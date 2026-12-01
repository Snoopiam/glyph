//! Glyph brand: the faceted Sapphire emblem (full colour, rendered from SVG) and the monochrome
//! outline mark (painted, follows the theme's text colour).
use crate::folderart::sd_rrect;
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

/// Window / taskbar icon: the emblem on an obsidian squircle tile.
pub fn app_icon(n: u32) -> RgbaImage {
    let nf = n as f32;
    let mut out = RgbaImage::new(n, n);
    let logo = crate::iconedit::render_svg(LOGO_SVG, n).unwrap_or_else(|_| RgbaImage::new(n, n));
    for (x, y, px) in out.enumerate_pixels_mut() {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let d = sd_rrect(fx, fy, (0.0, 0.0, nf, nf), nf * 0.23);
        let a = (0.5 - d).clamp(0.0, 1.0);
        // charcoal tile, a touch lighter at the top
        let t = fy / nf;
        let base = [0x2A as f32 - 10.0 * t, 0x2A as f32 - 10.0 * t, 0x30 as f32 - 10.0 * t];
        let l = logo.get_pixel(x.min(logo.width() - 1), y.min(logo.height() - 1)).0;
        let la = l[3] as f32 / 255.0;
        let c: Vec<u8> = (0..3).map(|i| (base[i] * (1.0 - la) + l[i] as f32 * la) as u8).collect();
        *px = image::Rgba([c[0], c[1], c[2], (a * 255.0) as u8]);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn emblem_svg_renders() {
        let img = crate::iconedit::render_svg(super::LOGO_SVG, 128).unwrap();
        assert_eq!((img.width(), img.height()), (128, 128));
        assert!(img.pixels().filter(|p| p.0[3] > 200).count() > 2000, "logo should have visible facets");
        let icon = super::app_icon(64);
        assert_eq!(icon.get_pixel(0, 0).0[3], 0, "corner outside the squircle is transparent");
        assert_eq!(icon.get_pixel(32, 4).0[3], 255);
    }
}
