//! Icon Editor: a Figma-style studio. Assets tree (left), a pan/zoom dot-grid canvas of 256px
//! artboards with live 64/16 previews (centre), and the style + adjustment inspector (right).
//! Styles and adjustments apply to every selected artboard; export / apply act on the focused one
//! (Export .ICO writes one file per selected artboard).
use crate::app::{App, Page};
use crate::iconedit::{self, BgRemoveMode, IconStylizerProvider, LocalShader, Prep, Style, StyleRequest};
use crate::pages::{elide, UV};
use crate::state;
use crate::theme::{self, btxt, f, p, toggle, txt, Kind};
use crate::winsys::{self, Src};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CornerRadius, Id, Key, Layout, Margin, Mesh, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle, Ui, UiBuilder, Vec2};
use egui_phosphor::regular as ph;
use image::{imageops, RgbaImage};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

/// Artboards open at once: each keeps its source, styled result, 8 variations and undo steps, so
/// past this the oldest closes; a soft warning comes first at `WARN_BOARDS`.
pub const MAX_BOARDS: usize = 24;
const WARN_BOARDS: usize = 20;
const BOARD: f32 = 256.0;
const GAP: f32 = 76.0;
/// Artboards per row in the tidy grid, and the row pitch (name label above, 64/16 previews below).
const COLS: usize = 4;
const ROW: f32 = BOARD + 190.0;
const UNDO_CAP: usize = 30;

/// World position (top-left) of the k-th slot of the tidy grid.
fn slot(k: usize) -> Vec2 {
    vec2((k % COLS) as f32 * (BOARD + GAP), (k / COLS) as f32 * ROW)
}

/// One undo step of an artboard. Pictures are shared, so 30 steps cost little memory.
pub struct BoardSnap {
    src: Arc<RgbaImage>,
    styled: Option<Arc<RgbaImage>>,
    prep: Prep,
    style: Option<Style>,
}

/// What can be dragged from the Assets tree onto the canvas.
#[derive(Clone, Debug, PartialEq)]
pub enum AssetRef {
    Item(String),
    File(PathBuf),
    Live,
}

/// One artboard: a source picture, its own adjustments, styled result and variations.
pub struct Board {
    pub id: u64,
    pub src: Arc<RgbaImage>,
    pub name: String,
    pub target: Option<String>,
    pub prep: Prep,
    pub before: Option<RgbaImage>,
    pub after: Option<Arc<RgbaImage>>,
    /// The style of `after`, if any.
    pub style: Option<Style>,
    /// Top-left on the canvas, in world units (artboards are 256 wide).
    pub pos: Vec2,
    undo: Vec<BoardSnap>,
    redo: Vec<BoardSnap>,
    /// before/after with the finishing touches (shadow): what gets shown, exported and applied
    pub out: Option<RgbaImage>,
    pub history: Vec<(Arc<RgbaImage>, Style)>,
    pub sel: bool,
    pub gen_prep: Option<Prep>,
    /// The worker's result, tagged with the style it was asked for (the dropdown may change meanwhile).
    busy: Option<Receiver<(Style, Result<RgbaImage, String>)>>,
    last_prep: Option<Prep>,
    stale: bool,
    tex: Vec<TextureHandle>, // before, out, 64, 16
    hist_tex: Vec<TextureHandle>,
    version: usize,
}

impl Board {
    fn new(id: u64, src: RgbaImage, name: String, target: Option<String>, pos: Vec2) -> Board {
        Board {
            id,
            src: Arc::new(src),
            name,
            target,
            prep: Prep::default(),
            before: None,
            after: None,
            style: None,
            pos,
            undo: vec![],
            redo: vec![],
            out: None,
            history: vec![],
            sel: true,
            gen_prep: None,
            busy: None,
            last_prep: None,
            stale: true,
            tex: vec![],
            hist_tex: vec![],
            version: 0,
        }
    }

    /// Swap in a new source picture (one undo step), keeping the artboard's target and adjustments.
    pub fn replace_src(&mut self, img: RgbaImage) {
        self.push_undo();
        self.src = Arc::new(img);
        self.last_prep = None;
        self.stale = true;
        self.refresh();
    }

    fn snap(&self) -> BoardSnap {
        BoardSnap { src: self.src.clone(), styled: self.after.clone(), prep: self.prep.clone(), style: self.style }
    }

    /// Remember the current state before an edit (a new edit drops the redo steps).
    pub fn push_undo(&mut self) {
        self.undo.push(self.snap());
        if self.undo.len() > UNDO_CAP {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn restore(&mut self, s: BoardSnap) {
        (self.src, self.after, self.prep, self.style) = (s.src, s.styled, s.prep, s.style);
        self.last_prep = None; // the source may have changed too: always re-run preprocess
        self.stale = true;
        self.refresh();
    }

    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else { return false };
        self.redo.push(self.snap());
        self.restore(s);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else { return false };
        self.undo.push(self.snap());
        self.restore(s);
        true
    }

    /// Re-run pre-processing / finishing when something changed. No textures (works headless).
    fn refresh(&mut self) {
        if self.last_prep.as_ref() != Some(&self.prep) {
            self.last_prep = Some(self.prep.clone());
            self.before = Some(iconedit::preprocess(&self.src, &self.prep));
            self.version += 1;
            self.stale = true;
        }
        if self.stale {
            self.out = self.after.as_deref().or(self.before.as_ref()).map(|i| iconedit::finish(i, &self.prep));
        }
    }

    fn accept(&mut self, img: RgbaImage, style: Style) {
        let img = Arc::new(img);
        self.history.insert(0, (img.clone(), style));
        self.history.truncate(8);
        self.hist_tex.clear();
        self.after = Some(img);
        self.style = Some(style);
        self.stale = true;
    }

    fn world_rect(&self) -> Rect {
        Rect::from_min_size(self.pos.to_pos2(), vec2(BOARD, BOARD))
    }
}

pub struct Studio {
    pub provider: Arc<dyn IconStylizerProvider>,
    /// Why the picked AI engine can't run yet (missing key...), re-checked now and then.
    pub engine_issue: Option<String>,
    pub engine_checked: Option<std::time::Instant>,
    /// Failures from worker jobs (an AI engine's error), shown as toasts.
    pub errors: Vec<String>,
    pub boards: Vec<Board>,
    pub focus: usize,
    pub accent: [u8; 3],
    pub style: Style,
    pub strength: f32,
    /// Glass: tint the symbol in the accent instead of keeping its colours.
    pub glass_mono: bool,
    pub prompt: String,
    pub seed: u32,
    pub backdrop: usize,
    pub auto_generate: bool,
    pub show_before: bool,
    pub tool: usize, // 0 select (the only tool: padding lives in Live Adjustments and the corner handles)
    pub pan: Vec2,
    pub zoom: f32,
    pub tree_query: String,
    pub apply_open: bool,
    pub apply_query: String,
    pub apply_sel: Option<String>,
    /// Auto-fit happened for the current set of artboards (only on first open; then the Fit button).
    fitted: bool,
    /// Dragging artboards around the canvas.
    moving: bool,
    /// A slider / handle edit began: snapshot the selection before its first change.
    edit_armed: bool,
    /// The canvas on screen last frame (for drops that land on an artboard).
    canvas: Rect,
    /// Clear all was pressed with several artboards open: asking first.
    confirm_clear: bool,
    /// Entrance animation: the frame the editor was last drawn, and when it was (re)entered.
    seen_pass: u64,
    entered_at: f64,
    next_id: u64,
    assets: Option<Vec<PathBuf>>,
    asset_tex: HashMap<PathBuf, Option<TextureHandle>>,
    previews_key: Option<(u64, usize, [u8; 3], bool)>,
    previews: Vec<TextureHandle>,
}

impl Default for Studio {
    fn default() -> Self {
        Studio {
            provider: Arc::new(LocalShader),
            engine_issue: None,
            engine_checked: None,
            errors: vec![],
            boards: vec![],
            focus: 0,
            accent: [10, 132, 255],
            style: Style::Glass,
            strength: 0.75,
            glass_mono: false,
            prompt: String::new(),
            seed: 1,
            backdrop: 0,
            auto_generate: false,
            show_before: false,
            tool: 0,
            pan: Vec2::ZERO,
            zoom: 1.0,
            tree_query: String::new(),
            apply_open: false,
            apply_query: String::new(),
            apply_sel: None,
            fitted: false,
            moving: false,
            edit_armed: false,
            canvas: Rect::NOTHING,
            confirm_clear: false,
            seen_pass: 0,
            entered_at: f64::NEG_INFINITY,
            next_id: 1,
            assets: None,
            asset_tex: HashMap::new(),
            previews_key: None,
            previews: vec![],
        }
    }
}

impl Studio {
    pub fn cur(&self) -> Option<&Board> {
        self.boards.get(self.focus)
    }
    pub fn cur_mut(&mut self) -> Option<&mut Board> {
        self.boards.get_mut(self.focus)
    }
    pub fn name(&self) -> String {
        self.cur().map(|b| b.name.clone()).unwrap_or_default()
    }
    pub fn selected(&self) -> usize {
        self.boards.iter().filter(|b| b.sel).count()
    }

    /// Add an artboard (or focus the one already showing this target). The oldest goes past the cap.
    pub fn set_source(&mut self, img: RgbaImage, name: String, target: Option<String>) {
        for b in &mut self.boards {
            b.sel = false;
        }
        if let Some(i) = target.as_ref().and_then(|t| self.boards.iter().position(|b| b.target.as_ref() == Some(t))) {
            self.focus = i;
            self.boards[i].sel = true;
            self.apply_sel = target;
            if *self.boards[i].src != img {
                self.boards[i].replace_src(img);
            }
            return;
        }
        if self.boards.len() >= MAX_BOARDS {
            let old = self.boards.remove(0);
            self.focus = self.focus.saturating_sub(1);
            self.errors.push(format!("{MAX_BOARDS} artboards is the limit: closed the oldest ({}) to keep memory in check", old.name));
        } else if self.boards.len() + 1 == WARN_BOARDS {
            self.errors.push(format!("{WARN_BOARDS} artboards open (about {} MB). Clear all closes them in one click.", self.memory_mb()));
        }
        self.apply_sel = target.clone();
        // the first grid slot no artboard (moved or not) covers
        let room = vec2(GAP / 2.0 - 1.0, (ROW - BOARD) / 2.0 - 1.0);
        let pos = (0..).map(slot).find(|p| !self.boards.iter().any(|b| b.world_rect().expand2(room).intersects(Rect::from_min_size(p.to_pos2(), vec2(BOARD, BOARD))))).unwrap_or_default();
        self.boards.push(Board::new(self.next_id, img, name, target, pos));
        self.next_id += 1;
        self.focus = self.boards.len() - 1;
    }

    pub fn remove(&mut self, i: usize) {
        if i < self.boards.len() {
            self.boards.remove(i);
            // the focused artboard keeps focus when one before it goes
            if i < self.focus {
                self.focus -= 1;
            }
            self.focus = self.focus.min(self.boards.len().saturating_sub(1));
        }
    }

    /// The artboard under a screen point on last frame's canvas (topmost first).
    pub fn board_at(&self, pt: Pos2) -> Option<usize> {
        if !self.canvas.contains(pt) {
            return None;
        }
        (0..self.boards.len()).rev().find(|&i| Rect::from_min_size(self.canvas.min + self.pan + self.boards[i].pos * self.zoom, vec2(BOARD, BOARD) * self.zoom).contains(pt))
    }

    /// Close every artboard (Clear all).
    pub fn clear(&mut self) {
        self.boards.clear();
        self.focus = 0;
        self.fitted = false;
        self.confirm_clear = false;
    }

    /// Rough memory held by the open artboards' pictures, in MB (shared undo / history pictures counted once).
    pub fn memory_mb(&self) -> usize {
        let mut seen = std::collections::HashSet::new();
        let mut bytes = 0usize;
        for b in &self.boards {
            let shared = std::iter::once(&b.src).chain(b.after.iter()).chain(b.history.iter().map(|h| &h.0)).chain(b.undo.iter().chain(&b.redo).flat_map(|u| std::iter::once(&u.src).chain(u.styled.iter())));
            for im in shared {
                if seen.insert(Arc::as_ptr(im)) {
                    bytes += im.as_raw().len();
                }
            }
            bytes += b.before.iter().chain(b.out.iter()).map(|i| i.as_raw().len()).sum::<usize>();
        }
        bytes / (1024 * 1024)
    }

