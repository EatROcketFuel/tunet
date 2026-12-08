pub mod capture;
pub mod devices;
pub mod loopback;
pub mod render;
pub mod ring;

use crate::audio::capture::{spawn_mic_capture, MicCaptureHandle};
use crate::audio::devices::{list_capture_devices, list_render_devices, AudioDeviceInfo};
use crate::audio::loopback::{spawn_process_loopback, ProcessLoopbackHandle};
use crate::audio::render::{spawn_virtual_mic_render, MixerInput, VirtualMicRenderHandle};
use crate::audio::ring::AudioRing;
use crate::config::{AppConfig, CableNode, NodeId};
use crate::process::list_process_pids_fast;
use crate::usbip::{
    detach_usb_mics_best_effort, find_usbip_exe, sync_usb_mics_async, UsbMicServer, MAX_USB_MICS,
};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default)]
pub struct AudioSnapshot {
    pub mic_vu: f32,
    pub node_out_vu: HashMap<String, f32>, // captured process audio level
    pub node_in_vu: HashMap<String, f32>,  // mixed virtual mic output level
    pub active_processes: HashSet<String>, // exe_names currently running
    pub render_devices: Vec<AudioDeviceInfo>,
    pub capture_devices: Vec<AudioDeviceInfo>,
    pub driver_cables_count: usize,
    pub usbip_installed: bool,
    pub usb_mics_attached: usize,
    pub usb_mic_attached_map: HashMap<usize, bool>,
    pub usb_mic_streaming_map: HashMap<usize, bool>,
}

pub struct AudioEngine {
    desired_config: Arc<Mutex<AppConfig>>,
    config_dirty: Arc<AtomicBool>,
    global_limiter: Arc<AtomicBool>,
    snapshot: Arc<Mutex<AudioSnapshot>>,
    stop: Arc<AtomicBool>,
}

impl AudioEngine {
    pub fn start(initial_config: AppConfig) -> Self {
        let global_limiter = Arc::new(AtomicBool::new(initial_config.global_limiter_enabled));
        let desired_config = Arc::new(Mutex::new(initial_config));
        let config_dirty = Arc::new(AtomicBool::new(true));
        let snapshot = Arc::new(Mutex::new(AudioSnapshot::default()));
        let stop = Arc::new(AtomicBool::new(false));

        let eng = Self {
            desired_config: desired_config.clone(),
            config_dirty: config_dirty.clone(),
            global_limiter: global_limiter.clone(),
            snapshot: snapshot.clone(),
            stop: stop.clone(),
        };

        thread::Builder::new()
            .name("audio-orchestrator".into())
            .spawn(move || {
                run_orchestrator(desired_config, config_dirty, global_limiter, snapshot, stop);
            })
            .ok();

        eng
    }

