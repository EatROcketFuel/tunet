pub mod graph;
pub mod icons;
pub mod picker;
pub mod settings;

use crate::audio::AudioEngine;
use crate::config::{AppConfig, HotkeyTarget, ThemeMode};
use crate::hotkeys::HotkeyRuntime;
use crate::tray::{
    win32_hide_window, win32_make_tool_window, win32_show_window, TrayAction, TrayController,
};
use crate::ui::graph::{draw_node_graph, GraphState};
use crate::ui::icons::IconCache;
use crate::ui::picker::{draw_process_picker, ProcessPickerState};
use crate::ui::settings::{draw_settings_contents, SettingsState};
use crate::usbip::{open_usbip_driver_page, sync_usb_mics_async, MAX_USB_MICS};
use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Pos2, RichText, Vec2, ViewportCommand};
use parking_lot::Mutex;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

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
    icons: IconCache,
    last_icon_scan: Instant,
    popup_visible: bool,
    visible_flag: Arc<AtomicBool>,
    hwnd_raw: isize,
    last_shown_at: Instant,
    quitting: bool,
    applied_theme: Option<ThemeMode>,
    show_first_run_driver_prompt: bool,
    driver_prompt_error: Option<String>,
}

fn is_our_window_foreground(hwnd_raw: isize) -> bool {
    if hwnd_raw == 0 {
        return true;
    }
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    unsafe {
        let fg = GetForegroundWindow();
        (fg.0 as isize) == hwnd_raw
    }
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

        let hwnd_raw: isize = cc
            .window_handle()
            .ok()
            .and_then(|wh| match wh.as_raw() {
                RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
                _ => None,
            })
            .unwrap_or(0);

        let initial_visible = !start_minimized;
        let visible_flag = Arc::new(AtomicBool::new(initial_visible));

        let engine = AudioEngine::start(config.clone());
        let tray_queue = Arc::new(Mutex::new(Vec::<TrayAction>::new()));
        let mut tray = None;
        let max_attempts = if start_minimized { 20 } else { 3 };
        for attempt in 0..max_attempts {
            match TrayController::create(
                cc.egui_ctx.clone(),
                hwnd_raw,
                visible_flag.clone(),
                tray_queue.clone(),
            ) {
                Ok(t) => {
                    tray = Some(t);
                    break;
                }
                Err(_) if attempt + 1 < max_attempts => {
                    std::thread::sleep(Duration::from_millis(500));
                }
                Err(_) => break,
            }
        }
        let mut hotkeys = HotkeyRuntime::new();
        hotkeys.sync_bindings(&config.hotkeys);

        // Listen for second-instance launch signals so re-running tunet.exe opens this popup
        if show_event_raw != 0 {
            let q = tray_queue.clone();
            let c = cc.egui_ctx.clone();
            let vis = visible_flag.clone();
            std::thread::Builder::new()
                .name("single-instance-listener".into())
                .spawn(move || {
                    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
                    use windows::Win32::System::Threading::{WaitForSingleObject, INFINITE};
                    let handle = HANDLE(show_event_raw as *mut _);
                    loop {
                        let res = unsafe { WaitForSingleObject(handle, INFINITE) };
                        if res == WAIT_OBJECT_0 {
                            vis.store(true, Ordering::SeqCst);
                            q.lock().push(TrayAction::ShowPopup);
                            win32_show_window(hwnd_raw);
                            c.request_repaint();
                        } else {
                            break;
                        }
                    }
                })
                .ok();
        }

        win32_make_tool_window(hwnd_raw);
        if start_minimized {
            win32_hide_window(hwnd_raw);
        } else {
            win32_show_window(hwnd_raw);
        }

        let show_first_run_driver_prompt = !config.driver_prompt_shown;
        let mut icons = IconCache::default();
        icons.refresh_from_running();

        Self {
            applied_theme: Some(config.theme),
            config,
            engine,
            tray,
            hotkeys,
            graph_state: GraphState::default(),
            picker_state: ProcessPickerState::default(),
            settings_state: SettingsState::default(),
            icons,
            last_icon_scan: Instant::now(),
            popup_visible: initial_visible,
            visible_flag,
            hwnd_raw,
            last_shown_at: Instant::now(),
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
        self.visible_flag.store(visible, Ordering::SeqCst);
        if visible {
            self.last_shown_at = Instant::now();
            win32_show_window(self.hwnd_raw);
            ctx.request_repaint();
        } else {
            self.settings_state.open = false;
            self.picker_state.open = false;
            self.graph_state.context_menu_node = None;
            self.graph_state.context_menu_cable = None;
            self.graph_state.context_menu_rect = None;
            ctx.clear_animations();
            win32_hide_window(self.hwnd_raw);
        }
    }
}

