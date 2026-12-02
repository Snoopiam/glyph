//! Palette, fonts and the small set of custom widgets every page shares.
use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, FontFamily, FontId, Margin, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui};
use std::cell::Cell;

#[derive(Clone, Copy)]
pub struct Pal {
    pub bg: Color32,
    pub side: Color32,
    pub card: Color32,
    pub card_hi: Color32,
    pub line: Color32,
    pub text: Color32,
    pub sub: Color32,
    pub faint: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub on_accent: Color32,
    pub warn: Color32,
    pub warn_bg: Color32,
    pub ok: Color32,
    pub danger: Color32,
    pub radius: u8,
    pub dark: bool,
}

/// WCAG relative luminance (0 = black, 1 = white).
pub fn luminance(c: Color32) -> f32 {
    let lin = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// Text on an accent fill: dark on bright accents (yellow, green, teal, orange), white otherwise.
/// The cut-off sits above pure max-contrast (~0.2) so the default blue, pink and red keep white text.
pub fn on_color(c: Color32) -> Color32 {
    if luminance(c) > 0.3 {
        Color32::from_rgb(0x14, 0x14, 0x16)
    } else {
        Color32::WHITE
    }
}

impl Pal {
    pub fn new(dark: bool, accent: Color32, radius: u8) -> Self {
        // premultiplied by hand = CSS-style rgba(); egui's from_rgba_unmultiplied blends in linear space and reads much brighter
        let soft = |a: f32| Color32::from_rgba_premultiplied((accent.r() as f32 * a) as u8, (accent.g() as f32 * a) as u8, (accent.b() as f32 * a) as u8, (a * 255.0) as u8);
        if dark {
            Pal {
                // Obsidian Charcoal
                bg: Color32::from_rgb(0x11, 0x11, 0x13),
                side: Color32::from_rgb(0x18, 0x18, 0x1B),
                card: Color32::from_rgb(0x18, 0x18, 0x1B),
                card_hi: Color32::from_rgb(0x23, 0x23, 0x27),
                line: Color32::from_rgba_premultiplied(20, 20, 20, 20), // rgba(255,255,255,0.08)
                text: Color32::from_rgb(0xF5, 0xF5, 0xF7),
                sub: Color32::from_rgb(0xA1, 0xA1, 0xAA),
                faint: Color32::from_rgb(0x71, 0x71, 0x7A),
                accent,
                accent_soft: soft(0.22),
                on_accent: on_color(accent),
                warn: Color32::from_rgb(246, 186, 52),
                warn_bg: Color32::from_rgb(46, 38, 22),
                ok: Color32::from_rgb(74, 222, 128),
                danger: Color32::from_rgb(248, 113, 113),
                radius,
                dark,
            }
        } else {
            Pal {
                // Alabaster light
                bg: Color32::from_rgb(0xF5, 0xF5, 0xF7),
                side: Color32::from_rgb(0xEC, 0xEC, 0xEF),
                card: Color32::WHITE,
                card_hi: Color32::from_rgb(0xEF, 0xEF, 0xF2),
                line: Color32::from_rgba_unmultiplied(0, 0, 0, 20),
                text: Color32::from_rgb(0x1D, 0x1D, 0x1F),
                sub: Color32::from_rgb(0x6E, 0x6E, 0x73),
                faint: Color32::from_rgb(0xA1, 0xA1, 0xA6),
                accent,
                accent_soft: soft(0.14),
                on_accent: on_color(accent),
                warn: Color32::from_rgb(245, 166, 35),
                warn_bg: Color32::from_rgb(255, 244, 214),
                ok: Color32::from_rgb(22, 163, 74),
                danger: Color32::from_rgb(220, 38, 38),
                radius,
                dark,
            }
        }
    }
    pub fn r(&self) -> CornerRadius {
        CornerRadius::same(self.radius)
    }
    pub fn rs(&self) -> CornerRadius {
        CornerRadius::same((self.radius as f32 * 0.66) as u8)
    }
}

/// Accent presets shared by Personalize and the Icon Editor.
pub const ACCENTS: [[u8; 3]; 8] = [[10, 132, 255], [139, 124, 246], [20, 184, 166], [34, 197, 94], [236, 72, 153], [249, 115, 22], [234, 179, 8], [239, 68, 68]];

thread_local! {
    static PAL: Cell<Pal> = Cell::new(Pal::new(true, Color32::from_rgb(10, 132, 255), 10));
}
pub fn p() -> Pal {
    PAL.with(|c| c.get())
}

thread_local! {
    static SHOW_CODES: Cell<bool> = const { Cell::new(false) };
}
pub fn set_show_codes(on: bool) {
    SHOW_CODES.with(|c| c.set(on));
}

/// With "Show AI / Action Codes" on: hovering shows the control's Action Code; right-click copies it.
pub fn code_hint(resp: Response, code: &str) -> Response {
    if !SHOW_CODES.with(|c| c.get()) || code.is_empty() {
        return resp;
    }
    let uri = crate::actions::Cmd::parse(code).map(|c| c.uri()).unwrap_or_default();
    if resp.secondary_clicked() {
        let shift = resp.ctx.input(|i| i.modifiers.shift);
        resp.ctx.copy_text(if shift { uri.clone() } else { code.to_string() });
        // the app shows a short "Copied" toast for this (theme has no access to App)
        resp.ctx.data_mut(|d| d.insert_temp(egui::Id::new(COPIED), if shift { "link" } else { "code" }));
    }
    let p = p();
    resp.on_hover_ui(|ui| {
        let badge = |ui: &mut Ui, text: &str, fill: Color32, color: Color32| {
            egui::Frame::new().fill(fill).corner_radius(CornerRadius::same(6)).inner_margin(Margin::symmetric(8, 4)).show(ui, |ui| {
                ui.label(RichText::new(text).monospace().size(12.0).color(color));
            });
        };
        badge(ui, &format!("{}  {code}", egui_phosphor::regular::LIGHTNING), p.accent_soft, p.accent);
        badge(ui, &format!("{}  {uri}", egui_phosphor::regular::LINK), p.card_hi, p.sub);
        ui.label(txt("Right-click: copy code  ·  Shift+right-click: copy link", 12.0, p.faint));
    })
}

/// Temp-data key `code_hint` sets after a right-click copy: "code" or "link".
pub const COPIED: &str = "code_hint_copied";

pub fn apply(ctx: &egui::Context, pal: Pal) {
    PAL.with(|c| c.set(pal));
    let mut v = if pal.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.panel_fill = pal.bg;
    v.window_fill = pal.card;
    v.window_stroke = Stroke::new(1.0_f32, pal.line);
    v.window_corner_radius = pal.r();
    v.menu_corner_radius = pal.rs();
    v.faint_bg_color = pal.card_hi;
    // text fields sit a step away from the panel they're on
    v.extreme_bg_color = if pal.dark { pal.bg } else { Color32::WHITE };
    v.override_text_color = Some(pal.text);
    v.hyperlink_color = pal.accent;
    v.selection.bg_fill = pal.accent_soft;
    v.selection.stroke = Stroke::new(1.0_f32, pal.accent);
    // controls (slider tracks, combo boxes) sit a step off the card; hovered / pressed a step further
    let (idle, hover) = if pal.dark { (pal.card_hi, lerp(pal.card_hi, Color32::WHITE, 0.07)) } else { (Color32::from_rgb(0xD4, 0xD4, 0xDA), Color32::from_rgb(0xC4, 0xC4, 0xCC)) };
    for (w, fill) in [(&mut v.widgets.noninteractive, pal.card), (&mut v.widgets.inactive, idle), (&mut v.widgets.hovered, hover), (&mut v.widgets.active, hover), (&mut v.widgets.open, idle)] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.corner_radius = pal.rs();
        w.fg_stroke = Stroke::new(1.0_f32, pal.text);
        w.bg_stroke = Stroke::NONE;
    }
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, pal.line); // inputs get a hairline
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.sub);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, pal.line);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal.accent);
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(14.0, 8.0);
        s.spacing.interact_size.y = 34.0;
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(14.5));
        s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(14.5));
        s.text_styles.insert(egui::TextStyle::Small, FontId::proportional(12.0));
        s.text_styles.insert(egui::TextStyle::Heading, FontId::new(28.0, bold_family()));
    });
}

pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let load = |f: &str| std::fs::read(format!("{windir}\\Fonts\\{f}")).ok();
    let mut bold = vec![];
    if let Some(d) = load("segoeui.ttf") {
        fonts.font_data.insert("segoe".into(), std::sync::Arc::new(egui::FontData::from_owned(d)));
        fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "segoe".into());
    }
    if let Some(d) = load("seguisb.ttf").or_else(|| load("segoeuib.ttf")) {
        fonts.font_data.insert("segoe-sb".into(), std::sync::Arc::new(egui::FontData::from_owned(d)));
        bold.push("segoe-sb".to_string());
    }
    let mut display = vec![];
    if let Some(d) = load("segoeuib.ttf") {
        fonts.font_data.insert("segoe-bold".into(), std::sync::Arc::new(egui::FontData::from_owned(d)));
        display.push("segoe-bold".to_string());
    }
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    let prop = fonts.families[&FontFamily::Proportional].clone();
    bold.extend(prop.clone());
    display.extend(bold.clone());
    fonts.families.insert(bold_family(), bold);
    fonts.families.insert(FontFamily::Name("display".into()), display);
    ctx.set_fonts(fonts);
}

pub fn bold_family() -> FontFamily {
    FontFamily::Name("bold".into())
}
/// Segoe UI Bold, for the wordmark (the "bold" family is Semibold).
pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("display".into()))
}
pub fn bf(size: f32) -> FontId {
    FontId::new(size, bold_family())
}
pub fn f(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn txt(s: impl Into<String>, size: f32, c: Color32) -> RichText {
    RichText::new(s).font(f(size)).color(c)
}
pub fn btxt(s: impl Into<String>, size: f32, c: Color32) -> RichText {
    RichText::new(s).font(bf(size)).color(c)
}

pub fn card_frame() -> egui::Frame {
    let p = p();
    egui::Frame::new().fill(p.card).corner_radius(p.r()).inner_margin(Margin::symmetric(20, 18)).stroke(Stroke::new(1.0_f32, p.line))
}

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    card_frame()
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            add(ui)
        })
        .inner
}