    pub fn update_config(&self, cfg: &AppConfig) {
        self.global_limiter
            .store(cfg.global_limiter_enabled, Ordering::Relaxed);
        *self.desired_config.lock() = cfg.clone();
        self.config_dirty.store(true, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> AudioSnapshot {
        self.snapshot.lock().clone()
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub fn resolve_cable_device_id(
    cable: &CableNode,
    render_devices: &[AudioDeviceInfo],
) -> Option<String> {
    if let Some(ref custom) = cable.device_id {
        if render_devices.iter().any(|d| &d.id == custom) {
            return Some(custom.clone());
        }
    }
    let needle = format!("cable {}", cable.cable_index);
    if let Some(d) = render_devices
        .iter()
        .find(|d| d.is_sound_router_cable && d.name.to_lowercase().contains(&needle))
    {
        return Some(d.id.clone());
    }
    render_devices
        .iter()
        .filter(|d| d.is_sound_router_cable)
        .nth(cable.cable_index.saturating_sub(1))
        .map(|d| d.id.clone())
}

fn run_orchestrator(
    desired_config: Arc<Mutex<AppConfig>>,
    config_dirty: Arc<AtomicBool>,
    global_limiter: Arc<AtomicBool>,
    snapshot: Arc<Mutex<AudioSnapshot>>,
    stop: Arc<AtomicBool>,
) {
    let usb_server = UsbMicServer::start(MAX_USB_MICS, global_limiter.clone());
    let mut usbip_installed = find_usbip_exe().is_some();

    // Automatically attach the configured number of USB microphones on startup!
    if usbip_installed {
        let initial_count = desired_config.lock().cable_nodes.len().max(1);
        sync_usb_mics_async(initial_count);
    }

    let mut mic_handle: Option<MicCaptureHandle> = None;
    let mut loopbacks: HashMap<String, ProcessLoopbackHandle> = HashMap::new();
    let mut renders: HashMap<String, VirtualMicRenderHandle> = HashMap::new();

    let mut last_device_scan = Instant::now() - Duration::from_secs(10);
    let mut last_process_scan = Instant::now() - Duration::from_secs(10);
    let mut cached_renders = Vec::new();
    let mut cached_captures = Vec::new();
    let mut active_pids: HashMap<String, u32> = HashMap::new();

    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        let mut need_rewire = config_dirty.swap(false, Ordering::Relaxed);

        if now.duration_since(last_device_scan) >= Duration::from_secs(6) {
            cached_renders = list_render_devices();
            cached_captures = list_capture_devices();
            usbip_installed = find_usbip_exe().is_some();
            last_device_scan = now;
        }

        let cfg = desired_config.lock().clone();

        // Fast ToolHelp32 PID check every 2.5s (no EnumWindows/OpenProcess overhead!)
        if now.duration_since(last_process_scan) >= Duration::from_millis(2500) || need_rewire {
            let pid_map = list_process_pids_fast();
            let mut new_pids = HashMap::new();
            for node in &cfg.nodes {
                let base_exe = node.base_exe_name().to_lowercase();
                if let Some(pids) = pid_map.get(&base_exe) {
                    if let Some(target_pid) = node.target_pid {
                        if pids.contains(&target_pid) {
                            new_pids.insert(node.exe_name.clone(), target_pid);
                        }
                    } else if let Some(&pid) = pids.first() {
                        new_pids.insert(node.exe_name.clone(), pid);
                    }
                }
            }
            if new_pids != active_pids {
                active_pids = new_pids;
                need_rewire = true;
            }
            last_process_scan = now;
        }

        // Reconcile Physical Mic capture
        let mic_changed = match &mic_handle {
            None => true,
            Some(h) => h.device_id != cfg.physical_mic_device_id,
        };
        if mic_changed {
            if let Some(old) = mic_handle.take() {
                old.stop_capture();
            }
            mic_handle = Some(spawn_mic_capture(
                cfg.physical_mic_device_id.clone(),
                cfg.physical_mic_volume,
            ));
            need_rewire = true;
        } else if let Some(ref h) = mic_handle {
            h.set_volume(cfg.physical_mic_volume);
        }

        if need_rewire {
            // 1. Reconcile process loopbacks (for any node that exists in graph & is running)
            let wanted_exes: HashSet<String> = cfg
                .nodes
                .iter()
                .filter(|n| active_pids.contains_key(&n.exe_name))
                .map(|n| n.exe_name.clone())
                .collect();

            loopbacks.retain(|exe, handle| {
                let keep = wanted_exes.contains(exe)
                    && active_pids.get(exe).copied() == Some(handle.pid);
                if !keep {
                    handle.stop_capture();
                }
                keep
            });

            for exe in &wanted_exes {
                if !loopbacks.contains_key(exe) {
                    if let Some(&pid) = active_pids.get(exe) {
                        loopbacks.insert(exe.clone(), spawn_process_loopback(exe.clone(), pid));
                    }
                }
            }

            // 2. Reconcile virtual mic renderers (WASAPI fallback for process nodes & manual-override cable nodes)
            let mut wanted_renders: HashMap<String, (String, bool)> = HashMap::new();
            for node in &cfg.nodes {
                if let Some(ref dev_id) = node.virtual_mic_device_id {
                    wanted_renders.insert(
                        node.exe_name.clone(),
                        (dev_id.clone(), node.muted_except_mic),
                    );
                }
            }
            for cable in &cfg.cable_nodes {
                if let Some(ref custom_dev) = cable.device_id {
                    if cached_renders.iter().any(|d| &d.id == custom_dev) {
                        wanted_renders.insert(
                            cable.id.clone(),
                            (custom_dev.clone(), cable.muted_except_mic),
                        );
                    }
                }
            }

            renders.retain(|exe, handle| {
                let keep = wanted_renders
                    .get(exe)
                    .map(|(dev_id, _)| dev_id == &handle.device_id)
                    .unwrap_or(false);
                if !keep {
                    handle.stop_render();
                }
                keep
            });

            for (exe, (dev_id, muted)) in &wanted_renders {
                if let Some(handle) = renders.get(exe) {
                    handle.set_muted_except_mic(*muted);
                } else {
                    renders.insert(
                        exe.clone(),
                        spawn_virtual_mic_render(
                            dev_id.clone(),
                            *muted,
                            global_limiter.clone(),
                        ),
                    );
                }
            }

            // 3. Build fan-out AudioRings from each source (mic / process loopback) to each receiving render
            let mut mic_sinks: Vec<Arc<AudioRing>> = Vec::new();
            let mut proc_sinks: HashMap<String, Vec<Arc<AudioRing>>> = HashMap::new();

            let proc_volumes: HashMap<String, f32> = cfg
                .nodes
                .iter()
                .map(|n| (n.exe_name.clone(), n.volume))
                .collect();

            for (to_exe, render_handle) in &renders {
                let mut mixer_inputs = Vec::new();
                for conn in &cfg.connections {
                    if &conn.to != to_exe {
                        continue;
                    }
                    let ring = Arc::new(AudioRing::new());
                    match &conn.from {
                        NodeId::PhysicalMic => {
                            mic_sinks.push(ring.clone());
                            mixer_inputs.push(MixerInput {
                                is_physical_mic: true,
                                volume: 1.0,
                                ring,
                            });
                        }
                        NodeId::Process(from_exe) => {
                            let vol = proc_volumes.get(from_exe).copied().unwrap_or(1.0);
                            proc_sinks
                                .entry(from_exe.clone())
                                .or_default()
                                .push(ring.clone());
                            mixer_inputs.push(MixerInput {
                                is_physical_mic: false,
                                volume: vol,
                                ring,
                            });
                        }
                    }
                }
                render_handle.set_inputs(mixer_inputs);
            }

            // 3b. Wire built-in USB/IP virtual microphones (Tunet Mic 1..8) directly from sources
            for cable in &cfg.cable_nodes {
                if let Some(usb_dev) = usb_server.device_for_cable_index(cable.cable_index) {
                    usb_dev.set_muted_except_mic(cable.muted_except_mic);
                    if cable.device_id.is_some() {
                        // Manual WASAPI override selected -> clear USB inputs
                        usb_dev.set_inputs(Vec::new());
                        continue;
                    }
                    let mut mixer_inputs = Vec::new();
                    for conn in &cfg.connections {
                        if conn.to != cable.id {
                            continue;
                        }
                        let ring = Arc::new(AudioRing::new());
                        match &conn.from {
                            NodeId::PhysicalMic => {
                                mic_sinks.push(ring.clone());
                                mixer_inputs.push(MixerInput {
                                    is_physical_mic: true,
                                    volume: 1.0,
                                    ring,
                                });
                            }
                            NodeId::Process(from_exe) => {
                                let vol = proc_volumes.get(from_exe).copied().unwrap_or(1.0);
                                proc_sinks
                                    .entry(from_exe.clone())
                                    .or_default()
                                    .push(ring.clone());
                                mixer_inputs.push(MixerInput {
                                    is_physical_mic: false,
                                    volume: vol,
                                    ring,
                                });
                            }
                        }
                    }
                    usb_dev.set_inputs(mixer_inputs);
                }
            }

            if let Some(ref mh) = mic_handle {
                mh.set_sinks(mic_sinks);
            }
            for (exe, lb) in &loopbacks {
                let sinks = proc_sinks.remove(exe).unwrap_or_default();
                lb.set_sinks(sinks);
            }
        }

        // Update UI snapshot
        let mut usb_attached_map = HashMap::new();
        let mut usb_streaming_map = HashMap::new();
        let mut usb_attached_count = 0usize;
        for d in &usb_server.devices {
            let att = d.is_attached();
            if att {
                usb_attached_count += 1;
            }
            usb_attached_map.insert(d.index, att);
            usb_streaming_map.insert(d.index, d.is_streaming());
        }

        let mut snap = AudioSnapshot {
            mic_vu: mic_handle.as_ref().map(|h| h.vu()).unwrap_or(0.0),
            node_out_vu: HashMap::new(),
            node_in_vu: HashMap::new(),
            active_processes: active_pids.keys().cloned().collect(),
            driver_cables_count: cached_renders
                .iter()
                .filter(|d| d.is_sound_router_cable)
                .count(),
            render_devices: cached_renders.clone(),
            capture_devices: cached_captures.clone(),
            usbip_installed,
            usb_mics_attached: usb_attached_count,
            usb_mic_attached_map: usb_attached_map,
            usb_mic_streaming_map: usb_streaming_map,
        };

        for (exe, lb) in &loopbacks {
            snap.node_out_vu.insert(exe.clone(), lb.vu());
        }
        for (exe, r) in &renders {
            snap.node_in_vu.insert(exe.clone(), r.vu());
        }
        for cable in &cfg.cable_nodes {
            if cable.device_id.is_none() {
                if let Some(usb_dev) = usb_server.device_for_cable_index(cable.cable_index) {
                    snap.node_in_vu.insert(cable.id.clone(), usb_dev.vu());
                }
            }
        }

        *snapshot.lock() = snap;
        thread::sleep(Duration::from_millis(50)); // 20 Hz VU updates
    }

    // Cleanup
    usb_server.shutdown();
    detach_usb_mics_best_effort();
    if let Some(mh) = mic_handle {
        mh.stop_capture();
    }
    for (_, lb) in loopbacks {
        lb.stop_capture();
    }
    for (_, r) in renders {
        r.stop_render();
    }
}