    /// Re-pack every artboard into the tidy grid, in order.
    pub fn tidy(&mut self) {
        for (k, b) in self.boards.iter_mut().enumerate() {
            b.pos = slot(k);
        }
    }

    pub fn snap_selected(&mut self) {
        for b in self.boards.iter_mut().filter(|b| b.sel) {
            b.push_undo();
        }
    }

    /// Undo / redo one step on every selected artboard that has one. True if anything changed.
    pub fn undo_selected(&mut self) -> bool {
        self.boards.iter_mut().filter(|b| b.sel).fold(false, |any, b| b.undo() | any)
    }
    pub fn redo_selected(&mut self) -> bool {
        self.boards.iter_mut().filter(|b| b.sel).fold(false, |any, b| b.redo() | any)
    }
    pub fn can_undo(&self) -> bool {
        self.boards.iter().any(|b| b.sel && !b.undo.is_empty())
    }
    pub fn can_redo(&self) -> bool {
        self.boards.iter().any(|b| b.sel && !b.redo.is_empty())
    }

    /// The picture that gets exported/applied from the focused artboard.
    pub fn output(&self) -> Option<&RgbaImage> {
        self.cur().and_then(|b| b.out.as_ref())
    }

    pub fn ensure_before(&mut self) {
        for b in &mut self.boards {
            b.refresh();
        }
    }

    fn request(&self) -> StyleRequest {
        StyleRequest { style: self.style, strength: self.strength, accent: self.accent, prompt: self.prompt.clone(), seed: self.seed, mono: self.glass_mono }
    }

    /// Synchronous styling of the given artboards, for the command layer.
    pub fn stylize_boards(&mut self, idx: &[usize]) -> Result<(), String> {
        self.ensure_before();
        self.seed = self.seed.wrapping_add(1);
        let req = self.request();
        // Action Codes run synchronously on the UI thread: always the offline shader (AI engines
        // run from the Generate button, on worker threads)
        let prov: Arc<dyn IconStylizerProvider> = Arc::new(LocalShader);
        for &i in idx {
            let b = self.boards.get_mut(i).ok_or("No such artboard")?;
            let img = prov.stylize(b.before.as_ref().ok_or("Nothing to style")?, &req)?;
            b.push_undo();
            b.gen_prep = Some(b.prep.clone());
            b.accept(img, req.style);
            b.refresh();
        }
        Ok(())
    }

    /// Style every selected artboard on worker threads (each press is a new variation).
    pub fn generate_selected(&mut self) {
        self.ensure_before();
        self.seed = self.seed.wrapping_add(1);
        let req = self.request();
        for b in self.boards.iter_mut().filter(|b| b.sel && b.busy.is_none()) {
            let Some(src) = b.before.clone() else { continue };
            b.push_undo();
            let (prov, req) = (self.provider.clone(), req.clone());
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send((req.style, prov.stylize(&src, &req)));
            });
            b.busy = Some(rx);
            b.gen_prep = Some(b.prep.clone());
        }
    }

    /// Back to the original icon: no style, default adjustments (history is kept).
    pub fn reset_selected(&mut self) {
        for b in self.boards.iter_mut().filter(|b| b.sel) {
            b.push_undo();
            b.prep = Prep::default();
            b.after = None;
            b.style = None;
            b.gen_prep = None;
            b.stale = true;
            b.refresh();
        }
    }

    pub fn busy(&self) -> bool {
        self.boards.iter().any(|b| b.busy.is_some())
    }

    /// Collect finished jobs, refresh pictures and textures. Returns true while work is pending.
    fn sync(&mut self, ctx: &egui::Context) -> bool {
        if self.auto_generate && !self.boards.is_empty() {
            self.auto_generate = false;
            self.generate_selected();
        }
        let engine = self.provider.name();
        let mut pending = false;
        for b in &mut self.boards {
            if let Some(rx) = &b.busy {
                match rx.try_recv() {
                    Ok((style, res)) => {
                        b.busy = None;
                        match res {
                            Ok(img) => b.accept(img, style),
                            Err(e) => self.errors.push(format!("{} · {engine}: {e}", b.name)),
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => pending = true,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        b.busy = None;
                        self.errors.push(format!("{} · {engine}: the style worker stopped without a result", b.name));
                    }
                }
            }
            b.refresh();
            if b.stale {
                b.stale = false;
                let load = |name: String, im: &RgbaImage| ctx.load_texture(name, egui::ColorImage::from_rgba_unmultiplied([im.width() as usize, im.height() as usize], im.as_raw()), egui::TextureOptions::LINEAR);
                b.tex.clear();
                if let (Some(bf), Some(out)) = (&b.before, &b.out) {
                    b.tex.push(load(format!("ab{}b", b.id), bf));
                    b.tex.push(load(format!("ab{}o", b.id), out));
                    for s in [64, 16] {
                        b.tex.push(load(format!("ab{}_{s}", b.id), &imageops::resize(out, s, s, imageops::FilterType::Lanczos3)));
                    }
                }
            }
            if b.hist_tex.len() != b.history.len() {
                b.hist_tex = b
                    .history
                    .iter()
                    .enumerate()
                    .map(|(k, (im, _))| {
                        let t = imageops::resize(&**im, 64, 64, imageops::FilterType::Triangle);
                        ctx.load_texture(format!("ab{}h{k}", b.id), egui::ColorImage::from_rgba_unmultiplied([64, 64], t.as_raw()), egui::TextureOptions::LINEAR)
                    })
                    .collect();
            }
        }
        // style card thumbnails from the focused artboard (or a sample folder)
        // the Monochrome toggle is in the key, so flipping it redraws the Glass card at once
        let key = self.cur().map(|b| (b.id, b.version, self.accent, self.glass_mono)).unwrap_or((0, 0, self.accent, self.glass_mono));
        if self.previews_key != Some(key) {
            self.previews_key = Some(key);
            let base = match self.cur().and_then(|b| b.before.as_ref()) {
                Some(b) => imageops::resize(b, 96, 96, imageops::FilterType::Triangle),
                None => crate::folderart::render(&Default::default(), 96),
            };
            self.previews = Style::ALL
                .iter()
                .filter_map(|&st| {
                    let req = StyleRequest { style: st, strength: 0.8, accent: self.accent, prompt: String::new(), seed: 1, mono: self.glass_mono };
                    let im = LocalShader.stylize(&base, &req).ok()?;
                    Some(ctx.load_texture(format!("pv{st:?}"), egui::ColorImage::from_rgba_unmultiplied([96, 96], im.as_raw()), egui::TextureOptions::LINEAR))
                })
                .collect();
        }
        pending
    }

    // ---------------------------------------------------------------- canvas geometry

    fn world_rect(&self, i: usize) -> Rect {
        self.boards[i].world_rect()
    }

    /// Zoom and pan so every artboard (with its label and previews) fits the view.
    fn fit(&mut self, view: Vec2) {
        let all = self.boards.iter().map(|b| b.world_rect()).reduce(|a, b| a.union(b)).unwrap_or(Rect::from_min_size(Pos2::ZERO, vec2(BOARD, BOARD)));
        let (left, right, top, bottom) = (all.left(), all.right(), all.top() - 40.0, all.bottom() + 130.0);
        self.zoom = ((view.x - 48.0) / (right - left)).min((view.y - 190.0) / (bottom - top)).clamp(0.25, 1.25);
        self.pan = view / 2.0 - vec2((left + right) / 2.0, (top + bottom) / 2.0) * self.zoom + vec2(0.0, 10.0);
    }

    /// 100% zoom, centred on the focused artboard (or the middle of the artboards).
    fn zoom_100(&mut self, view: Vec2) {
        self.zoom = 1.0;
        let c = self.cur().map(|b| b.world_rect().center()).or_else(|| self.boards.iter().map(|b| b.world_rect()).reduce(|a, b| a.union(b)).map(|r| r.center())).unwrap_or(Pos2::ZERO);
        self.pan = view / 2.0 - c.to_vec2();
    }

    fn zoom_at(&mut self, origin: Pos2, at: Pos2, factor: f32) {
        let world = (at - origin - self.pan) / self.zoom;
        self.zoom = (self.zoom * factor).clamp(0.25, 3.0);
        self.pan = at - origin - world * self.zoom;
    }

    /// Apply the fields that changed between `old` and `new` to every selected artboard.
    fn spread(&mut self, old: &Prep, new: &Prep) {
        for b in self.boards.iter_mut().filter(|b| b.sel) {
            spread_fields(old, new, &mut b.prep);
        }
    }

    // ---------------------------------------------------------------- imported assets

    fn assets(&mut self) -> &Vec<PathBuf> {
        self.assets.get_or_insert_with(|| list_assets(&assets_dir()))
    }

    fn asset_tex(&mut self, ctx: &egui::Context, path: &Path) -> Option<egui::TextureId> {
        self.asset_tex
            .entry(path.to_path_buf())
            .or_insert_with(|| {
                let im = iconedit::load_picture(&path.to_string_lossy()).ok()?;
                let t = imageops::resize(&im, 40, 40, imageops::FilterType::Triangle);
                Some(ctx.load_texture(path.to_string_lossy(), egui::ColorImage::from_rgba_unmultiplied([40, 40], t.as_raw()), egui::TextureOptions::LINEAR))
            })
            .as_ref()
            .map(|t| t.id())
    }
}

/// Copy the fields that differ between `old` and `new` into `p` (batch edits keep each artboard's other values).
pub fn spread_fields(old: &Prep, new: &Prep, p: &mut Prep) {
    if old.scale != new.scale {
        p.scale = new.scale;
    }
    if old.radius != new.radius {
        p.radius = new.radius;
    }
    if old.squircle != new.squircle {
        p.squircle = new.squircle;
    }
    if old.bg_mode != new.bg_mode {
        p.bg_mode = new.bg_mode;
    }
    if old.bg_tolerance != new.bg_tolerance {
        p.bg_tolerance = new.bg_tolerance;
    }
    if old.bg_feather != new.bg_feather {
        p.bg_feather = new.bg_feather;
    }
    if old.shadow != new.shadow {
        p.shadow = new.shadow;
    }
    if old.tint != new.tint {
        p.tint = new.tint;
    }
    if old.tint_color != new.tint_color {
        p.tint_color = new.tint_color;
    }
}

/// An artboard name made safe for a file name.
pub fn safe_name(name: &str) -> String {
    let n: String = name.trim_start_matches('.').chars().map(|c| if r#"\/:*?"<>|"#.contains(c) { '_' } else { c }).collect();
    if n.trim().is_empty() {
        "icon".into()
    } else {
        n
    }
}

pub fn assets_dir() -> PathBuf {
    state::data_dir().join("assets")
}

pub fn list_assets(dir: &Path) -> Vec<PathBuf> {
    let ok = ["png", "svg", "svgz", "ico", "jpg", "jpeg", "bmp", "webp", "gif"];
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| ok.contains(&e.to_string_lossy().to_lowercase().as_str()))).collect();
    v.sort();
    v
}

/// Copy a picture into the assets folder, never overwriting an existing file.
/// The 64px / 16px labels under each artboard's previews only fit from 85% zoom up.
pub fn show_size_labels(zoom: f32) -> bool {
    zoom >= 0.85
}

/// Picture files Glyph can open, split from everything else (count of skipped files).
/// The same file once: the shell's drop list and egui's can both report it (and differ in case
/// or form), so compare canonical, lower-cased paths.
pub fn dedup_drops(files: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    files.into_iter().filter(|f| seen.insert(std::fs::canonicalize(f).unwrap_or_else(|_| f.clone()).to_string_lossy().to_lowercase())).collect()
}