/// Uppercase accent heading with a small boxed icon, as used above every settings group.
pub fn section(ui: &mut Ui, icon: &str, title: &str) {
    let p = p();
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
        ui.painter().rect_filled(r, p.rs(), p.accent_soft.gamma_multiply(0.5));
        ui.painter().text(r.center(), Align2::CENTER_CENTER, icon, f(16.0), p.accent);
        ui.add_space(4.0);
        ui.label(btxt(title.to_uppercase(), 13.5, p.accent).extra_letter_spacing(1.0));
    });
    ui.add_space(6.0);
}

/// A settings row: title + description on the left, a control on the right.
pub fn row(ui: &mut Ui, title: &str, desc: &str, right: impl FnOnce(&mut Ui)) {
    let p = p();
    // the control's width from last frame: when label + control don't fit (a wide swatch row on a
    // small window), the control goes on its own line under the label instead of drawing over it
    let id = ui.id().with(("row", title));
    let ctl_w: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
    let stacked = ui.available_width() < 240.0 + ctl_w + 24.0;
    let labels = |ui: &mut Ui| {
        ui.label(btxt(title, 14.5, p.text));
        if !desc.is_empty() {
            ui.add(egui::Label::new(txt(desc, 13.0, p.sub)).wrap());
        }
    };
    let used = if stacked {
        ui.vertical(labels);
        ui.add_space(4.0);
        // wrapping, so a control wider than the card (10 swatches) flows onto a second line instead
        // of spilling past the card's left edge
        // (top-aligned in a zero-height child: a centred wrap layout would sit mid-way down the page)
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 0.0), egui::Layout::right_to_left(egui::Align::Min).with_main_wrap(true), right).response.rect
    } else {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - ctl_w.max(260.0) - 16.0).max(240.0));
                labels(ui);
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right).response.rect
        })
        .inner
    };
    // a right-to-left child's rect covers only what the control drew
    ui.data_mut(|d| d.insert_temp(id, used.width()));
    ui.add_space(14.0);
}

pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let p = p();
    let (rect, mut resp) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let off_fill = if p.dark { Color32::from_rgb(0x3A, 0x3A, 0x40) } else { Color32::from_rgb(0xD1, 0xD1, 0xD6) };
    let fill = lerp(off_fill, p.accent, t);
    ui.painter().rect_filled(rect, CornerRadius::same(11), fill);
    let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
    ui.painter().circle_filled(pos2(x, rect.center().y), 8.0, Color32::WHITE);
    resp
}

