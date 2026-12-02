//! Everything Glyph remembers, saved as one JSON file in %APPDATA%\Glyph.
use crate::folderart::Design;
use crate::winsys::{Backup, Target};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Change {
    pub name: String,
    pub target: Target,
    pub icon: String,
    pub backup: Backup,
    pub at: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Profile {
    pub name: String,
    pub created: u64,
    /// item id -> icon location
    pub icons: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Activity {
    pub at: u64,
    pub glyph: String,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    pub theme: usize, // 0 light, 1 dark, 2 system
    pub icon_size: usize,
    pub scale: f32,
    pub auto_apply: bool,
    pub launch_startup: bool,
    pub launch_tray: bool,
    pub confirm_reset: bool,
    pub guard: bool,
    pub guard_autofix: bool,
    pub browse: usize, // icon browser: 0 list, 1 column, 2 grid
    pub sidebar_collapsed: bool,
    pub layout: [bool; 5], // overview sections
    pub show_codes: bool,
    /// glyph:// handler registered once on first launch (the Settings button can remove it).
    pub uri_setup: bool,
    pub ai_autoapprove: bool,
    /// "Edit with Glyph" in Explorer's right-click menu (mirrors the registry, synced at start).
    pub context_menu: bool,
    /// Icon Editor engine (AI keys live in Credential Manager, not here).
    pub ai_engine: crate::ai::Engine,
    pub comfy_url: String,
    pub comfy_workflow: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: 1,
            icon_size: 1,
            scale: 1.0,
            auto_apply: true,
            launch_startup: false,
            launch_tray: false,
            confirm_reset: true,
            guard: true,
            guard_autofix: false,
            browse: 2,
            sidebar_collapsed: false,
            layout: [true; 5],
            show_codes: false,
            uri_setup: false,
            ai_autoapprove: false,
            context_menu: false,
            ai_engine: crate::ai::Engine::Local,
            comfy_url: crate::ai::COMFY_DEFAULT_URL.into(),
            comfy_workflow: String::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Live {
    pub enabled: bool,
    pub watch: bool,
    pub design: Design,
    pub places: Vec<String>,
    pub skip: Vec<String>,
    /// folder -> backup of its desktop.ini icon before we painted it
    pub painted: BTreeMap<String, Backup>,
}

impl Default for Live {
    fn default() -> Self {
        Live {
            enabled: false,
            watch: true,
            design: Design::default(),
            places: dirs::desktop_dir().map(|d| d.to_string_lossy().to_string()).into_iter().collect(),
            skip: vec![],
            painted: BTreeMap::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Personal {
    pub name: String,
    pub accent: [u8; 3],
    pub radius: u8,
}

impl Default for Personal {
    fn default() -> Self {
        Personal { name: "Glyph".into(), accent: [10, 132, 255], radius: 10 }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Store {
    pub changes: BTreeMap<String, Change>,
    pub profiles: Vec<Profile>,
    pub active_profile: Option<String>,
    pub activity: Vec<Activity>,
    pub settings: Settings,
    pub live: Live,
    pub personal: Personal,
    pub last_backup: Option<u64>,
    pub shortcuts_checked: Option<u64>,
    pub seen_at: u64,
}

pub fn data_dir() -> PathBuf {
    dirs::data_dir().unwrap_or_else(std::env::temp_dir).join("Glyph")
}

/// Pictures made for a change that may still wait in the pending queue (swept once applied or discarded).
pub fn staged_dir() -> PathBuf {
    data_dir().join("staged")
}

/// First run after the rename: copy %APPDATA%\Iconsmith to %APPDATA%\Glyph. Copy, not move:
/// icons already applied in Windows still point at files in the old folder.
fn migrate_old_data() {
    let new = data_dir();
    let old = new.with_file_name("Iconsmith");
    if new.exists() || !old.is_dir() {
        return;
    }
    let mut stack = vec![old.clone()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        let _ = std::fs::create_dir_all(new.join(d.strip_prefix(&old).unwrap_or(&d)));
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.file_name().is_some_and(|n| n != "bridge.json") {
                let _ = std::fs::copy(&p, new.join(p.strip_prefix(&old).unwrap_or(&p)));
            }
        }
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn ago(t: u64) -> String {
    let d = now().saturating_sub(t);
    match d {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86399 => format!("{} h ago", d / 3600),
        _ => format!("{} days ago", d / 86400),
    }
}

impl Store {
    pub fn load() -> Store {
        migrate_old_data();
        let mut s: Store = std::fs::read_to_string(data_dir().join("state.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        // old defaults from before the rebrand become the new ones
        if s.personal.name == "Iconsmith" {
            s.personal.name = "Glyph".into();
        }
        if s.personal.accent == [139, 124, 246] {
            s.personal.accent = [10, 132, 255];
        }
        s
    }
    pub fn save(&self) {
        let dir = data_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(s) = serde_json::to_string_pretty(self) {
            // write-then-rename so a crash never leaves a half-written file
            let tmp = dir.join("state.json.tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(tmp, dir.join("state.json"));
            }
        }
    }
    pub fn log(&mut self, glyph: &str, text: impl Into<String>) {
        self.activity.insert(0, Activity { at: now(), glyph: glyph.into(), text: text.into() });
        self.activity.truncate(200);
    }
}
