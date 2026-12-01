//! Glyph brand: the faceted Sapphire emblem (full colour, rendered from SVG) and the monochrome
//! outline mark (painted, follows the theme's text colour).
use eframe::egui::{self, pos2, vec2, Color32, Id, Pos2, Sense, Shape, Stroke, TextureHandle, Ui};
use image::RgbaImage;

pub const LOGO_SVG: &[u8] = include_bytes!("../assets/glyph-logo.svg");
pub const TITLE: &str = "Glyph — Icon Studio & Customizer for Windows";

/// Outline of the "G" in the 256×256 design space (glyph-mark.svg).
const OUTLINE: [(f32, f32); 19] = [
    (104., 56.), (156., 56.), (184., 84.), (166., 104.), (128., 84.), (94., 104.), (94., 152.), (128., 172.), (162., 152.), (128., 146.),
    (128., 126.), (192., 126.), (182., 176.), (154., 196.), (104., 196.), (78., 176.), (64., 132.), (72., 88.), (104., 56.),
];
const FACETS: [[(f32, f32); 2]; 5] = [[(104., 56.), (128., 84.)], [(72., 88.), (94., 104.)], [(64., 132.), (94., 152.)], [(104., 196.), (128., 172.)], [(162., 152.), (182., 176.)]];

/// Monochrome outline mark (title bar, sidebar header).
pub fn mark(ui: &mut Ui, size: f32, color: Color32) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let k = size / 256.0;
    let at = |(x, y): (f32, f32)| -> Pos2 { pos2(r.left() + x * k, r.top() + y * k) };
    let st = Stroke::new((12.0 * k).max(1.2), color);
    ui.painter().add(Shape::line(OUTLINE.iter().map(|p| at(*p)).collect(), st));
    for [a, b] in FACETS {
        ui.painter().line_segment([at(a), at(b)], st);
    }
    resp
}

/// The full-colour Sapphire emblem as a texture (rendered once, kept in egui memory).
pub fn emblem(ctx: &egui::Context) -> Option<TextureHandle> {
    let id = Id::new("glyph_emblem");
    if let Some(t) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return Some(t);
    }
    let img = crate::iconedit::render_svg(LOGO_SVG, 512).ok()?;
    let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
    let t = ctx.load_texture("glyph_emblem", ci, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, t.clone()));
    Some(t)
}

/// Squircle (superellipse, n=5) signed coverage helper: <0 inside. `u,v` in -1..1.
fn squircle(u: f32, v: f32) -> f32 {
    (u.abs().powi(5) + v.abs().powi(5)).powf(0.2) - 1.0
}

