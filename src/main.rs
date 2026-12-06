#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod config;
mod hotkeys;
mod process;
mod tray;
mod ui;

use crate::ui::{compute_popup_position, SoundRouterApp, POPUP_H, POPUP_W};
use egui::{Vec2, ViewportBuilder};

fn main() -> eframe::Result<()> {
    env_logger::init();

    let start_minimized = std::env::args().any(|a| a == "--minimized");
    let pos = compute_popup_position();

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
        "SoundRouter",
        options,
        Box::new(move |cc| Ok(Box::new(SoundRouterApp::new(cc, start_minimized)))),
    )
}
