use crate::audio::render::MixerInput;
use crate::audio::ring::{apply_soft_limiter, compute_vu_level, volume_to_gain};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

pub const MAX_USB_MICS: usize = 8;

pub const USBIP_PORT: u16 = 3240;
pub const USBIP_VERSION: u16 = 0x0111;
pub const OP_REQ_IMPORT: u16 = 0x8003;
pub const OP_REP_IMPORT: u16 = 0x0003;
pub const OP_REQ_DEVLIST: u16 = 0x8005;
pub const OP_REP_DEVLIST: u16 = 0x0005;

const CMD_SUBMIT: u32 = 1;
const CMD_UNLINK: u32 = 2;
const RET_SUBMIT: u32 = 3;
const RET_UNLINK: u32 = 4;

const DIR_OUT: u32 = 0;
const DIR_IN: u32 = 1;
const SPEED_FULL: u32 = 2;
const NO_ISO_PACKETS: u32 = 0xFFFF_FFFF;

const STATUS_OK: i32 = 0;
const STATUS_INVALID: i32 = -22;
const STATUS_PIPE: i32 = -32;
const STATUS_CONNRESET: i32 = -104;

const DESC_DEVICE: u8 = 0x01;
const DESC_CONFIG: u8 = 0x02;
const DESC_STRING: u8 = 0x03;
const DESC_INTERFACE: u8 = 0x04;
const DESC_ENDPOINT: u8 = 0x05;
const DESC_CS_INTERFACE: u8 = 0x24;
const DESC_CS_ENDPOINT: u8 = 0x25;

/// One virtual USB Audio Class 1.0 Microphone (capture-only, no speaker endpoint).
pub struct UsbMicDevice {
    pub index: usize, // 1..=4
    pub bus_id: String,
    pub product: String,
    device_desc: Vec<u8>,
    config_desc: Vec<u8>,
    strings: HashMap<u8, Vec<u8>>,

    // USB control state
    state: Mutex<UsbControlState>,

    // Live audio mixer inputs -> mixed on demand into ISO IN packets
    pub inputs: Arc<Mutex<Vec<MixerInput>>>,
    pub muted_except_mic: Arc<AtomicBool>,
    pub global_limiter: Arc<AtomicBool>,
    pub vu_bits: Arc<AtomicU32>,

    // Connection telemetry
    pub attached: Arc<AtomicBool>,
    pub streaming: Arc<AtomicBool>,
}

struct UsbControlState {
    configuration: u8,
    alt_setting: [u8; 2], // interface 0 (AC), interface 1 (AS capture)
    sample_rate: u32,
    mute: bool,
    volume: i16,
}

fn utf16_string_desc(s: &str) -> Vec<u8> {
    let encoded: Vec<u16> = s.encode_utf16().take(126).collect();
    let len = 2 + encoded.len() * 2;
    let mut out = Vec::with_capacity(len);
    out.push(len as u8);
    out.push(DESC_STRING);
    for ch in encoded {
        out.extend_from_slice(&ch.to_le_bytes());
    }
    out
}

fn build_device_descriptor(index: usize) -> Vec<u8> {
    let pid: u16 = 0xCA10 + index as u16;
    let mut b = vec![0u8; 18];
    b[0] = 18;
    b[1] = DESC_DEVICE;
    b[2..4].copy_from_slice(&0x0110u16.to_le_bytes()); // USB 1.1 Full-Speed
    b[7] = 64; // EP0 max packet size
    b[8..10].copy_from_slice(&0xFFFFu16.to_le_bytes()); // local experimental VID
    b[10..12].copy_from_slice(&pid.to_le_bytes());
    b[12..14].copy_from_slice(&0x0001u16.to_le_bytes());
    b[14] = 1; // manufacturer
    b[15] = 2; // product
    b[16] = 3; // serial
    b[17] = 1; // bNumConfigurations
    b
}

