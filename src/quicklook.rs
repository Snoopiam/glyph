//! QuickLook Inspector: the persistent right-hand pane on the target pages. Shows the selected
//! icon large over a generated wallpaper, the Windows size strip, preview-only style chips and
//! Apply / Restore / Open in Editor.
use crate::app::{App, Confirm, Page};
use crate::iconedit::{self, IconStylizerProvider, LocalShader, Style, StyleRequest};
use crate::theme::{self, btxt, f, p, txt};
use crate::winsys::{self, Src};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, Margin, Rect, Sense, Stroke, StrokeKind, TextureHandle, Ui, UiBuilder};
use egui_phosphor::regular as ph;
use image::{imageops, RgbaImage};
use std::sync::mpsc::{channel, Receiver, Sender};

const SIZES: [u32; 4] = [256, 64, 32, 16];

type Load = Box<dyn FnOnce() -> Option<RgbaImage> + Send>;

/// Work for the QuickLook worker: load a subject's icon, or style the loaded one.
enum Job {
    Load(Load),
    Style(RgbaImage, StyleRequest),
}

/// A finished job: the 256px picture and its SIZES, ready to upload.
struct Done {
    id: u64,
    base: bool,
    img: Option<RgbaImage>,
    sizes: Vec<RgbaImage>,
}

struct Worker {
    tx: Sender<(u64, Job)>,
    rx: Receiver<Done>,
}

