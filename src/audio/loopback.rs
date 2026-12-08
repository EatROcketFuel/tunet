use crate::audio::capture::{decode_wasapi_buffer, WAVE_FORMAT_IEEE_FLOAT_TAG};
use crate::audio::ring::{
    compute_vu_level, convert_to_48k_stereo, AudioRing, TARGET_SAMPLE_RATE,
};
use parking_lot::Mutex;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use windows::core::{implement, Interface, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioCaptureClient, IAudioClient, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
    VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
use windows::Win32::System::Com::{
    CoInitializeEx, IAgileObject, IAgileObject_Impl, BLOB, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;

#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct ActivationHandler {
    event: windows::Win32::Foundation::HANDLE,
    result: Mutex<Option<windows::core::Result<IAudioClient>>>,
}

impl Drop for ActivationHandler {
    fn drop(&mut self) {
        unsafe {
            if !self.event.0.is_null() {
                let _ = CloseHandle(self.event);
            }
        }
    }
}

impl IAgileObject_Impl for ActivationHandler_Impl {}

impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationHandler_Impl {
    fn ActivateCompleted(
        &self,
        activateoperation: windows::core::Ref<'_, IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        unsafe {
            let res = (|| -> windows::core::Result<IAudioClient> {
                let op = activateoperation
                    .as_ref()
                    .ok_or_else(|| windows::core::Error::from_win32())?;
                let mut hr = windows::core::HRESULT(0);
                let mut unk = None;
                op.GetActivateResult(&mut hr, &mut unk)?;
                hr.ok()?;
                let unk = unk.ok_or_else(|| windows::core::Error::from_win32())?;
                unk.cast::<IAudioClient>()
            })();

            *self.result.lock() = Some(res);
            let _ = SetEvent(self.event);
        }
        Ok(())
    }
}

/// Activate a Windows 10 (20348+) / Windows 11 Process Loopback IAudioClient for a target PID.
unsafe fn activate_process_loopback(pid: u32) -> windows::core::Result<IAudioClient> {
    let event = CreateEventW(None, true, false, PCWSTR::null())?;

    let handler_obj = ActivationHandler {
        event,
        result: Mutex::new(None),
    };
    let handler: IActivateAudioInterfaceCompletionHandler = handler_obj.into();

    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };

    // Wrap PROPVARIANT in ManuallyDrop so Drop does NOT call PropVariantClear/CoTaskMemFree
    // on our stack-allocated AUDIOCLIENT_ACTIVATION_PARAMS pointer.
    let prop = ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                        pBlobData: (&mut params as *mut AUDIOCLIENT_ACTIVATION_PARAMS) as *mut u8,
                    },
                },
            }),
        },
    });

    let _op = ActivateAudioInterfaceAsync(
        VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        &IAudioClient::IID,
        Some(&*prop),
        &handler,
    )?;

    let wait_res = WaitForSingleObject(event, 3000);

    if wait_res != WAIT_OBJECT_0 {
        return Err(windows::core::Error::from_win32());
    }

    // Extract result via concrete impl pointer
    let imp: &ActivationHandler = windows::core::AsImpl::as_impl(&handler);
    let res = imp.result.lock().take();
    match res {
        Some(r) => r,
        None => Err(windows::core::Error::from_win32()),
    }
}

pub struct ProcessLoopbackHandle {
    pub pid: u32,
    pub stop: Arc<AtomicBool>,
    pub vu_bits: Arc<AtomicU32>,
    pub sinks: Arc<Mutex<Vec<Arc<AudioRing>>>>,
}

impl ProcessLoopbackHandle {
    pub fn vu(&self) -> f32 {
        f32::from_bits(self.vu_bits.load(Ordering::Relaxed))
    }

    pub fn set_sinks(&self, new_sinks: Vec<Arc<AudioRing>>) {
        *self.sinks.lock() = new_sinks;
    }

    pub fn stop_capture(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub fn spawn_process_loopback(exe_name: String, pid: u32) -> ProcessLoopbackHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let vu_bits = Arc::new(AtomicU32::new(0));
    let sinks: Arc<Mutex<Vec<Arc<AudioRing>>>> = Arc::new(Mutex::new(Vec::new()));

    let handle = ProcessLoopbackHandle {
        pid,
        stop: stop.clone(),
        vu_bits: vu_bits.clone(),
        sinks: sinks.clone(),
    };

    thread::Builder::new()
        .name(format!("loopback-{exe_name}-{pid}"))
        .spawn(move || {
            let _ = run_loopback_thread(pid, stop, vu_bits, sinks);
        })
        .ok();

    handle
}

fn run_loopback_thread(
    pid: u32,
    stop: Arc<AtomicBool>,
    vu_bits: Arc<AtomicU32>,
    sinks: Arc<Mutex<Vec<Arc<AudioRing>>>>,
) -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

        let client = activate_process_loopback(pid)?;

        // Process loopback requires specifying desired format (48kHz stereo f32)
        let wf = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT_TAG,
            nChannels: 2,
            nSamplesPerSec: TARGET_SAMPLE_RATE,
            nAvgBytesPerSec: TARGET_SAMPLE_RATE * 2 * 4,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };

        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            200_000, // 20ms
            0,
            &wf,
            None,
        )?;

        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;

        let mut raw_f32 = Vec::with_capacity(2048);
        let mut stereo_48k = Vec::with_capacity(2048);

        while !stop.load(Ordering::Relaxed) {
            let Ok(mut packet_len) = capture.GetNextPacketSize() else {
                break;
            };

            if packet_len == 0 {
                thread::sleep(Duration::from_millis(8));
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
                decode_wasapi_buffer(data_ptr, num_frames as usize, &wf, true, silent, &mut raw_f32);
                let _ = capture.ReleaseBuffer(num_frames);

                convert_to_48k_stereo(
                    &raw_f32,
                    wf.nChannels as usize,
                    wf.nSamplesPerSec,
                    &mut stereo_48k,
                );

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
    Ok(())
}
