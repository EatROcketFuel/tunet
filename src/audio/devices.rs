use windows::core::{GUID, PCWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, EDataFlow, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ,
};

/// PKEY_Device_FriendlyName = {a45c254e-df1c-4efd-8020-67d146a850e0}, 14
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

#[derive(Debug, Clone)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub is_sound_router_cable: bool,
}

fn read_device_info(dev: &IMMDevice) -> Option<AudioDeviceInfo> {
    unsafe {
        let id_pwstr = dev.GetId().ok()?;
        let id = id_pwstr.to_string().ok()?;
        CoTaskMemFree(Some(id_pwstr.0 as *const _));

        let store = dev.OpenPropertyStore(STGM_READ).ok()?;
        let mut prop = store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME).ok()?;
        let name = prop.to_string();
        let _ = PropVariantClear(&mut prop);

        let lower = name.to_lowercase();
        let is_sound_router_cable =
            lower.contains("tunet") || lower.contains("soundrouter");

        Some(AudioDeviceInfo {
            id,
            name,
            is_sound_router_cable,
        })
    }
}

fn enumerate_devices(flow: EDataFlow) -> Vec<AudioDeviceInfo> {
    let mut out = Vec::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return out;
        };

        let Ok(collection) = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else {
            return out;
        };

        let count = collection.GetCount().unwrap_or(0);
        for i in 0..count {
            if let Ok(dev) = collection.Item(i) {
                if let Some(info) = read_device_info(&dev) {
                    out.push(info);
                }
            }
        }
    }
    // Sort SoundRouter cables to the top
    out.sort_by(|a, b| {
        b.is_sound_router_cable
            .cmp(&a.is_sound_router_cable)
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

/// List active render endpoints (we write mixed audio into SoundRouter Input N or virtual cables)
pub fn list_render_devices() -> Vec<AudioDeviceInfo> {
    enumerate_devices(eRender)
}

/// List active capture endpoints (physical microphones)
pub fn list_capture_devices() -> Vec<AudioDeviceInfo> {
    enumerate_devices(eCapture)
}

/// Open a specific IMMDevice by ID, or default device for `flow` if `id` is None
pub fn open_device_by_id(flow: EDataFlow, id: Option<&str>) -> windows::core::Result<IMMDevice> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        if let Some(dev_id) = id {
            let wide: Vec<u16> = dev_id.encode_utf16().chain(std::iter::once(0)).collect();
            if let Ok(dev) = enumerator.GetDevice(PCWSTR(wide.as_ptr())) {
                return Ok(dev);
            }
        }
        enumerator.GetDefaultAudioEndpoint(flow, eConsole)
    }
}
