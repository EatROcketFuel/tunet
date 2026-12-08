use std::collections::{BTreeMap, HashMap, HashSet};
use windows::core::{BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, EnumWindows, GetIconInfo, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, ICONINFO,
};

#[derive(Debug, Clone)]
pub struct SubProcessInfo {
    pub pid: u32,
    pub exe_name: String,
    pub exe_path: Option<String>,
    pub window_title: Option<String>,
    pub is_root: bool,
}

#[derive(Debug, Clone)]
pub struct RunningProcess {
    pub exe_name: String,         // lowercase, e.g. "spotify.exe"
    pub display_name: String,     // e.g. "Spotify"
    pub exe_path: Option<String>, // full path for icon extraction
    pub pids: Vec<u32>,
    pub subprocesses: Vec<SubProcessInfo>,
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

fn query_process_path(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if ok && size > 0 {
            Some(String::from_utf16_lossy(&buf[..size as usize]))
        } else {
            None
        }
    }
}

unsafe extern "system" fn enum_windows_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return BOOL(1);
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 {
        return BOOL(1);
    }
    let mut buf = vec![0u16; (len as usize) + 1];
    let copied = GetWindowTextW(hwnd, &mut buf);
    if copied > 0 {
        let title = String::from_utf16_lossy(&buf[..copied as usize])
            .trim()
            .to_string();
        if !title.is_empty() {
            let map = &mut *(lparam.0 as *mut HashMap<u32, String>);
            map.entry(pid).or_insert(title);
        }
    }
    BOOL(1)
}

fn collect_window_titles() -> HashMap<u32, String> {
    let mut map: HashMap<u32, String> = HashMap::new();
    unsafe {
        let _ = EnumWindows(
            Some(enum_windows_cb),
            LPARAM(&mut map as *mut HashMap<u32, String> as isize),
        );
    }
    map
}

/// Enumerate all running processes grouped by lowercase exe name.
/// For multi-process apps (Chrome, Discord, Electron), root PIDs (whose parent is not the same exe)
/// are placed first so Process Loopback captures the entire process tree.
pub fn list_running_processes() -> Vec<RunningProcess> {
    let mut map: BTreeMap<String, (RunningProcess, Vec<(u32, u32)>)> = BTreeMap::new();
    let self_pid = std::process::id();
    let titles = collect_window_titles();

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
                let parent_pid = entry.th32ParentProcessID;
                if pid != 0 && pid != self_pid {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let raw = String::from_utf16_lossy(&entry.szExeFile[..len]);
                    let lower = raw.to_lowercase();

                    if !lower.is_empty() && lower.ends_with(".exe") {
                        let (rec, pid_pairs) = map.entry(lower.clone()).or_insert_with(|| {
                            (
                                RunningProcess {
                                    exe_name: lower,
                                    display_name: friendly_name(&raw),
                                    exe_path: None,
                                    pids: Vec::new(),
                                    subprocesses: Vec::new(),
                                },
                                Vec::new(),
                            )
                        });
                        if rec.exe_path.is_none() {
                            rec.exe_path = query_process_path(pid);
                        }
                        pid_pairs.push((pid, parent_pid));
                    }
                }
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }

        let _ = CloseHandle(snapshot);
    }

    map.into_values()
        .map(|(mut rec, pid_pairs)| {
            let pid_set: HashSet<u32> = pid_pairs.iter().map(|&(pid, _)| pid).collect();
            let mut roots = Vec::new();
            let mut children = Vec::new();
            let mut subs = Vec::new();

            for (pid, ppid) in pid_pairs {
                let is_root = !pid_set.contains(&ppid);
                if is_root {
                    roots.push(pid);
                } else {
                    children.push(pid);
                }
                let sub_path = query_process_path(pid);
                subs.push(SubProcessInfo {
                    pid,
                    exe_name: rec.exe_name.clone(),
                    exe_path: sub_path.or_else(|| rec.exe_path.clone()),
                    window_title: titles.get(&pid).cloned(),
                    is_root,
                });
            }

            // Sort subprocesses: titled windows first, then root processes, then by PID
            subs.sort_by(|a, b| {
                b.window_title
                    .is_some()
                    .cmp(&a.window_title.is_some())
                    .then_with(|| b.is_root.cmp(&a.is_root))
                    .then_with(|| a.pid.cmp(&b.pid))
            });

            rec.pids = roots;
            rec.pids.extend(children);
            rec.subprocesses = subs;
            rec
        })
        .collect()
}

