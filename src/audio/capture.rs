use crate::audio::devices::open_device_by_id;
use crate::audio::ring::{compute_vu_level, convert_to_48k_stereo, volume_to_gain, AudioRing};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use windows::core::GUID;
use windows::Win32::Media::Audio::{
    eCapture, IAudioCaptureClient, IAudioClient, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_SHAREMODE_SHARED, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVE_FORMAT_PCM,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED};

pub const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;
pub const WAVE_FORMAT_EXTENSIBLE_TAG: u16 = 0xFFFE;
pub const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
    GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

/// Determine if a WASAPI mix_ptr points to IEEE float32 format (before freeing mix_ptr)
pub unsafe fn is_wasapi_float_format(wf_ptr: *const WAVEFORMATEX) -> bool {
    let wf = *wf_ptr;
    if wf.wFormatTag == WAVE_FORMAT_IEEE_FLOAT_TAG {
        true
    } else if wf.wFormatTag == WAVE_FORMAT_EXTENSIBLE_TAG {
        let ext = wf_ptr as *const WAVEFORMATEXTENSIBLE;
        let sub = std::ptr::addr_of!((*ext).SubFormat).read_unaligned();
        sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
    } else {
        false
    }
}

/// Convert raw WASAPI buffer (float32 or pcm16) into interleaved f32 samples
pub unsafe fn decode_wasapi_buffer(
    ptr: *const u8,
    frames: usize,
    wf: &WAVEFORMATEX,
    is_float: bool,
    is_silent: bool,
    out_f32: &mut Vec<f32>,
) {
    let channels = wf.nChannels as usize;
    let total = frames * channels;
    out_f32.clear();
    out_f32.resize(total, 0.0);
    if is_silent || ptr.is_null() || total == 0 {
        return;
    }

    if is_float && wf.wBitsPerSample == 32 {
        let slice = std::slice::from_raw_parts(ptr as *const f32, total);
        out_f32.copy_from_slice(slice);
    } else if (wf.wFormatTag == WAVE_FORMAT_PCM as u16 || wf.wFormatTag == WAVE_FORMAT_EXTENSIBLE_TAG)
        && wf.wBitsPerSample == 16
    {
        let slice = std::slice::from_raw_parts(ptr as *const i16, total);
        for (dst, &src) in out_f32.iter_mut().zip(slice.iter()) {
            *dst = src as f32 / 32768.0;
        }
    } else if wf.wBitsPerSample == 32 {
        let slice = std::slice::from_raw_parts(ptr as *const i32, total);
        for (dst, &src) in out_f32.iter_mut().zip(slice.iter()) {
            *dst = src as f32 / 2147483648.0;
        }
    }
}

pub struct MicCaptureHandle {
    pub stop: Arc<AtomicBool>,
    pub vu_bits: Arc<AtomicU32>,
    pub volume_bits: Arc<AtomicU32>,
    pub sinks: Arc<Mutex<Vec<Arc<AudioRing>>>>,
    pub device_id: Option<String>,
}

impl MicCaptureHandle {
    pub fn vu(&self) -> f32 {
        f32::from_bits(self.vu_bits.load(Ordering::Relaxed))
    }

    pub fn set_volume(&self, vol: f32) {
        self.volume_bits.store(vol.to_bits(), Ordering::Relaxed);
    }

    pub fn set_sinks(&self, new_sinks: Vec<Arc<AudioRing>>) {
        *self.sinks.lock() = new_sinks;
    }

    pub fn stop_capture(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub fn spawn_mic_capture(device_id: Option<String>, initial_volume: f32) -> MicCaptureHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let vu_bits = Arc::new(AtomicU32::new(0));
    let volume_bits = Arc::new(AtomicU32::new(initial_volume.to_bits()));
    let sinks: Arc<Mutex<Vec<Arc<AudioRing>>>> = Arc::new(Mutex::new(Vec::new()));

    let handle = MicCaptureHandle {
        stop: stop.clone(),
        vu_bits: vu_bits.clone(),
        volume_bits: volume_bits.clone(),
        sinks: sinks.clone(),
        device_id: device_id.clone(),
    };

    thread::Builder::new()
        .name("mic-capture".into())
        .spawn(move || {
            let _ = run_mic_loop(device_id.as_deref(), stop, vu_bits, volume_bits, sinks);
        })
        .ok();

    handle
}

fn run_mic_loop(
    device_id: Option<&str>,
    stop: Arc<AtomicBool>,
    vu_bits: Arc<AtomicU32>,
    volume_bits: Arc<AtomicU32>,
    sinks: Arc<Mutex<Vec<Arc<AudioRing>>>>,
) -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

        while !stop.load(Ordering::Relaxed) {
            let Ok(device) = open_device_by_id(eCapture, device_id) else {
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
            // 20ms buffer = 200,000 * 100ns
            if client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 200_000, 0, mix_ptr, None)
                .is_err()
            {
                CoTaskMemFree(Some(mix_ptr as *const _));
                thread::sleep(Duration::from_millis(500));
                continue;
            }
            CoTaskMemFree(Some(mix_ptr as *const _));

            let Ok(capture): windows::core::Result<IAudioCaptureClient> = client.GetService()
            else {
                thread::sleep(Duration::from_millis(500));
                continue;
            };

            if client.Start().is_err() {
                thread::sleep(Duration::from_millis(500));
                continue;
            }

            let mut raw_f32 = Vec::with_capacity(2048);
            let mut stereo_48k = Vec::with_capacity(2048);

            while !stop.load(Ordering::Relaxed) {
                let Ok(mut packet_len) = capture.GetNextPacketSize() else {
                    break;
                };

                if packet_len == 0 {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }

                while packet_len > 0 {
                    let mut data_ptr = std::ptr::null_mut();
                    let mut num_frames = 0u32;
                    let mut flags = 0u32;

                    if capture
                        .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                        .is_err()
                    {
                        break;
                    }

                    let silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
                    decode_wasapi_buffer(data_ptr, num_frames as usize, &wf, is_float, silent, &mut raw_f32);
                    let _ = capture.ReleaseBuffer(num_frames);

                    convert_to_48k_stereo(
                        &raw_f32,
                        wf.nChannels as usize,
                        wf.nSamplesPerSec,
                        &mut stereo_48k,
                    );

                    let vol = f32::from_bits(volume_bits.load(Ordering::Relaxed));
                    let gain = volume_to_gain(vol);
                    if (gain - 1.0).abs() > 0.001 {
                        for s in &mut stereo_48k {
                            *s *= gain;
                        }
                    }

                    let vu = compute_vu_level(&stereo_48k);
                    vu_bits.store(vu.to_bits(), Ordering::Relaxed);

                    let sink_list = sinks.lock().clone();
                    for ring in sink_list {
                        ring.push(&stereo_48k);
                    }

                    packet_len = capture.GetNextPacketSize().unwrap_or(0);
                }
            }

            let _ = client.Stop();
            vu_bits.store(0f32.to_bits(), Ordering::Relaxed);
        }
    }
    Ok(())
}
