use crate::config::{HotkeyBinding, HotkeyModifiers, HotkeyTarget};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::collections::HashMap;

pub struct HotkeyRuntime {
    manager: Option<GlobalHotKeyManager>,
    registered: HashMap<u32, (HotKey, HotkeyTarget)>,
}

impl HotkeyRuntime {
    pub fn new() -> Self {
        let manager = GlobalHotKeyManager::new().ok();
        Self {
            manager,
            registered: HashMap::new(),
        }
    }

    pub fn sync_bindings(&mut self, bindings: &[HotkeyBinding]) {
        let Some(ref mgr) = self.manager else {
            return;
        };

        let old: Vec<HotKey> = self.registered.values().map(|(hk, _)| *hk).collect();
        if !old.is_empty() {
            let _ = mgr.unregister_all(&old);
        }
        self.registered.clear();

        for b in bindings {
            if let Some(code) = parse_key_code(&b.key) {
                let mods = to_modifiers(&b.modifiers);
                let hk = HotKey::new(if mods.is_empty() { None } else { Some(mods) }, code);
                if mgr.register(hk).is_ok() {
                    self.registered.insert(hk.id(), (hk, b.target.clone()));
                }
            }
        }
    }

    pub fn poll_triggered(&self) -> Vec<HotkeyTarget> {
        let mut out = Vec::new();
        while let Ok(ev) = GlobalHotKeyEvent::receiver().try_recv() {
            if ev.state == HotKeyState::Pressed {
                if let Some((_, target)) = self.registered.get(&ev.id) {
                    out.push(target.clone());
                }
            }
        }
        out
    }
}

fn to_modifiers(m: &HotkeyModifiers) -> Modifiers {
    let mut out = Modifiers::empty();
    if m.ctrl {
        out |= Modifiers::CONTROL;
    }
    if m.alt {
        out |= Modifiers::ALT;
    }
    if m.shift {
        out |= Modifiers::SHIFT;
    }
    if m.win {
        out |= Modifiers::SUPER;
    }
    out
}

pub fn parse_key_code(key: &str) -> Option<Code> {
    match key.to_uppercase().as_str() {
        "F1" => Some(Code::F1),
        "F2" => Some(Code::F2),
        "F3" => Some(Code::F3),
        "F4" => Some(Code::F4),
        "F5" => Some(Code::F5),
        "F6" => Some(Code::F6),
        "F7" => Some(Code::F7),
        "F8" => Some(Code::F8),
        "F9" => Some(Code::F9),
        "F10" => Some(Code::F10),
        "F11" => Some(Code::F11),
        "F12" => Some(Code::F12),
        "A" => Some(Code::KeyA),
        "B" => Some(Code::KeyB),
        "C" => Some(Code::KeyC),
        "D" => Some(Code::KeyD),
        "E" => Some(Code::KeyE),
        "F" => Some(Code::KeyF),
        "G" => Some(Code::KeyG),
        "H" => Some(Code::KeyH),
        "I" => Some(Code::KeyI),
        "J" => Some(Code::KeyJ),
        "K" => Some(Code::KeyK),
        "L" => Some(Code::KeyL),
        "M" => Some(Code::KeyM),
        "N" => Some(Code::KeyN),
        "O" => Some(Code::KeyO),
        "P" => Some(Code::KeyP),
        "Q" => Some(Code::KeyQ),
        "R" => Some(Code::KeyR),
        "S" => Some(Code::KeyS),
        "T" => Some(Code::KeyT),
        "U" => Some(Code::KeyU),
        "V" => Some(Code::KeyV),
        "W" => Some(Code::KeyW),
        "X" => Some(Code::KeyX),
        "Y" => Some(Code::KeyY),
        "Z" => Some(Code::KeyZ),
        "0" => Some(Code::Digit0),
        "1" => Some(Code::Digit1),
        "2" => Some(Code::Digit2),
        "3" => Some(Code::Digit3),
        "4" => Some(Code::Digit4),
        "5" => Some(Code::Digit5),
        "6" => Some(Code::Digit6),
        "7" => Some(Code::Digit7),
        "8" => Some(Code::Digit8),
        "9" => Some(Code::Digit9),
        "INSERT" => Some(Code::Insert),
        "DELETE" => Some(Code::Delete),
        "HOME" => Some(Code::Home),
        "END" => Some(Code::End),
        "PAGEUP" => Some(Code::PageUp),
        "PAGEDOWN" => Some(Code::PageDown),
        "PAUSE" => Some(Code::Pause),
        _ => None,
    }
}

pub fn egui_key_to_name(key: egui::Key) -> Option<&'static str> {
    use egui::Key::*;
    match key {
        F1 => Some("F1"),
        F2 => Some("F2"),
        F3 => Some("F3"),
        F4 => Some("F4"),
        F5 => Some("F5"),
        F6 => Some("F6"),
        F7 => Some("F7"),
        F8 => Some("F8"),
        F9 => Some("F9"),
        F10 => Some("F10"),
        F11 => Some("F11"),
        F12 => Some("F12"),
        A => Some("A"),
        B => Some("B"),
        C => Some("C"),
        D => Some("D"),
        E => Some("E"),
        F => Some("F"),
        G => Some("G"),
        H => Some("H"),
        I => Some("I"),
        J => Some("J"),
        K => Some("K"),
        L => Some("L"),
        M => Some("M"),
        N => Some("N"),
        O => Some("O"),
        P => Some("P"),
        Q => Some("Q"),
        R => Some("R"),
        S => Some("S"),
        T => Some("T"),
        U => Some("U"),
        V => Some("V"),
        W => Some("W"),
        X => Some("X"),
        Y => Some("Y"),
        Z => Some("Z"),
        Num0 => Some("0"),
        Num1 => Some("1"),
        Num2 => Some("2"),
        Num3 => Some("3"),
        Num4 => Some("4"),
        Num5 => Some("5"),
        Num6 => Some("6"),
        Num7 => Some("7"),
        Num8 => Some("8"),
        Num9 => Some("9"),
        Insert => Some("Insert"),
        Delete => Some("Delete"),
        Home => Some("Home"),
        End => Some("End"),
        PageUp => Some("PageUp"),
        PageDown => Some("PageDown"),
        _ => None,
    }
}
