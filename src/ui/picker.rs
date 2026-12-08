use crate::audio::AudioSnapshot;
use crate::config::{AppConfig, Connection, NodeId, ProcessNode};
use crate::process::{list_running_processes, RunningProcess};
use crate::ui::icons::IconCache;
use egui::{CornerRadius, Ui, Vec2};
use std::collections::HashSet;

#[derive(Default)]
pub struct ProcessPickerState {
    pub open: bool,
    pub search: String,
    pub manual_exe: String,
    pub cached_processes: Vec<RunningProcess>,
    pub expanded_exes: HashSet<String>,
}

impl ProcessPickerState {
    pub fn open_and_refresh(&mut self, icons: &mut IconCache) {
        self.open = true;
        self.search.clear();
        self.cached_processes = list_running_processes();
        icons.register_processes(&self.cached_processes);
    }
}

/// Add a process (or specific subprocess PID) node with automatic virtual cable assignment and Physical Mic default route.
fn add_process_node(
    cfg: &mut AppConfig,
    snap: &AudioSnapshot,
    node_key: &str,
    display_name: &str,
    target_pid: Option<u32>,
    parent_exe_name: Option<String>,
) {
    let lower = node_key.trim().to_lowercase();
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
    let x = 250.0 + (idx % 2.0) * 165.0;
    let y = 36.0 + (idx / 2.0).floor() * 105.0;

    cfg.nodes.push(ProcessNode {
        exe_name: lower.clone(),
        display_name: display_name.to_string(),
        pos: [x, y],
        virtual_mic_device_id: auto_dev,
        muted_except_mic: false,
        active_profile: "По умолчанию".to_string(),
        custom_config_path: None,
        target_pid,
        parent_exe_name,
        volume: 1.0,
    });

    // Auto-connect Physical Mic so user's voice passes through by default
    cfg.connections.push(Connection {
        from: NodeId::PhysicalMic,
        to: lower.clone(),
        volume: 1.0,
    });

    cfg.sync_node_to_profile_file(&lower);
}

fn draw_icon_or_badge(ui: &mut Ui, icon_id: Option<egui::TextureId>, fallback_name: &str, size: f32) {
    if let Some(tid) = icon_id {
        ui.image(egui::load::SizedTexture::new(tid, Vec2::splat(size)));
    } else {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
        let initial = fallback_name
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        ui.painter()
            .rect_filled(rect, CornerRadius::same(3), egui::Color32::from_gray(80));
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            initial,
            egui::FontId::proportional((size * 0.62).max(9.0)),
            egui::Color32::WHITE,
        );
    }
}

