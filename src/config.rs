use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const PHYSICAL_MIC_ID: &str = "__physical_mic__";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum NodeId {
    PhysicalMic,
    Process(String), // lowercase exe name, e.g. "spotify.exe"
}

impl NodeId {
    pub fn as_key(&self) -> String {
        match self {
            NodeId::PhysicalMic => PHYSICAL_MIC_ID.to_string(),
            NodeId::Process(exe) => exe.to_lowercase(),
        }
    }

    pub fn from_key(key: &str) -> Self {
        if key == PHYSICAL_MIC_ID {
            NodeId::PhysicalMic
        } else {
            NodeId::Process(key.to_lowercase())
        }
    }
}

fn default_volume_one() -> f32 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeProfile {
    pub virtual_mic_device_id: Option<String>,
    pub muted_except_mic: bool,
    #[serde(default = "default_volume_one")]
    pub volume: f32,
    /// Per-source volume keyed by source NodeId::as_key()
    pub source_volumes: BTreeMap<String, f32>,
}

impl Default for NodeProfile {
    fn default() -> Self {
        Self {
            virtual_mic_device_id: None,
            muted_except_mic: false,
            volume: 1.0,
            source_volumes: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeConfigFile {
    pub exe_name: String,
    pub active_profile: String,
    pub profiles: BTreeMap<String, NodeProfile>,
}

impl NodeConfigFile {
    pub fn new(exe_name: &str) -> Self {
        let mut profiles = BTreeMap::new();
        profiles.insert("По умолчанию".to_string(), NodeProfile::default());
        Self {
            exe_name: exe_name.to_lowercase(),
            active_profile: "По умолчанию".to_string(),
            profiles,
        }
    }

    pub fn active_profile_ref(&self) -> NodeProfile {
        self.profiles
            .get(&self.active_profile)
            .cloned()
            .unwrap_or_default()
    }

    pub fn active_profile_mut(&mut self) -> &mut NodeProfile {
        self.profiles
            .entry(self.active_profile.clone())
            .or_default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessNode {
    pub exe_name: String,     // unique node key, e.g. "discord.exe" or "chrome.exe#12345"
    pub display_name: String, // e.g. "Discord"
    pub pos: [f32; 2],
    pub virtual_mic_device_id: Option<String>,
    pub muted_except_mic: bool,
    pub active_profile: String,
    pub custom_config_path: Option<PathBuf>,
    #[serde(default)]
    pub target_pid: Option<u32>,
    #[serde(default)]
    pub parent_exe_name: Option<String>,
    #[serde(default = "default_volume_one")]
    pub volume: f32,
}

impl ProcessNode {
    /// Base executable name (without `#pid` suffix) for icon lookup and process matching.
    pub fn base_exe_name(&self) -> &str {
        if let Some(ref parent) = self.parent_exe_name {
            return parent.as_str();
        }
        self.exe_name.split('#').next().unwrap_or(&self.exe_name)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CableNode {
    pub id: String,         // e.g. "__cable_1__"
    pub label: String,      // e.g. "Tunet Mic 1"
    pub cable_index: usize, // 1..=8
    pub pos: [f32; 2],
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub muted_except_mic: bool,
}

pub fn default_cable_nodes() -> Vec<CableNode> {
    vec![CableNode {
        id: "__cable_1__".to_string(),
        label: "Tunet Mic 1".to_string(),
        cable_index: 1,
        pos: [580.0, 140.0],
        device_id: None,
        muted_except_mic: false,
    }]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Connection {
    pub from: NodeId,
    pub to: String, // receiving process exe_name (lowercase)
    pub volume: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct HotkeyModifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum HotkeyTarget {
    AllNodes,
    Node(String), // lowercase exe_name
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HotkeyBinding {
    pub id: u32,
    pub modifiers: HotkeyModifiers,
    pub key: String, // e.g. "F9", "M", "1"
    pub target: HotkeyTarget,
}

impl HotkeyBinding {
    pub fn display_combo(&self) -> String {
        let mut parts = Vec::new();
        if self.modifiers.ctrl {
            parts.push("Ctrl");
        }
        if self.modifiers.alt {
            parts.push("Alt");
        }
        if self.modifiers.shift {
            parts.push("Shift");
        }
        if self.modifiers.win {
            parts.push("Win");
        }
        parts.push(self.key.as_str());
        parts.join(" + ")
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

impl Default for ThemeMode {
    fn default() -> Self {
        ThemeMode::Dark
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub physical_mic_device_id: Option<String>,
    pub physical_mic_volume: f32,
    pub physical_mic_pos: [f32; 2],
    pub global_limiter_enabled: bool,
    pub autostart: bool,
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default)]
    pub driver_prompt_shown: bool,
    #[serde(default = "default_cable_nodes")]
    pub cable_nodes: Vec<CableNode>,
    pub nodes: Vec<ProcessNode>,
    pub connections: Vec<Connection>,
    pub hotkeys: Vec<HotkeyBinding>,
    pub next_hotkey_id: u32,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            physical_mic_device_id: None,
            physical_mic_volume: 1.0,
            physical_mic_pos: [36.0, 140.0],
            global_limiter_enabled: true,
            autostart: false,
            theme: ThemeMode::Dark,
            driver_prompt_shown: false,
            cable_nodes: default_cable_nodes(),
            nodes: Vec::new(),
            connections: Vec::new(),
            hotkeys: Vec::new(),
            next_hotkey_id: 1,
        }
    }
}

pub fn config_dir() -> PathBuf {
    if let Some(proj) = directories::ProjectDirs::from("com", "Tunet", "Tunet") {
        let dir = proj.config_dir().to_path_buf();
        let _ = fs::create_dir_all(&dir);
        return dir;
    }
    let fallback = PathBuf::from(".");
    fallback
}

pub fn nodes_config_dir() -> PathBuf {
    let dir = config_dir().join("nodes");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn default_node_config_path(exe_name: &str) -> PathBuf {
    let safe: String = exe_name
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    nodes_config_dir().join(format!("{safe}.json"))
}

pub fn main_config_path() -> PathBuf {
    config_dir().join("config.json")
}

impl AppConfig {
    pub fn load() -> Self {
        let path = main_config_path();
        if let Ok(data) = fs::read_to_string(&path) {
            if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&data) {
                if cfg.cable_nodes.is_empty() {
                    cfg.cable_nodes = default_cable_nodes();
                } else {
                    for c in &mut cfg.cable_nodes {
                        if c.label == format!("Tunet Cable {}", c.cable_index) {
                            c.label = format!("Tunet Mic {}", c.cable_index);
                        }
                    }
                }
                cfg.autostart = is_windows_autostart_enabled();
                return cfg;
            }
        }
        let mut cfg = Self::default();
        cfg.autostart = is_windows_autostart_enabled();
        cfg
    }

    pub fn add_cable_node(&mut self, max_cables: usize) -> bool {
        if self.cable_nodes.len() >= max_cables {
            return false;
        }
        let next_idx = self.cable_nodes.len() + 1;
        let y = 24.0 + ((next_idx - 1) % 4) as f32 * 96.0;
        let x = if next_idx <= 4 { 580.0 } else { 385.0 };
        self.cable_nodes.push(CableNode {
            id: format!("__cable_{next_idx}__"),
            label: format!("Tunet Mic {next_idx}"),
            cable_index: next_idx,
            pos: [x, y],
            device_id: None,
            muted_except_mic: false,
        });
        true
    }

    pub fn remove_last_cable_node(&mut self) -> bool {
        if self.cable_nodes.len() <= 1 {
            return false;
        }
        if let Some(removed) = self.cable_nodes.pop() {
            self.connections.retain(|c| c.to != removed.id);
            return true;
        }
        false
    }

    pub fn save(&self) {
        let path = main_config_path();
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }

    pub fn node_config_path(&self, exe_name: &str) -> PathBuf {
        let lower = exe_name.to_lowercase();
        if let Some(node) = self.nodes.iter().find(|n| n.exe_name == lower) {
            if let Some(ref custom) = node.custom_config_path {
                return custom.clone();
            }
        }
        default_node_config_path(&lower)
    }

    pub fn load_node_config(&self, exe_name: &str) -> NodeConfigFile {
        let path = self.node_config_path(exe_name);
        if let Ok(data) = fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<NodeConfigFile>(&data) {
                return cfg;
            }
        }
        NodeConfigFile::new(exe_name)
    }

    pub fn save_node_config(&self, exe_name: &str, cfg: &NodeConfigFile) {
        let path = self.node_config_path(exe_name);
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(cfg) {
            let _ = fs::write(path, json);
        }
    }

    /// Sync current live node state & incoming connection volumes into its active profile file
    pub fn sync_node_to_profile_file(&self, exe_name: &str) {
        let lower = exe_name.to_lowercase();
        let Some(node) = self.nodes.iter().find(|n| n.exe_name == lower) else {
            return;
        };
        let mut ncfg = self.load_node_config(&lower);
        ncfg.active_profile = node.active_profile.clone();
        let prof = ncfg.active_profile_mut();
        prof.virtual_mic_device_id = node.virtual_mic_device_id.clone();
        prof.muted_except_mic = node.muted_except_mic;
        prof.volume = node.volume;
        prof.source_volumes.clear();
        for conn in &self.connections {
            if conn.to == lower {
                prof.source_volumes.insert(conn.from.as_key(), conn.volume);
            }
        }
        self.save_node_config(&lower, &ncfg);
    }

    /// Apply a loaded NodeConfigFile's active profile onto the live graph
    pub fn apply_node_config_file(&mut self, exe_name: &str, ncfg: &NodeConfigFile, custom_path: Option<PathBuf>) {
        let lower = exe_name.to_lowercase();
        let prof = ncfg.active_profile_ref();
        if let Some(node) = self.nodes.iter_mut().find(|n| n.exe_name == lower) {
            node.virtual_mic_device_id = prof.virtual_mic_device_id.clone();
            node.muted_except_mic = prof.muted_except_mic;
            node.volume = prof.volume.clamp(0.0, 2.0);
            node.active_profile = ncfg.active_profile.clone();
            if custom_path.is_some() {
                node.custom_config_path = custom_path;
            }
        }
        for conn in &mut self.connections {
            if conn.to == lower {
                if let Some(&vol) = prof.source_volumes.get(&conn.from.as_key()) {
                    conn.volume = vol.clamp(0.0, 2.0);
                }
            }
        }
        self.save();
    }

    pub fn import_node_config_from_path(&mut self, exe_name: &str, path: &Path) -> Result<(), String> {
        let data = fs::read_to_string(path).map_err(|e| format!("Не удалось прочитать файл: {e}"))?;
        let mut ncfg: NodeConfigFile =
            serde_json::from_str(&data).map_err(|e| format!("Неверный формат JSON: {e}"))?;
        ncfg.exe_name = exe_name.to_lowercase();
        self.apply_node_config_file(exe_name, &ncfg, Some(path.to_path_buf()));
        self.save_node_config(exe_name, &ncfg);
        Ok(())
    }

    pub fn export_node_config_to_path(&self, exe_name: &str, path: &Path) -> Result<(), String> {
        self.sync_node_to_profile_file(exe_name);
        let ncfg = self.load_node_config(exe_name);
        let json = serde_json::to_string_pretty(&ncfg)
            .map_err(|e| format!("Ошибка сериализации: {e}"))?;
        fs::write(path, json).map_err(|e| format!("Не удалось сохранить файл: {e}"))
    }
}

/// Check if Tunet is registered in Windows Startup (`HKCU\...\Run`).
pub fn is_windows_autostart_enabled() -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    };

    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run\0"
        .encode_utf16()
        .collect();
    let value_name: Vec<u16> = "Tunet\0".encode_utf16().collect();

    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let mut size = 0u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(value_name.as_ptr()),
            None,
            None,
            None,
            Some(&mut size),
        )
        .is_ok()
            && size > 0;
        let _ = RegCloseKey(hkey);
        ok
    }
}

/// Set or remove Windows Run registry key for autostart (and clear any disabled StartupApproved entry).
pub fn set_windows_autostart(enabled: bool) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_SET_VALUE, REG_BINARY, REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run\0"
        .encode_utf16()
        .collect();
    let approved_key: Vec<u16> =
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run\0"
            .encode_utf16()
            .collect();
    let value_name: Vec<u16> = "Tunet\0".encode_utf16().collect();

    unsafe {
        let mut hkey = HKEY::default();
        let status = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        );
        if status.is_err() {
            return Err(format!("Не удалось открыть реестр: {:?}", status));
        }

        let res = if enabled {
            let exe_raw = std::env::current_exe()
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .to_string();
            let exe = exe_raw.strip_prefix(r"\\?\").unwrap_or(&exe_raw);
            let cmd = format!("\"{exe}\" --minimized\0");
            let wide: Vec<u16> = cmd.encode_utf16().collect();
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            RegSetValueExW(
                hkey,
                PCWSTR(value_name.as_ptr()),
                Some(0),
                REG_SZ,
                Some(bytes),
            )
        } else {
            RegDeleteValueW(hkey, PCWSTR(value_name.as_ptr()))
        };

        let _ = RegCloseKey(hkey);

        // Explicitly mark Tunet as Enabled in Windows 11 Task Manager StartupApproved\Run
        if enabled {
            let mut ahkey = HKEY::default();
            if RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(approved_key.as_ptr()),
                Some(0),
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut ahkey,
                None,
            )
            .is_ok()
            {
                let enabled_blob: [u8; 12] = [0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
                let _ = RegSetValueExW(
                    ahkey,
                    PCWSTR(value_name.as_ptr()),
                    Some(0),
                    REG_BINARY,
                    Some(&enabled_blob),
                );
                let _ = RegCloseKey(ahkey);
            }
        }

        if enabled && res.is_err() {
            return Err(format!("Ошибка записи в реестр: {:?}", res));
        }
    }
    Ok(())
}
