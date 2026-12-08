#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod config;
mod hotkeys;
mod process;
mod tray;
mod ui;
mod usbip;

use crate::ui::{compute_popup_position, SoundRouterApp, POPUP_H, POPUP_W};
use egui::{Vec2, ViewportBuilder};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::{CreateEventW, CreateMutexW, SetEvent};

fn main() -> eframe::Result<()> {
    env_logger::init();

    // Single-instance guard: if Tunet is already running, signal it to open its popup and exit
    let mutex_name: Vec<u16> = "Local\\Tunet_SingleInstance_Mutex_v1\0"
        .encode_utf16()
        .collect();
    let event_name: Vec<u16> = "Local\\Tunet_ShowPopup_Event_v1\0"
        .encode_utf16()
        .collect();

    let (_mutex_guard, show_event_raw) = unsafe {
        let mutex = CreateMutexW(None, true, PCWSTR(mutex_name.as_ptr())).ok();
        let already_exists = GetLastError() == ERROR_ALREADY_EXISTS;
        let show_event = CreateEventW(None, false, false, PCWSTR(event_name.as_ptr())).ok();

        if already_exists {
            if let Some(ev) = show_event {
                let _ = SetEvent(ev);
            }
            return Ok(());
        }

        let raw = show_event.map(|h| h.0 as isize).unwrap_or(0);
        (mutex, raw)
    };

    let start_minimized = std::env::args().any(|a| a == "--minimized");
    // When starting minimized (autostart), place off-screen until hidden in new() so OpenGL/winit initializes reliably
    let pos = if start_minimized {
        egui::Pos2::new(-32000.0, -32000.0)
    } else {
        compute_popup_position(1.0)
    };

    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Tunet")
            .with_inner_size(Vec2::new(POPUP_W, POPUP_H))
            .with_position(pos)
            .with_decorations(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_resizable(false),
        ..Default::default()
    };

    eframe::run_native(
        "Tunet",
        options,
        Box::new(move |cc| {
            Ok(Box::new(SoundRouterApp::new(
                cc,
                start_minimized,
                show_event_raw,
            )))
        }),
    )
}