/// Microphone-only UAC1 Configuration Descriptor (Interface 0 = AC, Interface 1 = Capture AS EP 0x81).
fn build_mic_only_config_descriptor() -> Vec<u8> {
    let mut b: Vec<u8> = Vec::with_capacity(128);

    // Configuration header (wTotalLength patched at the end)
    // bNumInterfaces = 2 (AC + Capture AS)
    b.extend_from_slice(&[9, DESC_CONFIG, 0, 0, 2, 1, 0, 0x80, 50]);

    // Interface 0: AudioControl
    b.extend_from_slice(&[9, DESC_INTERFACE, 0, 0, 0, 0x01, 0x01, 0x00, 0]);
    // UAC1 AC Header: 1 AudioStreaming interface (1), wTotalLength = 9 + 12 + 10 + 9 = 40
    b.extend_from_slice(&[9, DESC_CS_INTERFACE, 0x01, 0x00, 0x01, 40, 0, 1, 1]);
    // Input Terminal (ID=1, Microphone 0x0201, 2 channels L+R)
    b.extend_from_slice(&[12, DESC_CS_INTERFACE, 0x02, 1, 0x01, 0x02, 0, 2, 0x03, 0x00, 0, 0]);
    // Feature Unit (ID=2, Source=1, Master Mute + Volume)
    b.extend_from_slice(&[10, DESC_CS_INTERFACE, 0x06, 2, 1, 1, 0x03, 0x00, 0x00, 0]);
    // Output Terminal (ID=3, USB Streaming 0x0101, Source=2)
    b.extend_from_slice(&[9, DESC_CS_INTERFACE, 0x03, 3, 0x01, 0x01, 0, 2, 0]);

    // Interface 1: Capture AudioStreaming, Alternate 0 (zero bandwidth)
    b.extend_from_slice(&[9, DESC_INTERFACE, 1, 0, 0, 0x01, 0x02, 0x00, 0]);
    // Interface 1: Capture AudioStreaming, Alternate 1 (48kHz 16-bit Stereo, Synchronous IN EP 0x81)
    b.extend_from_slice(&[9, DESC_INTERFACE, 1, 1, 1, 0x01, 0x02, 0x00, 0]);
    // AS General (bTerminalLink = 3, bDelay = 1, wFormatTag = PCM 0x0001)
    b.extend_from_slice(&[7, DESC_CS_INTERFACE, 0x01, 3, 1, 0x01, 0x00]);
    // AS Format Type I (PCM, 2ch, 2 bytes/subframe, 16 bit, 48000 Hz = 0x00BB80)
    b.extend_from_slice(&[11, DESC_CS_INTERFACE, 0x02, 1, 2, 2, 16, 1, 0x80, 0xBB, 0x00]);
    // Standard Endpoint (IN EP1 = 0x81, Isochronous Synchronous 0x0D, wMaxPacketSize = 192 bytes, bInterval = 1ms)
    b.extend_from_slice(&[9, DESC_ENDPOINT, 0x81, 0x0D, 0xC0, 0x00, 1, 0, 0]);
    // Class-Specific Endpoint
    b.extend_from_slice(&[7, DESC_CS_ENDPOINT, 0x01, 0, 0, 0, 0]);

    let total = b.len() as u16;
    b[2..4].copy_from_slice(&total.to_le_bytes());
    b
}