pub fn draw_process_picker(
    ctx: &egui::Context,
    cfg: &mut AppConfig,
    snap: &AudioSnapshot,
    state: &mut ProcessPickerState,
    icons: &mut IconCache,
) -> bool {
    if !state.open {
        return false;
    }

    let mut changed = false;
    let mut still_open = state.open;
    const SEARCH_W: f32 = 300.0;

    egui::Window::new("Добавить процесс")
        .open(&mut still_open)
        .collapsible(false)
        .resizable(false)
        .fixed_size([400.0, 380.0])
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui: &mut Ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut state.search)
                        .hint_text("Поиск процесса (например, spotify, chrome)...")
                        .desired_width(SEARCH_W),
                );
                if ui.button("Обновить").clicked() {
                    state.cached_processes = list_running_processes();
                    icons.register_processes(&state.cached_processes);
                }
            });

            ui.add_space(6.0);
            let q = state.search.to_lowercase();

            egui::ScrollArea::vertical()
                .max_height(255.0)
                .show(ui, |ui| {
                    for proc_item in &state.cached_processes {
                        let matches_main = q.is_empty()
                            || proc_item.exe_name.contains(&q)
                            || proc_item.display_name.to_lowercase().contains(&q);
                        let matches_sub = !q.is_empty()
                            && proc_item.subprocesses.iter().any(|s| {
                                s.window_title
                                    .as_deref()
                                    .map(|t| t.to_lowercase().contains(&q))
                                    .unwrap_or(false)
                                    || s.pid.to_string().contains(&q)
                            });
                        if !matches_main && !matches_sub {
                            continue;
                        }

                        let already = cfg.nodes.iter().any(|n| n.exe_name == proc_item.exe_name);
                        let is_multi = proc_item.subprocesses.len() > 1;
                        let is_expanded = state.expanded_exes.contains(&proc_item.exe_name);
                        let icon_id = icons.get_id(ctx, &proc_item.exe_name);

                        let full_label = if is_multi {
                            format!(
                                "{} ({}) · {}",
                                proc_item.display_name,
                                proc_item.exe_name,
                                proc_item.subprocesses.len()
                            )
                        } else {
                            format!("{} ({})", proc_item.display_name, proc_item.exe_name)
                        };

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            // Left '+' button
                            if already {
                                ui.add_enabled(
                                    false,
                                    egui::Button::new("✓").min_size(Vec2::new(22.0, 20.0)),
                                );
                            } else if ui
                                .add(egui::Button::new("+").min_size(Vec2::new(22.0, 20.0)))
                                .on_hover_text("Добавить весь процесс")
                                .clicked()
                            {
                                add_process_node(
                                    cfg,
                                    snap,
                                    &proc_item.exe_name,
                                    &proc_item.display_name,
                                    None,
                                    None,
                                );
                                changed = true;
                            }

                            // Expand arrow for multi-process apps
                            if is_multi {
                                let arrow = if is_expanded { "▼" } else { "▶" };
                                if ui
                                    .add(
                                        egui::Button::new(egui::RichText::new(arrow).small())
                                            .min_size(Vec2::new(20.0, 20.0)),
                                    )
                                    .on_hover_text("Показать подпроцессы")
                                    .clicked()
                                {
                                    if is_expanded {
                                        state.expanded_exes.remove(&proc_item.exe_name);
                                    } else {
                                        state.expanded_exes.insert(proc_item.exe_name.clone());
                                    }
                                }
                            } else {
                                ui.allocate_exact_size(Vec2::new(20.0, 20.0), egui::Sense::hover());
                            }

                            draw_icon_or_badge(ui, icon_id, &proc_item.display_name, 18.0);

                            // Truncated label bounded by search input width
                            let label_w = (SEARCH_W - 22.0 - 20.0 - 18.0 - 15.0).max(120.0);
                            ui.allocate_ui_with_layout(
                                Vec2::new(label_w, 20.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.add(egui::Label::new(&full_label).truncate())
                                        .on_hover_text(&full_label);
                                },
                            );
                        });

                        // Expanded subprocess rows
                        if is_multi && is_expanded {
                            for sub in &proc_item.subprocesses {
                                let sub_key = format!("{}#{}", proc_item.exe_name, sub.pid);
                                let sub_already = cfg.nodes.iter().any(|n| n.exe_name == sub_key);
                                // Own icon first, fallback to main process icon
                                let sub_icon = icons.get_id_with_fallback(
                                    ctx,
                                    &sub_key,
                                    Some(&proc_item.exe_name),
                                );

                                let sub_title = if let Some(ref title) = sub.window_title {
                                    format!("{} (PID {})", title, sub.pid)
                                } else if sub.is_root {
                                    format!("{} — главный (PID {})", proc_item.display_name, sub.pid)
                                } else {
                                    format!("{} — подпроцесс (PID {})", proc_item.display_name, sub.pid)
                                };

                                ui.horizontal(|ui| {
                                    ui.add_space(24.0);
                                    ui.spacing_mut().item_spacing.x = 5.0;

                                    if sub_already {
                                        ui.add_enabled(
                                            false,
                                            egui::Button::new("✓").min_size(Vec2::new(22.0, 18.0)),
                                        );
                                    } else if ui
                                        .add(egui::Button::new("+").min_size(Vec2::new(22.0, 18.0)))
                                        .on_hover_text("Добавить этот подпроцесс")
                                        .clicked()
                                    {
                                        let node_disp = sub
                                            .window_title
                                            .clone()
                                            .unwrap_or_else(|| {
                                                format!("{} ({})", proc_item.display_name, sub.pid)
                                            });
                                        add_process_node(
                                            cfg,
                                            snap,
                                            &sub_key,
                                            &node_disp,
                                            Some(sub.pid),
                                            Some(proc_item.exe_name.clone()),
                                        );
                                        changed = true;
                                    }

                                    draw_icon_or_badge(ui, sub_icon, &proc_item.display_name, 16.0);

                                    let sub_label_w =
                                        (SEARCH_W - 24.0 - 22.0 - 16.0 - 10.0).max(100.0);
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(sub_label_w, 18.0),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(&sub_title).small(),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(&sub_title);
                                        },
                                    );
                                });
                            }
                        }
                    }
                });

            ui.separator();
            ui.label(egui::RichText::new("Или ввести вручную (.exe):").small());
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new("+").min_size(Vec2::new(24.0, 22.0)))
                    .on_hover_text("Добавить процесс вручную")
                    .clicked()
                {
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
                        add_process_node(cfg, snap, &raw, &disp, None, None);
                        state.manual_exe.clear();
                        changed = true;
                    }
                }
                ui.add(
                    egui::TextEdit::singleline(&mut state.manual_exe)
                        .hint_text("например: cs2.exe")
                        .desired_width(SEARCH_W - 30.0),
                );
            });
        });

    state.open = still_open;
    changed
}