/// Pictures that can go straight onto a target card (Apply As-Is converts them to .ico).
pub fn card_droppable(f: &Path) -> bool {
    f.extension().is_some_and(|e| ["png", "ico", "svg", "svgz"].contains(&e.to_string_lossy().to_lowercase().as_str()))
}

pub fn droppable(files: &[PathBuf]) -> (Vec<PathBuf>, usize) {
    const EXTS: [&str; 9] = ["png", "ico", "svg", "svgz", "jpg", "jpeg", "webp", "bmp", "gif"];
    let (ok, bad): (Vec<PathBuf>, Vec<PathBuf>) = files.iter().cloned().partition(|f| f.is_file() && f.extension().is_some_and(|e| EXTS.contains(&e.to_string_lossy().to_lowercase().as_str())));
    (ok, bad.len())
}

pub fn import_asset(src: &Path, dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let stem = src.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let ext = src.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    let mut dst = dir.join(format!("{stem}.{ext}"));
    let mut k = 2;
    while dst.exists() {
        dst = dir.join(format!("{stem} ({k}).{ext}"));
        k += 1;
    }
    std::fs::copy(src, &dst).map_err(|e| e.to_string())?;
    Ok(dst)
}

/// Four-corner colour gradient (tl, tr, br, bl).
fn gradient(painter: &egui::Painter, r: Rect, c: [Color32; 4]) {
    let mut m = Mesh::default();
    for (pos, col) in [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()].into_iter().zip(c) {
        m.colored_vertex(pos, col);
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    painter.add(m);
}

/// Entrance progress 0..1 for `t` seconds after arriving in the editor (0.3s, cubic ease-out).
fn entrance(t: f64) -> f32 {
    let x = (t / 0.3).clamp(0.0, 1.0) as f32;
    1.0 - (1.0 - x).powi(3)
}

/// Screen spacing of the canvas dot grid: 24 world units times the zoom, halved or doubled
/// until it lands in 12..=48px.
fn grid_step(zoom: f32) -> f32 {
    let mut step = 24.0 * zoom;
    while step > 48.0 {
        step /= 2.0;
    }
    while step < 12.0 {
        step *= 2.0;
    }
    step
}

fn backdrop(painter: &egui::Painter, r: Rect, kind: usize, cell: f32) {
    match kind {
        0 => {
            let (c1, c2) = if p().dark { (Color32::from_rgb(54, 54, 58), Color32::from_rgb(42, 42, 46)) } else { (Color32::from_rgb(236, 236, 240), Color32::from_rgb(218, 218, 224)) };
            painter.rect_filled(r, CornerRadius::ZERO, c1);
            let cell = cell.max(5.0);
            let (cols, rows) = ((r.width() / cell).ceil() as i32, (r.height() / cell).ceil() as i32);
            for y in 0..rows {
                for x in 0..cols {
                    if (x + y) % 2 == 0 {
                        let c = Rect::from_min_size(r.min + vec2(x as f32 * cell, y as f32 * cell), vec2(cell, cell)).intersect(r);
                        painter.rect_filled(c, CornerRadius::ZERO, c2);
                    }
                }
            }
        }
        1 => gradient(painter, r, [Color32::from_rgb(18, 24, 44), Color32::from_rgb(30, 28, 62), Color32::from_rgb(10, 42, 70), Color32::from_rgb(14, 14, 22)]),
        _ => gradient(painter, r, [Color32::from_rgb(222, 234, 255), Color32::from_rgb(240, 236, 255), Color32::from_rgb(224, 244, 240), Color32::from_rgb(238, 240, 248)]),
    }
}

/// Inspector section title with a one-line explainer and an optional small button on the right.
fn section_head(ui: &mut Ui, icon: &str, title: &str, sub: &str, button: Option<&str>) -> bool {
    let p = p();
    let mut hit = false;
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.label(txt(icon, 13.0, p.accent));
        ui.label(btxt(title, 11.5, p.text).extra_letter_spacing(0.8));
        if let Some(b) = button {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                hit = ui.add(egui::Button::new(txt(format!("{}  {b}", ph::ARROW_COUNTER_CLOCKWISE), 12.0, p.sub)).frame(false)).on_hover_text("Back to default adjustments on the selected artboards").clicked();
            });
        }
    });
    ui.label(txt(sub, 11.5, p.faint));
    ui.add_space(4.0);
    hit
}

fn footer_button(ui: &mut Ui, primary: bool, icon: &str, label: &str) -> egui::Response {
    let p = p();
    let on = ui.is_enabled();
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    let hov = resp.hovered() && on;
    // disabled: neutral fill + muted text for every accent (a faded accent bar with faded on_accent
    // text vanished on bright accents)
    let (fill, fg, stroke) = if !on {
        (p.card_hi, p.sub, Stroke::new(1.0_f32, p.line))
    } else if primary {
        (if hov { theme::lerp(p.accent, Color32::WHITE, 0.12) } else { p.accent }, p.on_accent, Stroke::NONE)
    } else {
        (if hov { p.card_hi } else { p.card }, p.text, Stroke::new(1.0_f32, p.line))
    };
    ui.painter().rect(r, p.rs(), fill, stroke, StrokeKind::Inside);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, format!("{icon}  {label}"), theme::bf(13.5), fg);
    resp
}

fn panel_frame() -> egui::Frame {
    let p = p();
    egui::Frame::new().fill(p.side).corner_radius(p.r()).stroke(Stroke::new(1.0_f32, p.line)).inner_margin(Margin::same(12))
}

enum CanvasAct {
    Add(AssetRef),
    Remove(usize),
    ExportIco,
}

impl App {
    /// Load an existing icon (its custom icon if set, else Windows' current one) as an artboard.
    pub fn send_to_editor(&mut self, id: &str) -> Result<(), String> {
        let it = self.find(id).cloned().ok_or(format!("No target `{id}`"))?;
        let src = match self.icon_of(id) {
            Some(loc) => {
                let (p, i) = winsys::split_loc(&loc);
                Src::File(p, i)
            }
            None => it.src.clone(),
        };
        match winsys::load_icon_large(&src).map(|r| iconedit::from_rgba(r.w, r.h, r.px)) {
            Some(Ok(img)) => {
                self.studio.set_source(img, it.name.clone(), Some(it.id.clone()));
                self.page = Page::IconEditor;
                Ok(())
            }
            _ => Err("Couldn't read that icon".into()),
        }
    }

    fn studio_load_file(&mut self, path: &Path) {
        match iconedit::load_picture(&path.to_string_lossy()) {
            Ok(img) => {
                let name = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
                self.studio.set_source(img, name, None);
            }
            Err(e) => self.toast(format!("Couldn't open that picture: {e}"), true),
        }
    }

    /// The provider for the engine picked in Settings, or why it can't run yet.
    pub fn build_engine(&self) -> Result<Arc<dyn IconStylizerProvider>, String> {
        let s = &self.store.settings;
        let cfg = crate::ai::Config { openai_model: s.openai_model.clone(), comfy_url: s.comfy_url.clone(), comfy_workflow: s.comfy_workflow.clone() };
        crate::ai::provider(s.ai_engine, &cfg, crate::winsys::cred_get, Arc::new(crate::ai::Net::new()))
    }