impl UsbMicDevice {
    pub fn new(index: usize, global_limiter: Arc<AtomicBool>) -> Self {
        let product = format!("Tunet Mic {index}");
        let serial = format!("TUNET-MIC-{index:03}");
        let mut strings = HashMap::new();
        strings.insert(0, vec![4, DESC_STRING, 0x09, 0x04]); // en-US
        strings.insert(1, utf16_string_desc("Tunet"));
        strings.insert(2, utf16_string_desc(&product));
        strings.insert(3, utf16_string_desc(&serial));

        Self {
            index,
            bus_id: format!("1-{index}"),
            product,
            device_desc: build_device_descriptor(index),
            config_desc: build_mic_only_config_descriptor(),
            strings,
            state: Mutex::new(UsbControlState {
                configuration: 0,
                alt_setting: [0, 0],
                sample_rate: 48_000,
                mute: false,
                volume: 0,
            }),
            inputs: Arc::new(Mutex::new(Vec::new())),
            muted_except_mic: Arc::new(AtomicBool::new(false)),
            global_limiter,
            vu_bits: Arc::new(AtomicU32::new(0)),
            attached: Arc::new(AtomicBool::new(false)),
            streaming: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn set_inputs(&self, new_inputs: Vec<MixerInput>) {
        *self.inputs.lock() = new_inputs;
    }

    pub fn set_muted_except_mic(&self, muted: bool) {
        self.muted_except_mic.store(muted, Ordering::Relaxed);
    }

    pub fn vu(&self) -> f32 {
        f32::from_bits(self.vu_bits.load(Ordering::Relaxed))
    }

    pub fn is_attached(&self) -> bool {
        self.attached.load(Ordering::Relaxed)
    }

    pub fn is_streaming(&self) -> bool {
        self.streaming.load(Ordering::Relaxed)
    }

    fn capture_active(&self) -> bool {
        let st = self.state.lock();
        st.configuration == 1 && st.alt_setting[1] == 1
    }

    /// Mix all connected sources (Physical Mic + Process Loopbacks) directly into 16-bit stereo PCM bytes.
    /// Reuses caller-owned scratch buffers to avoid per-packet heap allocations.
    fn fill_capture_pcm(
        &self,
        out_bytes: &mut [u8],
        mix: &mut Vec<f32>,
        scratch: &mut Vec<f32>,
    ) {
        if !self.capture_active() {
            out_bytes.fill(0);
            self.vu_bits.store(0f32.to_bits(), Ordering::Relaxed);
            return;
        }

        let muted_by_usb = self.state.lock().mute;
        let sample_count = out_bytes.len() / 2; // 16-bit samples (interleaved L, R)
        if sample_count == 0 {
            return;
        }

        mix.clear();
        mix.resize(sample_count, 0.0);
        scratch.resize(sample_count, 0.0);

        let mute_non_mic = self.muted_except_mic.load(Ordering::Relaxed);
        {
            let inputs_guard = self.inputs.lock();
            for inp in inputs_guard.iter() {
                inp.ring.pop_into(scratch);
                if mute_non_mic && !inp.is_physical_mic {
                    continue;
                }
                let gain = volume_to_gain(inp.volume);
                if gain <= 0.0001 {
                    continue;
                }
                for (m, &s) in mix.iter_mut().zip(scratch.iter()) {
                    *m += s * gain;
                }
            }
        }

        if muted_by_usb {
            out_bytes.fill(0);
            self.vu_bits.store(0f32.to_bits(), Ordering::Relaxed);
            return;
        }

        let use_limiter = self.global_limiter.load(Ordering::Relaxed);
        for s in mix.iter_mut() {
            if use_limiter {
                *s = apply_soft_limiter(*s);
            } else {
                *s = s.clamp(-1.0, 1.0);
            }
        }

        let vu = compute_vu_level(mix);
        self.vu_bits.store(vu.to_bits(), Ordering::Relaxed);

        for (i, &sample) in mix.iter().enumerate() {
            let v = (sample * 32767.0).clamp(-32768.0, 32767.0) as i16;
            let bytes = v.to_le_bytes();
            out_bytes[i * 2] = bytes[0];
            out_bytes[i * 2 + 1] = bytes[1];
        }
    }

    fn handle_control(&self, setup: &[u8; 8], out: &[u8]) -> (Vec<u8>, i32) {
        let req_type = setup[0];
        let request = setup[1];
        let value = u16::from_le_bytes([setup[2], setup[3]]);
        let index = u16::from_le_bytes([setup[4], setup[5]]);
        let length = u16::from_le_bytes([setup[6], setup[7]]) as usize;

        let mut st = self.state.lock();
        let is_standard = (req_type & 0x60) == 0x00;

        if is_standard {
            match request {
                0x06 => {
                    // GET_DESCRIPTOR
                    let desc_type = (value >> 8) as u8;
                    let desc_idx = (value & 0xFF) as u8;
                    let data = match desc_type {
                        DESC_DEVICE if desc_idx == 0 => Some(self.device_desc.clone()),
                        DESC_CONFIG if desc_idx == 0 => Some(self.config_desc.clone()),
                        DESC_STRING => self.strings.get(&desc_idx).cloned(),
                        _ => None,
                    };
                    match data {
                        Some(mut v) => {
                            v.truncate(length);
                            return (v, STATUS_OK);
                        }
                        None => return (Vec::new(), STATUS_PIPE),
                    }
                }
                0x05 | 0x01 | 0x03 => return (Vec::new(), STATUS_OK), // SET_ADDRESS / CLEAR_FEATURE / SET_FEATURE
                0x09 => {
                    // SET_CONFIGURATION
                    let cfg = (value & 0xFF) as u8;
                    if cfg > 1 {
                        return (Vec::new(), STATUS_PIPE);
                    }
                    st.configuration = cfg;
                    st.alt_setting = [0, 0];
                    self.streaming.store(false, Ordering::Relaxed);
                    return (Vec::new(), STATUS_OK);
                }
                0x08 => {
                    // GET_CONFIGURATION
                    let mut v = vec![st.configuration];
                    v.truncate(length);
                    return (v, STATUS_OK);
                }
                0x0B => {
                    // SET_INTERFACE
                    let iface = (index & 0xFF) as u8;
                    let alt = (value & 0xFF) as u8;
                    if st.configuration != 1 || iface > 1 || alt > 1 || (iface == 0 && alt != 0) {
                        return (Vec::new(), STATUS_PIPE);
                    }
                    st.alt_setting[iface as usize] = alt;
                    self.streaming
                        .store(st.configuration == 1 && st.alt_setting[1] == 1, Ordering::Relaxed);
                    return (Vec::new(), STATUS_OK);
                }
                0x0A => {
                    // GET_INTERFACE
                    let iface = (index & 0xFF) as usize;
                    if iface > 1 {
                        return (Vec::new(), STATUS_PIPE);
                    }
                    let mut v = vec![st.alt_setting[iface]];
                    v.truncate(length);
                    return (v, STATUS_OK);
                }
                0x00 | 0x0C => {
                    // GET_STATUS / SYNCH_FRAME
                    let mut v = vec![0u8, 0u8];
                    v.truncate(length);
                    return (v, STATUS_OK);
                }
                _ => return (Vec::new(), STATUS_PIPE),
            }
        }

        // UAC1 Endpoint sampling frequency control (EP 0x81)
        let recipient = req_type & 0x1F;
        let selector = (value >> 8) as u8;
        let ep_addr = (index & 0xFF) as u8;
        if recipient == 0x02 && selector == 0x01 && ep_addr == 0x81 {
            match request {
                0x01 => {
                    // SET_CUR
                    if out.len() >= 3 {
                        let rate =
                            (out[0] as u32) | ((out[1] as u32) << 8) | ((out[2] as u32) << 16);
                        if rate != 48_000 {
                            return (Vec::new(), STATUS_PIPE);
                        }
                        st.sample_rate = rate;
                    }
                    return (Vec::new(), STATUS_OK);
                }
                0x81 => {
                    let mut v = rate24(st.sample_rate);
                    v.truncate(length);
                    return (v, STATUS_OK);
                }
                0x82 | 0x83 => {
                    let mut v = rate24(48_000);
                    v.truncate(length);
                    return (v, STATUS_OK);
                }
                0x84 => {
                    let mut v = rate24(1);
                    v.truncate(length);
                    return (v, STATUS_OK);
                }
                _ => {}
            }
        }

        // Feature Unit (ID=2 on Interface 0) mute/volume
        let entity_id = (index >> 8) as u8;
        let iface = (index & 0xFF) as u8;
        if recipient == 0x01 && iface == 0 && entity_id == 2 {
            match selector {
                0x01 => match request {
                    // MUTE_CONTROL
                    0x01 => {
                        if !out.is_empty() {
                            st.mute = out[0] != 0;
                        }
                        return (Vec::new(), STATUS_OK);
                    }
                    0x81 => {
                        let mut v = vec![if st.mute { 1 } else { 0 }];
                        v.truncate(length);
                        return (v, STATUS_OK);
                    }
                    _ => {}
                },
                0x02 => match request {
                    // VOLUME_CONTROL (1/256 dB)
                    0x01 => {
                        if out.len() >= 2 {
                            st.volume = i16::from_le_bytes([out[0], out[1]]);
                        }
                        return (Vec::new(), STATUS_OK);
                    }
                    0x81 => {
                        let mut v = st.volume.to_le_bytes().to_vec();
                        v.truncate(length);
                        return (v, STATUS_OK);
                    }
                    0x82 => {
                        let mut v = (-60i16 * 256).to_le_bytes().to_vec();
                        v.truncate(length);
                        return (v, STATUS_OK);
                    }
                    0x83 => {
                        let mut v = 0i16.to_le_bytes().to_vec();
                        v.truncate(length);
                        return (v, STATUS_OK);
                    }
                    0x84 => {
                        let mut v = 256i16.to_le_bytes().to_vec();
                        v.truncate(length);
                        return (v, STATUS_OK);
                    }
                    _ => {}
                },
                _ => {}
            }
        }

        (Vec::new(), STATUS_PIPE)
    }
}

fn rate24(rate: u32) -> Vec<u8> {
    vec![(rate & 0xFF) as u8, ((rate >> 8) & 0xFF) as u8, ((rate >> 16) & 0xFF) as u8]
}

pub struct UsbMicServer {
    pub devices: Vec<Arc<UsbMicDevice>>,
    stop: Arc<AtomicBool>,
    pub listening: Arc<AtomicBool>,
}

impl UsbMicServer {
    pub fn start(count: usize, global_limiter: Arc<AtomicBool>) -> Self {
        let devices: Vec<Arc<UsbMicDevice>> = (1..=count)
            .map(|i| Arc::new(UsbMicDevice::new(i, global_limiter.clone())))
            .collect();
        let stop = Arc::new(AtomicBool::new(false));
        let listening = Arc::new(AtomicBool::new(false));

        let devs_clone = devices.clone();
        let stop_clone = stop.clone();
        let listen_clone = listening.clone();

        thread::Builder::new()
            .name("tunet-usbip-server".into())
            .spawn(move || {
                let Ok(listener) = TcpListener::bind(("127.0.0.1", USBIP_PORT)) else {
                    log::error!("Failed to bind USB/IP server on 127.0.0.1:{USBIP_PORT}");
                    return;
                };
                let _ = listener.set_nonblocking(true);
                listen_clone.store(true, Ordering::Relaxed);

                while !stop_clone.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _addr)) => {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_nodelay(true);
                            let d = devs_clone.clone();
                            let s = stop_clone.clone();
                            thread::Builder::new()
                                .name("usbip-client".into())
                                .spawn(move || handle_client(stream, d, s))
                                .ok();
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(25));
                        }
                        Err(_) => break,
                    }
                }
                listen_clone.store(false, Ordering::Relaxed);
            })
            .ok();

        Self {
            devices,
            stop,
            listening,
        }
    }

    pub fn device_for_cable_index(&self, cable_index: usize) -> Option<Arc<UsbMicDevice>> {
        self.devices.iter().find(|d| d.index == cable_index).cloned()
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn read_u16_be(r: &mut impl Read) -> std::io::Result<u16> {
    let mut b = [0u8; 2];
    r.read_exact(&mut b)?;
    Ok(u16::from_be_bytes(b))
}

fn read_u32_be(r: &mut impl Read) -> std::io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_be_bytes(b))
}

