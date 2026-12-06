pub mod graph;
pub mod picker;
pub mod settings;

use crate::audio::AudioEngine;
use crate::config::{AppConfig, HotkeyTarget, ThemeMode};
use crate::hotkeys::HotkeyRuntime;
use crate::tray::{TrayAction, TrayController};
use crate::ui::graph::{draw_node_graph, GraphState};
use crate::ui::picker::{draw_process_picker, ProcessPickerState};
use crate::ui::settings::{draw_settings_contents, run_driver_script, SettingsState};
use egui::{Color32, FontData, FontDefinitions, FontFamily, Pos2, RichText, Vec2, ViewportBuilder, ViewportCommand, ViewportId};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;

pub const POPUP_W: f32 = 820.0;
pub const POPUP_H: f32 = 540.0;

/// Compute bottom-right popup position in logical points directly above the Windows taskbar.
pub fn compute_popup_position(scale: f32) -> Pos2 {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    let s = if scale > 0.25 { scale } else { 1.0 };
    unsafe {
        let mut rect = RECT::default();
        let ok = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut rect as *mut RECT as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        if ok.is_ok() {
            let work_left = rect.left as f32 / s;
            let work_top = rect.top as f32 / s;
            let work_right = rect.right as f32 / s;
            let work_bottom = rect.bottom as f32 / s;
            let x = (work_right - POPUP_W - 12.0).max(work_left + 8.0);
            let y = (work_bottom - POPUP_H - 10.0).max(work_top + 8.0);
            return Pos2::new(x, y);
        }
    }
    Pos2::new(120.0, 100.0)
}

pub fn install_cyrillic_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let candidates = [
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
        r"C:\Windows\Fonts\tahoma.ttf",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("win_ui".to_owned(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "win_ui".to_owned());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .push("win_ui".to_owned());
            break;
        }
    }
    ctx.set_fonts(fonts);
}

fn apply_theme(ctx: &egui::Context, theme: ThemeMode) {
    match theme {
        ThemeMode::Dark => ctx.set_visuals(egui::Visuals::dark()),
        ThemeMode::Light => ctx.set_visuals(egui::Visuals::light()),
    }
}

pub struct SoundRouterApp {
    config: AppConfig,
    engine: AudioEngine,
    tray: Option<TrayController>,
    hotkeys: HotkeyRuntime,
    graph_state: GraphState,
    picker_state: ProcessPickerState,
    settings_state: SettingsState,
    popup_visible: bool,
    quitting: bool,
    applied_theme: Option<ThemeMode>,
    show_first_run_driver_prompt: bool,
    driver_prompt_error: Option<String>,
}

