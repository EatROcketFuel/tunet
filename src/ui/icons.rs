use crate::process::{extract_exe_icon_rgba, list_running_processes, RunningProcess};
use egui::{ColorImage, Context, TextureHandle, TextureId, TextureOptions};
use std::collections::HashMap;

#[derive(Default)]
pub struct IconCache {
    paths: HashMap<String, String>,
    textures: HashMap<String, Option<TextureHandle>>,
}

impl IconCache {
    /// Register exe paths discovered from running processes (and their subprocesses).
    pub fn register_processes(&mut self, procs: &[RunningProcess]) {
        for p in procs {
            if let Some(ref path) = p.exe_path {
                self.register_path(&p.exe_name, path);
            }
            for sub in &p.subprocesses {
                if let Some(ref path) = sub.exe_path {
                    let sub_key = format!("{}#{}", sub.exe_name.to_lowercase(), sub.pid);
                    self.register_path(&sub_key, path);
                }
            }
        }
    }

    fn register_path(&mut self, key_raw: &str, path: &str) {
        let key = key_raw.to_lowercase();
        let changed = self.paths.get(&key).map(|old| old != path).unwrap_or(true);
        if changed {
            self.paths.insert(key.clone(), path.to_string());
            if matches!(self.textures.get(&key), Some(None)) {
                self.textures.remove(&key);
            }
        }
    }

    /// Scan currently running processes to discover exe paths for saved nodes.
    pub fn refresh_from_running(&mut self) {
        let procs = list_running_processes();
        self.register_processes(&procs);
    }

    /// Returns true if we do not yet have a loaded icon texture for this exe.
    pub fn is_missing(&self, exe_name: &str) -> bool {
        let key = exe_name.to_lowercase();
        !matches!(self.textures.get(&key), Some(Some(_)))
    }

    /// Lazily extract and upload the process icon to egui, returning its TextureId.
    pub fn get_id(&mut self, ctx: &Context, exe_name: &str) -> Option<TextureId> {
        let key = exe_name.to_lowercase();
        if !self.textures.contains_key(&key) {
            let handle = self
                .paths
                .get(&key)
                .and_then(|path| extract_exe_icon_rgba(path))
                .map(|(w, h, rgba)| {
                    let img = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                    ctx.load_texture(format!("exe_icon_{key}"), img, TextureOptions::LINEAR)
                });
            self.textures.insert(key.clone(), handle);
        }
        self.textures
            .get(&key)
            .and_then(|opt| opt.as_ref().map(|t| t.id()))
    }

    /// Get icon for a process/subprocess, falling back to its parent/base exe icon if unavailable.
    pub fn get_id_with_fallback(
        &mut self,
        ctx: &Context,
        key: &str,
        fallback_exe: Option<&str>,
    ) -> Option<TextureId> {
        if let Some(id) = self.get_id(ctx, key) {
            return Some(id);
        }
        if let Some(fb) = fallback_exe {
            if let Some(id) = self.get_id(ctx, fb) {
                return Some(id);
            }
        }
        if let Some((base, _)) = key.split_once('#') {
            return self.get_id(ctx, base);
        }
        None
    }
}