/// App icon: the faceted sapphire G in an anodized-obsidian squircle bezel with an inner bevel and
/// a soft blue glow. Used for the window/taskbar icon and the Overview hero badge.
pub fn app_icon(n: u32) -> RgbaImage {
    let nf = n as f32;
    let px1 = 2.0 / nf; // one pixel in -1..1 units
    let mut out = RgbaImage::new(n, n);
    let lsz = (nf * 0.6).round() as u32;
    let logo = crate::iconedit::render_svg(LOGO_SVG, lsz).unwrap_or_else(|_| RgbaImage::new(lsz, lsz));
    let off = (n - lsz) / 2;
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];
    for (x, y, px) in out.enumerate_pixels_mut() {
        let (u, v) = ((x as f32 + 0.5) / nf * 2.0 - 1.0, (y as f32 + 0.5) / nf * 2.0 - 1.0);
        let d = squircle(u, v);
        let cover = (-d / px1 + 0.5).clamp(0.0, 1.0);
        if cover <= 0.0 {
            continue;
        }
        let t = (v + 1.0) / 2.0;
        // anodized bezel: brushed-metal vertical gradient
        let mut c = mix([62.0, 62.0, 70.0], [24.0, 24.0, 29.0], t);
        // inner face, set in a little: deeper obsidian
        let face = squircle(u / 0.86, v / 0.86);
        let inner = (-face / px1 + 0.5).clamp(0.0, 1.0);
        c = mix(c, mix([30.0, 30.0, 36.0], [16.0, 16.0, 20.0], t), inner);
        // bevel: light catches the top edge of the face, the bottom edge falls into shadow
        let ring = (1.0 - (face.abs() / 0.035)).clamp(0.0, 1.0);
        c = if v < 0.0 { mix(c, [210.0, 215.0, 228.0], ring * 0.55 * (-v)) } else { mix(c, [6.0, 6.0, 8.0], ring * 0.6 * v) };
        // outer rim highlight
        let rim = (1.0 - (d.abs() / 0.02)).clamp(0.0, 1.0);
        c = mix(c, [150.0, 155.0, 168.0], rim * 0.35 * (1.0 - t));
        // soft sapphire glow behind the mark
        let g = (-(u * u + (v + 0.02) * (v + 0.02)) / 0.22).exp() * inner;
        c = mix(c, [10.0, 132.0, 255.0], g * 0.38);
        // the faceted G
        if x >= off && y >= off && x < off + lsz && y < off + lsz {
            let l = logo.get_pixel(x - off, y - off).0;
            c = mix(c, [l[0] as f32, l[1] as f32, l[2] as f32], l[3] as f32 / 255.0);
        }
        *px = image::Rgba([c[0] as u8, c[1] as u8, c[2] as u8, (cover * 255.0) as u8]);
    }
    out
}

/// The app icon as a texture for the hero badge (rendered once).
pub fn app_icon_texture(ctx: &egui::Context) -> TextureHandle {
    let id = Id::new("glyph_app_icon");
    if let Some(t) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return t;
    }
    let img = app_icon(512);
    let t = ctx.load_texture("glyph_app_icon", egui::ColorImage::from_rgba_unmultiplied([512, 512], img.as_raw()), egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, t.clone()));
    t
}

/// Sidebar monogram: a bold, simplified G (outline only, no facet lines) in a sapphire squircle,
/// legible at 28px.
pub fn monogram(ui: &mut Ui, size: f32) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let p = ui.painter();
    let rad = egui::CornerRadius::same((size * 0.3) as u8);
    p.rect_filled(r, rad, Color32::from_rgb(10, 132, 255));
    // top sheen
    p.rect_filled(egui::Rect::from_min_max(r.min, pos2(r.max.x, r.center().y)), egui::CornerRadius { nw: rad.nw, ne: rad.ne, sw: 0, se: 0 }, Color32::from_white_alpha(28));
    let inner = r.shrink(size * 0.16);
    let k = inner.width() / 256.0;
    let at = |(x, y): (f32, f32)| -> Pos2 { pos2(inner.left() + x * k, inner.top() + y * k) };
    p.add(Shape::line(OUTLINE.iter().map(|q| at(*q)).collect(), Stroke::new((24.0 * k).max(2.0), Color32::WHITE)));
    resp
}

#[cfg(test)]
mod tests {
    #[test]
    fn emblem_svg_renders() {
        let img = crate::iconedit::render_svg(super::LOGO_SVG, 128).unwrap();
        assert_eq!((img.width(), img.height()), (128, 128));
        assert!(img.pixels().filter(|p| p.0[3] > 200).count() > 2000, "logo should have visible facets");
        let icon = super::app_icon(128);
        assert_eq!(icon.get_pixel(0, 0).0[3], 0, "corner outside the squircle is transparent");
        assert_eq!(icon.get_pixel(64, 4).0[3], 255, "edge of the bezel is solid");
        let bezel = icon.get_pixel(64, 6).0;
        assert!(bezel[0] > 40 && (bezel[2] as i32 - bezel[0] as i32).abs() < 30, "neutral anodized metal at the top: {bezel:?}");
        let glow = icon.get_pixel(22, 64).0;
        assert!(glow[2] > glow[0] + 15, "blue glow on the inner face: {glow:?}");
    }
}