fn read_i32_be(r: &mut impl Read) -> std::io::Result<i32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(i32::from_be_bytes(b))
}

fn write_op_header(w: &mut impl Write, code: u16, status: u32) -> std::io::Result<()> {
    let mut buf = [0u8; 8];
    buf[0..2].copy_from_slice(&USBIP_VERSION.to_be_bytes());
    buf[2..4].copy_from_slice(&code.to_be_bytes());
    buf[4..8].copy_from_slice(&status.to_be_bytes());
    w.write_all(&buf)
}

fn write_usb_device(w: &mut impl Write, d: &UsbMicDevice) -> std::io::Result<()> {
    let mut path = [0u8; 256];
    let path_str = format!("/sys/devices/platform/tunet-mics/{}", d.bus_id);
    let pb = path_str.as_bytes();
    path[..pb.len().min(255)].copy_from_slice(&pb[..pb.len().min(255)]);

    let mut bus_id = [0u8; 32];
    let bb = d.bus_id.as_bytes();
    bus_id[..bb.len().min(31)].copy_from_slice(&bb[..bb.len().min(31)]);

    let mut out = Vec::with_capacity(312);
    out.extend_from_slice(&path);
    out.extend_from_slice(&bus_id);
    out.extend_from_slice(&1u32.to_be_bytes()); // busnum
    out.extend_from_slice(&(d.index as u32).to_be_bytes()); // devnum
    out.extend_from_slice(&SPEED_FULL.to_be_bytes());
    let dev = &d.device_desc;
    let vid = u16::from_le_bytes([dev[8], dev[9]]);
    let pid = u16::from_le_bytes([dev[10], dev[11]]);
    let bcd = u16::from_le_bytes([dev[12], dev[13]]);
    out.extend_from_slice(&vid.to_be_bytes());
    out.extend_from_slice(&pid.to_be_bytes());
    out.extend_from_slice(&bcd.to_be_bytes());
    out.push(dev[4]); // bDeviceClass
    out.push(dev[5]); // bDeviceSubClass
    out.push(dev[6]); // bDeviceProtocol
    out.push(1); // bConfigurationValue
    out.push(dev[17]); // bNumConfigurations
    out.push(2); // bNumInterfaces (AC + Capture AS)
    w.write_all(&out)
}