impl Worker {
    fn spawn(ctx: egui::Context) -> Worker {
        let (tx, jobs) = channel::<(u64, Job)>();
        let (out, rx) = channel();
        std::thread::spawn(move || {
            winsys::com_init(); // shell icon handlers are COM objects
            while let Ok(mut job) = jobs.recv() {
                // only the newest request can still be shown: skip the ones rapid clicks superseded
                while let Ok(newer) = jobs.try_recv() {
                    job = newer;
                }
                let (id, job) = job;
                let (base, img) = match job {
                    Job::Load(load) => (true, load()),
                    Job::Style(b, req) => (false, LocalShader.stylize(&b, &req).ok()),
                };
                let img = img.map(|i| square(&i, 256));
                let sizes = img.as_ref().map(sizes_of).unwrap_or_default();
                if out.send(Done { id, base, img, sizes }).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Worker { tx, rx }
    }
}

/// The picture at every SIZES step (Lanczos3), largest first.
fn sizes_of(img: &RgbaImage) -> Vec<RgbaImage> {
    SIZES.iter().map(|&n| if n == img.width() { img.clone() } else { imageops::resize(img, n, n, imageops::FilterType::Lanczos3) }).collect()
}

#[derive(Default)]
pub struct QuickLook {
    key: String,
    /// Bumped by every request; results tagged with an older one are dropped.
    gen: u64,
    busy: bool,
    base: Option<RgbaImage>,
    base_sizes: Vec<RgbaImage>,
    pub style: Option<Style>,
    styled: Option<RgbaImage>,
    styled_sizes: Vec<RgbaImage>,
    tex: Vec<TextureHandle>, // SIZES of what is shown
    wall: Option<(bool, TextureHandle)>,
    worker: Option<Worker>,
}

impl QuickLook {
    fn send(&mut self, ctx: &egui::Context, job: Job) {
        self.gen += 1;
        self.busy = true;
        let w = self.worker.get_or_insert_with(|| Worker::spawn(ctx.clone()));
        if w.tx.send((self.gen, job)).is_err() {
            self.busy = false;
        }
    }

    /// Point the inspector at a new subject; `load` runs on the worker, only when the subject changed.
    fn subject(&mut self, ctx: &egui::Context, key: String, load: impl FnOnce() -> Option<RgbaImage> + Send + 'static) {
        if key == self.key {
            return;
        }
        self.key = key;
        self.base = None;
        self.base_sizes.clear();
        self.style = None;
        self.styled = None;
        self.styled_sizes.clear();
        self.tex.clear();
        self.send(ctx, Job::Load(Box::new(load)));
    }

    pub fn styled(&self) -> Option<&RgbaImage> {
        self.style.and(self.styled.as_ref())
    }

    /// A load or style is still running.
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// Preview only: nothing is written until Apply. The style runs on the worker.
    fn pick(&mut self, ctx: &egui::Context, s: Style, accent: [u8; 3]) {
        self.tex.clear();
        self.styled = None;
        self.styled_sizes.clear();
        if self.style == Some(s) {
            self.style = None;
            self.gen += 1; // drops a style still running
            self.busy = false;
            return;
        }
        let Some(b) = self.base.clone() else { return };
        self.style = Some(s);
        let req = StyleRequest { style: s, strength: 0.8, accent, prompt: String::new(), seed: 1, mono: false };
        self.send(ctx, Job::Style(b, req));
    }

    /// Take finished jobs; stale ones (an older request id) are dropped.
    fn poll(&mut self) {
        let Some(w) = &self.worker else { return };
        let done: Vec<Done> = w.rx.try_iter().collect();
        for d in done {
            self.accept(d);
        }
    }

    fn accept(&mut self, d: Done) {
        if d.id != self.gen {
            return;
        }
        self.busy = false;
        self.tex.clear();
        if d.base {
            self.base = d.img;
            self.base_sizes = d.sizes;
        } else {
            if d.img.is_none() {
                self.style = None;
            }
            self.styled = d.img;
            self.styled_sizes = d.sizes;
        }
    }

    fn textures(&mut self, ctx: &egui::Context) -> &[TextureHandle] {
        self.poll();
        if self.tex.is_empty() {
            let sizes = if self.styled().is_some() { &self.styled_sizes } else { &self.base_sizes };
            self.tex = sizes
                .iter()
                .map(|im| {
                    let n = im.width() as usize;
                    ctx.load_texture(format!("ql{n}"), egui::ColorImage::from_rgba_unmultiplied([n, n], im.as_raw()), egui::TextureOptions::LINEAR)
                })
                .collect();
        }
        &self.tex
    }

    pub fn wallpaper(&mut self, ctx: &egui::Context, dark: bool) -> TextureHandle {
        if self.wall.as_ref().is_none_or(|w| w.0 != dark) {
            let im = wallpaper(dark, 640, 440);
            let ci = egui::ColorImage::from_rgba_unmultiplied([640, 440], im.as_raw());
            self.wall = Some((dark, ctx.load_texture("ql_wall", ci, egui::TextureOptions::LINEAR)));
        }
        self.wall.as_ref().unwrap().1.clone()
    }
}

/// Fit any picture into an n×n transparent square.
pub fn square(img: &RgbaImage, n: u32) -> RgbaImage {
    let side = img.width().max(img.height()).max(1);
    let mut sq = RgbaImage::new(side, side);
    imageops::overlay(&mut sq, img, ((side - img.width()) / 2) as i64, ((side - img.height()) / 2) as i64);
    if side == n {
        sq
    } else {
        imageops::resize(&sq, n, n, imageops::FilterType::Lanczos3)
    }
}

/// Abstract "desktop" backdrop: gradient mesh glows over two soft mountain ridges.
pub fn wallpaper(dark: bool, w: u32, h: u32) -> RgbaImage {
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];
    let (top, bottom) = if dark { ([16., 20., 34.], [9., 9., 13.]) } else { ([222., 232., 250.], [246., 242., 252.]) };
    let k = if dark { 1.0 } else { 0.7 };
    let blobs = [(0.22, 0.28, 0.42, [10., 132., 255.], 0.42 * k), (0.82, 0.18, 0.38, [56., 189., 248.], 0.26 * k), (0.62, 0.70, 0.48, [20., 184., 166.], 0.16 * k)];
    let (back, front) = if dark { ([24., 27., 42.], [12., 13., 19.]) } else { ([198., 208., 232.], [178., 190., 218.]) };
    let mut out = RgbaImage::new(w, h);
    for (x, y, px) in out.enumerate_pixels_mut() {
        let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
        let mut c = mix(top, bottom, v);
        for (cx, cy, r, col, a) in blobs {
            let d2 = ((u - cx) * 1.4).powi(2) + (v - cy).powi(2);
            c = mix(c, col, (-d2 / (r * r)).exp() * a);
        }
        let ridge1 = 0.58 + 0.06 * (u * 5.1 + 0.7).sin() + 0.03 * (u * 13.0 + 1.9).sin();
        let ridge2 = 0.74 + 0.05 * (u * 3.7 + 2.1).sin() + 0.02 * (u * 11.3).sin();
        let edge = |r: f32| ((v - r) * h as f32 / 1.5).clamp(0.0, 1.0);
        // faint rim light along the back ridge
        c = mix(c, [120., 170., 255.], (-((v - ridge1) * h as f32 / 2.5).powi(2)).exp() * 0.18 * k);
        c = mix(c, back, edge(ridge1) * 0.85);
        c = mix(c, front, edge(ridge2) * 0.92);
        *px = image::Rgba([c[0] as u8, c[1] as u8, c[2] as u8, 255]);
    }
    out
}

impl App {
    pub fn inspector(&mut self, ctx: &egui::Context) {
        let p = p();
        egui::SidePanel::right("quicklook")
            .exact_width(316.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(p.side).stroke(Stroke::new(1.0_f32, p.line)).inner_margin(Margin { left: 18, right: 18, top: 18, bottom: 18 }))
            .show(ctx, |ui| self.inspector_body(ui));
    }

    fn inspector_body(&mut self, ui: &mut Ui) {
        let p = p();
        ui.horizontal(|ui| {
            ui.label(txt(ph::EYE, 16.0, p.accent));
            ui.label(btxt("QuickLook Inspector", 14.5, p.text));
        });
        ui.add_space(12.0);
        match self.page {
            Page::FileTypes | Page::Windows | Page::Apps => self.inspect_item(ui),
            Page::LiveFolders => self.inspect_live(ui),
            Page::Profiles => self.inspect_profile(ui),
            _ => {}
        }
    }

    fn inspect_item(&mut self, ui: &mut Ui) {
        let which = match self.page {
            Page::FileTypes => 0,
            Page::Windows => 1,
            _ => 2,
        };
        let Some(it) = self.sel[which].clone().and_then(|id| self.find(&id).cloned()) else {
            self.ql.subject(ui.ctx(), String::new(), || None);
            self.ql_empty(ui, "Select an icon", "It shows here at every Windows size.\nArrow keys move, Enter changes it.");
            return;
        };
        let icon = self.icon_of(&it.id);
        let src = match &icon {
            Some(loc) => {
                let (fp, fi) = winsys::split_loc(loc);
                Src::File(fp, fi)
            }
            None => it.src.clone(),
        };
        self.ql.subject(ui.ctx(), format!("{}|{icon:?}", it.id), move || winsys::load_icon_large(&src).and_then(|r| iconedit::from_rgba(r.w, r.h, r.px).ok()));
        let custom = self.store.changes.contains_key(&it.id);
        let sub = format!("{}{}", if custom { "Custom icon" } else { "Windows default" }, if it.admin { "  ·  needs admin" } else { "" });
        let id_arg = crate::actions::Cmd { code: String::new(), args: [("id".to_string(), it.id.clone())].into() }.text();
        let codes = [format!("icon.apply{id_arg}"), format!("icon.restore{id_arg}"), format!("editor.load{id_arg}")];
        let btns = [apply_btn(self.ql.style.is_some(), self.ql.styled().is_some()), (ph::ARROW_COUNTER_CLOCKWISE, "Restore", custom), (ph::MAGIC_WAND, "Open in Editor", true)];
        match self.ql_body(ui, &it.name, &sub, true, btns, &codes) {
            Some(0) => match self.ql.styled().cloned() {
                Some(img) => {
                    // staged, not temp: it may wait in the pending queue; Glyph copies it when applying
                    // and sweeps it once applied or discarded
                    let path =
                        crate::state::staged_dir().join(format!("glyph-ql-{}-{}.ico", crate::state::now(), crate::folderart::design_hash(&crate::folderart::Design { emblem: Some(it.id.clone()), ..Default::default() })));
                    match iconedit::export_ico(&img, &path) {
                        Ok(()) => self.set_icon(&it.id, format!("{},0", path.display())),
                        Err(e) => self.toast(format!("Couldn't save the styled icon: {e}"), true),
                    }
                }
                // no style picked: choose a new icon file or library icon
                None => self.open_editor(&it.id),
            },
            Some(1) => self.exec_ui(&codes[1], &ui.ctx().clone()),
            Some(2) => {
                if let Err(e) = self.send_to_editor(&it.id) {
                    self.toast(e, true);
                }
                if let Some(s) = self.ql.style {
                    self.studio.style = s;
                    self.studio.auto_generate = true;
                }
            }
            _ => {}
        }
    }

    fn inspect_live(&mut self, ui: &mut Ui) {
        let d = self.store.live.design.clone();
        let dd = d.clone();
        self.ql.subject(ui.ctx(), format!("live|{}", crate::folderart::design_hash(&d)), move || Some(crate::folderart::render(&dd, 256)));
        let on = self.store.live.enabled;
        let sub = if on { format!("On  ·  {} folders painted", self.store.live.painted.len()) } else { "Off".to_string() };
        let btns = [(ph::PAINT_BUCKET, if on { "Repaint" } else { "Turn On" }, true), (ph::ARROW_COUNTER_CLOCKWISE, "Restore", on), (ph::MAGIC_WAND, "Open in Editor", true)];
        let codes = ["folder.live_set enabled=true".to_string(), "folder.live_set enabled=false".to_string(), "nav.editor".to_string()];
        match self.ql_body(ui, "Live Folder design", &sub, false, btns, &codes) {
            Some(0) => self.exec_ui("folder.live_set enabled=true", &ui.ctx().clone()),
            Some(1) => self.confirm = Some(Confirm::LiveOff),
            Some(2) => {
                self.studio.set_source(crate::folderart::render(&d, iconedit::WORK), "Live Folder".into(), None);
                self.page = Page::IconEditor;
            }
            _ => {}
        }
    }

    fn inspect_profile(&mut self, ui: &mut Ui) {
        let active = self.store.active_profile.as_ref().and_then(|n| self.store.profiles.iter().position(|pr| &pr.name == n));
        let Some(i) = self.sel_profile.filter(|&i| i < self.store.profiles.len()).or(active).or((!self.store.profiles.is_empty()).then_some(0)) else {
            self.ql.subject(ui.ctx(), String::new(), || None);
            self.ql_empty(ui, "No profile yet", "Save your current icons as a profile\nto preview it here.");
            return;
        };
        let pr = self.store.profiles[i].clone();
        let cover = pr.icons.values().next().cloned();
        let cv = cover.clone();
        self.ql.subject(ui.ctx(), format!("prof|{}|{}|{cover:?}", pr.name, pr.icons.len()), move || {
            let (fp, fi) = winsys::split_loc(cv.as_deref()?);
            winsys::load_icon_large(&Src::File(fp, fi)).and_then(|r| iconedit::from_rgba(r.w, r.h, r.px).ok())
        });
        let is_active = active == Some(i);
        let sub = format!("{} icons{}", pr.icons.len(), if is_active { "  ·  active" } else { "" });
        let btns = [(ph::PLAY, "Apply Profile", !is_active), (ph::ARROW_COUNTER_CLOCKWISE, "Restore All", !self.store.changes.is_empty()), (ph::MAGIC_WAND, "Open in Editor", cover.is_some())];
        let codes = [format!("profile.apply name=\"{}\"", pr.name), "icon.reset_all".to_string(), "nav.editor".to_string()];
        match self.ql_body(ui, &pr.name, &sub, false, btns, &codes) {
            Some(0) => self.confirm = Some(Confirm::ApplyProfile(i)),
            Some(1) => self.confirm = Some(Confirm::ResetAll),
            Some(2) => {
                if let Some(img) = self.ql.base.clone() {
                    self.studio.set_source(img, pr.name.clone(), None);
                    self.page = Page::IconEditor;
                }
            }
            _ => {}
        }
    }

    fn ql_preview(&mut self, ui: &mut Ui) -> Rect {
        let p = p();
        let wall = self.ql.wallpaper(ui.ctx(), p.dark);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 206.0), Sense::hover());
        egui::Image::new((wall.id(), r.size())).corner_radius(p.r()).paint_at(ui, r);
        ui.painter().rect_stroke(r, p.r(), Stroke::new(1.0_f32, p.line), StrokeKind::Inside);
        r
    }