    /// Files dropped on the window (Explorer drag-and-drop), from any page: pictures are imported
    /// into Glyph's assets and opened as artboards in the Icon Editor.
    pub fn take_drops(&mut self, ctx: &egui::Context) {
        if !self.drops_hooked && self.shot.is_none() {
            self.drops_hooked = crate::winsys::hook_drops(ctx);
        }
        let (mut files, at) = crate::winsys::take_drops();
        files.extend(ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect::<Vec<_>>()));
        let files = dedup_drops(files);
        if files.is_empty() {
            return;
        }
        // the drag left keyboard focus in Explorer: take it, so Ctrl+Z / Esc work right after a drop
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        // where it landed: the shell's drop point, else where Windows says the cursor is (OLE drops
        // carry no position and egui's pointer is stale after an OS drag), in client pixels
        let at = at.or_else(crate::winsys::cursor_in_window).map(|(x, y)| pos2(x as f32, y as f32) / ctx.pixels_per_point()).or_else(|| ctx.input(|i| i.pointer.latest_pos()));
        let (ok, skipped) = droppable(&files);
        if skipped > 0 {
            self.toast(format!("Skipped {skipped} file(s): drop PNG, ICO, SVG, JPG, WebP, BMP or GIF pictures."), true);
        }
        if ok.is_empty() {
            return;
        }
        if self.page == Page::IconEditor {
            // onto an artboard: its source picture is replaced (Ctrl+Z brings the old one back) and it
            // keeps its target; extra files, or a drop on empty canvas, open new artboards
            if let Some(i) = at.and_then(|p| self.studio.board_at(p)) {
                match import_asset(&ok[0], &assets_dir()).and_then(|dst| iconedit::load_picture(&dst.to_string_lossy())) {
                    Ok(img) => {
                        self.studio.boards[i].replace_src(img);
                        self.studio.focus = i;
                        self.toast(format!("Replaced the picture of {} (Ctrl+Z to undo)", self.studio.boards[i].name), false);
                    }
                    Err(e) => self.toast(format!("Couldn't open that picture: {e}"), true),
                }
                self.studio.assets = None;
                self.studio_import(&ok[1..]);
                return;
            }
        } else if let Some(id) = at.and_then(|p| self.drop_zones.iter().find(|z| z.0.contains(p)).map(|z| z.1.clone())) {
            // onto a target card: offer Apply As-Is / Style in Studio for that target
            if let Some(f) = ok.iter().find(|f| card_droppable(f)) {
                self.drop_offer = Some(crate::app::DropOffer { id, file: f.clone(), at: at.unwrap_or_default() });
                return;
            }
        }
        self.page = Page::IconEditor;
        self.studio_import(&ok);
    }

    /// Copy pictures into Glyph's assets and open each as an artboard.
    fn studio_import(&mut self, files: &[PathBuf]) {
        for fp in files {
            match import_asset(fp, &assets_dir()) {
                Ok(dst) => self.studio_load_file(&dst),
                Err(e) => self.toast(format!("Couldn't import {}: {e}", fp.display()), true),
            }
        }
        self.studio.assets = None;
    }

    fn studio_add(&mut self, a: AssetRef) {
        match a {
            AssetRef::Item(id) => {
                if let Err(e) = self.send_to_editor(&id) {
                    self.toast(e, true);
                }
            }
            AssetRef::File(p) => self.studio_load_file(&p),
            AssetRef::Live => self.studio.set_source(crate::folderart::render(&self.store.live.design, iconedit::WORK), "Live Folder".into(), None),
        }
    }

    pub fn studio_page(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        for e in std::mem::take(&mut self.studio.errors) {
            self.toast(e, true);
        }
        if self.studio.engine_checked.is_none_or(|t| t.elapsed().as_secs_f32() > 2.0) {
            self.studio.engine_checked = Some(std::time::Instant::now());
            self.studio.engine_issue = self.build_engine().err();
        }
        if self.studio.sync(&ctx) {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        let full = ui.available_rect_before_wrap();
        let full = Rect::from_min_max(full.min, pos2(full.max.x, full.max.y - 16.0));
        ui.allocate_rect(full, Sense::hover());
        let gap = 12.0;
        let tree = full.width() > 900.0;
        let (lw, rw) = (if tree { 236.0 } else { 0.0 }, 288.0);
        let left = Rect::from_min_size(full.min, vec2(lw, full.height()));
        let right = Rect::from_min_max(pos2(full.max.x - rw, full.min.y), full.max);
        let center = Rect::from_min_max(pos2(left.max.x + if tree { gap } else { 0.0 }, full.min.y), pos2(right.min.x - gap, full.max.y));
        // entrance: on arriving here the rails slide in from their sides and the canvas rises in,
        // all fading up over ~0.3s (ease-out), like stepping into a design workspace
        let (pass, now) = (ctx.cumulative_pass_nr(), ctx.input(|i| i.time));
        if self.studio.seen_pass + 1 < pass {
            self.studio.entered_at = now;
        }
        self.studio.seen_pass = pass;
        let e = entrance(now - self.studio.entered_at);
        if e < 1.0 {
            ctx.request_repaint();
        }
        let slide = |r: Rect, dx: f32, dy: f32| r.translate(vec2(dx, dy) * (1.0 - e));
        if tree {
            ui.scope_builder(UiBuilder::new().max_rect(slide(left, -32.0, 0.0)), |ui| {
                ui.set_opacity(e);
                self.studio_tree(ui)
            });
        }
        ui.scope_builder(UiBuilder::new().max_rect(center), |ui| {
            ui.set_opacity(e);
            self.studio_canvas(ui, slide(center, 0.0, 18.0))
        });
        ui.scope_builder(UiBuilder::new().max_rect(slide(right, 32.0, 0.0)), |ui| {
            ui.set_opacity(e);
            self.studio_inspector(ui)
        });
    }

    // ---------------------------------------------------------------- assets tree

    fn studio_tree(&mut self, ui: &mut Ui) {
        let p = p();
        let ctx = ui.ctx().clone();
        let mut add: Option<AssetRef> = None;
        let mut delete: Option<PathBuf> = None;
        let mut import = false;
        panel_frame().show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.horizontal(|ui| {
                ui.label(btxt("Project Assets", 14.0, p.text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    import = theme::button(ui, Kind::Ghost, ph::PLUS, "").on_hover_text("Import PNG, SVG or ICO (kept in Glyph's assets)").clicked();
                });
            });
            ui.add(egui::TextEdit::singleline(&mut self.studio.tree_query).hint_text(format!("{}  Filter assets…", ph::MAGNIFYING_GLASS)).desired_width(f32::INFINITY).margin(Margin::symmetric(8, 5)));
            ui.add_space(4.0);
            let q = self.studio.tree_query.trim().to_lowercase();
            let hit = |name: &str| q.is_empty() || name.to_lowercase().contains(&q);
            egui::ScrollArea::vertical().id_salt("ie_tree").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                let assets: Vec<PathBuf> = self.studio.assets().iter().filter(|a| hit(&a.file_stem().unwrap_or_default().to_string_lossy())).cloned().collect();
                group(ui, ph::IMAGES, "Imported", assets.len(), true, |ui| {
                    if assets.is_empty() {
                        ui.label(txt("  Drop pictures here or press +", 12.0, p.faint));
                    }
                    for a in &assets {
                        let tex = self.studio.asset_tex(&ctx, a);
                        let name = a.file_name().unwrap_or_default().to_string_lossy().to_string();
                        let resp = tree_row(ui, tex, ph::IMAGE, &name, AssetRef::File(a.clone()));
                        resp.context_menu(|ui| {
                            if ui.button(format!("{}  Remove from assets", ph::TRASH)).clicked() {
                                delete = Some(a.clone());
                                ui.close_menu();
                            }
                        });
                        if resp.clicked() {
                            add = Some(AssetRef::File(a.clone()));
                        }
                    }
                });
                for (icon, title, which, open) in [(ph::MONITOR, "Windows system", 1, true), (ph::SQUARES_FOUR, "Applications", 2, !q.is_empty()), (ph::FILE_TEXT, "File types", 0, !q.is_empty())] {
                    let items: Vec<crate::catalog::Item> = match which {
                        0 => &self.ft,
                        1 => &self.win,
                        _ => &self.apps,
                    }
                    .iter()
                    .filter(|i| hit(&i.name))
                    .take(80)
                    .cloned()
                    .collect();
                    group(ui, icon, title, items.len(), open, |ui| {
                        for it in &items {
                            let tex = self.item_tex(it);
                            if tree_row(ui, tex, ph::FILE, &it.name, AssetRef::Item(it.id.clone())).clicked() {
                                add = Some(AssetRef::Item(it.id.clone()));
                            }
                        }
                    });
                }
                if hit("live folder design") {
                    group(ui, ph::FOLDERS, "Live Folders", 1, true, |ui| {
                        if tree_row(ui, None, ph::FOLDER_SIMPLE, "Live Folder design", AssetRef::Live).clicked() {
                            add = Some(AssetRef::Live);
                        }
                    });
                }
            });
        });
        if import {
            if let Some(files) = rfd::FileDialog::new().add_filter("Pictures", &["png", "svg", "svgz", "ico", "jpg", "jpeg", "bmp", "webp", "gif"]).pick_files() {
                self.studio_import(&files);
            }
        }
        if let Some(a) = delete {
            // only Glyph's own copy in %APPDATA%\Glyph\assets, never the original
            let _ = std::fs::remove_file(&a);
            self.studio.assets = None;
            self.studio.asset_tex.remove(&a);
        }
        if let Some(a) = add {
            self.studio_add(a);
        }
    }

    // ---------------------------------------------------------------- canvas

    fn studio_canvas(&mut self, ui: &mut Ui, rect: Rect) {
        let p = p();
        let mut acts: Vec<CanvasAct> = vec![];
        let resp = ui.interact(rect, Id::new("ie_canvas"), Sense::click_and_drag());
        let st = &mut self.studio;
        st.canvas = rect;
        let painter = ui.painter().with_clip_rect(rect);
        let bg = if p.dark { Color32::from_rgb(0x0C, 0x0C, 0x0E) } else { Color32::from_rgb(0xE9, 0xE9, 0xEE) };
        painter.rect(rect, p.r(), bg, Stroke::new(1.0_f32, p.line), StrokeKind::Inside);
        // fit once when artboards first appear; after that only the Fit button moves the view, so a
        // window resize or panel toggle never undoes the user's own pan / zoom
        if st.boards.is_empty() {
            st.fitted = false;
        } else if !st.fitted {
            st.fitted = true;
            st.fit(rect.size());
        }
        // dot grid that moves with the canvas: dots stay 1.2px on screen at any zoom, and the spacing
        // steps by 2x (still on the 24-unit world grid) so it stays between 12 and 48px apart
        let step = grid_step(st.zoom);
        {
            let dot = if p.dark { Color32::from_white_alpha(26) } else { Color32::from_black_alpha(34) };
            let x0 = rect.left() + st.pan.x.rem_euclid(step);
            let y0 = rect.top() + st.pan.y.rem_euclid(step);
            let mut y = y0;
            while y < rect.bottom() {
                let mut x = x0;
                while x < rect.right() {
                    painter.circle_filled(pos2(x, y), 1.2, dot);
                    x += step;
                }
                y += step;
            }
        }
        // zoom (Ctrl+wheel / pinch) and pan (wheel) while hovering
        if ui.rect_contains_pointer(rect) {
            let (zd, scroll, ptr) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta, i.pointer.hover_pos()));
            if zd != 1.0 {
                if let Some(pt) = ptr {
                    st.zoom_at(rect.min, pt, zd);
                }
            } else if scroll != Vec2::ZERO {
                st.pan += scroll;
            }
        }
        let to_screen = |st: &Studio, w: Rect| Rect::from_min_size(rect.min + st.pan + w.min.to_vec2() * st.zoom, w.size() * st.zoom);
        // an artboard is grabbed by its body or its name label just above it (topmost first)
        let hit = |st: &Studio, pt: Pos2| {
            (0..st.boards.len()).rev().find(|&i| {
                let r = to_screen(st, st.world_rect(i));
                Rect::from_min_max(r.min - vec2(0.0, 24.0), r.max).expand(4.0).contains(pt)
            })
        };
        // pointer: click selects (Ctrl/Shift adds); drag on an artboard moves it (with the rest of the
        // selection), drag on empty canvas or with the middle button pans
        let mods = ui.input(|i| i.modifiers);
        if resp.clicked() {
            if let Some(pt) = resp.interact_pointer_pos() {
                match hit(st, pt) {
                    Some(i) if mods.ctrl || mods.shift => {
                        st.boards[i].sel = !st.boards[i].sel;
                        st.focus = i;
                    }
                    Some(i) => {
                        for b in &mut st.boards {
                            b.sel = false;
                        }
                        st.boards[i].sel = true;
                        st.focus = i;
                    }
                    None => {
                        for b in &mut st.boards {
                            b.sel = false;
                        }
                    }
                }
            }
        }
        if resp.drag_started() {
            let on = resp.interact_pointer_pos().and_then(|pt| hit(st, pt));
            st.moving = st.tool == 0 && on.is_some() && !resp.dragged_by(egui::PointerButton::Middle);
            if let (true, Some(i)) = (st.moving, on) {
                if !st.boards[i].sel {
                    for b in &mut st.boards {
                        b.sel = false;
                    }
                    st.boards[i].sel = true;
                }
                st.focus = i;
            }
        }
        if resp.dragged() {
            let d = resp.drag_delta();
            if st.moving {
                let z = st.zoom;
                for b in st.boards.iter_mut().filter(|b| b.sel) {
                    b.pos += d / z;
                }
            } else {
                st.pan += d;
            }
        }
        if resp.drag_stopped() {
            st.moving = false;
        }
        let over_board = resp.hover_pos().and_then(|pt| hit(st, pt)).is_some();
        resp.clone().on_hover_cursor(if resp.dragged() {
            egui::CursorIcon::Grabbing
        } else if over_board {
            egui::CursorIcon::Grab
        } else {
            egui::CursorIcon::Default
        });
        // keyboard: V select, Ctrl+A select all, Ctrl+Z / Ctrl+Y / Ctrl+Shift+Z undo-redo, Delete closes
        if !ui.ctx().wants_keyboard_input() {
            let (mut undo, mut redo) = (false, false);
            ui.input(|i| {
                // plain V only: Ctrl+V (paste) must not switch tools
                if i.key_pressed(Key::V) && !i.modifiers.any() {
                    st.tool = 0;
                }
                if i.modifiers.command && i.key_pressed(Key::A) {
                    for b in &mut st.boards {
                        b.sel = true;
                    }
                }
                if i.modifiers.command && (i.key_pressed(Key::Y) || (i.modifiers.shift && i.key_pressed(Key::Z))) {
                    redo = true;
                } else if i.modifiers.command && i.key_pressed(Key::Z) {
                    undo = true;
                }
            });
            // canvas zoom: Ctrl +/= (numpad + too), Ctrl -, Ctrl 0 fit, Ctrl 1 100%. Consumed here so
            // egui's own keyboard zoom (which would rescale the whole UI) never sees them
            let zoom_key = ui.input_mut(|i| {
                let mut hit = |k| i.consume_key(egui::Modifiers::COMMAND, k);
                [(Key::Equals, 1), (Key::Plus, 1), (Key::Minus, 2), (Key::Num0, 3), (Key::Num1, 4)].into_iter().find(|&(k, _)| hit(k)).map(|(_, a)| a)
            });
            match zoom_key {
                Some(1) => st.zoom_at(rect.min, rect.center(), 1.2),
                Some(2) => st.zoom_at(rect.min, rect.center(), 1.0 / 1.2),
                Some(3) => st.fit(rect.size()),
                Some(4) => st.zoom_100(rect.size()),
                _ => {}
            }
            if undo {
                st.undo_selected();
            }
            if redo {
                st.redo_selected();
            }
            if ui.input(|i| i.key_pressed(Key::Delete)) {
                for i in (0..st.boards.len()).rev().filter(|&i| st.boards[i].sel) {
                    acts.push(CanvasAct::Remove(i));
                }
            }
        }

        // artboards
        let hover = ui.ctx().pointer_hover_pos();
        for i in 0..st.boards.len() {
            let r = to_screen(st, st.world_rect(i));
            if !r.expand2(vec2(40.0, 140.0)).intersects(rect) {
                continue;
            }
            // corner handles of a selected artboard resize the icon's padding (Prep::scale), live
            if st.boards[i].sel {
                let id = st.boards[i].id;
                for (k, c) in [r.left_top(), r.right_top(), r.left_bottom(), r.right_bottom()].into_iter().enumerate() {
                    let cursor = if k == 0 || k == 3 { egui::CursorIcon::ResizeNwSe } else { egui::CursorIcon::ResizeNeSw };
                    let h = ui.interact(Rect::from_center_size(c, vec2(14.0, 14.0)), Id::new(("ab_corner", id, k)), Sense::drag()).on_hover_cursor(cursor);
                    if h.drag_started() {
                        st.boards[i].push_undo();
                        st.focus = i;
                    }
                    if h.dragged() {
                        // outward along the diagonal grows the icon: a full half-diagonal drag = +100%
                        let along = h.drag_delta().dot((c - r.center()).normalized());
                        let b = &mut st.boards[i];
                        b.prep.scale = (b.prep.scale + along / (r.width() * std::f32::consts::FRAC_1_SQRT_2)).clamp(0.5, 1.0);
                        b.refresh();
                    }
                }
            }
            let b = &st.boards[i];
            let focused = i == st.focus && b.sel;
            painter.text(r.left_top() - vec2(0.0, 8.0), Align2::LEFT_BOTTOM, elide(&b.name, ((r.width() - 24.0) / 7.0).max(6.0) as usize), theme::bf(12.5), if b.sel { p.accent } else { p.sub });
            // fixed 8px tiles on screen: scaling them with zoom turned the checker into big squares
            backdrop(&painter.with_clip_rect(r.intersect(rect)), r, st.backdrop, 8.0);
            let t = if st.show_before { b.tex.first() } else { b.tex.get(1) };
            if let Some(t) = t {
                painter.image(t.id(), r, UV, Color32::WHITE);
            }
            if b.busy.is_some() {
                painter.rect_filled(r, CornerRadius::ZERO, Color32::from_black_alpha(110));
                ui.put(Rect::from_center_size(r.center(), vec2(30.0, 30.0)), egui::Spinner::new().size(30.0).color(Color32::WHITE));
            }
            if b.sel {
                painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.5_f32, p.accent), StrokeKind::Outside);
                for c in [r.left_top(), r.right_top(), r.left_bottom(), r.right_bottom()] {
                    painter.rect(Rect::from_center_size(c, vec2(8.0, 8.0)), CornerRadius::same(1), Color32::WHITE, Stroke::new(1.5_f32, p.accent), StrokeKind::Middle);
                }
            } else {
                painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.0_f32, p.line), StrokeKind::Outside);
            }
            if focused {
                let label = format!("W: 256px / H: 256px  ·  {:.0}%", b.prep.scale * 100.0);
                let g = painter.layout_no_wrap(label, theme::bf(11.0), p.on_accent);
                let chip = Rect::from_center_size(r.center_bottom() + vec2(0.0, 16.0), g.size() + vec2(14.0, 6.0));
                painter.rect_filled(chip, CornerRadius::same(5), p.accent);
                painter.galley(chip.min + vec2(7.0, 3.0), g, p.on_accent);
            }
            // live 64 / 16 previews at real on-screen size; zoomed far out they'd run into the next
            // artboard's (labels merging into "1664px"), so they hide below ~130px artboards
            let y = r.bottom() + 34.0;
            let mut x = r.left();
            let strip: &[(f32, f32)] = if r.width() < 130.0 { &[] } else { &[(64.0, 80.0), (16.0, 32.0)] };
            for (k, &(s, tile)) in strip.iter().enumerate() {
                let tr = Rect::from_min_size(pos2(x, y + 80.0 - tile), vec2(tile, tile));
                backdrop(&painter.with_clip_rect(tr.intersect(rect)), tr, st.backdrop, 8.0);
                painter.rect_stroke(tr, CornerRadius::ZERO, Stroke::new(1.0_f32, p.line), StrokeKind::Outside);
                if let Some(t) = b.tex.get(2 + k) {
                    painter.image(t.id(), Rect::from_center_size(tr.center(), vec2(s, s)), UV, Color32::WHITE);
                }
                // zoomed out, neighbouring artboards' previews crowd together: drop the size labels
                if show_size_labels(st.zoom) {
                    painter.text(pos2(tr.center().x, y + 92.0), Align2::CENTER_CENTER, format!("{s:.0}px"), f(11.0), p.faint);
                }
                x += tile + 14.0;
            }
            // close button on hover
            let head = Rect::from_min_max(r.left_top() - vec2(0.0, 26.0), r.right_bottom());
            if hover.is_some_and(|h| head.contains(h)) {
                let xr = Rect::from_center_size(r.right_top() + vec2(-9.0, -15.0), vec2(18.0, 18.0));
                let xresp = ui.interact(xr, Id::new(("ab_close", b.id)), Sense::click()).on_hover_text("Close artboard");
                painter.rect_filled(xr, CornerRadius::same(5), if xresp.hovered() { p.card_hi } else { Color32::TRANSPARENT });
                painter.text(xr.center(), Align2::CENTER_CENTER, ph::X, f(12.0), p.sub);
                if xresp.clicked() {
                    acts.push(CanvasAct::Remove(i));
                }
            }
        }
        if st.boards.is_empty() {
            painter.text(rect.center() - vec2(0.0, 18.0), Align2::CENTER_CENTER, ph::SELECTION_PLUS, f(40.0), p.faint);
            painter.text(rect.center() + vec2(0.0, 22.0), Align2::CENTER_CENTER, "Drop a PNG, SVG or ICO here, or pick icons from Assets", f(14.0), p.sub);
            painter.text(rect.center() + vec2(0.0, 44.0), Align2::CENTER_CENTER, "Each one becomes a 256px artboard. Select several to style them together.", f(12.5), p.faint);
        }
        // drag from the Assets tree
        if resp.dnd_hover_payload::<AssetRef>().is_some() {
            painter.rect_stroke(rect.shrink(1.0), p.r(), Stroke::new(2.0_f32, p.accent), StrokeKind::Inside);
            let g = painter.layout_no_wrap(format!("{}  Drop to add an artboard", ph::PLUS_CIRCLE), theme::bf(13.0), p.on_accent);
            let chip = Rect::from_center_size(rect.center_bottom() - vec2(0.0, 70.0), g.size() + vec2(20.0, 10.0));
            painter.rect_filled(chip, CornerRadius::same(8), p.accent);
            painter.galley(chip.min + vec2(10.0, 5.0), g, p.on_accent);
        }
        if let Some(a) = resp.dnd_release_payload::<AssetRef>() {
            acts.push(CanvasAct::Add((*a).clone()));
        }

        // floating tool pill (top)
        let any = st.selected() > 0;
        let tools: [(&str, &str, bool, bool, &str); 5] = [
            (ph::CURSOR, "Select", st.tool == 0, true, ""),
            (ph::ARROW_U_UP_LEFT, "Undo", false, st.can_undo(), ""),
            (ph::ARROW_U_UP_RIGHT, "Redo", false, st.can_redo(), ""),
            (ph::ARROW_COUNTER_CLOCKWISE, "Reset", false, any, ""),
            (ph::EXPORT, "Export .ICO", false, any, "editor.export format=ico scope=selected path="),
        ];
        let bw = 74.0;
        let pill = Rect::from_center_size(pos2(rect.center().x, rect.top() + 42.0), vec2(bw * tools.len() as f32 + 12.0, 56.0));
        let shadow = egui::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(if p.dark { 110 } else { 40 }) }.as_shape(pill, p.r());
        painter.add(shadow);
        painter.rect(pill, p.r(), p.card, Stroke::new(1.0_f32, p.line), StrokeKind::Inside);
        let mut tool_hit = None;
        for (k, (icon, label, on, enabled, code)) in tools.iter().enumerate() {
            let br = Rect::from_min_size(pill.min + vec2(6.0 + k as f32 * bw, 6.0), vec2(bw, 44.0));
            let r = ui.interact(br, Id::new(("ie_tool", k)), if *enabled { Sense::click() } else { Sense::hover() });
            if *on {
                painter.rect_filled(br, p.rs(), p.accent_soft);
            } else if r.hovered() && *enabled {
                painter.rect_filled(br, p.rs(), p.card_hi);
            }
            let c = if !enabled {
                p.faint
            } else if *on {
                p.accent
            } else {
                p.text
            };
            painter.text(br.center() - vec2(0.0, 8.0), Align2::CENTER_CENTER, *icon, f(17.0), c);
            painter.text(br.center() + vec2(0.0, 12.0), Align2::CENTER_CENTER, *label, f(11.0), if *on { p.accent } else { p.sub });
            let hint = match k {
                0 => "Select and move artboards (V). Drag a corner handle to resize the icon's padding",
                1 => "Undo on the selected artboards (Ctrl+Z)",
                2 => "Redo on the selected artboards (Ctrl+Y or Ctrl+Shift+Z)",
                3 => "Clear the style and adjustments on the selected artboards (back to the original icon)",
                _ => "Export the selected artboards as .ico",
            };
            if theme::code_hint(r.on_hover_text(hint), code).clicked() && *enabled {
                tool_hit = Some(k);
            }
        }
        match tool_hit {
            Some(0) => st.tool = 0,
            Some(1) => {
                st.undo_selected();
            }
            Some(2) => {
                st.redo_selected();
            }
            Some(3) => st.reset_selected(),
            Some(4) => acts.push(CanvasAct::ExportIco),
            _ => {}
        }

        // status pill (bottom): zoom, counts, before/after, backdrop
        // a narrow canvas (small window) gets a compact bar: icon-only Fit / Tidy, counts in a tooltip
        let compact = rect.width() < 580.0;
        let bar = Rect::from_center_size(pos2(rect.center().x, rect.bottom() - 30.0), vec2(if compact { 332.0 } else { 572.0 }, 36.0));
        painter.rect(bar, CornerRadius::same(18), p.card, Stroke::new(1.0_f32, p.line), StrokeKind::Inside);
        let mut x = bar.left() + 10.0;
        let mut btn = |painter: &egui::Painter, w: f32, text: String, on: bool, id: &str, hint: &str| -> bool {
            let br = Rect::from_min_size(pos2(x, bar.top() + 5.0), vec2(w, 26.0));
            x += w + 2.0;
            let r = ui.interact(br, Id::new(("ie_bar", id)), Sense::click()).on_hover_text(hint);
            if on || r.hovered() {
                painter.rect_filled(br, CornerRadius::same(13), if on { p.accent_soft } else { p.card_hi });
            }
            painter.text(br.center(), Align2::CENTER_CENTER, text, f(12.5), if on { p.accent } else { p.text });
            r.clicked()
        };
        let center = rect.center();
        if btn(&painter, 26.0, ph::MINUS.into(), false, "zo", "Zoom out (Ctrl+-)") {
            st.zoom_at(rect.min, center, 1.0 / 1.2);
        }
        let zl = format!("{:.0}%", st.zoom * 100.0);
        if btn(&painter, 52.0, zl, false, "z100", "Actual size, centred on the focused artboard (Ctrl+1)") {
            st.zoom_100(rect.size());
        }
        if btn(&painter, 26.0, ph::PLUS.into(), false, "zi", "Zoom in (Ctrl+= or Ctrl++; Ctrl+wheel zooms at the pointer)") {
            st.zoom_at(rect.min, center, 1.2);
        }
        let n = st.boards.len();
        let counts = format!("{} {n} artboard{}  ·  {} selected", ph::STACK, if n == 1 { "" } else { "s" }, st.selected());
        let (fit, tidy) = if compact { (ph::CORNERS_OUT.to_string(), ph::SQUARES_FOUR.to_string()) } else { (format!("{} Fit", ph::CORNERS_OUT), format!("{} Tidy", ph::SQUARES_FOUR)) };
        if btn(&painter, if compact { 30.0 } else { 46.0 }, fit, false, "fit", "Fit all artboards in view (Ctrl+0)") {
            st.fit(rect.size());
        }
        if btn(
            &painter,
            if compact { 30.0 } else { 66.0 },
            tidy,
            false,
            "tidy",
            &if compact {
                format!(
                    "Tidy grid: re-pack the artboards into neat rows
{counts}"
                )
            } else {
                "Tidy grid: re-pack the artboards into neat rows".into()
            },
        ) {
            st.tidy();
            st.fit(rect.size());
        }
        if !compact {
            btn(
                &painter,
                170.0,
                counts,
                false,
                "count",
                &format!(
                    "Ctrl+A selects all, Delete closes the selected
~{} MB of pictures in memory",
                    st.memory_mb()
                ),
            );
        }
        let clear_hint = format!("Clear all: close every artboard ({n} open)");
        if btn(&painter, 30.0, ph::TRASH.into(), st.confirm_clear, "clear", &clear_hint) && n > 0 {
            if n == 1 {
                st.clear();
            } else {
                st.confirm_clear = !st.confirm_clear;
            }
        }
        let before = st.show_before;
        if btn(&painter, if compact { 62.0 } else { 82.0 }, if before { "Before".into() } else { "After".into() }, before, "ba", "Show the original (before) or the styled result (after)") {
            st.show_before = !before;
        }
        let bd = [ph::CHECKERBOARD, ph::MOON, ph::SUN][st.backdrop.min(2)];
        if btn(&painter, 30.0, bd.into(), false, "bd", "Backdrop: checker, dark, light") {
            st.backdrop = (st.backdrop + 1) % 3;
        }

        // Clear all with several artboards: a small confirm just above the bar
        if st.confirm_clear {
            let (mut yes, mut no) = (false, ui.input(|i| i.key_pressed(Key::Escape)));
            egui::Area::new(Id::new("ie_clear_confirm")).order(egui::Order::Foreground).pivot(Align2::CENTER_BOTTOM).fixed_pos(bar.center_top() - vec2(0.0, 8.0)).show(ui.ctx(), |ui| {
                egui::Frame::new().fill(p.card_hi).corner_radius(p.r()).stroke(Stroke::new(1.0_f32, p.line)).inner_margin(Margin::same(12)).show(ui, |ui| {
                    ui.label(btxt(format!("Close all {} artboards?", st.boards.len()), 13.5, p.text));
                    ui.label(txt("Their styles and undo history go too.", 12.0, p.sub));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        yes = theme::button(ui, Kind::Danger, ph::TRASH, "Close all").clicked();
                        no |= theme::button(ui, Kind::Secondary, "", "Cancel").clicked();
                    });
                });
            });
            if yes {
                st.clear();
            } else if no || st.boards.len() < 2 {
                st.confirm_clear = false;
            }
        }

        for a in acts {
            match a {
                CanvasAct::Add(a) => self.studio_add(a),
                CanvasAct::Remove(i) => self.studio.remove(i),
                CanvasAct::ExportIco => self.studio_export_selected(),
            }
        }
    }

    // ---------------------------------------------------------------- inspector

    fn studio_inspector(&mut self, ui: &mut Ui) {
        let p = p();
        let mut gen = false;
        let mut pick_engine = None;
        let mut open_ai_settings = false;
        let mut apply = false;
        let mut export_png = false;
        panel_frame().show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            // footer (Apply / Export) stays pinned; everything above it scrolls
            let body_h = (ui.available_height() - 104.0).max(120.0);
            egui::ScrollArea::vertical().id_salt("ie_insp").max_height(body_h).auto_shrink([false, false]).show(ui, |ui| {
                let engine = self.store.settings.ai_engine;
                let st = &mut self.studio;
                let n = st.selected();
                ui.horizontal(|ui| {
                    ui.label(txt(ph::SLIDERS_HORIZONTAL, 16.0, p.accent));
                    let title = match (n, st.cur()) {
                        (0, _) | (_, None) => "Properties".to_string(),
                        (1, Some(b)) => elide(&b.name, 26),
                        _ => format!("{n} artboards selected"),
                    };
                    ui.label(btxt(title, 14.5, p.text));
                });
                section_head(ui, ph::SPARKLE, "STYLE GENERATOR", if engine.is_local_shader() { "Cards apply at once · Generate rolls a new variation" } else { "Pick a style card, then Generate" }, None);
                ui.horizontal(|ui| {
                    ui.label(txt("Engine", 12.5, p.sub));
                    let names: Vec<&str> = crate::ai::Engine::ALL.iter().map(|e| e.name()).collect();
                    let cur = crate::ai::Engine::ALL.iter().position(|e| *e == engine).unwrap_or(0);
                    if let Some(i) = theme::select(ui, "ie_provider", cur, &names, ui.available_width() - 6.0) {
                        pick_engine = Some(crate::ai::Engine::ALL[i]);
                    }
                });
                let issue = if engine.is_local_shader() { None } else { st.engine_issue.clone() };
                if let Some(msg) = &issue {
                    // not set up yet: say what's missing and jump to the right Settings tab
                    egui::Frame::new().fill(p.accent_soft).stroke(Stroke::new(1.0_f32, p.accent)).corner_radius(p.r()).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(txt(ph::KEY, 15.0, p.accent));
                            ui.label(txt(msg, 12.5, p.text)).on_hover_text("Add it once in Settings → AI Engines and every Generate uses it. The built-in shader keeps working meanwhile.");
                        });
                        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
                        ui.painter().rect_filled(r, p.rs(), if resp.hovered() { theme::lerp(p.accent, Color32::WHITE, 0.12) } else { p.accent });
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, format!("{}  Open Settings → AI Engines", ph::GEAR_SIX), theme::bf(12.5), p.on_accent);
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            open_ai_settings = true;
                        }
                    });
                }
                ui.add_space(6.0);
                for (k, s) in Style::ALL.iter().enumerate() {
                    let on = st.style == *s;
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
                    let fill = if on {
                        p.accent_soft
                    } else if resp.hovered() {
                        p.card_hi
                    } else {
                        p.card
                    };
                    ui.painter().rect(r, p.rs(), fill, Stroke::new(1.0_f32, if on { p.accent } else { p.line }), StrokeKind::Inside);
                    let th = Rect::from_min_size(r.min + vec2(6.0, 6.0), vec2(38.0, 38.0));
                    if let Some(t) = st.previews.get(k) {
                        ui.painter().image(t.id(), th, UV, Color32::WHITE);
                    }
                    ui.painter().text(pos2(th.right() + 10.0, r.top() + 17.0), Align2::LEFT_CENTER, s.name(), theme::bf(13.5), p.text);
                    ui.painter().text(pos2(th.right() + 10.0, r.top() + 34.0), Align2::LEFT_CENTER, elide(s.blurb(), 30), f(11.0), p.sub);
                    let code = format!("editor.stylize style={}", crate::actions::style_code(*s));
                    if theme::code_hint(resp.on_hover_text(s.blurb()).on_hover_cursor(egui::CursorIcon::PointingHand), &code).clicked() {
                        st.style = *s;
                        // a card applies straight away with the offline shader; paid AI engines wait for Generate
                        gen = n > 0 && !st.busy() && engine.is_local_shader();
                    }
                    ui.add_space(4.0);
                }
                ui.label(btxt("Prompt modifier", 13.0, p.text));
                ui.add(egui::TextEdit::singleline(&mut st.prompt).hint_text("warm, neon, pastel, ocean, night…").desired_width(f32::INFINITY).margin(Margin::symmetric(8, 6)));
                ui.add_space(4.0);
                ui.label(btxt("Style strength", 13.0, p.text));
                theme::slider(ui, &mut st.strength, 0.0..=1.0, true);
                if st.style == Style::Glass {
                    ui.horizontal(|ui| {
                        ui.label(txt("Monochrome tint", 12.5, p.text));
                        if ui.with_layout(Layout::right_to_left(Align::Center), |ui| toggle(ui, &mut st.glass_mono)).inner.changed() {
                            gen = n > 0 && !st.busy() && engine.is_local_shader();
                        }
                    });
                }
                ui.add_space(6.0);
                let busy = st.busy();
                let ready = n > 0 && !busy && issue.is_none();
                let label = if busy {
                    "Generating…".to_string()
                } else if n > 1 {
                    format!("Generate for {n}")
                } else {
                    "Generate Style".to_string()
                };
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), if ready { Sense::click() } else { Sense::hover() });
                let fill = if ready && resp.hovered() { theme::lerp(p.accent, Color32::WHITE, 0.12) } else { p.accent };
                ui.painter().rect_filled(r, p.rs(), if ready || busy { fill } else { p.card_hi });
                if busy {
                    ui.put(Rect::from_center_size(r.left_center() + vec2(24.0, 0.0), vec2(16.0, 16.0)), egui::Spinner::new().size(16.0).color(p.on_accent));
                }
                ui.painter().text(r.center(), Align2::CENTER_CENTER, format!("{}  {label}", ph::SPARKLE), theme::bf(14.0), if ready || busy { p.on_accent } else { p.faint });
                gen |= theme::code_hint(resp, &format!("editor.stylize style={}", crate::actions::style_code(st.style))).clicked() && ready;
                if st.cur().is_some_and(|b| b.after.is_some() && b.gen_prep.as_ref() != Some(&b.prep)) {
                    ui.label(txt(format!("{}  Adjusted since the last Generate", ph::INFO), 12.0, p.warn));
                }

                ui.add_space(4.0);
                ui.label(btxt("Variations", 12.5, p.text));
                if let Some(b) = st.cur_mut() {
                    if b.history.is_empty() {
                        ui.label(txt("Each Generate adds one here. Click to bring it back.", 12.0, p.sub));
                    }
                    let mut pick = None;
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        for (k, t) in b.hist_tex.iter().enumerate() {
                            let (r, resp) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::click());
                            backdrop(&ui.painter().with_clip_rect(r), r, 0, 6.0);
                            ui.painter().image(t.id(), r.shrink(3.0), UV, Color32::WHITE);
                            let sel = b.after.as_ref().is_some_and(|a| Arc::ptr_eq(a, &b.history[k].0));
                            ui.painter().rect_stroke(r, CornerRadius::same(6), Stroke::new(if sel { 2.0_f32 } else { 1.0_f32 }, if sel { p.accent } else { p.line }), StrokeKind::Inside);
                            if resp.on_hover_text(b.history[k].1.name()).clicked() {
                                pick = Some(k);
                            }
                        }
                    });
                    if let Some(k) = pick {
                        b.push_undo();
                        b.after = Some(b.history[k].0.clone());
                        b.style = Some(b.history[k].1);
                        b.stale = true;
                    }
                }
                ui.add_space(6.0);
                let has_board = st.cur().is_some();
                if section_head(ui, ph::LIGHTNING, "LIVE ADJUSTMENTS", "Instant · no Generate needed", has_board.then_some("Reset")) {
                    for b in st.boards.iter_mut().filter(|b| b.sel) {
                        b.push_undo();
                        b.prep = Prep::default();
                        b.refresh();
                    }
                }
                let Some(old) = st.cur().map(|b| b.prep.clone()) else {
                    ui.label(txt("Add an artboard to adjust it.", 12.5, p.sub));
                    return;
                };
                let mut np = old.clone();
                // one undo step per slider gesture: armed when the drag (or a click / key press on
                // the slider) starts, taken just before the first change it makes
                let starts = |r: egui::Response| r.drag_started() || (r.changed() && !r.dragged());
                let mut arm = false;
                ui.label(btxt("Padding / scale", 12.5, p.text));
                arm |= starts(theme::slider(ui, &mut np.scale, 0.5..=1.0, true));
                ui.label(btxt("Corner radius", 12.5, p.text));
                arm |= starts(theme::slider(ui, &mut np.radius, 0.0..=1.0, true));
                ui.label(btxt("Drop shadow", 12.5, p.text));
                arm |= starts(theme::slider(ui, &mut np.shadow, 0.0..=1.0, true));
                ui.label(btxt("Accent tint", 12.5, p.text));
                arm |= starts(theme::slider(ui, &mut np.tint, 0.0..=1.0, true));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for a in theme::ACCENTS {
                        let (r, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                        ui.painter().circle_filled(r.center(), 9.0, Color32::from_rgb(a[0], a[1], a[2]));
                        if np.tint_color == a {
                            ui.painter().circle_stroke(r.center(), 11.0, Stroke::new(2.0_f32, p.text));
                        }
                        if resp.clicked() {
                            arm = true;
                            np.tint_color = a;
                            st.accent = a;
                            if np.tint == 0.0 {
                                np.tint = 0.5;
                            }
                        }
                    }
                });
                let mut rm = np.bg_mode != BgRemoveMode::Off;
                for (label, v) in [("Squircle mask", &mut np.squircle), ("Remove background", &mut rm)] {
                    ui.horizontal(|ui| {
                        ui.label(txt(label, 12.5, p.text));
                        arm |= ui.with_layout(Layout::right_to_left(Align::Center), |ui| toggle(ui, v)).inner.changed();
                    });
                }
                if rm != (np.bg_mode != BgRemoveMode::Off) {
                    np.bg_mode = if rm { BgRemoveMode::AutoCorners } else { BgRemoveMode::Off };
                }
                if rm {
                    // the board re-runs preprocess (Board::refresh) whenever its Prep differs
                    let mut m = (np.bg_mode == BgRemoveMode::GlobalKey) as usize;
                    if theme::segmented(ui, &mut m, &[("", "Corners"), ("", "Global key")]) {
                        arm = true;
                        np.bg_mode = [BgRemoveMode::AutoCorners, BgRemoveMode::GlobalKey][m];
                    }
                    ui.label(btxt("Tolerance", 12.5, p.text));
                    arm |= starts(theme::slider(ui, &mut np.bg_tolerance, 0.0..=1.0, true));
                    ui.label(btxt("Feather", 12.5, p.text));
                    arm |= starts(theme::slider(ui, &mut np.bg_feather, 0.0..=1.0, true));
                }
                st.edit_armed |= arm;
                if np != old {
                    if let Some(b) = st.cur_mut() {
                        b.sel = true;
                    }
                    if std::mem::take(&mut st.edit_armed) {
                        st.snap_selected();
                    }
                    st.spread(&old, &np);
                }
            });
            ui.add_space(6.0);
            let y = ui.cursor().top();
            ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0_f32, p.line));
            ui.add_space(10.0);
            let has = self.studio.output().is_some();
            // full-width, stacked: the panel is too narrow for both labels side by side
            ui.add_enabled_ui(has, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                apply = theme::code_hint(footer_button(ui, true, ph::TARGET, "Apply to Target…"), "editor.apply id=").clicked();
                export_png = theme::code_hint(footer_button(ui, false, ph::IMAGE, "Export PNG"), "editor.export format=png path=").clicked();
            });
        });
        if let Some(e) = pick_engine {
            self.store.settings.ai_engine = e;
            self.store.save();
            self.studio.engine_checked = None;
        }
        if open_ai_settings {
            self.page = Page::Settings;
            self.set_tab = crate::app::TAB_AI;
        }
        if gen {
            match self.build_engine() {
                Ok(prov) => self.studio.provider = prov,
                Err(e) => {
                    self.studio.engine_issue = Some(e);
                    gen = false;
                }
            }
        }
        if gen {
            self.studio.generate_selected();
        }
        if apply {
            self.studio.apply_open = true;
            self.studio.apply_query.clear();
            self.studio.apply_sel = self.studio.cur().and_then(|b| b.target.clone());
        }
        if export_png {
            self.studio_export_one(false);
        }
    }

    fn studio_export_one(&mut self, ico: bool) {
        self.studio.ensure_before();
        let Some(img) = self.studio.output().cloned() else { return };
        let name = safe_name(&self.studio.name());
        let (ext, label) = if ico { ("ico", "Icon") } else { ("png", "PNG picture") };
        let Some(path) = rfd::FileDialog::new().set_file_name(format!("{name}-styled.{ext}")).add_filter(label, &[ext]).save_file() else { return };
        let res = if ico { iconedit::export_ico(&img, &path) } else { iconedit::export_png(&img, &path) };
        match res {
            Ok(()) => {
                self.store.log(ph::DOWNLOAD_SIMPLE, format!("Exported {}", path.file_name().unwrap_or_default().to_string_lossy()));
                self.store.save();
                self.toast(format!("Saved {}", path.display()), false);
            }
            Err(e) => self.toast(e, true),
        }
    }

    /// One selected artboard: save-as dialog. Several: pick a folder, one .ico each.
    fn studio_export_selected(&mut self) {
        self.studio.ensure_before();
        if self.studio.selected() <= 1 {
            if let Some(i) = self.studio.boards.iter().position(|b| b.sel) {
                self.studio.focus = i;
            }
            return self.studio_export_one(true);
        }
        let Some(dir) = rfd::FileDialog::new().set_title("Folder for the exported icons").pick_folder() else { return };
        let (mut ok, mut failed) = (0, 0);
        for b in self.studio.boards.iter().filter(|b| b.sel) {
            let Some(img) = &b.out else { continue };
            let mut path = dir.join(format!("{}-styled.ico", safe_name(&b.name)));
            let mut k = 2;
            while path.exists() {
                path = dir.join(format!("{}-styled ({k}).ico", safe_name(&b.name)));
                k += 1;
            }
            if iconedit::export_ico(img, &path).is_ok() {
                ok += 1;
            } else {
                failed += 1;
            }
        }
        self.store.log(ph::DOWNLOAD_SIMPLE, format!("Exported {ok} icons"));
        self.store.save();
        self.toast(if failed == 0 { format!("Exported {ok} icons to {}", dir.display()) } else { format!("Exported {ok}, {failed} failed") }, failed > 0);
    }

    pub fn studio_apply_modal(&mut self, ctx: &egui::Context) {
        if !self.studio.apply_open {
            return;
        }
        let p = p();
        let mut close = false;
        let mut apply = None;
        let target = self.studio.cur().and_then(|b| b.target.clone());
        let m = egui::Modal::new(Id::new("ie_apply")).frame(egui::Frame::new().fill(p.card).corner_radius(p.r()).inner_margin(Margin::same(24)).stroke(Stroke::new(1.0_f32, p.line))).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.label(btxt("Apply to…", 20.0, p.text));
            ui.label(txt(format!("Pick the folder, file type or app that should get {}.", elide(&self.studio.name(), 30)), 13.5, p.sub));
            ui.add_space(8.0);
            ui.add(egui::TextEdit::singleline(&mut self.studio.apply_query).hint_text("Search .pdf, Downloads Folder, an app…").desired_width(f32::INFINITY).margin(Margin::symmetric(10, 7)));
            let q = self.studio.apply_query.trim().to_lowercase();
            let rows: Vec<(String, &'static str)> = self
                .ft
                .iter()
                .map(|i| (i, "File type"))
                .chain(self.win.iter().map(|i| (i, "Windows")))
                .chain(self.apps.iter().map(|i| (i, "App")))
                .filter(|(i, _)| q.is_empty() && target.as_deref() == Some(i.id.as_str()) || (!q.is_empty() && i.name.to_lowercase().contains(&q)) || (q.is_empty() && i.id.starts_with("dir:")))
                .take(80)
                .map(|(i, k)| (i.id.clone(), k))
                .collect();
            ui.add_space(6.0);
            egui::ScrollArea::vertical().max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
                if rows.is_empty() {
                    ui.label(txt("Nothing matches. Try another name.", 13.0, p.sub));
                }
                for (id, kind) in rows {
                    let Some(it) = self.find(&id).cloned() else { continue };
                    let sel = self.studio.apply_sel.as_deref() == Some(id.as_str());
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                    ui.painter().rect_filled(
                        r,
                        p.rs(),
                        if sel {
                            p.accent_soft
                        } else if resp.hovered() {
                            p.card_hi
                        } else {
                            Color32::TRANSPARENT
                        },
                    );
                    if let Some(t) = self.item_tex(&it) {
                        ui.painter().image(t, Rect::from_center_size(r.left_center() + vec2(22.0, 0.0), vec2(26.0, 26.0)), UV, Color32::WHITE);
                    }
                    ui.painter().text(r.left_center() + vec2(46.0, 0.0), Align2::LEFT_CENTER, &it.name, theme::bf(14.0), p.text);
                    let extra = if it.admin { format!("{}  {kind}", ph::SHIELD) } else { kind.to_string() };
                    ui.painter().text(r.right_center() - vec2(10.0, 0.0), Align2::RIGHT_CENTER, extra, f(12.0), p.faint);
                    if resp.clicked() {
                        self.studio.apply_sel = Some(id.clone());
                    }
                }
            });
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let ok = self.studio.apply_sel.is_some();
                if ui.add_enabled_ui(ok, |ui| theme::button(ui, Kind::Primary, ph::CHECK, "Apply")).inner.clicked() {
                    apply = self.studio.apply_sel.clone();
                }
                if theme::button(ui, Kind::Secondary, "", "Cancel").clicked() {
                    close = true;
                }
            });
        });
        if m.should_close() {
            close = true;
        }
        if let (Some(id), Some(img)) = (apply, self.studio.output().cloned()) {
            let path = state::data_dir().join("icons").join(format!("styled-{}-{}.ico", state::now(), self.studio.seed));
            match iconedit::export_ico(&img, &path) {
                Ok(()) => {
                    self.set_icon(&id, format!("{},0", path.display()));
                    close = true;
                }
                Err(e) => self.toast(e, true),
            }
        }
        if close {
            self.studio.apply_open = false;
        }
    }
}