#[derive(Clone, Copy)]
struct IsoPacket {
    offset: u32,
    length: u32,
    actual_length: u32,
    status: i32,
}

fn write_ret_submit(
    w: &mut impl Write,
    seq: u32,
    is_iso: bool,
    start_frame: u32,
    status: i32,
    actual_length: u32,
    data: &[u8],
    packets: &[IsoPacket],
    error_count: u32,
) -> std::io::Result<()> {
    let (actual, payload) = if status == STATUS_OK {
        (actual_length, data)
    } else {
        (0, &[][..])
    };
    let (num_pkts, sf) = if is_iso {
        (packets.len() as u32, start_frame)
    } else {
        (NO_ISO_PACKETS, 0)
    };

    let mut frame = Vec::with_capacity(48 + payload.len() + packets.len() * 16);
    frame.extend_from_slice(&RET_SUBMIT.to_be_bytes());
    frame.extend_from_slice(&seq.to_be_bytes());
    frame.extend_from_slice(&0u32.to_be_bytes()); // devid = 0
    frame.extend_from_slice(&0u32.to_be_bytes()); // direction = 0
    frame.extend_from_slice(&0u32.to_be_bytes()); // endpoint = 0
    frame.extend_from_slice(&status.to_be_bytes());
    frame.extend_from_slice(&actual.to_be_bytes());
    frame.extend_from_slice(&sf.to_be_bytes());
    frame.extend_from_slice(&num_pkts.to_be_bytes());
    frame.extend_from_slice(&error_count.to_be_bytes());
    frame.extend_from_slice(&0u64.to_be_bytes()); // padding
    frame.extend_from_slice(payload);
    for p in packets {
        frame.extend_from_slice(&p.offset.to_be_bytes());
        frame.extend_from_slice(&p.length.to_be_bytes());
        frame.extend_from_slice(&p.actual_length.to_be_bytes());
        frame.extend_from_slice(&p.status.to_be_bytes());
    }
    w.write_all(&frame)
}

fn write_ret_unlink(w: &mut impl Write, seq: u32, status: i32) -> std::io::Result<()> {
    let mut frame = [0u8; 48];
    frame[0..4].copy_from_slice(&RET_UNLINK.to_be_bytes());
    frame[4..8].copy_from_slice(&seq.to_be_bytes());
    frame[20..24].copy_from_slice(&status.to_be_bytes());
    w.write_all(&frame)
}