    fn ql_empty(&mut self, ui: &mut Ui, title: &str, body: &str) {
        let p = p();
        let r = self.ql_preview(ui);
        ui.painter().text(r.center(), Align2::CENTER_CENTER, ph::CURSOR_CLICK, f(40.0), Color32::from_white_alpha(if p.dark { 70 } else { 160 }));
        ui.add_space(16.0);
        ui.label(btxt(title, 16.0, p.text));
        ui.label(txt(body, 13.0, p.sub));
    }

    /// Shared inspector layout. Returns the index of the clicked button.
    fn ql_body(&mut self, ui: &mut Ui, title: &str, sub: &str, chips: bool, btns: [(&str, &str, bool); 3], codes: &[String; 3]) -> Option<usize> {
        let p = p();
        // a fixed footer for the action buttons and a scrolling body above it, so on short windows
        // (640-700px) the buttons never sit on top of the size strip or the Quick Style chips
        let full = ui.available_rect_before_wrap();
        let foot = Rect::from_min_max(pos2(full.left(), (full.bottom() - 88.0).max(full.top())), full.max);
        let body = Rect::from_min_max(full.min, pos2(full.right(), (foot.top() - 8.0).max(full.top())));
        ui.allocate_rect(full, Sense::hover());
        ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
            egui::ScrollArea::vertical().id_salt("ql_body").auto_shrink([false, false]).show(ui, |ui| {
                let ctx = ui.ctx().clone();
                let r = self.ql_preview(ui);
                let tex = self.ql.textures(&ctx).to_vec();
                match tex.first() {
                    Some(t) => {
                        let ir = Rect::from_center_size(r.center(), vec2(150.0, 150.0));
                        ui.painter().image(t.id(), ir, crate::pages::UV, Color32::WHITE);
                    }
                    None if self.ql.busy() => {
                        ui.put(Rect::from_center_size(r.center(), vec2(28.0, 28.0)), egui::Spinner::new().size(28.0).color(Color32::WHITE));
                    }
                    None => {
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, ph::IMAGE_BROKEN, f(36.0), Color32::from_white_alpha(120));
                    }
                }
                if let Some(s) = self.ql.styled().map(|_| self.ql.style.unwrap()) {
                    let g = ui.painter().layout_no_wrap(format!("{}  {} preview", ph::EYE, s.name()), theme::bf(11.5), Color32::WHITE);
                    let pr = Rect::from_min_size(r.min + vec2(10.0, 10.0), g.size() + vec2(16.0, 8.0));
                    ui.painter().rect_filled(pr, CornerRadius::same(8), Color32::from_black_alpha(140));
                    ui.painter().galley(pr.min + vec2(8.0, 4.0), g, Color32::WHITE);
                }
                ui.add_space(12.0);
                ui.label(btxt(crate::pages::elide(title, 30), 16.0, p.text));
                ui.label(txt(sub, 12.5, p.sub));
                ui.add_space(12.0);
                // size strip: each tile shows the real downscaled bitmap Windows would use
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    for (k, (boxw, draw)) in [(76.0, 60.0), (54.0, 40.0), (42.0, 32.0), (34.0, 16.0)].into_iter().enumerate() {
                        ui.vertical(|ui| {
                            let (br, _) = ui.allocate_exact_size(vec2(boxw, 76.0), Sense::hover());
                            let tile = Rect::from_min_size(pos2(br.left(), br.bottom() - boxw), vec2(boxw, boxw));
                            ui.painter().rect(tile, p.rs(), p.card, Stroke::new(1.0_f32, p.line), StrokeKind::Inside);
                            if let Some(t) = tex.get(k) {
                                ui.painter().image(t.id(), Rect::from_center_size(tile.center(), vec2(draw, draw)), crate::pages::UV, Color32::WHITE);
                            }
                            ui.allocate_ui_with_layout(vec2(boxw, 16.0), egui::Layout::top_down(egui::Align::Center), |ui| {
                                ui.label(txt(format!("{}px", SIZES[k]), 11.5, p.sub));
                            });
                        });
                    }
                });
                if chips {
                    ui.add_space(14.0);
                    ui.label(txt("QUICK STYLE  ·  preview", 11.0, p.faint));
                    ui.add_space(2.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        for (s, label) in Style::ALL.iter().zip(["Glass", "Mesh", "Skeuo", "Neuro", "Line"]) {
                            let on = self.ql.style == Some(*s);
                            let g = ui.painter().layout_no_wrap(label.to_string(), f(13.0), if on { p.on_accent } else { p.text });
                            let (cr, resp) = ui.allocate_exact_size(g.size() + vec2(20.0, 12.0), Sense::click());
                            let fill = if on {
                                p.accent
                            } else if resp.hovered() {
                                p.card_hi
                            } else {
                                p.card
                            };
                            ui.painter().rect(cr, CornerRadius::same(cr.height() as u8 / 2), fill, Stroke::new(1.0_f32, if on { p.accent } else { p.line }), StrokeKind::Inside);
                            ui.painter().galley(cr.center() - g.size() / 2.0, g, p.text);
                            if resp.on_hover_text(s.blurb()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                let a = self.store.personal.accent;
                                self.ql.pick(ui.ctx(), *s, a);
                            }
                        }
                    });
                }
            });
        });
        // buttons pinned to the bottom of the pane
        let mut hit = None;
        let area = foot;
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            let w = (area.width() - 8.0) / 2.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for k in [0, 2] {
                    if wide_button(ui, w, k == 0, btns[k], &codes[k]) {
                        hit = Some(k);
                    }
                }
            });
            ui.add_space(6.0);
            if wide_button(ui, area.width(), false, btns[1], &codes[1]) {
                hit = Some(1);
            }
        });
        hit
    }
}

