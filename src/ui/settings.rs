use crate::audio::AudioSnapshot;
use crate::config::{
    set_windows_autostart, AppConfig, HotkeyBinding, HotkeyModifiers, HotkeyTarget, ThemeMode,
};
use crate::hotkeys::egui_key_to_name;
use crate::usbip::{open_usbip_driver_page, sync_usb_mics_async};
use egui::{Color32, RichText, Ui};
use std::path::PathBuf;

pub struct SettingsState {
    pub open: bool,
    pub recording_hotkey: bool,
    pub draft_mods: HotkeyModifiers,
    pub draft_key: String,
    pub draft_target: HotkeyTarget,
    pub status_msg: Option<String>,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            open: false,
            recording_hotkey: false,
            draft_mods: HotkeyModifiers {
                ctrl: true,
                alt: false,
                shift: true,
                win: false,
            },
            draft_key: "M".to_string(),
            draft_target: HotkeyTarget::AllNodes,
            status_msg: None,
        }
    }
}

pub struct SettingsActions {
    pub config_changed: bool,
    pub hotkeys_changed: bool,
}

pub fn run_driver_script(script_name: &str) -> Result<(), String> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));

    let candidates = [
        exe_dir.join("driver").join(script_name),
        exe_dir.join(script_name),
    ];

    let script = candidates
        .into_iter()
        .find(|p| p.exists())
        .ok_or_else(|| format!("Скрипт {script_name} не найден рядом с программой"))?;

    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let verb: Vec<u16> = "runas\0".encode_utf16().collect();
    let file: Vec<u16> = format!("{}\0", script.to_string_lossy())
        .encode_utf16()
        .collect();
    let dir: Vec<u16> = format!(
        "{}\0",
        script
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default()
    )
    .encode_utf16()
    .collect();

    unsafe {
        let res = ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR(dir.as_ptr()),
            SW_SHOWNORMAL,
        );
        if (res.0 as isize) <= 32 {
            return Err("Не удалось запустить установщик драйвера (отменён UAC?)".to_string());
        }
    }
    Ok(())
}