fn handle_client(stream: TcpStream, devices: Vec<Arc<UsbMicDevice>>, stop: Arc<AtomicBool>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let Ok(mut write_stream) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::with_capacity(64 * 1024, stream);

    let Ok(ver) = read_u16_be(&mut reader) else {
        return;
    };
    let Ok(code) = read_u16_be(&mut reader) else {
        return;
    };
    let Ok(_status) = read_u32_be(&mut reader) else {
        return;
    };
    if ver != USBIP_VERSION {
        return;
    }

    match code {
        OP_REQ_DEVLIST => {
            if write_op_header(&mut write_stream, OP_REP_DEVLIST, 0).is_err() {
                return;
            }
            if write_stream
                .write_all(&(devices.len() as u32).to_be_bytes())
                .is_err()
            {
                return;
            }
            for d in &devices {
                if write_usb_device(&mut write_stream, d).is_err() {
                    return;
                }
                // 2 interfaces: AudioControl + AudioStreaming capture
                let ifaces: [[u8; 4]; 2] = [[0x01, 0x01, 0x00, 0], [0x01, 0x02, 0x00, 0]];
                for iface in &ifaces {
                    if write_stream.write_all(iface).is_err() {
                        return;
                    }
                }
            }
        }
        OP_REQ_IMPORT => {
            let mut bus_raw = [0u8; 32];
            if reader.read_exact(&mut bus_raw).is_err() {
                return;
            }
            let bus_id = String::from_utf8_lossy(&bus_raw)
                .trim_end_matches('\0')
                .to_string();
            let Some(dev) = devices.iter().find(|d| d.bus_id == bus_id).cloned() else {
                let _ = write_op_header(&mut write_stream, OP_REP_IMPORT, 1);
                return;
            };
            if write_op_header(&mut write_stream, OP_REP_IMPORT, 0).is_err() {
                return;
            }
            if write_usb_device(&mut write_stream, &dev).is_err() {
                return;
            }
            let _ = reader.get_ref().set_read_timeout(None);
            dev.attached.store(true, Ordering::Relaxed);
            handle_urbs(&mut reader, write_stream, &dev, &stop);
            dev.attached.store(false, Ordering::Relaxed);
            dev.streaming.store(false, Ordering::Relaxed);
            dev.vu_bits.store(0f32.to_bits(), Ordering::Relaxed);
        }
        _ => {}
    }
}

struct IsoJob {
    seq: u32,
    is_iso: bool,
    start_frame: u32,
    buf_len: u32,
    iso_packets: Vec<IsoPacket>,
    deadline: Option<Instant>,
    cancel_flag: Arc<AtomicBool>,
}

