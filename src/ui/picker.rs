use crate::audio::AudioSnapshot;
use crate::config::{AppConfig, Connection, NodeId, ProcessNode};
use crate::process::{list_running_processes, RunningProcess};
use egui::{CornerRadius, Ui};

#[derive(Default)]
pub struct ProcessPickerState {
    pub open: bool,
    pub search: String,
    pub manual_exe: String,
    pub cached_processes: Vec<RunningProcess>,
}

impl ProcessPickerState {
    pub fn open_and_refresh(&mut self) {
        self.open = true;
        self.search.clear();
        self.cached_processes = list_running_processes();
    }
}

/// Add a process node with automatic virtual cable assignment and Physical Mic default route
fn add_process_node(cfg: &mut AppConfig, snap: &AudioSnapshot, exe_name: &str, display_name: &str) {
    let lower = exe_name.trim().to_lowercase();
    if lower.is_empty() || cfg.nodes.iter().any(|n| n.exe_name == lower) {
        return;
    }

    // Pick first unused SoundRouter cable if available
    let used_devs: Vec<&str> = cfg
        .nodes
        .iter()
        .filter_map(|n| n.virtual_mic_device_id.as_deref())
        .collect();
    let auto_dev = snap
        .render_devices
        .iter()
        .find(|d| d.is_sound_router_cable && !used_devs.contains(&d.id.as_str()))
        .map(|d| d.id.clone());

    let idx = cfg.nodes.len() as f32;
    let x = 280.0 + (idx % 2.0) * 230.0;
    let y = 40.0 + (idx / 2.0).floor() * 115.0;

    cfg.nodes.push(ProcessNode {
        exe_name: lower.clone(),
        display_name: display_name.to_string(),
        pos: [x, y],
        virtual_mic_device_id: auto_dev,
        muted_except_mic: false,
        active_profile: "По умолчанию".to_string(),
        custom_config_path: None,
    });

    // Auto-connect Physical Mic so user's voice passes through by default
    cfg.connections.push(Connection {
        from: NodeId::PhysicalMic,
        to: lower.clone(),
        volume: 1.0,
    });

    cfg.sync_node_to_profile_file(&lower);
}

pub fn draw_process_picker(
    ctx: &egui::Context,
    cfg: &mut AppConfig,
    snap: &AudioSnapshot,
    state: &mut ProcessPickerState,
) -> bool {
    if !state.open {
        return false;
    }

    let mut changed = false;
    let mut still_open = state.open;

    egui::Window::new("Добавить процесс")
        .open(&mut still_open)
        .collapsible(false)
        .resizable(false)
        .fixed_size([360.0, 340.0])
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui: &mut Ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut state.search)
                        .hint_text("Поиск процесса (например, spotify, discord)...")
                        .desired_width(265.0),
                );
                if ui.button("Обновить").clicked() {
                    state.cached_processes = list_running_processes();
                }
            });

            ui.add_space(6.0);
            let q = state.search.to_lowercase();

            egui::ScrollArea::vertical()
                .max_height(220.0)
                .show(ui, |ui| {
                    for proc_item in &state.cached_processes {
                        if !q.is_empty()
                            && !proc_item.exe_name.contains(&q)
                            && !proc_item.display_name.to_lowercase().contains(&q)
                        {
                            continue;
                        }
                        let already = cfg.nodes.iter().any(|n| n.exe_name == proc_item.exe_name);
                        ui.horizontal(|ui| {
                            egui::Frame::NONE
                                .corner_radius(CornerRadius::same(4))
                                .show(ui, |ui| {
                                    ui.set_width(245.0);
                                    ui.label(format!(
                                        "{} ({})",
                                        proc_item.display_name, proc_item.exe_name
                                    ));
                                });
                            if already {
                                ui.add_enabled(false, egui::Button::new("Добавлен"));
                            } else if ui.button("+ Добавить").clicked() {
                                add_process_node(
                                    cfg,
                                    snap,
                                    &proc_item.exe_name,
                                    &proc_item.display_name,
                                );
                                changed = true;
                            }
                        });
                    }
                });

            ui.separator();
            ui.label(egui::RichText::new("Или ввести вручную (.exe):").small());
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut state.manual_exe)
                        .hint_text("например: cs2.exe")
                        .desired_width(250.0),
                );
                if ui.button("Добавить").clicked() {
                    let mut raw = state.manual_exe.trim().to_string();
                    if !raw.is_empty() {
                        if !raw.to_lowercase().ends_with(".exe") {
                            raw.push_str(".exe");
                        }
                        let disp = raw
                            .strip_suffix(".exe")
                            .or_else(|| raw.strip_suffix(".EXE"))
                            .unwrap_or(&raw)
                            .to_string();
                        add_process_node(cfg, snap, &raw, &disp);
                        state.manual_exe.clear();
                        changed = true;
                    }
                }
            });
        });

    state.open = still_open;
    changed
}