/// Ultra-lightweight PID lookup using only ToolHelp32 (no EnumWindows, no OpenProcess).
/// Returns lowercase exe_name -> Vec<pid> ordered with root PIDs first.
pub fn list_process_pids_fast() -> HashMap<String, Vec<u32>> {
    let mut raw: HashMap<String, Vec<(u32, u32)>> = HashMap::new();
    let self_pid = std::process::id();

    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return HashMap::new();
        };

        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };

        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let pid = entry.th32ProcessID;
                let ppid = entry.th32ParentProcessID;
                if pid > 4 && pid != self_pid {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let exe_raw = String::from_utf16_lossy(&entry.szExeFile[..len]);
                    let exe_lower = exe_raw.to_lowercase();
                    if exe_lower.ends_with(".exe") {
                        raw.entry(exe_lower).or_default().push((pid, ppid));
                    }
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }

    let mut out = HashMap::with_capacity(raw.len());
    for (exe, items) in raw {
        let pid_set: HashSet<u32> = items.iter().map(|&(p, _)| p).collect();
        let mut roots = Vec::new();
        let mut children = Vec::new();
        for (pid, ppid) in items {
            if !pid_set.contains(&ppid) {
                roots.push(pid);
            } else {
                children.push(pid);
            }
        }
        roots.sort_unstable();
        children.sort_unstable();
        roots.extend(children);
        out.insert(exe, roots);
    }
    out
}

/// Extract the application icon from an `.exe` file as top-down RGBA pixels.
pub fn extract_exe_icon_rgba(exe_path: &str) -> Option<(u32, u32, Vec<u8>)> {
    let wide: Vec<u16> = exe_path.encode_utf16().chain(std::iter::once(0)).collect();

    unsafe {
        let mut sfi = SHFILEINFOW::default();
        let res = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if res == 0 || sfi.hIcon.0.is_null() {
            return None;
        }

        let hicon = sfi.hIcon;
        let mut icon_info = ICONINFO::default();
        if GetIconInfo(hicon, &mut icon_info).is_err() {
            let _ = DestroyIcon(hicon);
            return None;
        }

        let result = (|| -> Option<(u32, u32, Vec<u8>)> {
            let target_bmp = if !icon_info.hbmColor.0.is_null() {
                icon_info.hbmColor
            } else {
                icon_info.hbmMask
            };
            if target_bmp.0.is_null() {
                return None;
            }

            let mut bmp = BITMAP::default();
            let got = GetObjectW(
                target_bmp.into(),
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut bmp as *mut BITMAP as *mut _),
            );
            if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
                return None;
            }

            let w = bmp.bmWidth as usize;
            let h = if icon_info.hbmColor.0.is_null() {
                (bmp.bmHeight / 2).max(1) as usize
            } else {
                bmp.bmHeight as usize
            };

            let hdc = CreateCompatibleDC(None);
            if hdc.0.is_null() {
                return None;
            }

            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32), // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let mut pixels = vec![0u8; w * h * 4];
            let lines = GetDIBits(
                hdc,
                target_bmp,
                0,
                h as u32,
                Some(pixels.as_mut_ptr() as *mut _),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            if lines == 0 {
                let _ = DeleteDC(hdc);
                return None;
            }

            // Convert BGRA -> RGBA and check if alpha channel is populated
            let mut has_alpha = false;
            for px in pixels.chunks_exact_mut(4) {
                px.swap(0, 2);
                if px[3] != 0 {
                    has_alpha = true;
                }
            }

            // For legacy icons without an alpha channel, derive alpha from hbmMask
            if !has_alpha {
                if !icon_info.hbmMask.0.is_null() {
                    let mut mask_pixels = vec![0u8; w * h * 4];
                    let mut mask_bmi = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER {
                            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: w as i32,
                            biHeight: -(h as i32),
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB.0,
                            ..Default::default()
                        },
                        ..Default::default()
                    };
                    let ml = GetDIBits(
                        hdc,
                        icon_info.hbmMask,
                        0,
                        h as u32,
                        Some(mask_pixels.as_mut_ptr() as *mut _),
                        &mut mask_bmi,
                        DIB_RGB_COLORS,
                    );
                    if ml > 0 {
                        for (px, mpx) in pixels.chunks_exact_mut(4).zip(mask_pixels.chunks_exact(4))
                        {
                            // In AND mask, black (0) = opaque, white (255) = transparent
                            px[3] = if mpx[0] == 0 { 255 } else { 0 };
                        }
                    } else {
                        for px in pixels.chunks_exact_mut(4) {
                            px[3] = 255;
                        }
                    }
                } else {
                    for px in pixels.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                }
            }

            let _ = DeleteDC(hdc);
            Some((w as u32, h as u32, pixels))
        })();

        if !icon_info.hbmColor.0.is_null() {
            let _ = DeleteObject(icon_info.hbmColor.into());
        }
        if !icon_info.hbmMask.0.is_null() {
            let _ = DeleteObject(icon_info.hbmMask.into());
        }
        let _ = DestroyIcon(hicon);

        result
    }
}