fn handle_urbs(
    reader: &mut BufReader<TcpStream>,
    write_stream: TcpStream,
    device: &Arc<UsbMicDevice>,
    stop: &Arc<AtomicBool>,
) {
    let writer = Arc::new(Mutex::new(write_stream));
    let mut iso_next = Instant::now();
    let pending: Arc<Mutex<HashMap<u32, Arc<AtomicBool>>>> = Arc::new(Mutex::new(HashMap::new()));
    let session_dead = Arc::new(AtomicBool::new(false));

    // Single persistent worker thread for all ISO IN URBs on this USB device (zero thread churn!)
    let (iso_tx, iso_rx) = mpsc::channel::<IsoJob>();
    {
        let dev = device.clone();
        let w_arc = writer.clone();
        let pend = pending.clone();
        let dead = session_dead.clone();
        let stp = stop.clone();

        let _ = thread::Builder::new()
            .name(format!("usbip-iso-{}", device.index))
            .spawn(move || {
                let mut pcm = Vec::<u8>::with_capacity(8192);
                let mut mix = Vec::<f32>::with_capacity(4096);
                let mut scratch = Vec::<f32>::with_capacity(4096);

                while let Ok(mut job) = iso_rx.recv() {
                    if let Some(dl) = job.deadline {
                        while !job.cancel_flag.load(Ordering::Relaxed)
                            && !stp.load(Ordering::Relaxed)
                            && !dead.load(Ordering::Relaxed)
                        {
                            let now = Instant::now();
                            if now >= dl {
                                break;
                            }
                            let rem = dl.saturating_duration_since(now);
                            // Sleep in clean chunks instead of busy-waiting
                            thread::sleep(rem.min(Duration::from_millis(5)));
                        }
                    }

                    pend.lock().remove(&job.seq);

                    if job.cancel_flag.load(Ordering::Relaxed) || stp.load(Ordering::Relaxed) {
                        for p in &mut job.iso_packets {
                            p.actual_length = 0;
                            p.status = STATUS_CONNRESET;
                        }
                        let mut w = w_arc.lock();
                        let _ = write_ret_submit(
                            &mut *w,
                            job.seq,
                            job.is_iso,
                            job.start_frame,
                            STATUS_CONNRESET,
                            0,
                            &[],
                            &job.iso_packets,
                            job.iso_packets.len() as u32,
                        );
                        continue;
                    }

                    if dead.load(Ordering::Relaxed) {
                        break;
                    }

                    let total_len: usize = if job.iso_packets.is_empty() {
                        job.buf_len as usize
                    } else {
                        let sum: usize = job.iso_packets.iter().map(|p| p.length as usize).sum();
                        if job.buf_len > 0 {
                            sum.min(job.buf_len as usize)
                        } else {
                            sum
                        }
                    };

                    pcm.resize(total_len, 0);
                    dev.fill_capture_pcm(&mut pcm, &mut mix, &mut scratch);

                    let mut remaining = pcm.len();
                    for p in &mut job.iso_packets {
                        p.status = STATUS_OK;
                        let wanted = (p.length as usize).min(remaining);
                        p.actual_length = wanted as u32;
                        remaining -= wanted;
                    }

                    let mut w = w_arc.lock();
                    if write_ret_submit(
                        &mut *w,
                        job.seq,
                        job.is_iso,
                        job.start_frame,
                        STATUS_OK,
                        pcm.len() as u32,
                        &pcm,
                        &job.iso_packets,
                        0,
                    )
                    .is_err()
                    {
                        dead.store(true, Ordering::Relaxed);
                        break;
                    }
                }
            });
    }

    while !stop.load(Ordering::Relaxed) && !session_dead.load(Ordering::Relaxed) {
        let Ok(cmd) = read_u32_be(reader) else { break };
        let Ok(seq) = read_u32_be(reader) else { break };
        let Ok(_devid) = read_u32_be(reader) else { break };
        let Ok(direction) = read_u32_be(reader) else { break };
        let Ok(endpoint) = read_u32_be(reader) else { break };

        match cmd {
            CMD_SUBMIT => {
                let Ok(_flags) = read_u32_be(reader) else { break };
                let Ok(buf_len) = read_u32_be(reader) else { break };
                let Ok(start_frame) = read_u32_be(reader) else { break };
                let Ok(num_packets) = read_u32_be(reader) else { break };
                let Ok(_interval) = read_u32_be(reader) else { break };
                let mut setup = [0u8; 8];
                if reader.read_exact(&mut setup).is_err() {
                    break;
                }
                if buf_len > 16 * 1024 * 1024 {
                    break;
                }
                let mut out_data = Vec::new();
                if direction == DIR_OUT && buf_len > 0 {
                    out_data.resize(buf_len as usize, 0);
                    if reader.read_exact(&mut out_data).is_err() {
                        break;
                    }
                }
                let is_iso = num_packets != NO_ISO_PACKETS && num_packets != 0;
                let mut iso_packets = Vec::new();
                if is_iso {
                    if num_packets > 4096 {
                        break;
                    }
                    iso_packets.reserve(num_packets as usize);
                    let mut ok = true;
                    for _ in 0..num_packets {
                        let (Ok(offset), Ok(length), Ok(actual_length), Ok(status)) = (
                            read_u32_be(reader),
                            read_u32_be(reader),
                            read_u32_be(reader),
                            read_i32_be(reader),
                        ) else {
                            ok = false;
                            break;
                        };
                        iso_packets.push(IsoPacket {
                            offset,
                            length,
                            actual_length,
                            status,
                        });
                    }
                    if !ok {
                        break;
                    }
                }

                // Control requests on EP 0 are handled synchronously to preserve enumeration order
                if endpoint == 0 {
                    let (mut resp_data, status) = device.handle_control(&setup, &out_data);
                    if resp_data.len() > buf_len as usize {
                        resp_data.truncate(buf_len as usize);
                    }
                    let actual = if direction == DIR_OUT && status == STATUS_OK {
                        resp_data.clear();
                        out_data.len() as u32
                    } else {
                        resp_data.len() as u32
                    };
                    let mut w = writer.lock();
                    if write_ret_submit(&mut *w, seq, false, 0, status, actual, &resp_data, &[], 0)
                        .is_err()
                    {
                        break;
                    }
                    continue;
                }

                // Isochronous IN capture on EP 1 (0x81) -> dispatch to single persistent worker
                if endpoint == 1 && direction == DIR_IN {
                    let deadline = if is_iso {
                        let dur = Duration::from_millis((num_packets as u64).min(250));
                        let now = Instant::now();
                        let base = if iso_next < now { now } else { iso_next };
                        let dl = base + dur;
                        iso_next = dl;
                        Some(dl)
                    } else {
                        None
                    };

                    let cancel_flag = Arc::new(AtomicBool::new(false));
                    pending.lock().insert(seq, cancel_flag.clone());

                    if iso_tx
                        .send(IsoJob {
                            seq,
                            is_iso,
                            start_frame,
                            buf_len,
                            iso_packets,
                            deadline,
                            cancel_flag,
                        })
                        .is_err()
                    {
                        break;
                    }
                } else {
                    for p in &mut iso_packets {
                        p.actual_length = 0;
                        p.status = STATUS_PIPE;
                    }
                    let mut w = writer.lock();
                    if write_ret_submit(
                        &mut *w,
                        seq,
                        is_iso,
                        start_frame,
                        STATUS_PIPE,
                        0,
                        &[],
                        &iso_packets,
                        iso_packets.len() as u32,
                    )
                    .is_err()
                    {
                        break;
                    }
                }
            }
            CMD_UNLINK => {
                let Ok(target_seq) = read_u32_be(reader) else { break };
                let mut reserved = [0u8; 24];
                if reader.read_exact(&mut reserved).is_err() {
                    break;
                }
                let found = if let Some(flag) = pending.lock().get(&target_seq) {
                    flag.store(true, Ordering::Relaxed);
                    true
                } else {
                    false
                };
                let status = if found { STATUS_CONNRESET } else { STATUS_OK };
                let mut w = writer.lock();
                if write_ret_unlink(&mut *w, seq, status).is_err() {
                    break;
                }
            }
            _ => break,
        }
    }

    session_dead.store(true, Ordering::Relaxed);
    for (_, flag) in pending.lock().drain() {
        flag.store(true, Ordering::Relaxed);
    }
}