/// Slim full-width slider (the default one inherits the tall 34px control height).
pub fn slider<N: egui::emath::Numeric>(ui: &mut Ui, v: &mut N, range: std::ops::RangeInclusive<N>, percent: bool) -> Response {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 18.0;
        ui.spacing_mut().slider_width = (ui.available_width() - 66.0).max(60.0);
        let mut s = egui::Slider::new(v, range);
        s = if percent { s.custom_formatter(|v, _| format!("{:.0}%", v * 100.0)) } else { s.show_value(false) };
        ui.add(s)
    })
    .inner
}

pub fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// Segmented control. Returns true when the value changed.
pub fn segmented(ui: &mut Ui, sel: &mut usize, opts: &[(&str, &str)]) -> bool {
    let p = p();
    let mut changed = false;
    egui::Frame::new().fill(if p.dark { p.side } else { p.card_hi }).corner_radius(p.rs()).inner_margin(Margin::same(3)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.horizontal(|ui| {
            // a right-to-left parent lays items out backwards; reverse so they read left to right
            let rtl = ui.layout().prefer_right_to_left();
            let order: Vec<usize> = if rtl { (0..opts.len()).rev().collect() } else { (0..opts.len()).collect() };
            for i in order {
                let (icon, label) = opts[i];
                let on = *sel == i;
                let text = if icon.is_empty() { label.to_string() } else { format!("{icon}  {label}") };
                let galley = ui.painter().layout_no_wrap(text, f(14.0), if on { p.text } else { p.sub });
                let (r, resp) = ui.allocate_exact_size(galley.size() + vec2(24.0, 14.0), Sense::click());
                if on {
                    ui.painter().rect_filled(r, p.rs(), p.card_hi);
                } else if resp.hovered() {
                    ui.painter().rect_filled(r, p.rs(), p.line.gamma_multiply(0.5));
                }
                let c = if on { p.accent } else { p.sub };
                ui.painter().galley_with_override_text_color(r.center() - galley.size() / 2.0, galley, c);
                if resp.clicked() && !on {
                    *sel = i;
                    changed = true;
                }
            }
        });
    });
    changed
}

/// Underlined tab strip. Each tab may carry a small badge.
pub fn tabs(ui: &mut Ui, sel: &mut usize, labels: &[(String, Option<String>)], codes: &[String]) -> bool {
    let p = p();
    let mut changed = false;
    let start = ui.cursor().min;
    // wraps onto a second line when narrow, so no tab ever hides off-screen
    let rect = ui
        .horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 22.0;
            for (i, (label, badge)) in labels.iter().enumerate() {
                let on = *sel == i;
                let c = if on { p.accent } else { p.sub };
                let g = ui.painter().layout_no_wrap(label.clone(), f(15.5), c);
                let bg = badge.as_ref().map(|b| ui.painter().layout_no_wrap(b.clone(), bf(10.5), p.accent));
                let w = g.size().x + bg.as_ref().map_or(0.0, |b| b.size().x + 8.0);
                let (r, resp) = ui.allocate_exact_size(vec2(w, 34.0), Sense::click());
                let resp = code_hint(resp, codes.get(i).map_or("", |s| s.as_str()));
                let c = if resp.hovered() && !on { p.text } else { c };
                ui.painter().galley_with_override_text_color(pos2(r.left(), r.top() + 4.0), g, c);
                if let Some(b) = bg {
                    ui.painter().galley(pos2(r.right() - b.size().x, r.top() + 8.0), b, p.accent);
                }
                if on {
                    let u = Rect::from_min_max(pos2(r.left(), r.bottom() - 3.0), pos2(r.right(), r.bottom()));
                    ui.painter().rect_filled(u, CornerRadius::same(2), p.accent);
                }
                if resp.clicked() && !on {
                    *sel = i;
                    changed = true;
                }
            }
        })
        .response
        .rect;
    let y = rect.bottom() + 0.5;
    ui.painter().hline(start.x..=ui.max_rect().right(), y, Stroke::new(1.0_f32, p.line));
    changed
}

pub fn pill(ui: &mut Ui, text: &str, fill: Color32, color: Color32) -> Response {
    let g = ui.painter().layout_no_wrap(text.to_string(), bf(12.5), color);
    let (r, resp) = ui.allocate_exact_size(g.size() + vec2(16.0, 8.0), Sense::hover());
    ui.painter().rect_filled(r, CornerRadius::same(6), fill);
    ui.painter().galley(r.center() - g.size() / 2.0, g, color);
    resp
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Primary,
    Secondary,
    Danger,
    Ghost,
    Warn,
}

