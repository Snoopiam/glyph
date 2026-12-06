//! Window shell: sidebar, top bar, search, icon loading, the icon editor and every action
//! that changes icons. Page bodies live in pages.rs.
use crate::catalog::{self, Item};
use crate::folderart;
use crate::state::{self, Change, Store};
use crate::theme::{self, btxt, f, p, txt, Kind};
use crate::winsys::{self, Rgba, Src, Target};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CornerRadius, Id, Key, Layout, Margin, Rect, Sense, Stroke, StrokeKind, TextureHandle, Ui};
use egui_phosphor::regular as ph;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Overview,
    FileTypes,
    Windows,
    Apps,
    IconEditor,
    LiveFolders,
    Profiles,
    Settings,
}

impl Page {
    pub fn label(self) -> &'static str {
        match self {
            Page::Overview => "Overview",
            Page::FileTypes => "File Types",
            Page::Windows => "Windows",
            Page::Apps => "Apps",
            Page::IconEditor => "Icon Editor",
            Page::LiveFolders => "Live Folders",
            Page::Profiles => "Profiles",
            Page::Settings => "Settings",
        }
    }
}

/// Pages visited, for the titlebar's Back chevron. Page changes anywhere (sidebar, actions,
/// breadcrumbs) are picked up once per frame by `track`, so no setter has to remember it.
#[derive(Default)]
pub struct History {
    stack: Vec<Page>,
    last: Option<Page>,
}

impl History {
    const MAX: usize = 20;
    pub fn track(&mut self, now: Page) {
        match self.last {
            Some(l) if l != now => {
                self.stack.push(l);
                if self.stack.len() > Self::MAX {
                    self.stack.remove(0);
                }
            }
            _ => {}
        }
        self.last = Some(now);
    }
    /// Where Back goes from `now` (Overview when there's no history), without recording the jump.
    pub fn peek(&self, now: Page) -> Page {
        self.stack.iter().rev().copied().find(|&p| p != now).unwrap_or(Page::Overview)
    }
    pub fn back(&mut self, now: Page) -> Page {
        let to = self.peek(now);
        while self.stack.pop().is_some_and(|p| p != to) {}
        self.last = Some(to);
        to
    }
}

// Live Folders is a Targets page in the sidebar, not a Settings tab
pub const SET_TABS: [&str; 7] = ["Preferences", "Personalize", "Icon Guard", "Troubleshoot", "Backup", "AI Engines", "About"];
/// Settings tab index of AI Engines (the editor's missing-key prompt jumps here).
pub const TAB_AI: usize = 5;

pub struct Icons {
    tx: Sender<(String, Src)>,
    rx: Receiver<(String, Option<Rgba>)>,
    tex: HashMap<String, TextureHandle>,
    asked: HashSet<String>,
    /// Keys Windows had no icon for: answered, so they no longer count as pending (otherwise the
    /// 30ms repaint below runs forever and burns CPU while idle).
    failed: HashSet<String>,
}

impl Icons {
    fn new() -> Icons {
        Self::with_loader(|s| {
            winsys::com_init();
            winsys::load_icon(s)
        })
    }
    /// The loader runs on a worker thread (tests pass a fake one).
    fn with_loader(load: impl Fn(&Src) -> Option<Rgba> + Send + 'static) -> Icons {
        let (tx, wrx) = channel::<(String, Src)>();
        let (wtx, rx) = channel();
        std::thread::spawn(move || {
            while let Ok((k, s)) = wrx.recv() {
                if wtx.send((k, load(&s))).is_err() {
                    break;
                }
            }
        });
        Icons { tx, rx, tex: HashMap::new(), asked: HashSet::new(), failed: HashSet::new() }
    }
    /// Asked but not answered yet (loaded or failed).
    fn pending(&self) -> bool {
        self.asked.len() > self.tex.len() + self.failed.len()
    }
    pub fn get(&mut self, key: &str, src: &Src) -> Option<&TextureHandle> {
        if !self.asked.contains(key) {
            self.asked.insert(key.to_string());
            let _ = self.tx.send((key.to_string(), src.clone()));
        }
        self.tex.get(key)
    }
    fn pump(&mut self, ctx: &egui::Context) {
        let mut any = false;
        while let Ok((k, img)) = self.rx.try_recv() {
            any = true;
            match img {
                Some(i) => {
                    let ci = egui::ColorImage::from_rgba_unmultiplied([i.w, i.h], &i.px);
                    self.tex.insert(k.clone(), ctx.load_texture(k, ci, egui::TextureOptions::LINEAR));
                }
                None => {
                    self.failed.insert(k);
                }
            }
        }
        if any || self.pending() {
            ctx.request_repaint_after(std::time::Duration::from_millis(30));
        }
    }
    pub fn clear(&mut self) {
        self.tex.clear();
        self.asked.clear();
        self.failed.clear();
    }
    /// Drop one icon so the next `get` loads it again.
    pub fn forget(&mut self, key: &str) {
        self.tex.remove(key);
        self.asked.remove(key);
        self.failed.remove(key);
    }
}

/// A picture dropped on a target card, waiting for "Apply As-Is" or "Style in Studio".
pub struct DropOffer {
    pub id: String,
    pub file: PathBuf,
    pub at: egui::Pos2,
}

pub struct Editor {
    pub id: String,
    pub choice: Option<String>,
    pub library: usize,
    pub lib_path: String,
    /// Every icon in `lib_path`; the grid shows LIB_PAGE of them at a time.
    pub lib_count: u32,
    pub lib_page: u32,
    pub error: Option<String>,
    /// The file dialog runs on its own thread: the picked file, with a thumbnail for pictures.
    pub picking: Option<Receiver<Option<Picked>>>,
    /// Preview of a picked picture file: (its path, texture).
    pub thumb: Option<(String, TextureHandle)>,
}

/// A picture file (not an icon container): previewed from its own pixels.
fn is_picture(path: &str) -> bool {
    let low = path.to_lowercase();
    [".png", ".jpg", ".jpeg", ".bmp", ".webp"].iter().any(|e| low.ends_with(e))
}

/// A file from the picker dialog, with a thumbnail when it is a picture.
type Picked = (PathBuf, Option<image::RgbaImage>);

/// Icons the legacy picker grid shows per page of a big DLL.
const LIB_PAGE: u32 = 400;

/// The picker page to show (clamped), how many pages there are, and that page's icon indexes.
fn lib_window(page: u32, count: u32) -> (u32, u32, std::ops::Range<u32>) {
    let pages = count.div_ceil(LIB_PAGE).max(1);
    let page = page.min(pages - 1);
    (page, pages, page * LIB_PAGE..count.min((page + 1) * LIB_PAGE))
}

/// Targets found at startup: file types, Windows icons, apps.
type Catalog = (Vec<Item>, Vec<Item>, Vec<Item>);

fn discover() -> Catalog {
    (catalog::file_types(), catalog::windows_items(), catalog::apps())
}

/// Periodic checks that read or write lots of Windows state, run on the jobs thread.
enum Job {
    /// Changed icons to verify: (id, change).
    Guard(Vec<(String, Change)>),
    Live {
        design: folderart::Design,
        ico: PathBuf,
        places: Vec<String>,
        skip: Vec<String>,
    },
}

/// What a [`Job`] found, applied on the UI thread.
enum JobDone {
    /// (id, icon it should show) for every change Windows no longer shows.
    Guard(Vec<(String, String)>),
    /// Folders newly painted, with their backups.
    Live(Result<Vec<(String, winsys::Backup)>, String>),
}

fn spawn_jobs(ctx: egui::Context) -> (Sender<Job>, Receiver<JobDone>) {
    let (tx, jobs) = channel::<Job>();
    let (out, rx) = channel();
    std::thread::spawn(move || {
        winsys::com_init();
        for job in jobs {
            let done = match job {
                Job::Guard(changes) => JobDone::Guard(changes.into_iter().filter(|(_, c)| winsys::read(&c.target).as_deref() != Some(c.icon.as_str())).map(|(id, c)| (id, c.icon)).collect()),
                Job::Live { design, ico, places, skip } => JobDone::Live((|| {
                    if !ico.exists() {
                        folderart::save_ico(&design, &ico)?;
                    }
                    Ok(paint_places(&format!("{},0", ico.display()), &places, &skip).1)
                })()),
            };
            if out.send(done).is_err() {
                break;
            }
            ctx.request_repaint();
        }
    });
    (tx, rx)
}

/// Gives every folder in `places` the `icon` (`skip` is lowercase names or paths). Returns how
/// many folders show it and the backups of the ones painted just now.
pub fn paint_places(icon: &str, places: &[String], skip: &[String]) -> (usize, Vec<(String, winsys::Backup)>) {
    let (mut n, mut new) = (0, vec![]);
    for place in places {
        let Ok(rd) = std::fs::read_dir(place) else { continue };
        for e in rd.flatten() {
            let path = e.path();
            let name = e.file_name().to_string_lossy().to_lowercase();
            if !path.is_dir() || name.starts_with('.') || name.starts_with('$') || skip.iter().any(|s| *s == name || path.to_string_lossy().to_lowercase() == *s) {
                continue;
            }
            let key = path.to_string_lossy().to_string();
            let t = Target::Folder(key.clone());
            if winsys::read(&t).as_deref() == Some(icon) {
                n += 1;
                continue;
            }
            if let Ok(b) = winsys::apply(&t, icon) {
                new.push((key, b));
                n += 1;
            }
        }
    }
    (n, new)
}

pub enum Confirm {
    ResetAll,
    DeepClean,
    DeleteProfile(usize),
    ApplyProfile(usize),
    LiveOff,
}

