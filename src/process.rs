use std::collections::BTreeMap;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};

#[derive(Debug, Clone)]
pub struct RunningProcess {
    pub exe_name: String,     // lowercase, e.g. "spotify.exe"
    pub display_name: String, // e.g. "Spotify"
    pub pids: Vec<u32>,
}

fn friendly_name(exe_name: &str) -> String {
    let trimmed = exe_name
        .strip_suffix(".exe")
        .or_else(|| exe_name.strip_suffix(".EXE"))
        .unwrap_or(exe_name);
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => exe_name.to_string(),
    }
}

/// Enumerate all running processes grouped by lowercase exe name.
pub fn list_running_processes() -> Vec<RunningProcess> {
    let mut map: BTreeMap<String, RunningProcess> = BTreeMap::new();
    let self_pid = std::process::id();

    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return Vec::new();
        };

        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };

        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                let pid = entry.th32ProcessID;
                if pid != 0 && pid != self_pid {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let raw = String::from_utf16_lossy(&entry.szExeFile[..len]);
                    let lower = raw.to_lowercase();

                    if !lower.is_empty() && lower.ends_with(".exe") {
                        let rec = map.entry(lower.clone()).or_insert_with(|| RunningProcess {
                            exe_name: lower,
                            display_name: friendly_name(&raw),
                            pids: Vec::new(),
                        });
                        rec.pids.push(pid);
                    }
                }
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }

        let _ = CloseHandle(snapshot);
    }

    map.into_values().collect()
}

/// Find active PIDs for a given lowercase exe_name (e.g. "spotify.exe")
pub fn find_pids_for_exe(exe_name: &str) -> Vec<u32> {
    let target = exe_name.to_lowercase();
    list_running_processes()
        .into_iter()
        .find(|p| p.exe_name == target)
        .map(|p| p.pids)
        .unwrap_or_default()
}
