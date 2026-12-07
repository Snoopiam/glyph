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
    /// OpenAI image model (empty: the built-in default).
    pub openai_model: String,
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
            openai_model: String::new(),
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
        Live { enabled: false, watch: true, design: Design::default(), places: dirs::desktop_dir().map(|d| d.to_string_lossy().to_string()).into_iter().collect(), skip: vec![], painted: BTreeMap::new() }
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
    /// Set when state.json couldn't be read in full: what was kept and where the original went.
    #[serde(skip)]
    pub load_problem: Option<String>,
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

/// Copy an unreadable state.json next to itself as `state-unreadable-<time>.json`.
fn keep_aside(path: &std::path::Path) -> Option<PathBuf> {
    let dst = path.with_file_name(format!("state-unreadable-{}.json", now()));
    std::fs::copy(path, &dst).ok().map(|_| dst)
}

fn problem_text(why: &str, lost: usize, kept: Option<&std::path::Path>) -> String {
    let lost = if lost > 0 { format!(" {lost} saved icon change(s) couldn't be recovered.") } else { String::new() };
    match kept {
        Some(k) => format!("Glyph's saved state had a problem ({why}).{lost} The original file is kept at {}.", k.display()),
        None => format!("Glyph's saved state had a problem ({why}).{lost} The original file couldn't be copied aside."),
    }
}

/// Every part of a state.json that still reads on its own. Returns the store and how many
/// changes or painted folders had to be dropped.
fn salvage(v: &serde_json::Value) -> (Store, usize) {
    use serde::de::DeserializeOwned;
    fn part<T: DeserializeOwned>(v: &serde_json::Value, k: &str) -> Option<T> {
        v.get(k).and_then(|x| serde_json::from_value(x.clone()).ok())
    }
    fn each<T: DeserializeOwned>(v: Option<&serde_json::Value>, lost: &mut usize) -> BTreeMap<String, T> {
        let mut out = BTreeMap::new();
        for (k, x) in v.and_then(|x| x.as_object()).into_iter().flatten() {
            match serde_json::from_value(x.clone()) {
                Ok(t) => {
                    out.insert(k.clone(), t);
                }
                Err(_) => *lost += 1,
            }
        }
        out
    }
    let mut lost = 0;
    let d = Store::default();
    let changes = each(v.get("changes"), &mut lost);
    let live = part(v, "live").unwrap_or_else(|| Live { enabled: v["live"]["enabled"].as_bool().unwrap_or(false), painted: each(v["live"].get("painted"), &mut lost), ..Live::default() });
    let s = Store {
        changes,
        live,
        profiles: part(v, "profiles").unwrap_or(d.profiles),
        active_profile: part(v, "active_profile").unwrap_or(d.active_profile),
        activity: part(v, "activity").unwrap_or(d.activity),
        settings: part(v, "settings").unwrap_or(d.settings),
        personal: part(v, "personal").unwrap_or(d.personal),
        last_backup: part(v, "last_backup").unwrap_or(d.last_backup),
        shortcuts_checked: part(v, "shortcuts_checked").unwrap_or(d.shortcuts_checked),
        seen_at: part(v, "seen_at").unwrap_or(d.seen_at),
        load_problem: None,
    };
    (s, lost)
}

impl Store {
    pub fn load() -> Store {
        migrate_old_data();
        let mut s = Store::load_from(&data_dir());
        // old defaults from before the rebrand become the new ones
        if s.personal.name == "Iconsmith" {
            s.personal.name = "Glyph".into();
        }
        if s.personal.accent == [139, 124, 246] {
            s.personal.accent = [10, 132, 255];
        }
        s
    }

    /// Read `state.json` from `dir`. The file holds the only record of how to put original icons
    /// back, so a file that doesn't read cleanly (cut short, or written by a newer Glyph) is
    /// never just replaced by an empty one: it is copied aside first, and every part that still
    /// reads (each change and painted folder on its own) is kept.
    pub fn load_from(dir: &std::path::Path) -> Store {
        let path = dir.join("state.json");
        let text = match std::fs::read(&path) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Store::default(),
            Err(e) => {
                // exists but can't be read (locked by another program?): copying it may work
                let kept = keep_aside(&path);
                return Store { load_problem: Some(problem_text(&e.to_string(), 0, kept.as_deref())), ..Store::default() };
            }
        };
        if let Ok(s) = serde_json::from_str::<Store>(&text) {
            return s;
        }
        let kept = keep_aside(&path);
        let (s, lost) = match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(v) => salvage(&v),
            Err(_) => (Store::default(), 0),
        };
        let why = if lost == 0 && s.changes.is_empty() && s.live.painted.is_empty() { "it couldn't be read" } else { "parts of it couldn't be read" };
        Store { load_problem: Some(problem_text(why, lost, kept.as_deref())), ..s }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("glyph-state-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn change(icon: &str) -> Change {
        Change { name: "PDF".into(), target: Target::Folder(r"C:\x".into()), icon: icon.into(), backup: Backup { prev: Some("old.ico,0".into()), expand: false, created: false, was_readonly: None }, at: 1 }
    }

    #[test]
    fn backups_survive_a_save_and_load() {
        let d = scratch("roundtrip");
        let mut s = Store::default();
        s.changes.insert("ft:.pdf".into(), change("new.ico,0"));
        s.live.painted.insert(r"C:\f".into(), Backup { prev: None, expand: false, created: true, was_readonly: None });
        std::fs::write(d.join("state.json"), serde_json::to_string(&s).unwrap()).unwrap();
        let back = Store::load_from(&d);
        assert!(back.load_problem.is_none());
        assert_eq!(back.changes["ft:.pdf"].backup.prev.as_deref(), Some("old.ico,0"));
        assert!(back.live.painted[r"C:\f"].created);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn no_file_is_a_clean_first_run() {
        let d = scratch("missing");
        let s = Store::load_from(&d);
        assert!(s.load_problem.is_none() && s.changes.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_from_a_newer_glyph_keeps_every_backup_it_can() {
        let d = scratch("newer");
        let mut s = Store::default();
        s.changes.insert("ft:.pdf".into(), change("a.ico,0"));
        s.changes.insert("ft:.txt".into(), change("b.ico,0"));
        let mut v = serde_json::to_value(&s).unwrap();
        // a settings value and a target kind this version doesn't know
        v["settings"]["ai_engine"] = serde_json::json!("SomeFutureEngine");
        v["changes"]["ft:.txt"]["target"] = serde_json::json!({"Cloud": "x"});
        std::fs::write(d.join("state.json"), v.to_string()).unwrap();
        let back = Store::load_from(&d);
        assert!(back.changes.contains_key("ft:.pdf"), "the readable change is kept");
        assert!(!back.changes.contains_key("ft:.txt"));
        let msg = back.load_problem.expect("the problem is reported");
        assert!(msg.contains("1 saved icon change"), "{msg}");
        let kept: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("state-unreadable-")).collect();
        assert_eq!(kept.len(), 1, "the original is copied aside");
        assert_eq!(std::fs::read_to_string(kept[0].path()).unwrap(), v.to_string());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_cut_short_file_is_kept_aside_not_lost() {
        let d = scratch("cut");
        std::fs::write(d.join("state.json"), r#"{"changes": {"ft:.pdf": {"name": "P"#).unwrap();
        let back = Store::load_from(&d);
        assert!(back.changes.is_empty());
        assert!(back.load_problem.is_some());
        assert!(std::fs::read_dir(&d).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("state-unreadable-")));
        let _ = std::fs::remove_dir_all(&d);
    }
}