pub struct App {
    pub store: Store,
    pub page: Page,
    pub set_tab: usize,
    pub tabs: [usize; 3],
    pub status: usize,
    pub ft: Vec<Item>,
    pub win: Vec<Item>,
    pub apps: Vec<Item>,
    pub icons: Icons,
    pub editor: Option<Editor>,
    /// Target cards drawn last frame (screen rect, item id), for files dropped onto one.
    pub drop_zones: Vec<(Rect, String)>,
    pub drop_offer: Option<DropOffer>,
    pub confirm: Option<Confirm>,
    pub toast: Option<(String, bool, f64)>,
    pub pending: BTreeMap<String, String>,
    pub search: String,
    pub notif_open: bool,
    /// Window controls (min / max / close) and the bell, as drawn last frame.
    chrome: Rect,
    bell: Rect,
    /// Search dropdown: open, keyboard-highlighted row, and where it was drawn.
    search_open: bool,
    search_sel: Option<usize>,
    search_pop: Rect,
    pub drops_hooked: bool,
    /// Settings › AI Engines: typed (unsaved) keys and the saved keys' last 4 characters.
    pub ai_key_input: [String; 2],
    pub ai_key_saved: Option<[Option<String>; 2]>,
    pub new_profile: Option<(Option<usize>, String)>,
    pub guard_issues: Vec<String>,
    pub last_guard: f64,
    pub last_watch: f64,
    pub live_tex: Option<(String, TextureHandle)>,
    pub studio: crate::studio::Studio,
    /// Selected target per browser page (file types, windows, apps) and on Profiles.
    pub sel: [Option<String>; 3],
    pub sel_profile: Option<usize>,
    pub ql: crate::quicklook::QuickLook,
    /// Row range the icon browser drew last frame (keeps the keyboard selection in view).
    pub vis_rows: (usize, usize),
    pub shot: Option<PathBuf>,
    frame: u64,
    shot_sent: bool,
    applied_theme: Option<(bool, [u8; 3], u8, f32)>,
    pub bridge_rx: Option<std::sync::mpsc::Receiver<crate::bridge::Request>>,
    pub bridge_on: bool,
    pub ext: std::collections::VecDeque<crate::bridge::Request>,
    pub ext_preview: Option<String>,
    /// Startup discovery of targets, until it lands in ft / win / apps.
    catalog_rx: Option<Receiver<Catalog>>,
    /// `--page` picks needing the catalog: editor sample artboards, QuickLook selection.
    start_editor: bool,
    start_select: bool,
    jobs: Option<(Sender<Job>, Receiver<JobDone>)>,
    guard_running: bool,
    live_running: bool,
    history: History,
    /// Sidebar state for this Icon Editor visit (None outside it); never saved
    editor_side: Option<bool>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext, shot: Option<PathBuf>, startup: Option<Result<crate::actions::Cmd, String>>) -> App {
        if shot.is_some() {
            // check pictures start clean: no scroll offsets or open panels restored from a real session
            cc.egui_ctx.memory_mut(|m| *m = egui::Memory::default());
        }
        // layout checks: `--size WxH` wins over a remembered window size
        if let Some((w, h)) = std::env::args().skip_while(|a| a != "--size").nth(1).and_then(|s| s.split_once('x').and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)))) {
            cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
            cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(w, h)));
        }
        theme::install_fonts(&cc.egui_ctx);
        let mut store = if shot.is_some() { Store::default() } else { Store::load() };
        if shot.is_none() {
            store.settings.launch_startup = winsys::launch_on_startup();
            store.settings.context_menu = winsys::context_menu_registered();
            if !store.settings.uri_setup {
                winsys::register_uri(true);
                store.settings.uri_setup = true;
                store.save();
            }
        }
        // discovery reads a lot of the registry: off the UI thread, except for check pictures
        let ((ft, win, apps), catalog_rx) = if shot.is_some() {
            (discover(), None)
        } else {
            let (tx, rx) = channel();
            let ctx = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                winsys::com_init(); // shortcuts and shell folders are read through COM
                let _ = tx.send(discover());
                ctx.request_repaint();
            });
            (Default::default(), Some(rx))
        };
        let bridge_rx = if shot.is_none() { crate::bridge::serve(cc.egui_ctx.clone()) } else { None };
        let mut ext = std::collections::VecDeque::new();
        let mut link_err = None;
        match startup {
            // a link that started the app: same path as any outside request (no one waits for the reply)
            Some(Ok(cmd)) => ext.push_back(crate::bridge::Request { cmd, link: true, reply: std::sync::mpsc::channel().0 }),
            Some(Err(e)) => link_err = Some((format!("Couldn't open that glyph:// link: {e}"), true, 0.0)),
            None => {}
        }
        // a state.json that didn't read cleanly: say so (the original was copied aside)
        if let Some(m) = store.load_problem.clone() {
            store.log(ph::WARNING, m.clone());
            link_err = link_err.or(Some((m, true, 0.0)));
        }
        let mut app = App {
            store,
            page: Page::Overview,
            set_tab: 0,
            tabs: [0; 3],
            status: 0,
            ft,
            win,
            apps,
            icons: Icons::new(),
            editor: None,
            drop_zones: Vec::new(),
            drop_offer: None,
            confirm: None,
            toast: link_err,
            drops_hooked: false,
            ai_key_input: Default::default(),
            ai_key_saved: None,
            pending: BTreeMap::new(),
            search: String::new(),
            notif_open: false,
            chrome: Rect::NOTHING,
            bell: Rect::NOTHING,
            search_open: false,
            search_sel: None,
            search_pop: Rect::NOTHING,
            new_profile: None,
            guard_issues: vec![],
            last_guard: 0.0,
            last_watch: 0.0,
            live_tex: None,
            studio: crate::studio::Studio::default(),
            sel: Default::default(),
            sel_profile: None,
            ql: Default::default(),
            vis_rows: (0, 0),
            shot,
            frame: 0,
            shot_sent: false,
            applied_theme: None,
            bridge_on: bridge_rx.is_some(),
            bridge_rx,
            ext,
            ext_preview: None,
            catalog_rx,
            start_editor: false,
            start_select: false,
            jobs: None,
            guard_running: false,
            live_running: false,
            history: History::default(),
            editor_side: None,
        }
        .start_on(std::env::args().skip_while(|a| a != "--page").nth(1));
        if app.catalog_rx.is_none() {
            app.catalog_ready();
        }
        app
    }

    /// Startup discovery is still running (pages show a spinner, outside requests wait).
    pub fn catalog_loading(&self) -> bool {
        self.catalog_rx.is_some()
    }

    fn poll_catalog(&mut self) {
        let Some(rx) = &self.catalog_rx else { return };
        match rx.try_recv() {
            Ok((ft, win, apps)) => {
                (self.ft, self.win, self.apps) = (ft, win, apps);
                self.catalog_rx = None;
                self.catalog_ready();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.catalog_rx = None;
                self.toast("Couldn't list the icons on this PC", true);
            }
        }
    }

    /// The parts of `--page` that need the targets list.
    fn catalog_ready(&mut self) {
        if std::mem::take(&mut self.start_editor) {
            for name in ["Chrome", "Recycle Bin"] {
                if let Some(id) = self.apps.iter().chain(&self.win).find(|i| i.name.contains(name)).map(|i| i.id.clone()) {
                    if let Err(e) = self.send_to_editor(&id) {
                        self.toast(e, true);
                    }
                }
            }
            let n = self.studio.boards.len();
            for (k, b) in self.studio.boards.iter_mut().enumerate() {
                b.sel = k != 1 || n < 3;
            }
            self.studio.auto_generate = true;
        }
        if std::mem::take(&mut self.start_select) {
            // check pictures: show QuickLook with something in it
            for (w, list) in [(0, &self.ft), (1, &self.win), (2, &self.apps)] {
                self.sel[w] = list.iter().find(|i| i.name.contains("Chrome") || i.name.contains("Recycle")).or(list.first()).map(|i| i.id.clone());
            }
        }
    }

    /// `--page files|windows|apps|profiles|settings[:tab]` opens a page directly (handy for checks).
    fn start_on(mut self, page: Option<String>) -> Self {
        let Some(pg) = page else { return self };
        let pg_has_view = pg.contains(':');
        let (name, tab) = pg.split_once(':').map(|(a, b)| (a.to_string(), b.parse().unwrap_or(0))).unwrap_or((pg, 0));
        self.page = match name.as_str() {
            "files" => Page::FileTypes,
            "windows" => Page::Windows,
            "apps" => Page::Apps,
            "profiles" => Page::Profiles,
            "live" => Page::LiveFolders,
            "editor" => {
                // a sample so a check picture shows the editor in use
                // three artboards, two selected and styled together
                self.studio.set_source(crate::folderart::render(&Default::default(), 256), "Folder Icon - Production".into(), None);
                self.start_editor = true; // Chrome and Recycle Bin join once the catalog is in
                                          // --style glass|mesh|skeuo|neu|line picks the style for the check picture
                if let Some(st) = std::env::args().skip_while(|a| a != "--style").nth(1) {
                    if let Some(st) = crate::iconedit::Style::ALL.into_iter().find(|s| crate::actions::style_code(*s) == st) {
                        self.studio.style = st;
                    }
                }
                if let Some(e) = std::env::args().skip_while(|a| a != "--engine").nth(1) {
                    // check pictures only (screenshot mode runs on a fresh default store)
                    let e = match e.as_str() {
                        "openai" => crate::ai::Engine::OpenAI,
                        "fal" => crate::ai::Engine::Fal,
                        "comfy" => crate::ai::Engine::Comfy,
                        _ => crate::ai::Engine::Local,
                    };
                    self.store.settings.ai_engine = e;
                }
                Page::IconEditor
            }
            "settings" => Page::Settings,
            _ => Page::Overview,
        };
        self.set_tab = tab;
        if matches!(self.page, Page::FileTypes | Page::Windows | Page::Apps) && pg_has_view {
            self.store.settings.browse = tab; // --page apps:0|1|2 picks list / column / grid
        }
        self.start_select = true;
        if std::env::args().any(|a| a == "--light") {
            self.store.settings.theme = 0;
        }
        if std::env::args().any(|a| a == "--collapsed") {
            self.store.settings.sidebar_collapsed = true; // layout checks with the narrow sidebar
        }
        self
    }

    pub fn toast(&mut self, msg: impl Into<String>, err: bool) {
        self.toast = Some((msg.into(), err, 0.0));
    }

    pub fn find(&self, id: &str) -> Option<&Item> {
        self.ft.iter().chain(&self.win).chain(&self.apps).find(|i| i.id == id)
    }

    pub fn icon_of(&self, id: &str) -> Option<String> {
        self.pending.get(id).cloned().or_else(|| self.store.changes.get(id).map(|c| c.icon.clone()))
    }

    /// Texture for an item as it will look (custom icon if set, else Windows' current icon).
    pub fn item_tex(&mut self, it: &Item) -> Option<egui::TextureId> {
        match self.icon_of(&it.id) {
            Some(loc) => {
                let (p, i) = winsys::split_loc(&loc);
                self.icons.get(&format!("f:{loc}"), &Src::File(p, i)).map(|t| t.id())
            }
            None => self.icons.get(&format!("i:{}", it.id), &it.src).map(|t| t.id()),
        }
    }

    // ------------------------------------------------------------ icon actions

    /// Copy picked pictures into Glyph's own folder (PNG/JPG become .ico) so changes
    /// survive the original file being moved or deleted.
    pub fn import_icon(&self, path: &str) -> Result<String, String> {
        let lower = path.to_lowercase();
        let dir = state::data_dir().join("icons");
        let stem = std::path::Path::new(path).file_stem().unwrap_or_default().to_string_lossy().to_string();
        let tag = folderart::design_hash(&folderart::Design { emblem: Some(path.to_string()), ..Default::default() });
        if lower.ends_with(".ico") {
            let dst = dir.join(format!("{stem}-{}.ico", &tag[..6]));
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            std::fs::copy(path, &dst).map_err(|e| e.to_string())?;
            Ok(format!("{},0", dst.display()))
        } else if [".png", ".jpg", ".jpeg", ".bmp", ".gif", ".webp", ".svg"].iter().any(|e| lower.ends_with(e)) {
            let dst = dir.join(format!("{stem}-{}.ico", &tag[..6]));
            folderart::image_to_ico(path, &dst)?;
            Ok(format!("{},0", dst.display()))
        } else {
            Ok(format!("{path},0"))
        }
    }

    pub fn set_icon(&mut self, id: &str, icon: String) {
        if self.store.settings.auto_apply {
            self.apply_now(id, &icon);
            self.sweep_staged();
        } else {
            self.pending.insert(id.to_string(), icon);
            self.toast("Added to pending changes. Press Apply all when ready.", false);
        }
    }

    pub fn apply_now(&mut self, id: &str, icon: &str) -> bool {
        let Some(it) = self.find(id).cloned() else { return false };
        // a staged picture is temporary: Windows gets a lasting copy in Glyph's icons folder
        let imported;
        let icon = if winsys::split_loc(icon).0.to_lowercase().starts_with(&state::staged_dir().to_string_lossy().to_lowercase()) {
            match self.import_icon(&winsys::split_loc(icon).0) {
                Ok(loc) => {
                    imported = loc;
                    imported.as_str()
                }
                Err(e) => {
                    self.toast(e, true);
                    return false;
                }
            }
        } else {
            icon
        };
        // Keep the very first backup so Reset always returns to the true original.
        let (target, prior) = match self.store.changes.get(id) {
            Some(c) => (c.target.clone(), Some(c.backup.clone())),
            None => (it.target(), None),
        };
        match winsys::apply(&target, icon) {
            Ok(b) => {
                let backup = prior.unwrap_or(b);
                self.store.changes.insert(id.to_string(), Change { name: it.name.clone(), target, icon: icon.to_string(), backup, at: state::now() });
                self.store.log(ph::PAINT_BRUSH, format!("Changed the icon of {}", it.name));
                self.store.save();
                self.toast(format!("{} has a new icon", it.name), false);
                true
            }
            Err(e) => {
                self.toast(e, true);
                false
            }
        }
    }

    pub fn reset_item(&mut self, id: &str) -> bool {
        self.pending.remove(id);
        let Some(c) = self.store.changes.get(id).cloned() else { return true };
        match winsys::restore(&c.target, &c.backup) {
            Ok(()) => {
                self.store.changes.remove(id);
                self.icons.forget(&format!("i:{id}"));
                self.store.log(ph::ARROW_COUNTER_CLOCKWISE, format!("Put back the original icon of {}", c.name));
                self.store.save();
                true
            }
            Err(e) => {
                self.toast(e, true);
                false
            }
        }
    }

    pub fn reset_all(&mut self) {
        let ids: Vec<String> = self.store.changes.keys().cloned().collect();
        let n = ids.len();
        let failed = ids.iter().filter(|id| !self.reset_item(id)).count();
        self.clear_pending();
        self.live_off();
        self.store.active_profile = None;
        self.store.log(ph::ARROW_COUNTER_CLOCKWISE, format!("Reset {} icons", n - failed));
        self.store.save();
        winsys::refresh_icon_cache();
        if failed == 0 {
            self.toast(format!("All {n} icons are back to the Windows default"), false);
        }
    }

    pub fn apply_pending(&mut self) {
        let p = std::mem::take(&mut self.pending);
        let n = p.iter().filter(|(id, icon)| self.apply_now(id, icon)).count();
        self.sweep_staged();
        self.toast(format!("Applied {n} of {} changes", p.len()), n != p.len());
    }

    /// Drop the queue (Discard / Reset all) and the staged pictures it held.
    pub fn clear_pending(&mut self) {
        self.pending.clear();
        self.sweep_staged();
    }

    /// Delete staged pictures nothing pending refers to any more (applied ones were copied).
    pub fn sweep_staged(&self) {
        let queued: Vec<String> = self.pending.values().map(|v| winsys::split_loc(v).0.to_lowercase()).collect();
        for f in std::fs::read_dir(state::staged_dir()).into_iter().flatten().flatten() {
            if !queued.contains(&f.path().to_string_lossy().to_lowercase()) {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }

    pub fn apply_profile(&mut self, i: usize) {
        let Some(pr) = self.store.profiles.get(i).cloned() else { return };
        let current: Vec<String> = self.store.changes.keys().filter(|k| !pr.icons.contains_key(*k)).cloned().collect();
        for id in current {
            self.reset_item(&id);
        }
        let mut ok = 0;
        for (id, icon) in &pr.icons {
            if self.store.changes.get(id).is_some_and(|c| &c.icon == icon) || self.apply_now(id, icon) {
                ok += 1;
            }
        }
        self.store.active_profile = Some(pr.name.clone());
        self.store.log(ph::BOOKMARK_SIMPLE, format!("Switched to profile {}", pr.name));
        self.store.save();
        self.toast(format!("Profile {} applied ({ok} icons)", pr.name), false);
    }

    pub fn save_profile(&mut self, name: String, overwrite: Option<usize>) {
        let icons = self.store.changes.iter().map(|(k, c)| (k.clone(), c.icon.clone())).collect();
        let pr = state::Profile { name: name.clone(), created: state::now(), icons };
        match overwrite {
            Some(i) if i < self.store.profiles.len() => self.store.profiles[i] = pr,
            _ => self.store.profiles.push(pr),
        }
        self.store.active_profile = Some(name.clone());
        self.store.log(ph::BOOKMARK_SIMPLE, format!("Saved profile {name}"));
        self.store.save();
        self.toast(format!("Profile {name} saved"), false);
    }

    pub fn backup_snapshot(&mut self) -> Option<PathBuf> {
        let dir = state::data_dir().join("backups");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("snapshot-{}.json", state::now()));
        let json = serde_json::to_string_pretty(&self.store).ok()?;
        std::fs::write(&path, json).ok()?;
        self.store.last_backup = Some(state::now());
        self.store.log(ph::SHIELD_CHECK, "Saved a backup snapshot");
        self.store.save();
        Some(path)
    }

    pub fn check_guard(&mut self) {
        self.guard_issues.clear();
        let changes: Vec<(String, Change)> = self.store.changes.iter().map(|(k, c)| (k.clone(), c.clone())).collect();
        for (id, c) in changes {
            if winsys::read(&c.target).as_deref() != Some(c.icon.as_str()) {
                if self.store.settings.guard_autofix && winsys::apply(&c.target, &c.icon).is_ok() {
                    self.store.log(ph::SHIELD_CHECK, format!("Icon Guard fixed {}", c.name));
                } else {
                    self.guard_issues.push(id);
                }
            }
        }
        self.store.save();
    }

    // ------------------------------------------------------------ live folders

    pub fn live_icon_path(&self) -> PathBuf {
        let d = &self.store.live.design;
        state::data_dir().join("icons").join(format!("folder-{}.ico", folderart::design_hash(d)))
    }

    pub fn live_paint(&mut self) -> usize {
        let ico = self.live_icon_path();
        if !ico.exists() {
            if let Err(e) = folderart::save_ico(&self.store.live.design, &ico) {
                self.toast(e, true);
                return 0;
            }
        }
        let skip: Vec<String> = self.store.live.skip.iter().map(|s| s.to_lowercase()).collect();
        let (n, new) = paint_places(&format!("{},0", ico.display()), &self.store.live.places, &skip);
        for (key, b) in new {
            self.store.live.painted.entry(key).or_insert(b);
        }
        self.store.save();
        n
    }

    pub fn live_off(&mut self) {
        let painted = std::mem::take(&mut self.store.live.painted);
        let total = painted.len();
        let (kept, first_err) = restore_painted(painted, |dir, b| winsys::restore(&Target::Folder(dir.to_string()), b));
        let failed = kept.len();
        // folders that couldn't be put back keep their backup, so turning Live Folders off again retries them
        self.store.live.painted = kept;
        self.store.live.enabled = false;
        if total > 0 {
            self.store.log(ph::FOLDERS, format!("Live folders off: {} folders put back", total - failed));
        }
        self.store.save();
        if let Some(e) = first_err {
            self.toast(format!("Put back {} of {total} folders. {failed} couldn't be changed and stay listed to try again: {e}", total - failed), true);
        }
    }

    // ------------------------------------------------------------ chrome

    fn sync_theme(&mut self, ctx: &egui::Context) {
        let s = &self.store.settings;
        let dark = match s.theme {
            0 => false,
            1 => true,
            _ => ctx.input(|i| i.raw.system_theme) != Some(egui::Theme::Light),
        };
        theme::set_show_codes(s.show_codes);
        let key = (dark, self.store.personal.accent, self.store.personal.radius, s.scale);
        if self.applied_theme != Some(key) {
            let a = self.store.personal.accent;
            theme::apply(ctx, theme::Pal::new(dark, Color32::from_rgb(a[0], a[1], a[2]), self.store.personal.radius));
            ctx.set_zoom_factor(s.scale);
            self.applied_theme = Some(key);
        }
    }

    fn resize_edges(&self, ctx: &egui::Context) {
        let maxed = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if maxed {
            return;
        }
        let r = ctx.screen_rect();
        let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else { return };
        // the Close / Maximize / Minimize buttons reach the window's top-right edge: a click there
        // is theirs, not a resize
        if self.chrome.expand(2.0).contains(pos) || ctx.dragged_id().is_some() {
            return;
        }
        let m = 5.0;
        use egui::ResizeDirection as D;
        let (l, rt, t, b) = (pos.x < r.left() + m, pos.x > r.right() - m, pos.y < r.top() + m, pos.y > r.bottom() - m);
        let dir = match (l, rt, t, b) {
            (true, _, true, _) => Some(D::NorthWest),
            (_, true, true, _) => Some(D::NorthEast),
            (true, _, _, true) => Some(D::SouthWest),
            (_, true, _, true) => Some(D::SouthEast),
            (true, ..) => Some(D::West),
            (_, true, ..) => Some(D::East),
            (_, _, true, _) => Some(D::North),
            (_, _, _, true) => Some(D::South),
            _ => None,
        };
        if let Some(d) = dir {
            let icon = match d {
                D::North | D::South => egui::CursorIcon::ResizeVertical,
                D::East | D::West => egui::CursorIcon::ResizeHorizontal,
                D::NorthWest | D::SouthEast => egui::CursorIcon::ResizeNwSe,
                _ => egui::CursorIcon::ResizeNeSw,
            };
            ctx.set_cursor_icon(icon);
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(d));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn nav_item(&mut self, ui: &mut Ui, icon: &str, label: &str, on: bool, badge: Option<String>, collapsed: bool, code: &str) -> bool {
        let p = p();
        let w = ui.available_width();
        let (r, resp) = ui.allocate_exact_size(vec2(w, 34.0), Sense::click());
        if on {
            ui.painter().rect(r, p.rs(), p.card_hi, Stroke::new(1.0_f32, p.line), StrokeKind::Inside);
        } else if resp.hovered() {
            ui.painter().rect_filled(r, p.rs(), p.card.gamma_multiply(0.7));
        }
        let c = if on { p.text } else { p.text.gamma_multiply(0.92) };
        let ix = if collapsed { r.center().x } else { r.left() + 20.0 };
        ui.painter().text(pos2(ix, r.center().y), Align2::CENTER_CENTER, icon, f(17.0), if on { p.accent } else { p.sub });
        if !collapsed {
            ui.painter().text(pos2(r.left() + 42.0, r.center().y), Align2::LEFT_CENTER, label, if on { theme::bf(14.0) } else { f(14.0) }, c);
            if let Some(b) = badge {
                let g = ui.painter().layout_no_wrap(b, theme::bf(11.5), p.accent);
                let br = Rect::from_center_size(pos2(r.right() - 14.0 - g.size().x / 2.0, r.center().y), g.size() + vec2(12.0, 6.0));
                ui.painter().rect_filled(br, CornerRadius::same(6), p.accent_soft);
                ui.painter().galley(br.center() - g.size() / 2.0, g, p.accent);
            }
        }
        let resp = if collapsed { resp.on_hover_text(label) } else { resp };
        theme::code_hint(resp, code).clicked()
    }

    fn side_collapsed(&self) -> bool {
        self.editor_side.unwrap_or(self.store.settings.sidebar_collapsed)
    }

    fn sidebar(&mut self, ctx: &egui::Context) {
        let p = p();
        let collapsed = self.side_collapsed();
        egui::SidePanel::left("side")
            .exact_width(if collapsed { 76.0 } else { 224.0 })
            .resizable(false)
            .frame(egui::Frame::new().fill(p.side).inner_margin(Margin { left: 13, right: 13, top: 16, bottom: 14 }).stroke(Stroke::new(1.0_f32, p.line)))
            .show(ctx, |ui| {
                // Brand block (also a drag handle for the borderless window)
                let top = ui.horizontal(|ui| {
                    if collapsed {
                        ui.add_space(9.0);
                    }
                    crate::brand::mini_icon(ui, 28.0);
                    if !collapsed {
                        ui.add_space(4.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(btxt(&self.store.personal.name, 17.0, p.text));
                            ui.label(txt("Icon Studio", 12.0, p.sub));
                        });
                    }
                });
                let drag = ui.interact(top.response.rect, Id::new("brand_drag"), Sense::click_and_drag());
                if drag.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                ui.add_space(22.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                let group = |ui: &mut Ui, title: &str| {
                    if collapsed {
                        ui.add_space(10.0);
                    } else {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add_space(10.0);
                            ui.label(btxt(title, 11.5, p.faint));
                        });
                        ui.add_space(4.0);
                    }
                };
                let count = |s: &App, pre: &str| {
                    let n = s.store.changes.keys().filter(|k| k.starts_with(pre)).count();
                    (n > 0).then(|| n.to_string())
                };
                let c_ft = count(self, "ft:");
                let c_app = count(self, "app:");
                let c_win = {
                    let n = self.store.changes.keys().filter(|k| !k.starts_with("ft:") && !k.starts_with("app:")).count();
                    (n > 0).then(|| n.to_string())
                };
                let pg = self.page;
                let live_badge = self.store.live.enabled.then(|| "ON".to_string());
                let profiles = (!self.store.profiles.is_empty()).then(|| self.store.profiles.len().to_string());
                let favorites: [(&str, &str, bool, Option<String>, &str); 3] = [
                    (ph::HOUSE, "Overview", pg == Page::Overview, None, "nav.overview"),
                    (ph::MAGIC_WAND, "Icon Editor", pg == Page::IconEditor, Some("NEW".into()), "nav.editor"),
                    (ph::GEAR_SIX, "Settings", pg == Page::Settings, None, "nav.settings"),
                ];
                let targets: [(&str, &str, bool, Option<String>, &str); 5] = [
                    (ph::MONITOR, "Windows", pg == Page::Windows, c_win, "nav.windows"),
                    (ph::SQUARES_FOUR, "Apps", pg == Page::Apps, c_app, "nav.apps"),
                    (ph::FILE_TEXT, "File Types", pg == Page::FileTypes, c_ft, "nav.files"),
                    (ph::FOLDERS, "Live Folders", pg == Page::LiveFolders, live_badge, "nav.live"),
                    (ph::BOOKMARK_SIMPLE, "Profiles", pg == Page::Profiles, profiles, "nav.profiles"),
                ];
                for (title, items) in [("Favorites", favorites.to_vec()), ("Targets", targets.to_vec())] {
                    group(ui, title);
                    for (icon, label, on, badge, code) in items {
                        if self.nav_item(ui, icon, label, on, badge, collapsed, code) {
                            self.exec_ui(code, ctx);
                        }
                    }
                    ui.add_space(14.0);
                }
                // bottom block
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.horizontal(|ui| {
                        if !collapsed {
                            // icon and word are one target
                            let help = ui.horizontal(|ui| {
                                ui.label(txt(ph::QUESTION, 19.0, p.sub));
                                ui.label(txt("Help", 15.0, p.text));
                            });
                            if ui.interact(help.response.rect, Id::new("help"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                self.page = Page::Settings;
                                self.set_tab = SET_TABS.len() - 1; // About
                            }
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let ic = if collapsed { ph::SIDEBAR } else { ph::SIDEBAR_SIMPLE };
                            if theme::button(ui, Kind::Ghost, ic, "").on_hover_text(if collapsed { "Expand sidebar" } else { "Collapse sidebar" }).clicked() {
                                if self.editor_side.is_some() {
                                    self.editor_side = Some(!collapsed); // this visit only
                                } else {
                                    self.store.settings.sidebar_collapsed = !collapsed;
                                    self.store.save();
                                }
                            }
                        });
                    });
                    ui.add_space(8.0);
                    if !collapsed {
                        // System (2) shows the mode it resolved to, so a click flips away from that
                        let mut t = usize::from(p.dark);
                        ui.scope(|ui| {
                            if theme::segmented(ui, &mut t, &[(ph::SUN, "Light"), (ph::MOON, "Dark")]) {
                                self.store.settings.theme = t;
                                self.store.save();
                            }
                        });
                    }
                });
            });
    }

    fn topbar(&mut self, ctx: &egui::Context) {
        let p = p();
        egui::TopBottomPanel::top("top").exact_height(62.0).frame(egui::Frame::new().fill(p.bg).inner_margin(Margin { left: 18, right: 0, top: 0, bottom: 0 }).stroke(Stroke::new(1.0_f32, p.line))).show(ctx, |ui| {
            let full = ui.max_rect();
            let bg = ui.interact(full, Id::new("top_drag"), Sense::click_and_drag());
            if bg.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            let maxed = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            // x-range between the path/view switcher and the right-hand group: the only "empty" titlebar
            let mut gap = (f32::INFINITY, f32::NEG_INFINITY);
            ui.horizontal_centered(|ui| {
                // path bar: ‹  Glyph › Apps › Chrome
                // back chevron only when there's somewhere to go back to
                if self.history.peek(self.page) != self.page {
                    let (back, back_resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
                    if back_resp.hovered() {
                        ui.painter().rect_filled(back, p.rs(), p.card_hi);
                    }
                    ui.painter().text(back.center(), Align2::CENTER_CENTER, ph::CARET_LEFT, f(16.0), p.text);
                    if back_resp.on_hover_text(format!("Back to {}", self.history.peek(self.page).label())).clicked() {
                        self.page = self.history.back(self.page);
                    }
                }
                ui.add_space(4.0);
                let (page_name, which) = match self.page {
                    Page::Overview => (None, None),
                    Page::FileTypes => (Some("File Types"), Some(0)),
                    Page::Windows => (Some("Windows"), Some(1)),
                    Page::Apps => (Some("Apps"), Some(2)),
                    Page::LiveFolders => (Some("Live Folders"), None),
                    Page::Profiles => (Some("Profiles"), None),
                    Page::IconEditor => (Some("Icon Editor"), None),
                    Page::Settings => (Some(SET_TABS[self.set_tab.min(SET_TABS.len() - 1)]), None),
                };
                let leaf = match (which, self.page) {
                    (Some(w), _) => self.sel[w].as_ref().and_then(|id| self.find(id)).map(|it| it.name.clone()),
                    (_, Page::Profiles) => self.sel_profile.and_then(|i| self.store.profiles.get(i)).map(|pr| pr.name.clone()),
                    _ => None,
                };
                // Overview is the root; sub-pages read  ‹ Overview › Apps › Chrome
                let mut parts: Vec<String> = vec!["Overview".into()];
                if self.page == Page::Settings {
                    parts.push("Settings".into());
                }
                parts.extend(page_name.map(String::from));
                parts.extend(leaf.map(|l| crate::pages::elide(&l, 32)));
                // room left of the view switcher and the right group (search, bell, window buttons):
                // drop leading crumbs, then shorten the last, so the path never runs under the search box
                let search_w = Self::search_width(ui.ctx());
                let right_w = 150.0 + 26.0 + 36.0 + 14.0 + search_w + if which.is_some() { 146.0 } else { 0.0 };
                let budget = (ui.available_width() - right_w - 16.0).max(60.0);
                let est = |ps: &[String]| ps.iter().map(|s| s.chars().count() as f32 * 7.6).sum::<f32>() + ps.len().saturating_sub(1) as f32 * 22.0;
                let mut dropped = 0;
                while parts.len() > 1 && est(&parts) > budget {
                    parts.remove(0);
                    dropped += 1;
                }
                if est(&parts) > budget {
                    let last = parts.len() - 1;
                    let room = ((budget - est(&parts[..last]) - if last > 0 { 22.0 } else { 0.0 }) / 7.6).max(4.0) as usize;
                    parts[last] = crate::pages::elide(&parts[last], room);
                }
                let last = parts.len() - 1;
                for (k, part) in parts.iter().enumerate() {
                    if k > 0 {
                        ui.label(txt(ph::CARET_RIGHT, 12.0, p.faint));
                    }
                    let resp = ui.add(egui::Label::new(if k == last { btxt(part, 14.0, p.text) } else { txt(part, 14.0, p.sub) }).sense(Sense::click()));
                    let k = k + dropped; // position in the full path
                    if resp.clicked() && k == 0 {
                        self.page = Page::Overview;
                    } else if resp.clicked() && k == 1 && which.is_some() {
                        self.sel[which.unwrap()] = None;
                    }
                }
                if which.is_some() {
                    ui.add_space(18.0);
                    let mut v = self.store.settings.browse.min(2);
                    if theme::segmented(ui, &mut v, &[(ph::LIST_BULLETS, ""), (ph::COLUMNS, ""), (ph::SQUARES_FOUR, "")]) {
                        self.store.settings.browse = v;
                        self.store.save();
                    }
                }
                gap.0 = ui.cursor().min.x;
                let right = ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let mut controls = Rect::NOTHING;
                    for (icon, cmd) in [(ph::X, 2), (ph::SQUARE, 1), (ph::MINUS, 0)] {
                        let (r, resp) = ui.allocate_exact_size(vec2(50.0, 62.0), Sense::click());
                        controls = controls.union(r);
                        let under = match (resp.hovered(), cmd) {
                            (true, 2) => Color32::from_rgb(196, 43, 28),
                            (true, _) => p.card,
                            _ => p.bg,
                        };
                        if resp.hovered() {
                            ui.painter().rect_filled(r, CornerRadius::ZERO, under);
                        }
                        // white × on the red hover in both themes
                        let ink = if cmd == 2 && resp.hovered() { Color32::WHITE } else { p.text };
                        if cmd == 1 && maxed {
                            // Restore: two overlapping squares, the front one masking the back
                            let front = Rect::from_center_size(r.center() + vec2(-1.5, 1.5), vec2(9.0, 9.0));
                            let s = Stroke::new(1.2_f32, ink);
                            ui.painter().rect_stroke(front.translate(vec2(3.0, -3.0)), CornerRadius::same(1), s, StrokeKind::Inside);
                            ui.painter().rect_filled(front, CornerRadius::same(1), under);
                            ui.painter().rect_stroke(front, CornerRadius::same(1), s, StrokeKind::Inside);
                        } else {
                            ui.painter().text(r.center(), Align2::CENTER_CENTER, icon, f(15.0), ink);
                        }
                        let resp = if cmd == 1 { resp.on_hover_text(if maxed { "Restore" } else { "Maximize" }) } else { resp };
                        if resp.clicked() {
                            match cmd {
                                0 => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
                                1 => ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maxed)),
                                _ => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                            }
                        }
                    }
                    self.chrome = controls;
                    ui.add_space(26.0);
                    // bell
                    let unread = self.store.activity.iter().filter(|a| a.at > self.store.seen_at).count();
                    let (r, resp) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::click());
                    self.bell = r;
                    if resp.hovered() {
                        ui.painter().rect_filled(r, p.rs(), p.card);
                    }
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, ph::BELL, f(19.0), p.text);
                    if unread > 0 {
                        ui.painter().circle_filled(r.center() + vec2(7.0, -8.0), 4.5, p.accent);
                    }
                    if resp.clicked() {
                        self.notif_open = !self.notif_open;
                        self.store.seen_at = state::now();
                        self.store.save();
                    }
                    ui.add_space(14.0);
                    self.search_box(ui);
                });
                gap.1 = right.response.rect.left();
            });
            let on_gap = ctx.input(|i| i.pointer.interact_pos()).is_some_and(|pt| pt.x > gap.0 && pt.x < gap.1);
            if bg.double_clicked() && on_gap {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maxed));
            }
        });
    }

    /// The search box shrinks on narrow windows so the breadcrumb keeps room.
    fn search_width(ctx: &egui::Context) -> f32 {
        if ctx.screen_rect().width() < 1100.0 {
            200.0
        } else {
            286.0
        }
    }

    fn search_box(&mut self, ui: &mut Ui) {
        let p = p();
        let id = Id::new("search");
        let (r, _) = ui.allocate_exact_size(vec2(Self::search_width(ui.ctx()), 36.0), Sense::hover());
        let focused = ui.memory(|m| m.has_focus(id));
        ui.painter().rect(r, p.rs(), p.card, if focused { Stroke::new(1.0_f32, p.accent) } else { Stroke::NONE }, StrokeKind::Inside);
        ui.painter().text(pos2(r.left() + 20.0, r.center().y), Align2::CENTER_CENTER, ph::MAGNIFYING_GLASS, f(17.0), p.accent);
        ui.painter().text(pos2(r.right() - 12.0, r.center().y), Align2::RIGHT_CENTER, "Ctrl K", f(12.0), p.faint);
        let inner = Rect::from_min_max(pos2(r.left() + 36.0, r.top() + 4.0), pos2(r.right() - 56.0, r.bottom() - 4.0));
        let te = ui.put(
            inner,
            egui::TextEdit::singleline(&mut self.search)
                .id(id)
                .frame(false)
                .hint_text(txt(if r.width() < 250.0 { "Search..." } else { "Search icons or actions..." }, 14.0, p.sub))
                .font(f(14.0))
                .vertical_align(Align::Center),
        );
        if ui.input(|i| i.modifiers.command && i.key_pressed(Key::K)) {
            te.request_focus();
        }
        if te.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.search.clear();
            te.surrender_focus();
        }
        if te.changed() || te.gained_focus() {
            self.search_open = true;
            if te.changed() {
                self.search_sel = None;
            }
        }
        // a click anywhere outside the box and its dropdown closes the dropdown (the text stays)
        let outside = ui.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !r.contains(p) && !self.search_pop.contains(p)));
        if outside {
            self.search_open = false;
            te.surrender_focus();
        }
        let q = self.search.trim().to_lowercase();
        if q.is_empty() || !self.search_open {
            self.search_pop = Rect::NOTHING;
            return;
        }
        let results: Vec<(String, String, &'static str)> = self
            .ft
            .iter()
            .map(|i| (i, "File type"))
            .chain(self.win.iter().map(|i| (i, "Windows")))
            .chain(self.apps.iter().map(|i| (i, "App")))
            .filter(|(i, _)| i.name.to_lowercase().contains(&q))
            .take(6)
            .map(|(i, k)| (i.id.clone(), i.name.clone(), k))
            .collect();
        // actions: a full Action Code / glyph:// link runs as typed; otherwise match titles and codes
        let mut acts: Vec<(String, String, bool)> = vec![];
        if let Ok(c) = crate::actions::Cmd::parse(&self.search) {
            if let Some(d) = crate::actions::def(&c.code) {
                let ready = d.args.iter().all(|a| !a.2 || c.get(a.0).is_some());
                acts.push((self.search.trim().to_string(), format!("Run: {}", d.title), ready));
            }
        }
        for d in crate::actions::ACTIONS.iter().filter(|d| d.title.to_lowercase().contains(&q) || d.code.contains(&q)) {
            if acts.len() >= 5 || acts.first().is_some_and(|a| a.0.split_whitespace().next() == Some(d.code)) {
                continue;
            }
            acts.push((d.code.to_string(), d.title.to_string(), d.args.iter().all(|a| !a.2)));
        }
        let mut run_act: Option<(String, bool)> = None;
        // the Enter that picks a result is ours: the page below would read it as "change this icon"
        let enter = te.lost_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));
        let mut open = None;
        // Up / Down walk the rows (actions first, then icons); Enter takes the highlighted one
        let rows = acts.len() + results.len();
        if te.has_focus() && rows > 0 {
            let (up, down) = ui.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown)));
            if down {
                self.search_sel = Some(self.search_sel.map_or(0, |k| (k + 1) % rows));
            }
            if up {
                self.search_sel = Some(self.search_sel.map_or(rows - 1, |k| (k + rows - 1) % rows));
            }
        }
        let sel = self.search_sel.filter(|&k| k < rows);
        // names are shortened to the room left of the right-aligned tag, so the two never collide
        let chars = |room: f32| (room / 7.4).max(6.0) as usize;
        // at least 320pt wide (the box itself shrinks on small windows), kept inside the window
        let pop_w = r.width().max(320.0);
        let pop_x = r.left().min(ui.ctx().screen_rect().right() - pop_w - 12.0);
        let pop = egui::Area::new(Id::new("search_pop")).order(egui::Order::Foreground).fixed_pos(pos2(pop_x, r.bottom() + 6.0)).show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(p.card)
                .corner_radius(p.r())
                .stroke(Stroke::new(1.0_f32, p.line))
                .inner_margin(Margin::same(8))
                .shadow(egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(90) })
                .show(ui, |ui| {
                    ui.set_width(pop_w - 16.0);
                    if results.is_empty() && acts.is_empty() {
                        ui.label(txt("Nothing matches.", 13.5, p.sub));
                    }
                    let w = pop_w - 16.0;
                    for (k, (code, title, ready)) in acts.iter().enumerate() {
                        let resp = ui.horizontal(|ui| {
                            ui.label(txt(ph::LIGHTNING, 18.0, p.accent));
                            ui.label(txt(crate::pages::elide(title, chars(w - 26.0 - 96.0)), 14.0, p.text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(txt(crate::pages::elide(code, 14), 11.5, p.faint)));
                        });
                        let resp = ui.interact(resp.response.rect, Id::new(("act", code)), Sense::click());
                        if sel == Some(k) {
                            ui.painter().rect_filled(resp.rect.expand(2.0), p.rs(), p.accent_soft);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(resp.rect.expand(2.0), p.rs(), p.accent_soft.gamma_multiply(0.5));
                        }
                        if resp.clicked() {
                            run_act = Some((code.clone(), *ready));
                        }
                    }
                    if !acts.is_empty() && !results.is_empty() {
                        ui.separator();
                    }
                    for (k, (id, name, kind)) in results.iter().enumerate() {
                        let resp = ui.horizontal(|ui| {
                            let it = self.find(id).cloned();
                            let tex = it.and_then(|it| self.item_tex(&it));
                            let (ir, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                            if let Some(t) = tex {
                                ui.painter().image(t, ir, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                            }
                            ui.label(txt(crate::pages::elide(name, chars(w - 32.0 - 74.0)), 14.0, p.text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(txt(*kind, 12.0, p.faint)));
                        });
                        let resp = ui.interact(resp.response.rect, Id::new(("sr", id)), Sense::click());
                        if sel == Some(acts.len() + k) {
                            ui.painter().rect_filled(resp.rect.expand(2.0), p.rs(), p.accent_soft);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(resp.rect.expand(2.0), p.rs(), p.accent_soft.gamma_multiply(0.5));
                        }
                        if resp.clicked() {
                            open = Some(id.clone());
                        }
                    }
                });
        });
        self.search_pop = pop.response.rect;
        if enter && sel.is_some() {
            let k = sel.unwrap_or_default();
            match acts.get(k) {
                Some(a) => run_act = Some((a.0.clone(), a.2)),
                None => open = results.get(k - acts.len()).map(|r| r.0.clone()),
            }
        } else if enter {
            match (acts.first(), results.first()) {
                (Some(a), _) if a.1.starts_with("Run:") || results.is_empty() => run_act = Some((a.0.clone(), a.2)),
                (_, Some(r)) => open = Some(r.0.clone()),
                _ => {}
            }
        }
        if let Some((code, ready)) = run_act {
            if ready {
                self.search.clear();
                self.exec_ui(&code, &ui.ctx().clone());
            } else {
                // needs arguments: leave it in the bar to complete
                let d = crate::actions::def(code.split_whitespace().next().unwrap_or(""));
                let need: Vec<String> = d.map(|d| d.args.iter().filter(|a| a.2).map(|a| format!("{}=", a.0)).collect()).unwrap_or_default();
                self.search = if code.contains(' ') { code } else { format!("{code} {}", need.join(" ")) };
                te.request_focus();
            }
        }
        if let Some(id) = open {
            self.search.clear();
            self.search_sel = None;
            self.reveal(&id);
        }
    }

    /// Go to the target's browser page and select it, so QuickLook shows it.
    pub fn reveal(&mut self, id: &str) {
        let (page, which) = match id.split(':').next() {
            Some("ft") => (Page::FileTypes, 0),
            Some("app") => (Page::Apps, 2),
            _ => (Page::Windows, 1),
        };
        self.page = page;
        self.tabs[which] = 0;
        self.status = 0;
        self.sel[which] = Some(id.to_string());
    }

    /// The popover for a picture dropped on a target card: apply it as-is (converted to a
    /// multi-size .ico) or open it in Studio bound to that target.
    fn drop_offer_ui(&mut self, ctx: &egui::Context) {
        let Some(off) = &self.drop_offer else { return };
        let (id, file, at) = (off.id.clone(), off.file.clone(), off.at);
        let Some(it) = self.find(&id).cloned() else {
            self.drop_offer = None;
            return;
        };
        let p = p();
        let fname = file.file_name().unwrap_or_default().to_string_lossy().to_string();
        let (mut apply, mut studio, mut cancel) = (false, false, ctx.input(|i| i.key_pressed(egui::Key::Escape)));
        egui::Area::new(Id::new("drop_offer")).order(egui::Order::Foreground).fixed_pos(at + vec2(8.0, 8.0)).constrain(true).show(ctx, |ui| {
            egui::Frame::new()
                .fill(p.card_hi)
                .corner_radius(p.r())
                .stroke(Stroke::new(1.0_f32, p.accent))
                .inner_margin(Margin::same(14))
                .shadow(egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(110) })
                .show(ui, |ui| {
                    ui.set_max_width(320.0);
                    ui.horizontal(|ui| {
                        ui.label(btxt(format!("{}  New icon for {}", ph::IMAGE, crate::pages::elide(&it.name, 26)), 14.0, p.text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| cancel |= theme::button(ui, Kind::Ghost, ph::X, "").on_hover_text("Cancel (Esc)").clicked());
                    });
                    ui.label(txt(crate::pages::elide(&fname, 44), 12.0, p.sub));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        apply = theme::button(ui, Kind::Primary, ph::CHECK, "Apply As-Is").on_hover_text("Convert to a multi-size .ico and apply it (or add it to pending changes)").clicked();
                        studio = theme::button(ui, Kind::Secondary, ph::MAGIC_WAND, "Style in Studio").on_hover_text("Open it in the Icon Editor, ready to apply to this target").clicked();
                    });
                });
        });
        if apply {
            match self.import_icon(&file.to_string_lossy()) {
                Ok(loc) => self.set_icon(&id, loc),
                Err(e) => self.toast(format!("Couldn't convert {fname}: {e}"), true),
            }
        }
        if studio {
            match crate::iconedit::load_picture(&file.to_string_lossy()) {
                Ok(img) => {
                    self.studio.set_source(img, it.name.clone(), Some(id.clone()));
                    self.page = Page::IconEditor;
                }
                Err(e) => self.toast(format!("Couldn't open {fname}: {e}"), true),
            }
        }
        if apply || studio || cancel {
            self.drop_offer = None;
        }
    }

    pub fn open_editor(&mut self, id: &str) {
        self.editor = Some(Editor { id: id.to_string(), choice: None, library: 0, lib_path: String::new(), lib_count: 0, lib_page: 0, error: None, picking: None, thumb: None });
    }

    fn editor_ui(&mut self, ctx: &egui::Context) {
        let Some(id) = self.editor.as_ref().map(|e| e.id.clone()) else { return };
        let p = p();
        let Some(it) = self.find(&id).cloned() else {
            self.editor = None;
            return;
        };
        let ed = self.editor.as_mut().unwrap();
        const LIBS: [(&str, &str); 5] = [("Modern", "imageres.dll"), ("Classic", "shell32.dll"), ("Devices", "DDORes.dll"), ("Network", "netshell.dll"), ("Old school", "moricons.dll")];
        if ed.lib_path.is_empty() {
            let sys = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into()) + "\\System32\\";
            ed.lib_path = sys + LIBS[ed.library].1;
            ed.lib_count = winsys::icon_count(&ed.lib_path);
        }
        // the file dialog's answer, from its own thread
        let picked = ed.picking.as_ref().map(|rx| rx.try_recv());
        match picked {
            Some(Ok(res)) => {
                ed.picking = None;
                if let Some((f, thumb)) = res {
                    let fs = f.to_string_lossy().to_string();
                    let low = fs.to_lowercase();
                    if low.ends_with(".exe") || low.ends_with(".dll") || low.ends_with(".icl") {
                        ed.lib_count = winsys::icon_count(&fs);
                        ed.lib_path = fs;
                        ed.lib_page = 0;
                        ed.library = 99;
                    } else {
                        ed.thumb =
                            thumb.map(|im| (fs.clone(), ctx.load_texture("ed_thumb", egui::ColorImage::from_rgba_unmultiplied([im.width() as usize, im.height() as usize], im.as_raw()), egui::TextureOptions::LINEAR)));
                        ed.choice = Some(fs);
                    }
                }
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => ed.picking = None,
            _ => {}
        }
        let mut close = false;
        let mut action: Option<u8> = None; // 1 apply, 2 reset
        let modal = egui::Modal::new(Id::new("editor")).frame(egui::Frame::new().fill(p.card).corner_radius(p.r()).inner_margin(Margin::same(24)).stroke(Stroke::new(1.0_f32, p.line)));
        let resp = modal.show(ctx, |ui| {
            ui.set_width(720.0);
            let current = self.icon_of(&id);
            let cur_tex = self.item_tex(&it);
            let ed = self.editor.as_mut().unwrap();
            let choice = ed.choice.clone();
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
                ui.painter().rect_filled(r, p.r(), p.card_hi);
                if let Some(t) = cur_tex {
                    ui.painter().image(t, r.shrink(10.0), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.label(btxt(&it.name, 22.0, p.text));
                    let status = if current.is_some() { "Custom icon" } else { "Windows default" };
                    ui.horizontal(|ui| {
                        theme::pill(ui, status, if current.is_some() { p.accent_soft } else { p.card_hi }, if current.is_some() { p.accent } else { p.sub });
                        if it.admin {
                            theme::pill(ui, &format!("{}  Needs admin", ph::SHIELD), p.warn_bg, p.warn);
                        }
                    });
                });
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if theme::button(ui, Kind::Ghost, ph::X, "").clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(14.0);
            ui.label(btxt("Pick a new icon", 15.0, p.text));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let waiting = ed.picking.is_some();
                let label = if waiting { "Choosing…" } else { "Choose a file…" };
                if ui.add_enabled_ui(!waiting, |ui| theme::button(ui, Kind::Secondary, ph::FOLDER_OPEN, label)).inner.clicked() {
                    // a thread of its own, so Glyph keeps drawing while the dialog is open
                    let (tx, rx) = channel();
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let f = rfd::FileDialog::new().add_filter("Icons and pictures", &["ico", "png", "jpg", "jpeg", "bmp", "webp", "exe", "dll", "icl"]).pick_file();
                        let thumb = f.as_ref().filter(|f| is_picture(&f.to_string_lossy())).and_then(|f| crate::iconedit::load_picture(&f.to_string_lossy()).ok()).map(|im| crate::quicklook::square(&im, 72));
                        let _ = tx.send(f.map(|f| (f, thumb)));
                        ctx.request_repaint();
                    });
                    ed.picking = Some(rx);
                }
                ui.label(txt("ICO, PNG, JPG, or any program / DLL", 12.5, p.sub));
            });
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(txt("Windows icon libraries:", 13.0, p.sub));
                for (i, (n, dll)) in LIBS.iter().enumerate() {
                    let on = ed.library == i;
                    if ui.selectable_label(on, txt(*n, 13.5, if on { p.accent } else { p.text })).clicked() && !on {
                        ed.library = i;
                        let sys = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into()) + "\\System32\\";
                        ed.lib_path = sys + dll;
                        ed.lib_count = winsys::icon_count(&ed.lib_path);
                        ed.lib_page = 0;
                    }
                }
                if ed.library == 99 {
                    // a program or DLL picked with Choose a file
                    let name = std::path::Path::new(&ed.lib_path).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                    let _ = ui.selectable_label(true, txt(format!("{}  {name}", ph::FILE), 13.5, p.accent)).on_hover_text(&ed.lib_path);
                }
            });
            let lib = ed.lib_path.clone();
            let count = ed.lib_count;
            let (page, pages, shown) = lib_window(ed.lib_page, count);
            ed.lib_page = page;
            let mut picked = None;
            egui::Frame::new().fill(p.bg).corner_radius(p.rs()).inner_margin(Margin::same(8)).show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(230.0).auto_shrink([false, true]).show(ui, |ui| {
                    if count == 0 {
                        ui.label(txt("No icons in this file.", 13.0, p.sub));
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                        for i in shown.clone().map(|i| i as i32) {
                            let loc = format!("{lib},{i}");
                            let (r, resp) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::click());
                            let sel = choice.as_deref() == Some(loc.as_str());
                            if sel {
                                ui.painter().rect(r, p.rs(), p.accent_soft, Stroke::new(1.5_f32, p.accent), StrokeKind::Inside);
                            } else if resp.hovered() {
                                ui.painter().rect_filled(r, p.rs(), p.card_hi);
                            }
                            if ui.is_rect_visible(r) {
                                if let Some(t) = self.icons.get(&format!("f:{loc}"), &Src::File(lib.clone(), i)) {
                                    ui.painter().image(t.id(), r.shrink(8.0), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                                }
                            }
                            if resp.clicked() {
                                picked = Some(loc);
                            }
                        }
                    });
                });
            });
            let ed = self.editor.as_mut().unwrap();
            if pages > 1 {
                // big files page through LIB_PAGE icons at a time; only visible ones are loaded
                ui.horizontal(|ui| {
                    if ui.add_enabled(ed.lib_page > 0, egui::Button::new(format!("{}  Previous", ph::CARET_LEFT))).clicked() {
                        ed.lib_page -= 1;
                    }
                    ui.label(txt(format!("Icons {}–{} of {count}", shown.start + 1, shown.end), 12.5, p.sub));
                    if ui.add_enabled(ed.lib_page + 1 < pages, egui::Button::new(format!("Next  {}", ph::CARET_RIGHT))).clicked() {
                        ed.lib_page += 1;
                    }
                });
            }
            if let Some(pk) = picked {
                ed.choice = Some(pk);
            }
            ui.add_space(12.0);
            // preview of the new choice
            let choice = ed.choice.clone();
            let err = ed.error.clone();
            let thumb = ed.thumb.as_ref().filter(|t| choice.as_ref() == Some(&t.0)).map(|t| t.1.id());
            ui.horizontal(|ui| {
                ui.label(txt("New icon:", 13.5, p.sub));
                if let Some(c) = &choice {
                    let (fp, fi) = winsys::split_loc(c);
                    let key = format!("f:{c}");
                    let (r, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
                    let png = is_picture(&fp);
                    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    match thumb {
                        Some(t) if png => {
                            ui.painter().image(t, r, uv, Color32::WHITE);
                        }
                        _ if png => {
                            ui.painter().text(r.center(), Align2::CENTER_CENTER, ph::IMAGE, f(24.0), p.accent);
                        }
                        _ => {
                            if let Some(t) = self.icons.get(&key, &Src::File(fp.clone(), fi)) {
                                ui.painter().image(t.id(), r, uv, Color32::WHITE);
                            }
                        }
                    }
                    let short = std::path::Path::new(&fp).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                    ui.label(txt(if png { short } else { format!("{short}  #{fi}") }, 13.0, p.text));
                } else {
                    ui.label(txt("nothing picked yet", 13.0, p.faint));
                }
            });
            if let Some(e) = err {
                ui.label(txt(&e, 13.0, p.danger));
                if winsys::needs_admin(&e) {
                    admin_button(ui);
                }
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                if current.is_some() && theme::button(ui, Kind::Danger, ph::ARROW_COUNTER_CLOCKWISE, "Reset to default").clicked() {
                    action = Some(2);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = if self.store.settings.auto_apply { "Apply" } else { "Add to pending" };
                    let ok = choice.is_some();
                    if ui.add_enabled_ui(ok, |ui| theme::button(ui, Kind::Primary, ph::CHECK, label)).inner.clicked() {
                        action = Some(1);
                    }
                    if theme::button(ui, Kind::Secondary, "", "Cancel").clicked() {
                        close = true;
                    }
                });
            });
        });
        if resp.should_close() {
            close = true;
        }
        match action {
            Some(1) => {
                let choice = self.editor.as_ref().and_then(|e| e.choice.clone()).unwrap_or_default();
                let (fp, _) = winsys::split_loc(&choice);
                let res = if std::path::Path::new(&fp).extension().is_some_and(|e| ["exe", "dll", "icl"].contains(&e.to_string_lossy().to_lowercase().as_str())) { Ok(choice.clone()) } else { self.import_icon(&fp) };
                match res {
                    Ok(loc) => {
                        let before = self.store.changes.len();
                        self.set_icon(&id, loc);
                        if self.toast.as_ref().is_none_or(|t| !t.1) || self.store.changes.len() != before || !self.pending.is_empty() {
                            close = true;
                        }
                    }
                    Err(e) => self.editor.as_mut().unwrap().error = Some(e),
                }
            }
            Some(2) if self.reset_item(&id) => {
                self.toast(format!("{} is back to the Windows default", it.name), false);
                close = true;
            }
            _ => {}
        }
        if close {
            self.editor = None;
        }
    }

    fn confirm_ui(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.confirm else { return };
        let p = p();
        let (title, body, label, danger) = match c {
            Confirm::ResetAll => ("Reset every icon?", "All icons you changed go back to the Windows default. Profiles stay saved.", "Reset all icons", true),
            Confirm::DeepClean => ("Restart Explorer?", "Your taskbar and open folders close for a few seconds while the icon cache is rebuilt.", "Restart Explorer", false),
            Confirm::DeleteProfile(_) => ("Delete this profile?", "The saved look is removed. Your current icons don't change.", "Delete", true),
            Confirm::ApplyProfile(_) => ("Switch profile?", "Icons not in this profile go back to the Windows default.", "Switch", false),
            Confirm::LiveOff => ("Turn off Live folders?", "Every folder Live folders painted is put back the way it was.", "Turn off", true),
        };
        let mut go = None;
        let m = egui::Modal::new(Id::new("confirm")).frame(egui::Frame::new().fill(p.card).corner_radius(p.r()).inner_margin(Margin::same(24))).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.label(btxt(title, 19.0, p.text));
            ui.add_space(4.0);
            ui.label(txt(body, 14.0, p.sub));
            ui.add_space(18.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::button(ui, if danger { Kind::Danger } else { Kind::Primary }, "", label).clicked() {
                    go = Some(true);
                }
                if theme::button(ui, Kind::Secondary, "", "Cancel").clicked() {
                    go = Some(false);
                }
            });
        });
        if m.should_close() {
            go = Some(false);
        }
        if let Some(yes) = go {
            let c = self.confirm.take().unwrap();
            if yes {
                match c {
                    Confirm::ResetAll => self.reset_all(),
                    Confirm::DeepClean => {
                        winsys::deep_clean_icon_cache();
                        self.icons.clear();
                        self.store.log(ph::BROOM, "Rebuilt the icon cache");
                    }
                    Confirm::DeleteProfile(i) => {
                        if i < self.store.profiles.len() {
                            let n = self.store.profiles.remove(i).name;
                            if self.store.active_profile.as_deref() == Some(n.as_str()) {
                                self.store.active_profile = None;
                            }
                            self.store.save();
                        }
                    }
                    Confirm::ApplyProfile(i) => self.apply_profile(i),
                    Confirm::LiveOff => self.live_off(),
                }
            }
        }
    }

    fn overlays(&mut self, ctx: &egui::Context) {
        let p = p();
        // pending changes bar
        if !self.pending.is_empty() {
            // centred on the page area: half the sidebar to the right, half the QuickLook panel to the left
            let side = if self.side_collapsed() { 76.0 } else { 224.0 };
            let ql = if matches!(self.page, Page::FileTypes | Page::Windows | Page::Apps | Page::LiveFolders | Page::Profiles) { 316.0 } else { 0.0 };
            egui::Area::new(Id::new("pending")).order(egui::Order::Foreground).anchor(Align2::CENTER_BOTTOM, vec2((side - ql) / 2.0, -22.0)).show(ctx, |ui| {
                egui::Frame::new()
                    .fill(p.card_hi)
                    .corner_radius(p.r())
                    .stroke(Stroke::new(1.0_f32, p.accent))
                    .inner_margin(Margin::symmetric(18, 10))
                    .shadow(egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(100) })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let n = self.pending.len();
                            ui.label(btxt(format!("{}  {n} change{} ready", ph::STACK, if n == 1 { "" } else { "s" }), 14.5, p.text));
                            ui.add_space(16.0);
                            if theme::button(ui, Kind::Secondary, "", "Discard").clicked() {
                                self.clear_pending();
                            }
                            if theme::button(ui, Kind::Primary, ph::CHECK, "Apply all").clicked() {
                                self.apply_pending();
                            }
                        });
                    });
            });
        }
        // toast
        let dt = ctx.input(|i| i.stable_dt) as f64;
        if let Some((msg, err, t)) = self.toast.as_mut() {
            *t += dt;
            let life = *t;
            let (msg, err) = (msg.clone(), *err);
            let admin = err && winsys::needs_admin(&msg);
            let mut dismiss = false;
            // above the pending-changes bar when it shows: on a narrow window they'd overlap
            let lift = if self.pending.is_empty() { -24.0 } else { -88.0 };
            egui::Area::new(Id::new("toast")).order(egui::Order::Tooltip).anchor(Align2::RIGHT_BOTTOM, vec2(-24.0, lift)).show(ctx, |ui| {
                egui::Frame::new().fill(p.card_hi).corner_radius(p.r()).stroke(Stroke::new(1.0_f32, if err { p.danger } else { p.line })).inner_margin(Margin::symmetric(16, 12)).show(ui, |ui| {
                    ui.set_max_width(380.0);
                    ui.horizontal(|ui| {
                        ui.label(txt(if err { ph::WARNING_CIRCLE } else { ph::CHECK_CIRCLE }, 18.0, if err { p.danger } else { p.ok }));
                        ui.label(txt(&msg, 14.0, p.text));
                    });
                    if admin {
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            admin_button(ui);
                            dismiss = theme::button(ui, Kind::Ghost, "", "Not now").clicked();
                        });
                    }
                });
            });
            // admin prompts stay until acted on, dismissed or replaced; the rest time out
            if let Some(ttl) = toast_ttl(err, admin) {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                dismiss |= life > ttl;
            }
            if dismiss {
                self.toast = None;
            }
        }
        // notifications
        if self.notif_open {
            let r = ctx.screen_rect();
            // under the bell, kept inside the window (372 = 340 content + margins)
            let x = (self.bell.right() - 372.0).min(r.right() - 384.0).max(r.left() + 12.0);
            let area = egui::Area::new(Id::new("notif")).order(egui::Order::Foreground).fixed_pos(pos2(x, self.bell.bottom().max(52.0) + 6.0)).show(ctx, |ui| {
                egui::Frame::new()
                    .fill(p.card)
                    .corner_radius(p.r())
                    .stroke(Stroke::new(1.0_f32, p.line))
                    .inner_margin(Margin::same(16))
                    .shadow(egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(100) })
                    .show(ui, |ui| {
                        ui.set_width(340.0);
                        ui.label(btxt("Notifications", 16.0, p.text));
                        ui.add_space(6.0);
                        if self.store.activity.is_empty() {
                            ui.label(txt("You're all caught up.", 13.5, p.sub));
                        }
                        egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                            for a in self.store.activity.iter().take(30) {
                                ui.horizontal(|ui| {
                                    ui.label(txt(&a.glyph, 16.0, p.accent));
                                    ui.vertical(|ui| {
                                        ui.label(txt(&a.text, 13.5, p.text));
                                        ui.label(txt(state::ago(a.at), 11.5, p.faint));
                                    });
                                });
                            }
                        });
                    });
            });
            if ctx.input(|i| i.pointer.any_click()) && !area.response.contains_pointer() && !ctx.input(|i| i.pointer.hover_pos()).is_some_and(|h| self.bell.contains(h)) {
                self.notif_open = false;
            }
        }
    }

    /// Icon Guard (every 60 s) and Live Folders watch (every 8 s) run on the jobs thread; the UI
    /// only wakes when one is due or has finished, instead of on a fixed timer.
    fn background_jobs(&mut self, ctx: &egui::Context) {
        if self.shot.is_some() {
            return;
        }
        self.poll_jobs();
        let t = ctx.input(|i| i.time);
        let guard_on = self.store.settings.guard && !self.store.changes.is_empty();
        let live_on = self.store.live.enabled && self.store.live.watch;
        if guard_on && !self.guard_running && t - self.last_guard > 60.0 {
            self.last_guard = t;
            let changes = self.store.changes.iter().map(|(k, c)| (k.clone(), c.clone())).collect();
            self.guard_running = self.send_job(ctx, Job::Guard(changes));
        }
        if live_on && !self.live_running && t - self.last_watch > 8.0 {
            self.last_watch = t;
            let l = &self.store.live;
            let job = Job::Live { design: l.design.clone(), ico: self.live_icon_path(), places: l.places.clone(), skip: l.skip.iter().map(|s| s.to_lowercase()).collect() };
            self.live_running = self.send_job(ctx, job);
        }
        let next = [guard_on.then_some(self.last_guard + 60.0 - t), live_on.then_some(self.last_watch + 8.0 - t)].into_iter().flatten().fold(f64::INFINITY, f64::min);
        if next.is_finite() {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(next.max(0.25)));
        }
    }

    fn send_job(&mut self, ctx: &egui::Context, job: Job) -> bool {
        self.jobs.get_or_insert_with(|| spawn_jobs(ctx.clone())).0.send(job).is_ok()
    }

    /// Apply what the jobs thread found. Windows was read off-thread; the few writes (an Icon
    /// Guard fix) happen here, and only for changes still the same as when the job started.
    fn poll_jobs(&mut self) {
        let Some((_, rx)) = &self.jobs else { return };
        let done: Vec<JobDone> = rx.try_iter().collect();
        for d in done {
            match d {
                JobDone::Guard(drift) => {
                    self.guard_running = false;
                    self.guard_issues.clear();
                    let mut fixed = false;
                    for (id, icon) in drift {
                        // changed or reset since the job started: the next pass judges it
                        let Some(c) = self.store.changes.get(&id).filter(|c| c.icon == icon).cloned() else { continue };
                        if self.store.settings.guard_autofix && winsys::apply(&c.target, &c.icon).is_ok() {
                            self.store.log(ph::SHIELD_CHECK, format!("Icon Guard fixed {}", c.name));
                            fixed = true;
                        } else {
                            self.guard_issues.push(id);
                        }
                    }
                    if fixed {
                        self.store.save();
                    }
                }
                JobDone::Live(Err(e)) => {
                    self.live_running = false;
                    self.toast(e, true);
                }
                JobDone::Live(Ok(new)) => {
                    self.live_running = false;
                    if !self.store.live.enabled {
                        // turned off while the job ran: put back what it just painted
                        let (kept, err) = restore_painted(new.into_iter().collect(), |dir, b| winsys::restore(&Target::Folder(dir.to_string()), b));
                        if !kept.is_empty() {
                            // keep their backups so turning Live Folders off again can retry them
                            self.store.live.painted.extend(kept);
                            self.store.save();
                            self.toast(format!("Some folders painted just now couldn't be put back: {}", err.unwrap_or_default()), true);
                        }
                        continue;
                    }
                    let mut added = 0;
                    for (key, b) in new {
                        if let std::collections::btree_map::Entry::Vacant(e) = self.store.live.painted.entry(key) {
                            e.insert(b);
                            added += 1;
                        }
                    }
                    if added > 0 {
                        self.store.log(ph::FOLDERS, format!("Live folders painted {added} new folder(s)"));
                        self.store.save();
                    }
                }
            }
        }
    }

    fn screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.shot.clone() else { return };
        self.frame += 1;
        ctx.request_repaint();
        if self.frame >= 120 && !self.shot_sent {
            self.shot_sent = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        let img = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = img {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let raw: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
            if let Some(buf) = image::RgbaImage::from_raw(img.size[0] as u32, img.size[1] as u32, raw) {
                if let Err(e) = buf.save(&path) {
                    eprintln!("screenshot failed: {e}");
                }
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.frame > 600 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

/// The full-colour Sapphire emblem (About, Overview).
pub fn logo(ui: &mut Ui, size: f32) {
    match crate::brand::emblem(ui.ctx()) {
        Some(t) => {
            ui.add(egui::Image::new((t.id(), vec2(size, size))));
        }
        None => {
            crate::brand::mark(ui, size, p().accent);
        }
    }
}

/// The Icon Editor starts each visit with the sidebar collapsed; leaving drops back to the saved setting.
fn editor_side(in_editor: bool, cur: Option<bool>) -> Option<bool> {
    if in_editor {
        Some(cur.unwrap_or(true))
    } else {
        None
    }
}

/// Seconds a toast stays up; None = until dismissed (admin prompts need an answer).
fn toast_ttl(err: bool, admin: bool) -> Option<f64> {
    match (err, admin) {
        (_, true) => None,
        (true, false) => Some(7.0),
        _ => Some(3.5),
    }
}

/// Inline "Restart as Administrator" (UAC). Closes this window only if the elevated copy started.
pub fn admin_button(ui: &mut Ui) {
    if theme::button(ui, Kind::Primary, ph::SHIELD_CHECK, "Restart as Administrator").clicked() && winsys::restart_as_admin() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

impl eframe::App for App {
    fn persist_egui_memory(&self) -> bool {
        self.shot.is_none()
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        p().bg.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.sync_theme(ctx);
        self.icons.pump(ctx);
        self.poll_catalog();
        self.screenshot(ctx);
        self.background_jobs(ctx);
        self.take_drops(ctx);
        self.drop_zones.clear(); // the page below registers this frame's target cards
        let r = ctx.screen_rect();
        if r.width() < 200.0 || r.height() < 200.0 {
            // minimized: nothing to draw (layout would get negative widths), but keep serving requests
            if self.ext.front().is_some_and(|q| q.cmd.needs_confirm() && !self.store.settings.ai_autoapprove) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            } else {
                self.pump_bridge(ctx);
            }
            return;
        }
        self.history.track(self.page);
        self.editor_side = editor_side(self.page == Page::IconEditor, self.editor_side);
        self.sidebar(ctx);
        self.topbar(ctx);
        if matches!(self.page, Page::FileTypes | Page::Windows | Page::Apps | Page::LiveFolders | Page::Profiles) {
            self.inspector(ctx);
        }
        let p = p();
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(Margin { left: 32, right: 28, top: 26, bottom: 0 })).show(ctx, |ui| self.page_ui(ui));
        self.editor_ui(ctx);
        self.drop_offer_ui(ctx);
        self.studio_apply_modal(ctx);
        self.pump_bridge(ctx);
        self.confirm_ui(ctx);
        if let Some(what) = ctx.data_mut(|d| d.remove_temp::<&'static str>(Id::new(theme::COPIED))) {
            self.toast(format!("Copied {what}"), false);
        }
        self.overlays(ctx);
        // last: the UI above has claimed its clicks (window buttons) before an edge press starts a resize
        self.resize_edges(ctx);
    }
}

/// Put painted folders back. Returns the ones that couldn't be (with their backups) and the
/// first error, so a failure never throws away the only record of a folder's original icon.
fn restore_painted(painted: BTreeMap<String, winsys::Backup>, mut restore: impl FnMut(&str, &winsys::Backup) -> Result<(), String>) -> (BTreeMap<String, winsys::Backup>, Option<String>) {
    let mut kept = BTreeMap::new();
    let mut first_err = None;
    for (dir, b) in painted {
        let path = std::path::Path::new(&dir);
        if !path.exists() {
            // on a drive that isn't plugged in: keep it for next time; deleted: nothing to put back
            if path.ancestors().last().is_some_and(|root| !root.as_os_str().is_empty() && !root.exists()) {
                kept.insert(dir, b);
            }
            continue;
        }
        if let Err(e) = restore(&dir, &b) {
            first_err.get_or_insert(e);
            kept.insert(dir, b);
        }
    }
    (kept, first_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_folders_that_fail_to_restore_keep_their_backup() {
        let root = std::env::temp_dir().join(format!("glyph-live-off-{}", std::process::id()));
        let (ok, bad) = (root.join("ok"), root.join("bad"));
        std::fs::create_dir_all(&ok).unwrap();
        std::fs::create_dir_all(&bad).unwrap();
        let key = |p: &std::path::Path| p.to_string_lossy().to_string();
        let b = winsys::Backup { prev: Some("old.ico,0".into()), expand: false, created: false, was_readonly: None };
        let mut painted = BTreeMap::new();
        painted.insert(key(&ok), b.clone());
        painted.insert(key(&bad), b.clone());
        painted.insert(key(&root.join("deleted")), b.clone());
        painted.insert(r"Q:\no-such-drive\f".to_string(), b.clone());
        let (kept, err) = restore_painted(painted, |dir, _| if dir.ends_with("bad") { Err("access denied".into()) } else { Ok(()) });
        assert_eq!(err.as_deref(), Some("access denied"));
        assert!(kept.contains_key(&key(&bad)), "a failed folder stays listed with its backup");
        assert!(!kept.contains_key(&key(&ok)), "a restored folder is done");
        assert!(!kept.contains_key(&key(&root.join("deleted"))), "a deleted folder has nothing to put back");
        if !std::path::Path::new(r"Q:\").exists() {
            assert!(kept.contains_key(r"Q:\no-such-drive\f"), "a drive that isn't plugged in is kept for later");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn back_walks_the_page_history() {
        let mut h = History::default();
        assert_eq!(h.peek(Page::Overview), Page::Overview, "nothing visited: Back goes home");
        for pg in [Page::Overview, Page::Apps, Page::Apps, Page::Settings, Page::Windows] {
            h.track(pg);
        }
        assert_eq!(h.back(Page::Windows), Page::Settings);
        h.track(Page::Settings); // the next frame sees the page Back set: not recorded again
        assert_eq!(h.back(Page::Settings), Page::Apps);
        assert_eq!(h.back(Page::Apps), Page::Overview);
        assert_eq!(h.back(Page::Overview), Page::Overview);
        for _ in 0..50 {
            h.track(Page::Apps);
            h.track(Page::Windows);
        }
        assert!(h.stack.len() <= History::MAX);
    }

    #[test]
    fn editor_collapses_the_sidebar_per_visit() {
        assert_eq!(editor_side(true, None), Some(true), "entering collapses");
        assert_eq!(editor_side(true, Some(false)), Some(false), "a manual expand holds for the visit");
        assert_eq!(editor_side(false, Some(false)), None, "leaving restores the saved setting");
        assert_eq!(editor_side(false, None), None);
    }

    #[test]
    fn admin_toasts_never_time_out() {
        assert_eq!(toast_ttl(true, true), None);
        assert_eq!(toast_ttl(true, false), Some(7.0));
        assert_eq!(toast_ttl(false, false), Some(3.5));
    }

    #[test]
    fn big_icon_files_page_through_the_picker() {
        assert_eq!(lib_window(0, 0), (0, 1, 0..0));
        assert_eq!(lib_window(0, 369), (0, 1, 0..369), "imageres fits one page");
        assert_eq!(lib_window(0, 1000), (0, 3, 0..400));
        assert_eq!(lib_window(2, 1000), (2, 3, 800..1000));
        assert_eq!(lib_window(9, 1000), (2, 3, 800..1000), "a page past the end clamps to the last");
        assert_eq!(lib_window(1, 800), (1, 2, 400..800));
    }

    #[test]
    fn live_paint_job_paints_new_folders_once_and_honours_skip() {
        let root = std::env::temp_dir().join(format!("glyph-live-{}", std::process::id()));
        for d in ["Alpha", "Beta", ".hidden", "Skipme"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let ico = root.join("folder.ico");
        folderart::save_ico(&Default::default(), &ico).unwrap();
        let icon = format!("{},0", ico.display());
        let places = [root.to_string_lossy().to_string()];
        let (n, new) = paint_places(&icon, &places, &["skipme".into()]);
        assert_eq!((n, new.len()), (2, 2), "Alpha and Beta, not .hidden or Skipme");
        let (n, new) = paint_places(&icon, &places, &["skipme".into()]);
        assert_eq!((n, new.len()), (2, 0), "already painted folders count but aren't painted again");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn icons_without_a_windows_icon_stop_the_repaint_loop() {
        let ctx = egui::Context::default();
        // one icon Windows can't give (None), one it can
        let mut icons = Icons::with_loader(|s| match s {
            Src::Path(p) if p == "missing" => None,
            _ => Some(Rgba { w: 1, h: 1, px: vec![0, 0, 0, 255] }),
        });
        assert!(icons.get("a", &Src::Path("missing".into())).is_none());
        assert!(icons.get("b", &Src::Path("ok".into())).is_none());
        assert!(icons.pending());
        let t0 = std::time::Instant::now();
        while icons.pending() && t0.elapsed().as_secs() < 5 {
            icons.pump(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!icons.pending(), "a None answer counts as answered");
        assert!(icons.failed.contains("a") && icons.tex.contains_key("b"));
        // asking again doesn't re-queue it; forget() lets it load again
        icons.get("a", &Src::Path("missing".into()));
        assert!(!icons.pending());
        icons.forget("a");
        icons.get("a", &Src::Path("missing".into()));
        assert!(icons.pending());
    }
}