/// Locate installed `usbip.exe` from `usbip-win2` without spawning any console process.
pub fn find_usbip_exe() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files\USBip\usbip.exe",
        r"C:\Program Files\usbip-win2\usbip.exe",
        r"C:\Program Files\usbip\usbip.exe",
        r"C:\Program Files (x86)\USBip\usbip.exe",
        r"C:\Program Files (x86)\usbip-win2\usbip.exe",
    ];
    for c in candidates {
        let p = PathBuf::from(c);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let p = dir.join("usbip.exe");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Open the official signed `usbip-win2` releases page in the user's browser.
pub fn open_usbip_driver_page() {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    let url: Vec<u16> = "https://github.com/vadimgrn/usbip-win2/releases/latest\0"
        .encode_utf16()
        .collect();
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(url.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Automatically sync attached USB microphones (`1-1..1-count`) in the background.
/// Tries silent non-elevated `usbip.exe` first; falls back to a single hidden elevated call if needed.
pub fn sync_usb_mics_async(count: usize) {
    let target_count = count.clamp(1, MAX_USB_MICS);
    let _ = thread::Builder::new()
        .name("usbip-sync".into())
        .spawn(move || {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;

            let Some(usbip) = find_usbip_exe() else {
                return;
            };

            // Give the local TCP listener a moment on cold start
            thread::sleep(Duration::from_millis(150));

            // Try direct silent detach + attach first (works without UAC if user/driver permits)
            let mut all_ok = true;
            if let Ok(out) = Command::new(&usbip)
                .arg("port")
                .creation_flags(CREATE_NO_WINDOW)
                .output()
            {
                let text = String::from_utf8_lossy(&out.stdout);
                let mut cur_port: Option<String> = None;
                for line in text.lines() {
                    let t = line.trim();
                    if let Some(rest) = t.strip_prefix("Port ") {
                        if let Some((num, _)) = rest.split_once(':') {
                            cur_port = Some(num.trim().to_string());
                            continue;
                        }
                    }
                    if t.contains("127.0.0.1:3240") {
                        if let Some(p) = cur_port.take() {
                            match Command::new(&usbip)
                                .args(["detach", "-p", &p])
                                .creation_flags(CREATE_NO_WINDOW)
                                .output()
                            {
                                Ok(r) if r.status.success() => {}
                                _ => all_ok = false,
                            }
                        }
                    }
                }
            }

            if all_ok {
                for i in 1..=target_count {
                    match Command::new(&usbip)
                        .args(["attach", "-r", "127.0.0.1", "-b", &format!("1-{i}")])
                        .creation_flags(CREATE_NO_WINDOW)
                        .output()
                    {
                        Ok(r) if r.status.success() => {}
                        _ => {
                            all_ok = false;
                            break;
                        }
                    }
                }
            }

            if !all_ok {
                let _ = attach_usb_mics_elevated(target_count);
            }
        });
}

/// Attach `Tunet Mic 1..=count` via elevated `usbip.exe` (single UAC prompt).
pub fn attach_usb_mics_elevated(count: usize) -> Result<(), String> {
    let usbip = find_usbip_exe().ok_or_else(|| {
        "Драйвер usbip-win2 не найден. Сначала установите его по кнопке выше.".to_string()
    })?;
    let usbip_str = usbip.to_string_lossy().replace('\'', "''");

    let mut script = format!(
        "$u = '{usbip_str}'; \
         $ports = & $u port 2>&1; \
         $cur = $null; \
         foreach ($line in $ports) {{ \
             if ($line -match '^Port\\s+(\\d+):') {{ $cur = $Matches[1] }} \
             elseif ($cur -and $line -match '127\\.0\\.0\\.1:3240') {{ & $u detach -p $cur | Out-Null; $cur = $null }} \
         }}; "
    );
    for i in 1..=count {
        script.push_str(&format!("& $u attach -r 127.0.0.1 -b 1-{i} | Out-Null; "));
    }

    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let verb: Vec<u16> = "runas\0".encode_utf16().collect();
    let file: Vec<u16> = "powershell.exe\0".encode_utf16().collect();
    let args = format!("-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -Command \"{script}\"\0");
    let args_w: Vec<u16> = args.encode_utf16().collect();

    unsafe {
        let res = ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(args_w.as_ptr()),
            PCWSTR::null(),
            SW_HIDE,
        );
        if (res.0 as isize) <= 32 {
            return Err("Не удалось запустить подключение USB-микрофонов от Администратора.".to_string());
        }
    }
    Ok(())
}

/// Detach any Tunet USB microphones on exit (best effort, no console window).
pub fn detach_usb_mics_best_effort() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let Some(usbip) = find_usbip_exe() else {
        return;
    };
    let Ok(out) = Command::new(&usbip)
        .arg("port")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut cur_port: Option<String> = None;
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Port ") {
            if let Some((num, _)) = rest.split_once(':') {
                cur_port = Some(num.trim().to_string());
                continue;
            }
        }
        if t.contains("127.0.0.1:3240") {
            if let Some(p) = cur_port.take() {
                let _ = Command::new(&usbip)
                    .args(["detach", "-p", &p])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output();
            }
        }
    }
}
