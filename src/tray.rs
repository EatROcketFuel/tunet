use egui::Context;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ShowPopup,
    HidePopup,
    OpenSettings,
    Quit,
}

pub fn win32_show_window(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, SetForegroundWindow, SetWindowPos, ShowWindow, SystemParametersInfoW,
        HWND_TOPMOST, SPI_GETWORKAREA, SWP_NOSIZE, SWP_SHOWWINDOW, SW_SHOW,
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut _);
        let mut wr = RECT::default();
        let mut wa = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_ok()
            && SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut wa as *mut RECT as *mut _),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
        {
            let w = (wr.right - wr.left).max(100);
            let h = (wr.bottom - wr.top).max(100);
            let x = (wa.right - w - 12).max(wa.left + 8);
            let y = (wa.bottom - h - 10).max(wa.top + 8);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_SHOWWINDOW,
            );
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn win32_hide_window(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    };
    unsafe {
        // Park off-screen instead of SW_HIDE so Windows still delivers any pending WM_PAINT
        // to winit/eframe — preventing the 100%-core busy-spin bug on hidden Win32 windows.
        let hwnd = HWND(hwnd_raw as *mut _);
        let _ = SetWindowPos(
            hwnd,
            None,
            -32000,
            -32000,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

pub fn win32_make_tool_window(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetWindowLongW, GWL_EXSTYLE, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    };
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut _);
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        let new_style = (style | WS_EX_TOOLWINDOW.0 as i32) & !(WS_EX_APPWINDOW.0 as i32);
        let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, new_style);
    }
}

pub struct TrayController {
    _tray: TrayIcon,
    queue: Arc<Mutex<Vec<TrayAction>>>,
}

impl TrayController {
    pub fn create(
        ctx: Context,
        hwnd_raw: isize,
        visible_flag: Arc<AtomicBool>,
        queue: Arc<Mutex<Vec<TrayAction>>>,
    ) -> Result<Self, String> {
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

        // Direct Win32 event handlers: call ShowWindow/SetForegroundWindow directly on HWND
        // so hidden eframe windows ALWAYS wake up immediately!
        {
            let q = queue.clone();
            let c = ctx.clone();
            let vis = visible_flag.clone();
            TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = ev
                {
                    let was_visible = vis.load(Ordering::SeqCst);
                    if was_visible {
                        vis.store(false, Ordering::SeqCst);
                        q.lock().push(TrayAction::HidePopup);
                        win32_hide_window(hwnd_raw);
                        c.request_repaint();
                    } else {
                        vis.store(true, Ordering::SeqCst);
                        q.lock().push(TrayAction::ShowPopup);
                        win32_show_window(hwnd_raw);
                        c.request_repaint();
                    }
                }
            }));
        }

        {
            let q = queue.clone();
            let c = ctx.clone();
            let vis = visible_flag.clone();
            MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
                if ev.id == id_open {
                    vis.store(true, Ordering::SeqCst);
                    q.lock().push(TrayAction::ShowPopup);
                    win32_show_window(hwnd_raw);
                    c.request_repaint();
                } else if ev.id == id_settings {
                    vis.store(true, Ordering::SeqCst);
                    q.lock().push(TrayAction::OpenSettings);
                    win32_show_window(hwnd_raw);
                    c.request_repaint();
                } else if ev.id == id_quit {
                    q.lock().push(TrayAction::Quit);
                    win32_show_window(hwnd_raw);
                    c.request_repaint();
                }
            }));
        }

        let icon = build_app_icon();

        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Tunet")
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
