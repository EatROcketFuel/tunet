use crate::audio::capture::{
    is_wasapi_float_format, WAVE_FORMAT_EXTENSIBLE_TAG,
};
use crate::audio::devices::open_device_by_id;
use crate::audio::ring::{compute_vu_level, AudioRing, TARGET_SAMPLE_RATE};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use windows::Win32::Media::Audio::{
    eRender, IAudioClient, IAudioRenderClient, AUDCLNT_SHAREMODE_SHARED, WAVE_FORMAT_PCM,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED};

#[derive(Clone)]
pub struct MixerInput {
    pub is_physical_mic: bool,
    pub volume: f32,
    pub ring: Arc<AudioRing>,
}

pub struct VirtualMicRenderHandle {
    pub device_id: String,
    pub stop: Arc<AtomicBool>,
    pub muted_except_mic: Arc<AtomicBool>,
    pub global_limiter: Arc<AtomicBool>,
    pub vu_bits: Arc<AtomicU32>,
    pub inputs: Arc<Mutex<Vec<MixerInput>>>,
}

impl VirtualMicRenderHandle {
    pub fn vu(&self) -> f32 {
        f32::from_bits(self.vu_bits.load(Ordering::Relaxed))
    }

    pub fn set_inputs(&self, new_inputs: Vec<MixerInput>) {
        *self.inputs.lock() = new_inputs;
    }

    pub fn set_muted_except_mic(&self, muted: bool) {
        self.muted_except_mic.store(muted, Ordering::Relaxed);
    }

    pub fn stop_render(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Smooth soft-clipper / brickwall limiter around -0.5 dBFS (~0.94)
#[inline]
fn apply_limiter(sample: f32) -> f32 {
    const THRESHOLD: f32 = 0.85;
    const CEILING: f32 = 0.96;
    let abs = sample.abs();
    if abs <= THRESHOLD {
        sample
    } else {
        let excess = abs - THRESHOLD;
        let headroom = CEILING - THRESHOLD;
        let shaped = THRESHOLD + headroom * (excess / headroom).tanh();
        shaped.copysign(sample)
    }
}

pub fn spawn_virtual_mic_render(
    device_id: String,
    muted_except_mic: bool,
    global_limiter: Arc<AtomicBool>,
) -> VirtualMicRenderHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let muted = Arc::new(AtomicBool::new(muted_except_mic));
    let vu_bits = Arc::new(AtomicU32::new(0));
    let inputs: Arc<Mutex<Vec<MixerInput>>> = Arc::new(Mutex::new(Vec::new()));

    let handle = VirtualMicRenderHandle {
        device_id: device_id.clone(),
        stop: stop.clone(),
        muted_except_mic: muted.clone(),
        global_limiter: global_limiter.clone(),
        vu_bits: vu_bits.clone(),
        inputs: inputs.clone(),
    };

    thread::Builder::new()
        .name("virtual-mic-render".into())
        .spawn(move || {
            let _ = run_render_loop(&device_id, stop, muted, global_limiter, vu_bits, inputs);
        })
        .ok();

    handle
}

fn run_render_loop(
    device_id: &str,
    stop: Arc<AtomicBool>,
    muted_except_mic: Arc<AtomicBool>,
    global_limiter: Arc<AtomicBool>,
    vu_bits: Arc<AtomicU32>,
    inputs: Arc<Mutex<Vec<MixerInput>>>,
) -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

        while !stop.load(Ordering::Relaxed) {
            let Ok(device) = open_device_by_id(eRender, Some(device_id)) else {
                vu_bits.store(0f32.to_bits(), Ordering::Relaxed);
                thread::sleep(Duration::from_millis(500));
                continue;
            };

            let Ok(client): windows::core::Result<IAudioClient> = device.Activate(CLSCTX_ALL, None)
            else {
                thread::sleep(Duration::from_millis(500));
                continue;
            };

            let Ok(mix_ptr) = client.GetMixFormat() else {
                thread::sleep(Duration::from_millis(500));
                continue;
            };

            let wf = *mix_ptr;
            let is_float = is_wasapi_float_format(mix_ptr);
            // 20ms buffer
            if client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 200_000, 0, mix_ptr, None)
                .is_err()
            {
                CoTaskMemFree(Some(mix_ptr as *const _));
                thread::sleep(Duration::from_millis(500));
                continue;
            }
            CoTaskMemFree(Some(mix_ptr as *const _));

            let Ok(buf_frames) = client.GetBufferSize() else {
                thread::sleep(Duration::from_millis(500));
                continue;
            };