impl eframe::App for SoundRouterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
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
                    TrayAction::ShowPopup => {
                        self.settings_state.open = false;
                        self.show_popup(ctx, true);
                    }
                    TrayAction::HidePopup => {
                        self.show_popup(ctx, false);
                    }
                    TrayAction::OpenSettings => {
                        self.settings_state.open = true;
                        self.show_popup(ctx, true);
                    }
                    TrayAction::Quit => {
                        self.quitting = true;
                        self.engine.shutdown();
                        self.tray = None; // remove tray icon cleanly before exit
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

        // Auto-hide popup when user switches to another OS window
        if self.popup_visible
            && self.last_shown_at.elapsed() >= Duration::from_millis(350)
            && !is_our_window_foreground(self.hwnd_raw)
        {
            self.show_popup(ctx, false);
            return;
        }

        if !self.popup_visible {
            // Do NOT schedule request_repaint_after while hidden!
            // Windows does not deliver WM_PAINT to SW_HIDE windows, so an expired repaint timer
            // causes winit to busy-spin at 100% of a CPU core. Tray/event callbacks wake us on demand.
            return;
        }

        // Only repaint periodically while the popup is actually visible (~20 Hz for VU meters)
        ctx.request_repaint_after(Duration::from_millis(50));

        let snap = self.engine.snapshot();

        // Periodically discover exe paths for nodes whose icon hasn't loaded yet
        if self.popup_visible
            && self.last_icon_scan.elapsed() >= Duration::from_secs(6)
            && self
                .config
                .nodes
                .iter()
                .any(|n| self.icons.is_missing(n.base_exe_name()))
        {
            self.icons.refresh_from_running();
            self.last_icon_scan = Instant::now();
        }

        // Main popup window contents
        // Top bar (clean, no hints)
        egui::TopBottomPanel::top("top_bar")
            .exact_height(32.0)
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.strong("Tunet");
                    if self.settings_state.open {
                        ui.separator();
                        if ui.small_button("← Карта узлов").clicked() {
                            self.settings_state.open = false;
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Скрыть").clicked() {
                            self.show_popup(ctx, false);
                        }
                    });
                });
            });

        // If Settings is open, render it inside the main Tunet window (never freezes on focus change!)
        if self.settings_state.open {
            let mut s_changed = false;
            let mut hk_changed = false;
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.inner_margin(12.0))
                .show(ctx, |ui| {
                    let s_actions = draw_settings_contents(
                        ui,
                        &mut self.config,
                        &snap,
                        &mut self.settings_state,
                    );
                    s_changed = s_actions.config_changed;
                    hk_changed = s_actions.hotkeys_changed;
                });
            if hk_changed {
                self.hotkeys.sync_bindings(&self.config.hotkeys);
            }
            if s_changed {
                self.commit_config();
            }
            return;
        }

        // Bottom panel: Add Process + joined (+/- node) + Settings + process strip
        egui::TopBottomPanel::bottom("bottom_bar")
            .exact_height(46.0)
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    if ui.button("+ Добавить процесс").clicked() {
                        self.picker_state.open_and_refresh(&mut self.icons);
                    }

                    // Joined segmented button: [+ Узел | − Узел]
                    let can_add = self.config.cable_nodes.len() < MAX_USB_MICS;
                    let can_del = self.config.cable_nodes.len() > 1;
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let add_btn = egui::Button::new("+ Узел").corner_radius(CornerRadius {
                            nw: 4,
                            sw: 4,
                            ne: 0,
                            se: 0,
                        });
                        if ui
                            .add_enabled(can_add, add_btn)
                            .on_hover_text("Добавить виртуальный USB-микрофон и переподключить USB")
                            .clicked()
                        {
                            if self.config.add_cable_node(MAX_USB_MICS) {
                                self.commit_config();
                                sync_usb_mics_async(self.config.cable_nodes.len());
                            }
                        }

                        let del_btn = egui::Button::new("− Узел").corner_radius(CornerRadius {
                            nw: 0,
                            sw: 0,
                            ne: 4,
                            se: 4,
                        });
                        if ui
                            .add_enabled(can_del, del_btn)
                            .on_hover_text("Удалить последний виртуальный USB-микрофон и переподключить USB")
                            .clicked()
                        {
                            if self.config.remove_last_cable_node() {
                                self.graph_state.context_menu_cable = None;
                                self.graph_state.context_menu_rect = None;
                                self.commit_config();
                                sync_usb_mics_async(self.config.cable_nodes.len());
                            }
                        }
                    });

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
                                            let btn = if let Some(tid) = self
                                                .icons
                                                .get_id_with_fallback(
                                                    ctx,
                                                    &node.exe_name,
                                                    Some(node.base_exe_name()),
                                                )
                                            {
                                                egui::Button::image_and_text(
                                                    egui::load::SizedTexture::new(
                                                        tid,
                                                        Vec2::splat(14.0),
                                                    ),
                                                    label,
                                                )
                                            } else {
                                                egui::Button::new(label)
                                            };
                                            if ui
                                                .add(btn)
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
                    let g_actions = draw_node_graph(
                        ui,
                        &mut self.config,
                        &snap,
                        &mut self.graph_state,
                        &mut self.icons,
                    );
                    if g_actions.config_changed {
                        self.commit_config();
                    }
                });

            // Process picker dialog
            if draw_process_picker(
                ctx,
                &mut self.config,
                &snap,
                &mut self.picker_state,
                &mut self.icons,
            ) {
                self.commit_config();
            }

            // First-run USB microphone driver prompt (only if usbip-win2 is not installed)
            if self.show_first_run_driver_prompt {
                if snap.usbip_installed || snap.usb_mics_attached > 0 {
                    self.show_first_run_driver_prompt = false;
                    self.config.driver_prompt_shown = true;
                    self.commit_config();
                } else {
                    let mut dismiss = false;
                    egui::Window::new("Виртуальные USB-микрофоны Tunet")
                        .collapsible(false)
                        .resizable(false)
                        .fixed_size([410.0, 175.0])
                        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                        .show(ctx, |ui| {
                            ui.label("Tunet создаёт виртуальные USB-микрофоны (Tunet Mic) через драйвер usbip-win2.");
                            if let Some(ref err) = self.driver_prompt_error {
                                ui.add_space(4.0);
                                ui.label(RichText::new(err).small().color(Color32::from_rgb(239, 68, 68)));
                            }
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                if ui.button("Скачать usbip-win2").clicked() {
                                    open_usbip_driver_page();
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
}