impl SoundRouterApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        start_minimized: bool,
        show_event_raw: isize,
    ) -> Self {
        install_cyrillic_fonts(&cc.egui_ctx);

        let config = AppConfig::load();
        apply_theme(&cc.egui_ctx, config.theme);

        let engine = AudioEngine::start(config.clone());
        let tray_queue = Arc::new(Mutex::new(Vec::<TrayAction>::new()));
        let tray = TrayController::create(cc.egui_ctx.clone(), tray_queue.clone()).ok();
        let mut hotkeys = HotkeyRuntime::new();
        hotkeys.sync_bindings(&config.hotkeys);

        // Listen for second-instance launch signals so re-running tunet.exe opens this popup
        if show_event_raw != 0 {
            let q = tray_queue.clone();
            let c = cc.egui_ctx.clone();
            std::thread::Builder::new()
                .name("single-instance-listener".into())
                .spawn(move || {
                    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
                    use windows::Win32::System::Threading::{WaitForSingleObject, INFINITE};
                    let handle = HANDLE(show_event_raw as *mut _);
                    loop {
                        let res = unsafe { WaitForSingleObject(handle, INFINITE) };
                        if res == WAIT_OBJECT_0 {
                            q.lock().push(TrayAction::ShowPopup);
                            c.send_viewport_cmd(ViewportCommand::Visible(true));
                            c.request_repaint();
                        } else {
                            break;
                        }
                    }
                })
                .ok();
        }

        if start_minimized {
            cc.egui_ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        } else {
            let pos = compute_popup_position(cc.egui_ctx.pixels_per_point());
            cc.egui_ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
            cc.egui_ctx.send_viewport_cmd(ViewportCommand::Focus);
        }

        let show_first_run_driver_prompt = !config.driver_prompt_shown;

        Self {
            applied_theme: Some(config.theme),
            config,
            engine,
            tray,
            hotkeys,
            graph_state: GraphState::default(),
            picker_state: ProcessPickerState::default(),
            settings_state: SettingsState::default(),
            popup_visible: !start_minimized,
            quitting: false,
            show_first_run_driver_prompt,
            driver_prompt_error: None,
        }
    }

    fn commit_config(&mut self) {
        self.config.save();
        self.engine.update_config(&self.config);
    }

    fn toggle_mute_target(&mut self, target: &HotkeyTarget) {
        match target {
            HotkeyTarget::AllNodes => {
                let any_unmuted = self.config.nodes.iter().any(|n| !n.muted_except_mic);
                let exes: Vec<String> = self.config.nodes.iter().map(|n| n.exe_name.clone()).collect();
                for n in &mut self.config.nodes {
                    n.muted_except_mic = any_unmuted;
                }
                for exe in exes {
                    self.config.sync_node_to_profile_file(&exe);
                }
            }
            HotkeyTarget::Node(exe) => {
                if let Some(n) = self.config.nodes.iter_mut().find(|n| &n.exe_name == exe) {
                    n.muted_except_mic = !n.muted_except_mic;
                }
                self.config.sync_node_to_profile_file(exe);
            }
        }
        self.commit_config();
    }

    fn show_popup(&mut self, ctx: &egui::Context, visible: bool) {
        self.popup_visible = visible;
        if visible {
            let pos = compute_popup_position(ctx.pixels_per_point());
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        } else {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }
}