            let Ok(render): windows::core::Result<IAudioRenderClient> = client.GetService() else {
                thread::sleep(Duration::from_millis(500));
                continue;
            };

            if client.Start().is_err() {
                thread::sleep(Duration::from_millis(500));
                continue;
            }

            let out_channels = wf.nChannels as usize;
            let out_rate = wf.nSamplesPerSec.max(8000);
            let mut mix_48k = Vec::<f32>::with_capacity(4096);
            let mut tmp_48k = Vec::<f32>::with_capacity(4096);

            while !stop.load(Ordering::Relaxed) {
                let Ok(padding) = client.GetCurrentPadding() else {
                    break;
                };
                let avail_frames = buf_frames.saturating_sub(padding) as usize;
                if avail_frames < 128 {
                    thread::sleep(Duration::from_millis(4));
                    continue;
                }

                // Compute how many 48kHz stereo frames correspond to avail_frames at out_rate
                let src_frames = if out_rate == TARGET_SAMPLE_RATE {
                    avail_frames
                } else {
                    ((avail_frames as f64) * (TARGET_SAMPLE_RATE as f64 / out_rate as f64))
                        .round()
                        .max(1.0) as usize
                };

                let src_samples = src_frames * 2;
                mix_48k.clear();
                mix_48k.resize(src_samples, 0.0);
                tmp_48k.resize(src_samples, 0.0);

                let mute_non_mic = muted_except_mic.load(Ordering::Relaxed);
                let input_list = inputs.lock().clone();

                for inp in &input_list {
                    // Always drain ring to avoid stale latency when unmuting
                    inp.ring.pop_into(&mut tmp_48k);
                    if mute_non_mic && !inp.is_physical_mic {
                        continue;
                    }
                    let gain = inp.volume;
                    if gain <= 0.0001 {
                        continue;
                    }
                    for (m, &s) in mix_48k.iter_mut().zip(tmp_48k.iter()) {
                        *m += s * gain;
                    }
                }

                if global_limiter.load(Ordering::Relaxed) {
                    for s in &mut mix_48k {
                        *s = apply_limiter(*s);
                    }
                } else {
                    for s in &mut mix_48k {
                        *s = s.clamp(-1.0, 1.0);
                    }
                }

                let vu = compute_vu_level(&mix_48k);
                vu_bits.store(vu.to_bits(), Ordering::Relaxed);

                let Ok(buf_ptr) = render.GetBuffer(avail_frames as u32) else {
                    break;
                };

                // Write into render buffer (with simple linear resampling if out_rate != 48k)
                let ratio = src_frames as f64 / avail_frames as f64;
                if is_float && wf.wBitsPerSample == 32 {
                    let dst = std::slice::from_raw_parts_mut(
                        buf_ptr as *mut f32,
                        avail_frames * out_channels,
                    );
                    for f in 0..avail_frames {
                        let sf = ((f as f64 * ratio) as usize).min(src_frames - 1);
                        let l = mix_48k[sf * 2];
                        let r = mix_48k[sf * 2 + 1];
                        let base = f * out_channels;
                        if out_channels == 1 {
                            dst[base] = 0.5 * (l + r);
                        } else {
                            dst[base] = l;
                            dst[base + 1] = r;
                            for c in 2..out_channels {
                                dst[base + c] = 0.0;
                            }
                        }
                    }
                } else if (wf.wFormatTag == WAVE_FORMAT_PCM as u16
                    || wf.wFormatTag == WAVE_FORMAT_EXTENSIBLE_TAG)
                    && wf.wBitsPerSample == 16
                {
                    let dst = std::slice::from_raw_parts_mut(
                        buf_ptr as *mut i16,
                        avail_frames * out_channels,
                    );
                    for f in 0..avail_frames {
                        let sf = ((f as f64 * ratio) as usize).min(src_frames - 1);
                        let l = (mix_48k[sf * 2].clamp(-1.0, 1.0) * 32767.0) as i16;
                        let r = (mix_48k[sf * 2 + 1].clamp(-1.0, 1.0) * 32767.0) as i16;
                        let base = f * out_channels;
                        if out_channels == 1 {
                            dst[base] = (((l as i32) + (r as i32)) / 2) as i16;
                        } else {
                            dst[base] = l;
                            dst[base + 1] = r;
                            for c in 2..out_channels {
                                dst[base + c] = 0;
                            }
                        }
                    }
                }

                let _ = render.ReleaseBuffer(avail_frames as u32, 0);
            }

            let _ = client.Stop();
            vu_bits.store(0f32.to_bits(), Ordering::Relaxed);
        }
    }
    Ok(())
}