/// Collapsible tree group with a count.
fn group(ui: &mut Ui, icon: &str, title: &str, n: usize, open: bool, body: impl FnOnce(&mut Ui)) {
    let p = p();
    egui::CollapsingHeader::new(btxt(format!("{icon}  {title}"), 12.5, p.text))
        .id_salt(title)
        .default_open(open)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            body(ui);
        })
        .header_response
        .on_hover_text(format!("{n} items"));
}

/// One draggable, clickable tree row.
fn tree_row(ui: &mut Ui, tex: Option<egui::TextureId>, glyph: &str, name: &str, payload: AssetRef) -> egui::Response {
    let p = p();
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click_and_drag());
    if resp.drag_started() {
        resp.dnd_set_drag_payload(payload);
    }
    if resp.hovered() || resp.dragged() {
        ui.painter().rect_filled(r, p.rs(), p.card_hi);
    }
    let ic = Rect::from_center_size(pos2(r.left() + 13.0, r.center().y), vec2(18.0, 18.0));
    match tex {
        Some(t) => {
            ui.painter().image(t, ic, UV, Color32::WHITE);
        }
        None => {
            ui.painter().text(ic.center(), Align2::CENTER_CENTER, glyph, f(15.0), p.accent);
        }
    }
    ui.painter().text(pos2(r.left() + 30.0, r.center().y), Align2::LEFT_CENTER, elide(name, ((r.width() - 36.0) / 6.6).max(6.0) as usize), f(12.5), p.text);
    let resp = resp.on_hover_text(format!("{name}\nClick or drag onto the canvas"));
    if resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(c: u8) -> RgbaImage {
        RgbaImage::from_pixel(64, 64, image::Rgba([c, c, 255, 255]))
    }

    #[test]
    fn artboards_add_focus_existing_and_cap() {
        let mut s = Studio::default();
        s.set_source(img(1), "a".into(), Some("ft:.a".into()));
        s.set_source(img(2), "b".into(), Some("ft:.b".into()));
        assert_eq!((s.boards.len(), s.focus, s.selected()), (2, 1, 1));
        s.set_source(img(3), "a again".into(), Some("ft:.a".into()));
        assert_eq!((s.boards.len(), s.focus), (2, 0), "re-opening a target focuses its artboard");
        assert!(s.boards[0].sel && !s.boards[1].sel);
        for k in 0..30 {
            s.set_source(img(k), format!("x{k}"), None);
        }
        assert_eq!(s.boards.len(), MAX_BOARDS);
        assert!(s.errors.iter().any(|e| e.contains("limit")), "closing the oldest is announced");
        assert!(s.errors.iter().any(|e| e.contains("MB")), "a soft warning came first, with the memory estimate");
        assert_eq!(s.cur().unwrap().name, "x29");
        s.remove(s.focus);
        assert!(s.focus < s.boards.len());
    }

    #[test]
    fn batch_generate_styles_only_selected() {
        let ctx = egui::Context::default();
        let mut s = Studio::default();
        for k in 0..3 {
            s.set_source(img(k * 40), format!("b{k}"), None);
        }
        s.boards[0].sel = true;
        s.boards[1].sel = false;
        s.boards[2].sel = true;
        s.generate_selected();
        let t0 = std::time::Instant::now();
        while s.sync(&ctx) && t0.elapsed().as_secs() < 20 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(s.boards[0].after.is_some() && s.boards[2].after.is_some());
        assert!(s.boards[1].after.is_none(), "unselected artboard untouched");
        assert_eq!(s.boards[0].tex.len(), 4, "before, out, 64, 16");
    }

    #[test]
    fn reset_restores_the_original_on_selected_only() {
        let mut s = Studio::default();
        s.set_source(img(1), "a".into(), None);
        s.set_source(img(2), "b".into(), None);
        for b in &mut s.boards {
            b.prep.shadow = 0.5;
            b.after = Some(Arc::new(img(9)));
        }
        s.boards[0].sel = true;
        s.boards[1].sel = false;
        s.reset_selected();
        assert!(s.boards[0].after.is_none() && s.boards[0].prep == Prep::default());
        assert!(s.boards[1].after.is_some() && s.boards[1].prep.shadow == 0.5, "unselected artboard untouched");
        s.ensure_before();
        let expect = iconedit::finish(&iconedit::preprocess(&img(1), &Prep::default()), &Prep::default());
        assert_eq!(s.boards[0].out.as_ref(), Some(&expect), "shows the unmodified icon again");
    }

    #[test]
    fn spread_copies_only_changed_fields_to_selection() {
        let mut s = Studio::default();
        s.set_source(img(1), "a".into(), None);
        s.set_source(img(2), "b".into(), None);
        s.boards[0].prep.radius = 0.4;
        for b in &mut s.boards {
            b.sel = true;
        }
        let old = s.boards[1].prep.clone();
        let new = Prep { shadow: 0.6, ..old.clone() };
        s.spread(&old, &new);
        assert_eq!(s.boards[0].prep.shadow, 0.6);
        assert_eq!(s.boards[0].prep.radius, 0.4, "untouched fields keep their own value");
    }

    #[test]
    fn imported_assets_persist_without_overwriting() {
        let dir = std::env::temp_dir().join(format!("glyph-assets-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = std::env::temp_dir().join(format!("glyph-src-{}.png", std::process::id()));
        img(9).save(&src).unwrap();
        let a = import_asset(&src, &dir).unwrap();
        let b = import_asset(&src, &dir).unwrap();
        assert_ne!(a, b, "second import gets a new name");
        assert_eq!(list_assets(&dir).len(), 2, "a fresh listing (next session) still sees both");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(&src);
    }

    #[test]
    fn dropped_files_import_pictures_and_open_artboards() {
        let base = std::env::temp_dir().join(format!("glyph-drop-test-{}", std::process::id()));
        let (src, dir) = (base.join("explorer"), base.join("assets"));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(src.join("folder.png")).unwrap(); // a folder, not a picture
        img(1).save(src.join("a.png")).unwrap();
        std::fs::write(src.join("Logo.SVG"), crate::brand::LOGO_SVG).unwrap();
        std::fs::write(src.join("notes.txt"), "hi").unwrap();
        let dropped = ["a.png", "Logo.SVG", "notes.txt", "missing.png", "folder.png"].map(|f| src.join(f));
        let (ok, skipped) = droppable(&dropped);
        assert_eq!(ok, vec![src.join("a.png"), src.join("Logo.SVG")]);
        assert_eq!(skipped, 3);
        let mut s = Studio::default();
        for f in &ok {
            let dst = import_asset(f, &dir).unwrap();
            assert!(dst.starts_with(&dir) && dst.exists(), "copied into the assets folder");
            let pic = iconedit::load_picture(&dst.to_string_lossy()).unwrap();
            s.set_source(pic, dst.file_stem().unwrap().to_string_lossy().into(), None);
        }
        assert_eq!(s.boards.len(), 2, "each dropped picture opens as an artboard");
        assert_eq!(list_assets(&dir).len(), 2, "listed under Imported");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn undo_redo_restores_prep_and_style_per_artboard_and_caps_at_30() {
        let mut s = Studio::default();
        s.set_source(img(1), "a".into(), None);
        s.set_source(img(2), "b".into(), None);
        for b in &mut s.boards {
            b.sel = true;
        }
        s.snap_selected();
        s.boards[0].prep.shadow = 0.7;
        s.boards[1].prep.radius = 0.3;
        s.stylize_boards(&[0]).unwrap(); // a generate is its own undo step
        assert!(s.boards[0].after.is_some() && s.can_undo());
        assert!(s.undo_selected());
        assert!(s.boards[0].after.is_none() && s.boards[0].style.is_none() && s.boards[0].prep.shadow == 0.7, "undid the style only");
        assert!(s.undo_selected());
        assert_eq!((s.boards[0].prep.shadow, s.boards[1].prep.radius), (0.0, 0.0), "both selected artboards back");
        assert!(s.redo_selected());
        assert_eq!((s.boards[0].prep.shadow, s.boards[1].prep.radius), (0.7, 0.3));
        assert!(s.redo_selected() && s.boards[0].after.is_some(), "the style comes back too");
        assert!(!s.can_redo());
        // a new edit drops the redo steps; only the last 30 are kept
        s.boards[1].sel = false;
        for k in 0..40 {
            s.boards[0].push_undo();
            s.boards[0].prep.tint = k as f32 / 100.0;
        }
        assert_eq!(s.boards[0].undo.len(), UNDO_CAP);
        s.boards[0].undo();
        assert_eq!(s.boards[0].prep.tint, 0.38);
        assert_eq!(s.boards[0].out.as_ref().map(|o| o.width()), Some(iconedit::WORK), "picture rebuilt on restore");
    }

    #[test]
    fn removing_an_earlier_artboard_keeps_focus_on_the_same_one() {
        let mut s = Studio::default();
        for k in 0..4 {
            s.set_source(img(k), format!("b{k}"), None);
        }
        s.focus = 2;
        s.remove(0);
        assert_eq!(s.cur().unwrap().name, "b2", "focus follows its artboard");
        s.remove(s.focus);
        assert_eq!(s.focus, 1);
        s.remove(1);
        s.remove(0);
        assert_eq!((s.boards.len(), s.focus), (0, 0));
    }

    #[test]
    fn new_artboards_fill_a_wrapped_grid_and_tidy_repacks() {
        let mut s = Studio::default();
        for k in 0..6 {
            s.set_source(img(k), format!("b{k}"), None);
        }
        assert_eq!(s.boards[3].pos, slot(3));
        assert_eq!(s.boards[4].pos, vec2(0.0, ROW), "the 5th artboard starts a new row");
        // a dragged artboard keeps its place, and the next one takes the slot it freed
        s.boards[1].pos = vec2(2000.0, 1500.0);
        s.set_source(img(9), "new".into(), None);
        assert_eq!(s.boards[6].pos, slot(1));
        assert_eq!(s.boards[1].pos, vec2(2000.0, 1500.0));
        // no two artboards (with their labels and previews) overlap
        for a in 0..s.boards.len() {
            for b in a + 1..s.boards.len() {
                assert!(!s.boards[a].world_rect().intersects(s.boards[b].world_rect()));
            }
        }
        s.tidy();
        assert!((0..s.boards.len()).all(|k| s.boards[k].pos == slot(k)));
    }

    #[test]
    fn zoom_100_centres_the_focused_artboard() {
        let mut s = Studio::default();
        for k in 0..6 {
            s.set_source(img(k), format!("b{k}"), None);
        }
        s.focus = 5;
        s.zoom = 0.4;
        let view = vec2(900.0, 700.0);
        s.zoom_100(view);
        let c = s.pan + s.boards[5].world_rect().center().to_vec2() * s.zoom;
        assert_eq!((s.zoom, c), (1.0, view / 2.0));
    }

    #[test]
    fn wheel_zoom_keeps_the_point_under_the_pointer() {
        let mut s = Studio { zoom: 0.6, pan: vec2(40.0, 25.0), ..Default::default() };
        let (origin, at) = (pos2(300.0, 80.0), pos2(780.0, 450.0));
        let world = (at - origin - s.pan) / s.zoom;
        for f in [1.2, 1.2, 1.0 / 1.2, 3.0] {
            s.zoom_at(origin, at, f);
            let back = origin + s.pan + world * s.zoom;
            assert!((back - at).length() < 1e-3, "pointer drifted to {back:?} at zoom {}", s.zoom);
        }
        assert!(s.zoom <= 3.0, "clamped");
    }

    #[test]
    fn drops_are_imported_once_even_when_both_sources_report_them() {
        let dir = std::env::temp_dir().join(format!("glyph-dedup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("A.png");
        img(1).save(&a).unwrap();
        let upper = PathBuf::from(a.to_string_lossy().to_uppercase());
        let got = dedup_drops(vec![a.clone(), upper, a.clone(), dir.join("b.svg")]);
        assert_eq!(got, vec![a, dir.join("b.svg")]);
        assert!(card_droppable(Path::new("x.SVG")) && card_droppable(Path::new("y.ico")) && !card_droppable(Path::new("z.jpg")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replacing_an_artboards_source_keeps_its_target_and_undoes() {
        let mut s = Studio::default();
        s.set_source(img(1), "Chrome".into(), Some("app:chrome".into()));
        s.set_source(img(2), "other".into(), None);
        s.ensure_before();
        s.boards[0].prep.shadow = 0.4;
        s.boards[0].replace_src(img(200));
        assert_eq!(*s.boards[0].src, img(200));
        assert_eq!((s.boards[0].target.as_deref(), s.boards[0].prep.shadow), (Some("app:chrome"), 0.4), "target and adjustments kept");
        let expect = iconedit::finish(&iconedit::preprocess(&img(200), &s.boards[0].prep), &s.boards[0].prep);
        assert_eq!(s.boards[0].out.as_ref(), Some(&expect), "picture rebuilt at once");
        s.boards[0].undo();
        assert_eq!(*s.boards[0].src, img(1), "Ctrl+Z restores the old source");
        // re-opening a bound target with a different picture refreshes it and re-binds Apply
        s.apply_sel = None;
        s.set_source(img(77), "Chrome".into(), Some("app:chrome".into()));
        assert_eq!((s.boards.len(), s.focus, s.apply_sel.as_deref()), (2, 0, Some("app:chrome")));
        assert_eq!(*s.boards[0].src, img(77));
        // the drop hit test uses last frame's canvas transform
        s.canvas = Rect::from_min_size(pos2(100.0, 50.0), vec2(1200.0, 800.0));
        s.zoom = 0.5;
        s.pan = vec2(10.0, 20.0);
        let c = s.canvas.min + s.pan + (s.boards[1].pos + vec2(128.0, 128.0)) * s.zoom;
        assert_eq!(s.board_at(c), Some(1));
        assert_eq!(s.board_at(pos2(5.0, 5.0)), None);
    }

    #[test]
    fn dot_grid_spacing_stays_between_12_and_48px() {
        for z in [0.25, 0.4, 0.5, 1.0, 1.7, 2.0, 2.5, 3.0] {
            let s = grid_step(z);
            assert!((12.0..=48.0).contains(&s), "zoom {z}: step {s}");
            // still a power-of-two fraction or multiple of the 24-unit world grid
            let k = s / (24.0 * z);
            assert!((k.log2() - k.log2().round()).abs() < 1e-4, "zoom {z}: factor {k}");
        }
    }

    #[test]
    fn entrance_eases_out_and_settles() {
        assert_eq!(entrance(-1.0), 0.0);
        assert!(entrance(0.1) > 0.5, "fast start (ease-out)");
        assert!(entrance(0.2) < 1.0 && entrance(0.2) > entrance(0.1));
        assert_eq!((entrance(0.3), entrance(5.0), entrance(f64::INFINITY)), (1.0, 1.0, 1.0));
    }

    #[test]
    fn clear_all_closes_every_artboard() {
        let mut s = Studio::default();
        for k in 0..5 {
            s.set_source(img(k), format!("b{k}"), None);
        }
        assert!(s.memory_mb() < 100);
        s.confirm_clear = true;
        s.clear();
        assert_eq!((s.boards.len(), s.focus, s.confirm_clear, s.memory_mb()), (0, 0, false, 0));
    }

    #[test]
    fn size_labels_hide_when_zoomed_out() {
        assert!(!show_size_labels(0.61) && !show_size_labels(0.84));
        assert!(show_size_labels(0.85) && show_size_labels(1.0));
    }
}