impl eframe::App for SoundRouterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Keep polling tray + hotkeys + VU meters smoothly (~30Hz when visible, ~10Hz when hidden)
        let repaint_ms = if self.popup_visible || self.settings_state.open {
            33
        } else {
            100
        };
        ctx.request_repaint_after(Duration::from_millis(repaint_ms));

        if self.applied_theme != Some(self.config.theme) {
            apply_theme(ctx, self.config.theme);
            self.applied_theme = Some(self.config.theme);
        }

        // Intercept window close button: hide to tray instead of exiting
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.show_popup(ctx, false);
        }

        // Poll tray icon actions
        if let Some(ref tray) = self.tray {
            for action in tray.drain_actions() {
                match action {
                    TrayAction::TogglePopup => {
                        let next = !self.popup_visible;
                        self.show_popup(ctx, next);
                    }
                    TrayAction::ShowPopup => {
                        self.show_popup(ctx, true);
                    }
                    TrayAction::OpenSettings => {
                        self.settings_state.open = true;
                        if !self.popup_visible {
                            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                        }
                    }
                    TrayAction::Quit => {
                        self.quitting = true;
                        self.engine.shutdown();
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                        return;
                    }
                }
            }
        }

        // Poll global hotkeys
        let triggered = self.hotkeys.poll_triggered();
        for target in triggered {
            self.toggle_mute_target(&target);
        }

        let snap = self.engine.snapshot();

        // Main popup window contents
        if self.popup_visible {
            // Top bar
            egui::TopBottomPanel::top("top_bar")
                .exact_height(34.0)
                .show(ctx, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.strong("Tunet");
                        ui.separator();
                        ui.label(
                            RichText::new("ЛКМ по узлу — мьют кроме мик · ПКМ — громкость и конфиг")
                                .small()
                                .weak(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Скрыть").clicked() {
                                self.show_popup(ctx, false);
                            }
                        });
                    });
                });

            // Bottom panel: process list + Add Process + Settings button
            egui::TopBottomPanel::bottom("bottom_bar")
                .exact_height(46.0)
                .show(ctx, |ui| {
                    ui.horizontal_centered(|ui| {
                        if ui.button("+ Добавить процесс").clicked() {
                            self.picker_state.open_and_refresh();
                        }
                        if ui.button("Настройки").clicked() {
                            self.settings_state.open = true;
                        }
                        ui.separator();

                        // Compact process list strip
                        egui::ScrollArea::horizontal()
                            .id_salt("process_strip")
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    if self.config.nodes.is_empty() {
                                        ui.label(
                                            RichText::new("Нажмите «+ Добавить процесс», чтобы добавить программы на карту")
                                                .small()
                                                .weak(),
                                        );
                                    } else {
                                        let mut toggle_exe = None;
                                        for node in &self.config.nodes {
                                            let running =
                                                snap.active_processes.contains(&node.exe_name);
                                            let col = if node.muted_except_mic {
                                                Color32::from_rgb(239, 68, 68)
                                            } else if running {
                                                Color32::from_rgb(34, 197, 94)
                                            } else {
                                                Color32::from_rgb(148, 163, 184)
                                            };
                                            let label = RichText::new(&node.display_name)
                                                .small()
                                                .color(col);
                                            if ui
                                                .button(label)
                                                .on_hover_text("Нажмите для быстрого мьюта входящих кроме физ. микрофона")
                                                .clicked()
                                            {
                                                toggle_exe = Some(node.exe_name.clone());
                                            }
                                        }
                                        if let Some(exe) = toggle_exe {
                                            self.toggle_mute_target(&HotkeyTarget::Node(exe));
                                        }
                                    }
                                });
                            });
                    });
                });

            // Main central area: Node Graph Canvas (occupies most of the popup)
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.inner_margin(6.0))
                .show(ctx, |ui| {
                    let g_actions =
                        draw_node_graph(ui, &mut self.config, &snap, &mut self.graph_state);
                    if g_actions.config_changed {
                        self.commit_config();
                    }
                });

            // Process picker dialog
            if draw_process_picker(ctx, &mut self.config, &snap, &mut self.picker_state) {
                self.commit_config();
            }

            // First-run driver installation prompt
            if self.show_first_run_driver_prompt {
                if snap.driver_cables_count > 0 {
                    self.show_first_run_driver_prompt = false;
                    self.config.driver_prompt_shown = true;
                    self.commit_config();
                } else {
                    let mut dismiss = false;
                    egui::Window::new("Установка драйвера Tunet")
                        .collapsible(false)
                        .resizable(false)
                        .fixed_size([390.0, 175.0])
                        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                        .show(ctx, |ui| {
                            ui.label("Для передачи звука в микрофоны приложений нужен виртуальный аудиодрайвер Tunet (4 кабеля).");
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Потребуются права Администратора и перезагрузка ПК после установки.")
                                    .small()
                                    .weak(),
                            );
                            if let Some(ref err) = self.driver_prompt_error {
                                ui.add_space(4.0);
                                ui.label(RichText::new(err).small().color(Color32::from_rgb(239, 68, 68)));
                            }
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                if ui.button("Установить драйвер (Админ)").clicked() {
                                    match run_driver_script("install_driver.bat") {
                                        Ok(()) => dismiss = true,
                                        Err(e) => self.driver_prompt_error = Some(e),
                                    }
                                }
                                if ui.button("Позже").clicked() {
                                    dismiss = true;
                                }
                            });
                        });
                    if dismiss {
                        self.show_first_run_driver_prompt = false;
                        self.config.driver_prompt_shown = true;
                        self.commit_config();
                    }
                }
            }
        }

        // Separate native OS Settings Window
        if self.settings_state.open {
            let mut close_settings = false;
            let mut s_changed = false;
            let mut hk_changed = false;

            ctx.show_viewport_immediate(
                ViewportId::from_hash_of("tunet_settings_window"),
                ViewportBuilder::default()
                    .with_title("Tunet — Настройки")
                    .with_inner_size(Vec2::new(520.0, 500.0))
                    .with_resizable(true)
                    .with_always_on_top(),
                |ctx, _class| {
                    apply_theme(ctx, self.config.theme);
                    if ctx.input(|i| i.viewport().close_requested()) {
                        close_settings = true;
                    }
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let s_actions = draw_settings_contents(
                            ui,
                            &mut self.config,
                            &snap,
                            &mut self.settings_state,
                        );
                        s_changed = s_actions.config_changed;
                        hk_changed = s_actions.hotkeys_changed;
                    });
                },
            );

            if close_settings {
                self.settings_state.open = false;
            }
            if hk_changed {
                self.hotkeys.sync_bindings(&self.config.hotkeys);
            }
            if s_changed {
                self.commit_config();
            }
        }
    }
}