fn wide_button(ui: &mut Ui, w: f32, primary: bool, (icon, label, enabled): (&str, &str, bool), code: &str) -> bool {
    let p = p();
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (r, resp) = ui.allocate_exact_size(vec2(w, 38.0), sense);
    let (fill, fg) = match (primary, resp.hovered() && enabled) {
        (true, h) => (if h { theme::lerp(p.accent, Color32::WHITE, 0.12) } else { p.accent }, p.on_accent),
        (false, h) => (if h { p.card_hi } else { p.card }, p.text),
    };
    let fg = if enabled { fg } else { fg.gamma_multiply(0.4) };
    ui.painter().rect(r, p.rs(), if enabled { fill } else { fill.gamma_multiply(0.6) }, if primary { Stroke::NONE } else { Stroke::new(1.0_f32, p.line) }, StrokeKind::Inside);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, format!("{icon}  {label}"), theme::bf(13.5), fg);
    let resp = if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
    theme::code_hint(resp, code).clicked() && enabled
}

/// QuickLook's first button: with no Quick Style picked it opens the icon chooser instead of
/// applying; with a style still rendering it waits (disabled).
fn apply_btn(style: bool, ready: bool) -> (&'static str, &'static str, bool) {
    match (style, ready) {
        (false, _) => (ph::FOLDER_OPEN, "Choose Icon…", true),
        (true, ready) => (ph::CHECK, "Apply Icon", ready),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_button_needs_a_rendered_style() {
        assert_eq!(apply_btn(false, false).1, "Choose Icon…");
        assert_eq!(apply_btn(true, false), (ph::CHECK, "Apply Icon", false));
        assert_eq!(apply_btn(true, true), (ph::CHECK, "Apply Icon", true));
    }

    fn lum(img: &RgbaImage) -> f32 {
        img.pixels().map(|p| (p.0[0] as f32 + p.0[1] as f32 + p.0[2] as f32) / 3.0).sum::<f32>() / (img.width() * img.height()) as f32
    }

    #[test]
    fn wallpaper_matches_theme() {
        let d = wallpaper(true, 64, 44);
        let l = wallpaper(false, 64, 44);
        assert_eq!((d.width(), d.height()), (64, 44));
        assert!(lum(&d) < 60.0, "dark wallpaper too bright: {}", lum(&d));
        assert!(lum(&l) > 170.0, "light wallpaper too dark: {}", lum(&l));
        // ridges make the bottom darker than the sky in dark mode
        assert!(d.get_pixel(32, 43).0[2] < d.get_pixel(14, 10).0[2]);
    }

    #[test]
    fn square_pads_and_scales() {
        let s = square(&RgbaImage::from_pixel(40, 20, image::Rgba([255, 0, 0, 255])), 32);
        assert_eq!((s.width(), s.height()), (32, 32));
        assert_eq!(s.get_pixel(16, 1).0[3], 0, "padding is transparent");
        assert!(s.get_pixel(16, 16).0[3] > 200);
    }

    /// Block until the worker has answered the newest request.
    fn settle(q: &mut QuickLook) {
        while q.busy() {
            let d = q.worker.as_ref().unwrap().rx.recv_timeout(std::time::Duration::from_secs(10)).expect("worker answers");
            q.accept(d);
        }
    }

    fn solid(c: [u8; 4]) -> Option<RgbaImage> {
        Some(RgbaImage::from_pixel(64, 64, image::Rgba(c)))
    }

    #[test]
    fn style_chip_is_preview_and_toggles() {
        let ctx = egui::Context::default();
        let mut q = QuickLook::default();
        q.subject(&ctx, "a".into(), || solid([10, 132, 255, 255]));
        settle(&mut q);
        q.pick(&ctx, Style::Glass, [10, 132, 255]);
        settle(&mut q);
        assert!(q.styled().is_some());
        assert_eq!(q.styled_sizes.iter().map(|i| i.width()).collect::<Vec<_>>(), SIZES, "sizes are made on the worker");
        q.pick(&ctx, Style::Glass, [10, 132, 255]);
        assert!(q.styled().is_none(), "clicking the same chip clears the preview");
        q.pick(&ctx, Style::Line, [10, 132, 255]);
        q.subject(&ctx, "b".into(), || None);
        settle(&mut q);
        assert!(q.styled().is_none(), "new selection drops the preview");
    }

    #[test]
    fn rapid_clicks_keep_only_the_newest_result() {
        let ctx = egui::Context::default();
        let mut q = QuickLook::default();
        q.subject(&ctx, "slow".into(), || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            solid([255, 0, 0, 255])
        });
        for k in 0..5u8 {
            q.subject(&ctx, format!("k{k}"), move || solid([0, k, 0, 255]));
        }
        settle(&mut q);
        assert_eq!(q.base.as_ref().unwrap().get_pixel(128, 128).0, [0, 4, 0, 255], "the last click wins");
        // a style for a selection that has since changed is dropped too
        q.pick(&ctx, Style::Mesh, [10, 132, 255]);
        q.subject(&ctx, "after".into(), || solid([1, 2, 3, 255]));
        settle(&mut q);
        assert!(q.styled().is_none() && q.style.is_none());
        assert_eq!(q.base.as_ref().unwrap().get_pixel(128, 128).0, [1, 2, 3, 255]);
    }
}