pub fn draw_settings_contents(
    ui: &mut Ui,
    cfg: &mut AppConfig,
    snap: &AudioSnapshot,
    state: &mut SettingsState,
) -> SettingsActions {
    let mut actions = SettingsActions {
        config_changed: false,
        hotkeys_changed: false,
    };

    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.heading("Настройки Tunet");
        ui.add_space(6.0);

        // 1. Theme (Dark / Light)
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Оформление").strong());
            ui.horizontal(|ui| {
                if ui
                    .selectable_value(&mut cfg.theme, ThemeMode::Dark, "Тёмная тема")
                    .changed()
                {
                    actions.config_changed = true;
                }
                if ui
                    .selectable_value(&mut cfg.theme, ThemeMode::Light, "Светлая тема")
                    .changed()
                {
                    actions.config_changed = true;
                }
            });
        });

        ui.add_space(6.0);

        // 2. Physical Microphone + Global Limiter + Autostart
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Аудио и система").strong());

            let cur_mic_label = cfg
                .physical_mic_device_id
                .as_ref()
                .and_then(|id| snap.capture_devices.iter().find(|d| &d.id == id))
                .map(|d| d.name.clone())
                .unwrap_or_else(|| "Микрофон Windows по умолчанию".to_string());

            ui.horizontal(|ui| {
                ui.label("Физический микрофон:");
                egui::ComboBox::from_id_salt("settings_phys_mic")
                    .selected_text(cur_mic_label)
                    .width(240.0)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(
                                cfg.physical_mic_device_id.is_none(),
                                "Микрофон Windows по умолчанию",
                            )
                            .clicked()
                        {
                            cfg.physical_mic_device_id = None;
                            actions.config_changed = true;
                        }
                        for dev in &snap.capture_devices {
                            let selected =
                                cfg.physical_mic_device_id.as_deref() == Some(dev.id.as_str());
                            if ui.selectable_label(selected, &dev.name).clicked() {
                                cfg.physical_mic_device_id = Some(dev.id.clone());
                                actions.config_changed = true;
                            }
                        }
                    });
            });

            if ui
                .checkbox(
                    &mut cfg.global_limiter_enabled,
                    "Глобальный лимитер (защита от перегруза на всех виртуальных микрофонах)",
                )
                .changed()
            {
                actions.config_changed = true;
            }

            if ui
                .checkbox(&mut cfg.autostart, "Автозапуск вместе с Windows")
                .changed()
            {
                match set_windows_autostart(cfg.autostart) {
                    Ok(()) => {
                        state.status_msg = Some(if cfg.autostart {
                            "Автозапуск включён".to_string()
                        } else {
                            "Автозапуск отключён".to_string()
                        });
                    }
                    Err(e) => {
                        state.status_msg = Some(e);
                    }
                }
                actions.config_changed = true;
            }
        });

        ui.add_space(6.0);

        // 3. Global Hotkeys
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Горячие клавиши (мьют входящих кроме физ. микрофона)").strong());

            if cfg.hotkeys.is_empty() {
                ui.label(RichText::new("Связки клавиш пока не добавлены").weak().small());
            } else {
                let mut remove_idx = None;
                for (i, hk) in cfg.hotkeys.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.strong(hk.display_combo());
                        ui.label("→");
                        let target_name = match &hk.target {
                            HotkeyTarget::AllNodes => "Все узлы".to_string(),
                            HotkeyTarget::Node(exe) => cfg
                                .nodes
                                .iter()
                                .find(|n| &n.exe_name == exe)
                                .map(|n| n.display_name.clone())
                                .unwrap_or_else(|| exe.clone()),
                        };
                        ui.label(target_name);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Удалить").clicked() {
                                remove_idx = Some(i);
                            }
                        });
                    });
                }
                if let Some(idx) = remove_idx {
                    cfg.hotkeys.remove(idx);
                    actions.config_changed = true;
                    actions.hotkeys_changed = true;
                }
            }

            ui.separator();
            ui.label(RichText::new("Добавить новую связку:").small());

            // Key recorder
            if state.recording_hotkey {
                ui.ctx().input(|i| {
                    for ev in &i.events {
                        if let egui::Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } = ev
                        {
                            if let Some(name) = egui_key_to_name(*key) {
                                state.draft_mods = HotkeyModifiers {
                                    ctrl: modifiers.ctrl,
                                    alt: modifiers.alt,
                                    shift: modifiers.shift,
                                    win: modifiers.command && !modifiers.ctrl,
                                };
                                state.draft_key = name.to_string();
                                state.recording_hotkey = false;
                            }
                        }
                    }
                });
            }

            ui.horizontal(|ui| {
                let rec_label = if state.recording_hotkey {
                    "Нажмите связку клавиш...".to_string()
                } else {
                    let preview = HotkeyBinding {
                        id: 0,
                        modifiers: state.draft_mods.clone(),
                        key: state.draft_key.clone(),
                        target: HotkeyTarget::AllNodes,
                    };
                    format!("Клавиши: {}", preview.display_combo())
                };
                if ui.button(rec_label).clicked() {
                    state.recording_hotkey = !state.recording_hotkey;
                }

                let target_label = match &state.draft_target {
                    HotkeyTarget::AllNodes => "Все узлы".to_string(),
                    HotkeyTarget::Node(exe) => cfg
                        .nodes
                        .iter()
                        .find(|n| &n.exe_name == exe)
                        .map(|n| n.display_name.clone())
                        .unwrap_or_else(|| exe.clone()),
                };

                egui::ComboBox::from_id_salt("hotkey_target_combo")
                    .selected_text(target_label)
                    .width(135.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut state.draft_target,
                            HotkeyTarget::AllNodes,
                            "Все узлы",
                        );
                        for n in &cfg.nodes {
                            ui.selectable_value(
                                &mut state.draft_target,
                                HotkeyTarget::Node(n.exe_name.clone()),
                                &n.display_name,
                            );
                        }
                    });

                if ui.button("+ Добавить").clicked() && !state.draft_key.is_empty() {
                    let id = cfg.next_hotkey_id;
                    cfg.next_hotkey_id += 1;
                    cfg.hotkeys.push(HotkeyBinding {
                        id,
                        modifiers: state.draft_mods.clone(),
                        key: state.draft_key.clone(),
                        target: state.draft_target.clone(),
                    });
                    actions.config_changed = true;
                    actions.hotkeys_changed = true;
                }
            });
        });

        ui.add_space(6.0);

        // 4. Built-in USB/IP Virtual Microphones (signed usbip-win2, NO Test Mode!)
        let wanted_mics = cfg.cable_nodes.len().max(1);
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Виртуальные USB-микрофоны (Tunet Mic)").strong());
            if snap.usbip_installed {
                if snap.usb_mics_attached > 0 {
                    ui.label(
                        RichText::new(format!(
                            "Активно USB-микрофонов: {} / {} (подключаются автоматически)",
                            snap.usb_mics_attached, wanted_mics
                        ))
                        .color(Color32::from_rgb(34, 197, 94)),
                    );
                } else {
                    ui.label(
                        RichText::new("Драйвер usbip-win2 найден — подключение USB-микрофонов...")
                            .color(Color32::from_rgb(245, 158, 11)),
                    );
                }
            } else {
                ui.label(
                    RichText::new("Нужен драйвер usbip-win2")
                        .color(Color32::from_rgb(245, 158, 11)),
                );
            }

            ui.horizontal(|ui| {
                if !snap.usbip_installed {
                    if ui.button("Скачать usbip-win2").clicked() {
                        open_usbip_driver_page();
                        state.status_msg = Some(
                            "Открыта страница официального подписанного драйвера usbip-win2".to_string(),
                        );
                    }
                }
                if ui.button("Переподключить USB-микрофоны").clicked() {
                    sync_usb_mics_async(wanted_mics);
                    state.status_msg = Some(format!(
                        "Синхронизация {wanted_mics} виртуальных USB-микрофонов запущена"
                    ));
                }
            });
        });

        if let Some(ref msg) = state.status_msg {
            ui.add_space(6.0);
            ui.label(RichText::new(msg).small().italics());
        }
    });

    actions
}