pub fn button(ui: &mut Ui, kind: Kind, icon: &str, label: &str) -> Response {
    let p = p();
    let (fill, color, stroke) = match kind {
        Kind::Primary => (p.accent, p.on_accent, Stroke::NONE),
        Kind::Secondary => (p.card_hi, p.text, Stroke::new(1.0_f32, p.line)),
        Kind::Danger => (p.card_hi, p.danger, Stroke::new(1.0_f32, p.line)),
        Kind::Ghost => (Color32::TRANSPARENT, p.sub, Stroke::NONE),
        Kind::Warn => (p.warn, Color32::from_rgb(40, 28, 0), Stroke::NONE),
    };
    let text = if icon.is_empty() {
        label.to_string()
    } else if label.is_empty() {
        icon.to_string()
    } else {
        format!("{icon}  {label}")
    };
    let g = ui.painter().layout_no_wrap(text, bf(14.0), color);
    let (r, resp) = ui.allocate_exact_size(g.size() + vec2(28.0, 18.0), Sense::click());
    let fill = if resp.hovered() {
        match kind {
            Kind::Primary | Kind::Warn => lerp(fill, Color32::WHITE, 0.12),
            Kind::Ghost => p.card_hi,
            _ => p.line,
        }
    } else {
        fill
    };
    ui.painter().rect(r, p.rs(), fill, stroke, StrokeKind::Inside);
    ui.painter().galley(r.center() - g.size() / 2.0, g, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Rounded square with an icon glyph, used as the page title badge.
pub fn icon_box(ui: &mut Ui, icon: &str, size: f32) {
    let p = p();
    let (r, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    ui.painter().rect(r, p.rs(), p.card_hi, Stroke::new(1.0_f32, p.line), StrokeKind::Inside);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, icon, f(size * 0.5), p.text);
}

pub fn page_title(ui: &mut Ui, icon: &str, title: &str, subtitle: &str) {
    let p = p();
    ui.horizontal(|ui| {
        icon_box(ui, icon, 40.0);
        ui.add_space(6.0);
        ui.label(btxt(title, 28.0, p.text));
    });
    if !subtitle.is_empty() {
        ui.label(txt(subtitle, 14.5, p.sub));
    }
}

/// Dropdown on the Obsidian surface: the open list marks the active option with a Sapphire bar on
/// its left edge (not egui's default highlight). Returns the newly picked index.
pub fn select(ui: &mut Ui, id: &str, current: usize, options: &[&str], width: f32) -> Option<usize> {
    let p = p();
    let mut picked = None;
    egui::ComboBox::from_id_salt(id).width(width).selected_text(txt(options.get(current).copied().unwrap_or(""), 13.5, p.text)).show_ui(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for (i, name) in options.iter().enumerate() {
            let (r, resp) = ui.allocate_exact_size(vec2(width.max(ui.available_width()), 32.0), Sense::click());
            let on = i == current;
            let painter = ui.painter();
            if on {
                painter.rect_filled(r, p.rs(), p.accent_soft);
                let bar = egui::Rect::from_min_size(r.min + vec2(0.0, 7.0), vec2(3.0, r.height() - 14.0));
                painter.rect_filled(bar, CornerRadius::same(2), p.accent);
            } else if resp.hovered() {
                painter.rect_filled(r, p.rs(), p.card_hi);
            }
            painter.text(r.left_center() + vec2(14.0, 0.0), Align2::LEFT_CENTER, *name, f(13.5), if on { p.text } else { p.sub });
            if resp.clicked() && !on {
                picked = Some(i);
            }
        }
    });
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bright_accents_get_dark_text() {
        let on = |c: [u8; 3]| Pal::new(true, Color32::from_rgb(c[0], c[1], c[2]), 10).on_accent;
        // blue, purple, pink, red keep white; teal, green, orange, yellow go dark
        for (c, white) in ACCENTS.iter().zip([true, true, false, false, true, false, false, true]) {
            assert_eq!(on(*c) == Color32::WHITE, white, "{c:?}");
        }
        assert!(luminance(Color32::WHITE) > 0.99 && luminance(Color32::BLACK) < 0.01);
    }
}
