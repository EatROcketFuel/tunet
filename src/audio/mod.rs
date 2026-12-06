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
use crate::config::{AppConfig, NodeId};
use crate::process::find_pids_for_exe;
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

fn run_orchestrator(
    desired_config: Arc<Mutex<AppConfig>>,
    config_dirty: Arc<AtomicBool>,
    global_limiter: Arc<AtomicBool>,
    snapshot: Arc<Mutex<AudioSnapshot>>,
    stop: Arc<AtomicBool>,
) {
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

        if now.duration_since(last_device_scan) >= Duration::from_secs(3) {
            cached_renders = list_render_devices();
            cached_captures = list_capture_devices();
            last_device_scan = now;
        }

        let cfg = desired_config.lock().clone();

        // Check running PIDs for all configured nodes every 1.2s
        if now.duration_since(last_process_scan) >= Duration::from_millis(1200) || need_rewire {
            let mut new_pids = HashMap::new();
            for node in &cfg.nodes {
                let pids = find_pids_for_exe(&node.exe_name);
                if let Some(&pid) = pids.first() {
                    new_pids.insert(node.exe_name.clone(), pid);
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

            // 2. Reconcile virtual mic renderers (one per receiving node with a selected virtual_mic_device_id)
            let mut wanted_renders: HashMap<String, (String, bool)> = HashMap::new();
            for node in &cfg.nodes {
                if let Some(ref dev_id) = node.virtual_mic_device_id {
                    wanted_renders.insert(
                        node.exe_name.clone(),
                        (dev_id.clone(), node.muted_except_mic),
                    );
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
                        spawn_virtual_mic_render(dev_id.clone(), *muted, global_limiter.clone()),
                    );
                }
            }

            // 3. Build fan-out AudioRings from each source (mic / process loopback) to each receiving render
            let mut mic_sinks: Vec<Arc<AudioRing>> = Vec::new();
            let mut proc_sinks: HashMap<String, Vec<Arc<AudioRing>>> = HashMap::new();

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
                                volume: conn.volume,
                                ring,
                            });
                        }
                        NodeId::Process(from_exe) => {
                            proc_sinks
                                .entry(from_exe.clone())
                                .or_default()
                                .push(ring.clone());
                            mixer_inputs.push(MixerInput {
                                is_physical_mic: false,
                                volume: conn.volume,
                                ring,
                            });
                        }
                    }
                }
                render_handle.set_inputs(mixer_inputs);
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
        };

        for (exe, lb) in &loopbacks {
            snap.node_out_vu.insert(exe.clone(), lb.vu());
        }
        for (exe, r) in &renders {
            snap.node_in_vu.insert(exe.clone(), r.vu());
        }

        *snapshot.lock() = snap;
        thread::sleep(Duration::from_millis(33)); // ~30 FPS VU updates
    }

    // Cleanup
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
