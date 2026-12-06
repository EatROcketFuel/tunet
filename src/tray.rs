use egui::{Context, ViewportCommand};
use parking_lot::Mutex;
use std::sync::Arc;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    TogglePopup,
    ShowPopup,
    OpenSettings,
    Quit,
}

pub struct TrayController {
    _tray: TrayIcon,
    queue: Arc<Mutex<Vec<TrayAction>>>,
}

impl TrayController {
    pub fn create(ctx: Context, queue: Arc<Mutex<Vec<TrayAction>>>) -> Result<Self, String> {
        let menu = Menu::new();
        let item_open = MenuItem::new("Открыть карту узлов", true, None);
        let item_settings = MenuItem::new("Настройки", true, None);
        let item_quit = MenuItem::new("Выход", true, None);

        let id_open: MenuId = item_open.id().clone();
        let id_settings: MenuId = item_settings.id().clone();
        let id_quit: MenuId = item_quit.id().clone();

        menu.append(&item_open).map_err(|e| e.to_string())?;
        menu.append(&item_settings).map_err(|e| e.to_string())?;
        menu.append(&item_quit).map_err(|e| e.to_string())?;

        // Direct Win32 event handlers: fire immediately even while the egui window is hidden!
        {
            let q = queue.clone();
            let c = ctx.clone();
            TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = ev
                {
                    q.lock().push(TrayAction::TogglePopup);
                    // Wake hidden window event loop immediately
                    c.send_viewport_cmd(ViewportCommand::Visible(true));
                    c.request_repaint();
                }
            }));
        }

        {
            let q = queue.clone();
            let c = ctx.clone();
            MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
                if ev.id == id_open {
                    q.lock().push(TrayAction::ShowPopup);
                    c.send_viewport_cmd(ViewportCommand::Visible(true));
                    c.request_repaint();
                } else if ev.id == id_settings {
                    q.lock().push(TrayAction::OpenSettings);
                    c.send_viewport_cmd(ViewportCommand::Visible(true));
                    c.request_repaint();
                } else if ev.id == id_quit {
                    q.lock().push(TrayAction::Quit);
                    c.send_viewport_cmd(ViewportCommand::Visible(true));
                    c.request_repaint();
                }
            }));
        }

        let icon = build_app_icon();

        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Tunet — маршрутизация звука")
            .with_icon(icon)
            .build()
            .map_err(|e| e.to_string())?;

        Ok(Self { _tray: tray, queue })
    }

    pub fn drain_actions(&self) -> Vec<TrayAction> {
        let mut q = self.queue.lock();
        std::mem::take(&mut *q)
    }
}

fn build_app_icon() -> Icon {
    const W: usize = 32;
    const H: usize = 32;
    let mut rgba = vec![0u8; W * H * 4];

    let set_px = |buf: &mut [u8], x: usize, y: usize, r: u8, g: u8, b: u8, a: u8| {
        if x < W && y < H {
            let i = (y * W + x) * 4;
            buf[i] = r;
            buf[i + 1] = g;
            buf[i + 2] = b;
            buf[i + 3] = a;
        }
    };

    for y in 0..H {
        for x in 0..W {
            let dx = (x as f32 - 15.5).abs();
            let dy = (y as f32 - 15.5).abs();
            let rx = (dx - 9.5).max(0.0);
            let ry = (dy - 9.5).max(0.0);
            let dist = (rx * rx + ry * ry).sqrt();
            if dist <= 5.5 {
                let border = dist > 4.2;
                if border {
                    set_px(&mut rgba, x, y, 56, 189, 248, 255);
                } else {
                    set_px(&mut rgba, x, y, 22, 26, 36, 255);
                }
            }
        }
    }

    for step in 0..=40 {
        let t = step as f32 / 40.0;
        let omt = 1.0 - t;
        let x = omt * omt * omt * 9.0
            + 3.0 * omt * omt * t * 18.0
            + 3.0 * omt * t * t * 14.0
            + t * t * t * 23.0;
        let y = omt * omt * omt * 21.0
            + 3.0 * omt * omt * t * 21.0
            + 3.0 * omt * t * t * 11.0
            + t * t * t * 11.0;
        for oy in -1..=1 {
            for ox in -1..=1 {
                let px = (x.round() as i32 + ox) as usize;
                let py = (y.round() as i32 + oy) as usize;
                set_px(&mut rgba, px, py, 56, 189, 248, 255);
            }
        }
    }

    for &(cx, cy, r, g, b) in &[
        (9.0f32, 21.0f32, 34u8, 197u8, 94u8),
        (23.0, 11.0, 249, 115, 22),
    ] {
        for y in 0..H {
            for x in 0..W {
                let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
                if d <= 4.0 {
                    set_px(&mut rgba, x, y, r, g, b, 255);
                }
            }
        }
    }

    Icon::from_rgba(rgba, W as u32, H as u32).expect("valid 32x32 icon")
}
