//! Icon Editor engine: picture loading (PNG/JPG/ICO/SVG...), pre-processing, the pluggable
//! stylizer interface, the built-in offline shader for the five styles, and export.
// the shaders walk several same-sized pixel buffers with one index; an iterator per buffer reads worse
#![allow(clippy::needless_range_loop)]
use crate::folderart::sd_rrect;
use image::{imageops, RgbaImage};

/// Working resolution of the editor canvas (exports are scaled down from this).
pub const WORK: u32 = 512;
/// Every .ico Glyph writes carries these frames (the sizes Explorer, the taskbar and dialogs ask for).
pub const ICO_SIZES: [u32; 6] = [256, 64, 48, 32, 24, 16];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Style {
    Glass,
    Mesh,
    Skeuo,
    Neu,
    Line,
}

impl Style {
    pub const ALL: [Style; 5] = [Style::Glass, Style::Mesh, Style::Skeuo, Style::Neu, Style::Line];
    pub fn name(self) -> &'static str {
        match self {
            Style::Glass => "Glassmorphism",
            Style::Mesh => "Gradient & Mesh",
            Style::Skeuo => "Skeuomorphism",
            Style::Neu => "Neumorphism",
            Style::Line => "Line / Glyph",
        }
    }
    pub fn blurb(self) -> &'static str {
        match self {
            Style::Glass => "Frosted layers, specular rim, vibrant backing",
            Style::Mesh => "Fluid multi-color mesh, clean silhouette",
            Style::Skeuo => "Brushed metal, studio light, cast shadow",
            Style::Neu => "Soft extruded relief on a matte surface",
            Style::Line => "Uniform rounded strokes, no fills",
        }
    }
}

#[derive(Clone, Debug)]
pub struct StyleRequest {
    pub style: Style,
    pub strength: f32,
    pub accent: [u8; 3],
    pub prompt: String,
    pub seed: u32,
    /// Glass only: tint the symbol in the accent instead of keeping its own colours.
    pub mono: bool,
}

/// Plug-in point for styling backends. The built-in [`LocalShader`] runs offline and instantly;
/// a local or cloud image-to-image model can implement the same trait and be swapped in.
pub trait IconStylizerProvider: Send + Sync {
    fn name(&self) -> &'static str;
    fn stylize(&self, src: &RgbaImage, req: &StyleRequest) -> Result<RgbaImage, String>;
}

pub struct LocalShader;

impl IconStylizerProvider for LocalShader {
    fn name(&self) -> &'static str {
        "Built-in shader (offline)"
    }
    fn stylize(&self, src: &RgbaImage, req: &StyleRequest) -> Result<RgbaImage, String> {
        if src.width() == 0 || src.width() != src.height() {
            return Err("The picture must be square".into());
        }
        let (accent, seed) = tweak(req.accent, &req.prompt, req.seed);
        let s = req.strength.clamp(0.0, 1.0);
        Ok(match req.style {
            Style::Glass => glass(src, accent, s, seed, req.mono),
            Style::Mesh => mesh(src, accent, s, seed),
            Style::Skeuo => skeuo(src, accent, s),
            Style::Neu => neu(src, accent, s),
            Style::Line => line(src, accent, s),
        })
    }
}

// ------------------------------------------------------------------ loading & export

pub fn from_rgba(w: usize, h: usize, px: Vec<u8>) -> Result<RgbaImage, String> {
    let n = px.len();
    RgbaImage::from_raw(w as u32, h as u32, px).filter(|i| i.width() > 0 && i.height() > 0).ok_or_else(|| format!("Bad bitmap: {n} bytes for {w}×{h}"))
}

pub fn load_picture(path: &str) -> Result<RgbaImage, String> {
    let low = path.to_lowercase();
    let img = if low.ends_with(".svg") || low.ends_with(".svgz") {
        render_svg(&std::fs::read(path).map_err(|e| e.to_string())?, WORK)?
    } else if low.ends_with(".ico") {
        ico_best_frame(&std::fs::read(path).map_err(|e| e.to_string())?)?.to_rgba8()
    } else {
        use image::ImageDecoder;
        let mut dec = image::ImageReader::open(path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?.into_decoder().map_err(|e| e.to_string())?;
        let o = dec.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
        let mut im = image::DynamicImage::from_decoder(dec).map_err(|e| e.to_string())?;
        im.apply_orientation(o); // EXIF rotation from phones and cameras
        im.to_rgba8()
    };
    if img.width() == 0 || img.height() == 0 {
        return Err("That picture is empty (0×0)".into());
    }
    Ok(img)
}

/// The largest (then deepest) frame of an .ico. image's own decoder ranks bit depth first, and
/// PNG frames often store 0 there, so a 32-bit 16px frame would beat the 256px one. Sizes come
/// from each frame's own header: the directory's one-byte size can't say 484 (it wraps to 228).
fn ico_best_frame(data: &[u8]) -> Result<image::DynamicImage, String> {
    let rd = |o: usize| u16::from_le_bytes([data[o], data[o + 1]]);
    if data.len() < 6 || rd(2) != 1 {
        return Err("Not an .ico file".into());
    }
    let u32at = |o: usize, be: bool| data.get(o..o + 4).map(|b| if be { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) });
    let frame_of = |o: usize| Some((u32at(o + 12, false)? as usize, u32at(o + 8, false)? as usize));
    // (width, height) from the frame header: PNG IHDR, or BMP info header (height counts the mask too)
    let size = |o: usize| -> (u32, u32) {
        let side = |b: u8| if b == 0 { 256 } else { b as u32 };
        let dir = (side(data[o]), side(data[o + 1]));
        let Some((off, _)) = frame_of(o) else { return dir };
        if data.get(off..off + 8) == Some(b"\x89PNG\r\n\x1a\n") {
            u32at(off + 16, true).zip(u32at(off + 20, true)).unwrap_or(dir)
        } else {
            u32at(off + 4, false).zip(u32at(off + 8, false)).map(|(w, h)| (w, (h as i32).unsigned_abs() / 2)).unwrap_or(dir)
        }
    };
    let best = (0..rd(4) as usize).map(|i| 6 + i * 16).filter(|&o| o + 16 <= data.len()).max_by_key(|&o| (size(o).0 as u64 * size(o).1 as u64, rd(o + 6))).ok_or("That .ico has no images")?;
    let (off, len) = frame_of(best).ok_or("That .ico is cut short")?;
    let frame = data.get(off..off.saturating_add(len)).ok_or("That .ico is cut short")?;
    // re-wrap the one frame as a single-image .ico (image decodes PNG and BMP + mask frames from
    // there), with the true size in the entry: 0 means "256 or more" to its check
    let (w, h) = size(best);
    let mut one = vec![0, 0, 1, 0, 1, 0, if w >= 256 { 0 } else { w as u8 }, if h >= 256 { 0 } else { h as u8 }];
    let entry = &data[best..best + 16];
    one.extend_from_slice(&entry[2..12]);
    one.extend_from_slice(&22u32.to_le_bytes());
    one.extend_from_slice(frame);
    image::load_from_memory_with_format(&one, image::ImageFormat::Ico).map_err(|e| e.to_string())
}

/// Renders SVG (or gzip-compressed .svgz) data so its longer side is `px` pixels.
pub fn render_svg(data: &[u8], px: u32) -> Result<RgbaImage, String> {
    // usvg reads the gzip header of .svgz itself
    let tree = resvg::usvg::Tree::from_data(data, &resvg::usvg::Options::default()).map_err(|e| e.to_string())?;
    let sz = tree.size();
    let long = sz.width().max(sz.height());
    if px == 0 || !long.is_finite() || long <= 0.0 {
        return Err("That SVG has no size".into());
    }
    let k = px as f32 / long;
    let (w, h) = ((sz.width() * k).round() as u32, (sz.height() * k).round() as u32);
    if w == 0 || h == 0 {
        return Err(format!("That SVG is too thin to draw ({}×{})", sz.width(), sz.height()));
    }
    let mut pm = resvg::tiny_skia::Pixmap::new(w, h).ok_or("That SVG has no size")?;
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(k, k), &mut pm.as_mut());
    let px = pm.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    });
    from_rgba(w as usize, h as usize, px.collect())
}

pub fn export_ico(img: &RgbaImage, path: &std::path::Path) -> Result<(), String> {
    crate::folderart::save_ico_sizes(img, &ICO_SIZES, path)
}

pub fn export_png(img: &RgbaImage, path: &std::path::Path) -> Result<(), String> {
    img.save(path).map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ pre-processing

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BgRemoveMode {
    Off,
    /// Flood fill from the corners (or strip a solid card): only connected background goes.
    AutoCorners,
    /// Key out the corner colour everywhere, including enclosed holes.
    GlobalKey,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Prep {
    pub scale: f32,
    pub radius: f32,
    pub squircle: bool,
    pub bg_mode: BgRemoveMode,
    /// 0..1 colour distance that still counts as background.
    pub bg_tolerance: f32,
    /// 0..1 extra distance over which alpha ramps back to opaque.
    pub bg_feather: f32,
    /// 0..1 soft drop shadow, added after styling (see [`finish`]).
    pub shadow: f32,
    /// 0..1 recolour toward `tint_color`, keeping the icon's light and shade.
    pub tint: f32,
    pub tint_color: [u8; 3],
}

impl Default for Prep {
    fn default() -> Self {
        Prep { scale: 0.9, radius: 0.0, squircle: false, bg_mode: BgRemoveMode::Off, bg_tolerance: 0.08, bg_feather: 0.20, shadow: 0.0, tint: 0.0, tint_color: [10, 132, 255] }
    }
}

/// CatmullRom resize on premultiplied alpha: resizing straight alpha drags the hidden (often
/// black) colour of transparent pixels into the edges as a dark halo.
fn resize_premul(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let f = image::Rgba32FImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y).0.map(|c| c as f32 / 255.0);
        image::Rgba([p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]])
    });
    let r = imageops::resize(&f, w, h, imageops::FilterType::CatmullRom);
    RgbaImage::from_fn(w, h, |x, y| {
        let p = r.get_pixel(x, y).0;
        let a = p[3].clamp(0.0, 1.0); // CatmullRom overshoots
        let u = |c: f32| if a > 0.0 { ((c / a).clamp(0.0, 1.0) * 255.0).round() as u8 } else { 0 };
        image::Rgba([u(p[0]), u(p[1]), u(p[2]), (a * 255.0).round() as u8])
    })
}

/// Fit the source into the square work canvas, with optional background removal and corner mask.
pub fn preprocess(src: &RgbaImage, p: &Prep) -> RgbaImage {
    let n = WORK;
    if src.width() == 0 || src.height() == 0 {
        return RgbaImage::new(n, n);
    }
    let mut img = src.clone();
    remove_background(&mut img, p.bg_mode, p.bg_tolerance, p.bg_feather);
    let side = (n as f32 * p.scale.clamp(0.5, 1.0)).round();
    let k = side / img.width().max(img.height()) as f32;
    let (w, h) = (((img.width() as f32 * k).round() as u32).clamp(1, n), ((img.height() as f32 * k).round() as u32).clamp(1, n));
    let small = resize_premul(&img, w, h);
    let mut out = RgbaImage::new(n, n);
    let (x0, y0) = ((n - w) / 2, (n - h) / 2);
    imageops::overlay(&mut out, &small, x0 as i64, y0 as i64);
    if p.radius > 0.0 || p.squircle {
        let b = (x0 as f32 / n as f32, y0 as f32 / n as f32, (x0 + w) as f32 / n as f32, (y0 + h) as f32 / n as f32);
        for (x, y, px) in out.enumerate_pixels_mut() {
            let (u, v) = ((x as f32 + 0.5) / n as f32, (y as f32 + 0.5) / n as f32);
            let c = mask(u, v, b, p.radius.max(0.08) * (b.2 - b.0).min(b.3 - b.1) * 0.5, p.squircle, n as f32);
            px.0[3] = (px.0[3] as f32 * c) as u8;
        }
    }
    if p.tint > 0.0 {
        let t = c3(p.tint_color);
        for px in out.pixels_mut() {
            let c = c3([px.0[0], px.0[1], px.0[2]]);
            let l = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
            let target = [(t[0] * l * 1.8).min(1.0), (t[1] * l * 1.8).min(1.0), (t[2] * l * 1.8).min(1.0)];
            let m = mix(c, target, p.tint.clamp(0.0, 1.0));
            px.0[..3].copy_from_slice(&[(m[0] * 255.0) as u8, (m[1] * 255.0) as u8, (m[2] * 255.0) as u8]);
        }
    }
    out
}

/// Last touch after styling: the soft drop shadow (kept out of the stylizer so styles don't trace it).
pub fn finish(img: &RgbaImage, p: &Prep) -> RgbaImage {
    if p.shadow <= 0.0 {
        return img.clone();
    }
    let (w, h) = img.dimensions();
    let off = (h as f32 * 0.03).round() as u32;
    let blur = w as f32 * 0.025;
    // room the shadow needs under the icon: its offset plus the blur's reach
    let room = off + (blur * 2.0).ceil() as u32;
    let bottom = (0..h).rev().find(|&y| (0..w).any(|x| img.get_pixel(x, y).0[3] > 8));
    let inset;
    let img = match bottom {
        // content reaches into that room: shrink it a little around the centre so the shadow isn't cut off
        Some(b) if b + room >= h && h > 2 * room => {
            let k = (h - 2 * room) as f32 / h as f32;
            let (sw, shh) = (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1));
            let small = imageops::resize(img, sw, shh, imageops::FilterType::Lanczos3);
            let mut c = RgbaImage::new(w, h);
            imageops::overlay(&mut c, &small, ((w - sw) / 2) as i64, ((h - shh) / 2) as i64);
            inset = c;
            &inset
        }
        _ => img,
    };
    let mut sh = RgbaImage::new(w, h);
    for (x, y, px) in img.enumerate_pixels() {
        if y + off < h {
            sh.put_pixel(x, y + off, image::Rgba([0, 0, 0, (px.0[3] as f32 * p.shadow.clamp(0.0, 1.0) * 0.75) as u8]));
        }
    }
    let mut out = imageops::fast_blur(&sh, blur);
    imageops::overlay(&mut out, img, 0, 0);
    out
}

/// Clear the background matching the corner colour. Alpha follows
/// `smoothstep(tol, tol + feather, dist)` (dist = RGB L1 distance / 765), so anti-aliased edges
/// fade out instead of snapping at a hard cutoff.
pub fn remove_background(img: &mut RgbaImage, mode: BgRemoveMode, tol: f32, feather: f32) {
    let (w, h) = (img.width() as i64, img.height() as i64);
    if mode == BgRemoveMode::Off || w == 0 || h == 0 {
        return;
    }
    let (tol, feather) = (tol.clamp(0.0, 1.0), feather.clamp(0.0, 1.0));
    let keep = |c: [u8; 4], k: [u8; 4]| {
        let d = (0..3).map(|i| (c[i] as i32 - k[i] as i32).abs()).sum::<i32>() as f32 / 765.0;
        if feather <= 0.0 {
            (d > tol) as u8 as f32
        } else {
            smooth(tol, tol + feather, d)
        }
    };
    let corners = [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)];
    let mut fac = vec![1.0f32; (w * h) as usize];
    if mode == BgRemoveMode::GlobalKey {
        let mut keys: Vec<[u8; 4]> = corners.iter().map(|&(x, y)| img.get_pixel(x as u32, y as u32).0).filter(|c| c[3] >= 128).collect();
        if corners.iter().all(|&(x, y)| img.get_pixel(x as u32, y as u32).0[3] < 16) {
            // already cut out (a rounded app card): key the dominant colour around the icon's
            // bounding box instead, which is the card fill
            keys = perimeter_key(img).into_iter().collect();
        }
        if keys.is_empty() {
            return;
        }
        let k = [0, 1, 2, 3].map(|i| (keys.iter().map(|c| c[i] as u32).sum::<u32>() / keys.len() as u32) as u8);
        for (f, p) in fac.iter_mut().zip(img.pixels()) {
            *f = keep(p.0, k);
        }
    } else {
        if strip_card(img) {
            return;
        }
        let mut seen = vec![false; (w * h) as usize];
        for (cx, cy) in corners {
            let refc = img.get_pixel(cx as u32, cy as u32).0;
            if refc[3] < 128 {
                continue;
            }
            let mut stack = vec![(cx, cy)];
            while let Some((x, y)) = stack.pop() {
                if x < 0 || y < 0 || x >= w || y >= h || seen[(y * w + x) as usize] {
                    continue;
                }
                let c = img.get_pixel(x as u32, y as u32).0;
                let a = keep(c, refc);
                if a >= 1.0 || c[3] < 8 {
                    continue;
                }
                let i = (y * w + x) as usize;
                seen[i] = true;
                fac[i] = fac[i].min(a);
                stack.extend([(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]);
            }
        }
    }
    for (p, f) in img.pixels_mut().zip(&fac) {
        p.0[3] = (p.0[3] as f32 * f).round() as u8;
    }
}

/// The most common opaque colour on the rim of the visible pixels' bounding box (L1 within 30
/// counts as the same colour), or None when nothing on that rim is opaque.
fn perimeter_key(img: &RgbaImage) -> Option<[u8; 4]> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if p.0[3] >= 128 {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
    }
    if x0 > x1 {
        return None;
    }
    let ring: Vec<[u8; 4]> = (x0..=x1).flat_map(|x| [(x, y0), (x, y1)]).chain((y0..=y1).flat_map(|y| [(x0, y), (x1, y)])).map(|(x, y)| img.get_pixel(x, y).0).filter(|c| c[3] >= 128).collect();
    let close = |a: [u8; 4], b: [u8; 4]| (0..3).map(|i| (a[i] as i32 - b[i] as i32).abs()).sum::<i32>() <= 30;
    ring.iter().copied().max_by_key(|&c| ring.iter().filter(|&&o| close(o, c)).count())
}

/// If the icon is already cut out (transparent corners) but sits on a solid card (rounded tile,
/// maybe with a rim or a soft drop shadow), clear the card and keep only the glyph. True if it did.
pub fn strip_card(img: &mut RgbaImage) -> bool {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 || [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)].iter().any(|&(x, y)| img.get_pixel(x, y).0[3] >= 128) {
        return false;
    }
    let backdrop = strip_backdrop(img);
    let Some(card) = card_mask(img) else {
        if backdrop {
            let keep: Vec<bool> = img.pixels().map(|p| p.0[3] >= 128).collect();
            feather(img, &keep);
        }
        return backdrop;
    };
    unblend_edges(img, &card);
    let keep: Vec<bool> = img.pixels().zip(&card).map(|(p, c)| !*c && p.0[3] >= 128).collect();
    feather(img, &keep);
    true
}

/// A full-bleed square backdrop behind the real tile (a black square around a rimmed card): clear
/// it when it is one solid colour. Flat pixels within a tight tolerance only, flooded from the
/// outer edge, so it stops at the tile's bevel. True if it cleared one.
fn strip_backdrop(img: &mut RgbaImage) -> bool {
    let (w, h) = (img.width() as i64, img.height() as i64);
    let px = |img: &RgbaImage, x: i64, y: i64| img.get_pixel(x as u32, y as u32).0;
    let diff = |a: [u8; 4], b: [u8; 4]| -> i32 { (0..3).map(|i| (a[i] as i32 - b[i] as i32).abs()).sum() };
    let (mut x0, mut y0, mut x1, mut y1, mut cnt) = (w, h, -1, -1, 0i64);
    for (x, y, p) in img.enumerate_pixels() {
        if p.0[3] >= 128 {
            let (x, y) = (x as i64, y as i64);
            (x0, y0, x1, y1, cnt) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y), cnt + 1);
        }
    }
    // only a sharp-cornered square fills its box; a rounded card, a folder or a free shape is the icon
    let aspect = (x1 - x0 + 1) as f32 / (y1 - y0 + 1).max(1) as f32;
    if x1 < x0 || !(0.9..=1.11).contains(&aspect) || (cnt as f32) < 0.985 * ((x1 - x0 + 1) * (y1 - y0 + 1)) as f32 {
        return false;
    }
    if x1 - x0 < 16 || y1 - y0 < 16 {
        return false;
    }
    // sample 2px in: the outermost row is often a lighter/darker resampling or antialias line
    let (ix0, iy0, ix1, iy1) = (x0 + 2, y0 + 2, x1 - 2, y1 - 2);
    let edge = |x: i64, y: i64| x == ix0 || y == iy0 || x == ix1 || y == iy1;
    let ring: Vec<[u8; 4]> = (ix0..=ix1).flat_map(|x| [(x, iy0), (x, iy1)]).chain((iy0..=iy1).flat_map(|y| [(ix0, y), (ix1, y)])).map(|(x, y)| px(img, x, y)).collect();
    let fc = *ring.iter().max_by_key(|&&c| ring.iter().filter(|&&o| diff(o, c) <= 24).count()).unwrap();
    if ring.iter().filter(|&&c| diff(c, fc) <= 24).count() * 10 < ring.len() * 9 {
        return false; // the outer ring isn't one solid colour
    }
    let flat = |x: i64, y: i64| {
        let c = px(img, x, y);
        [(2, 0), (-2, 0), (0, 2), (0, -2)].iter().all(|(dx, dy)| {
            let (nx, ny) = (x + dx, y + dy);
            nx < x0 || ny < y0 || nx > x1 || ny > y1 || diff(px(img, nx, ny), c) <= 24
        })
    };
    let mut gone = vec![false; (w * h) as usize];
    let mut stack: Vec<(i64, i64)> = (ix0..=ix1).flat_map(|x| (iy0..=iy1).map(move |y| (x, y))).filter(|&(x, y)| edge(x, y) && diff(px(img, x, y), fc) <= 24).collect();
    while let Some((x, y)) = stack.pop() {
        if std::mem::replace(&mut gone[(y * w + x) as usize], true) {
            continue;
        }
        for (nx, ny) in [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)] {
            if nx >= ix0 && ny >= iy0 && nx <= ix1 && ny <= iy1 && !gone[(ny * w + nx) as usize] && diff(px(img, nx, ny), fc) <= 24 && flat(nx, ny) {
                stack.push((nx, ny));
            }
        }
    }
    // and the outer 2px frame itself, which the flood skipped
    for y in y0..=y1 {
        for x in x0..=x1 {
            if (x < ix0 || y < iy0 || x > ix1 || y > iy1) && px(img, x, y)[3] >= 128 {
                gone[(y * w + x) as usize] = true;
            }
        }
    }
    let n = gone.iter().filter(|&&g| g).count() as i64;
    if n * 20 < cnt || n * 10 > cnt * 9 {
        return false; // a thin border, or nothing but backdrop (that would be the icon)
    }
    for (p, &g) in img.pixels_mut().zip(&gone) {
        if g {
            p.0[3] = 0;
        }
    }
    true
}

/// Clean cut-out edges: drop specks, then rebuild alpha from the kept mask with a ~1.5px ramp
/// (a slightly blurred mask, re-sharpened), so stair-steps and notches left by the cut read as
/// smooth antialiasing. Pixels that become partly visible take their colour from kept neighbours.
fn feather(img: &mut RgbaImage, keep: &[bool]) {
    let n = img.width() as usize;
    let h = img.height() as usize;
    if n != h {
        return;
    }
    let mut keep = keep.to_vec();
    // speck cleanup: kept islands smaller than ~0.03% of the canvas
    let min = (n * n / 3000).max(4);
    drop_islands(&mut keep, n, false, |m| m.len() >= min);
    let m: Vec<f32> = keep.iter().map(|&k| if k { 1.0 } else { 0.0 }).collect();
    let b = blur(&m, n, 1);
    let src = img.clone();
    for y in 0..n {
        for x in 0..n {
            let i = y * n + x;
            let ramp = ((b[i] - 0.5) / 0.6 + 0.5).clamp(0.0, 1.0);
            let p = img.get_pixel_mut(x as u32, y as u32);
            if keep[i] {
                p.0[3] = (src.get_pixel(x as u32, y as u32).0[3] as f32 * ramp) as u8;
            } else if ramp > 0.0 {
                // outside the mask but inside the ramp: borrow the colour of kept neighbours
                let mut acc = [0u32; 3];
                let mut k = 0;
                for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1), (-1, 1), (1, -1)] {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx >= 0 && ny >= 0 && (nx as usize) < n && (ny as usize) < n && keep[ny as usize * n + nx as usize] {
                        let c = src.get_pixel(nx as u32, ny as u32).0;
                        (0..3).for_each(|j| acc[j] += c[j] as u32);
                        k += 1;
                    }
                }
                match std::num::NonZeroU32::new(k) {
                    Some(k) => p.0 = [(acc[0] / k) as u8, (acc[1] / k) as u8, (acc[2] / k) as u8, (ramp * 255.0) as u8],
                    None => p.0[3] = 0,
                }
            } else {
                p.0[3] = 0;
            }
        }
    }
}

/// Clear every island of `m` (4-connected, or 8-connected with `diag`) for which `keep` says no.
fn drop_islands(m: &mut [bool], n: usize, diag: bool, keep: impl Fn(&[usize]) -> bool) {
    let mut seen = vec![false; m.len()];
    for start in 0..m.len() {
        if !m[start] || seen[start] {
            continue;
        }
        let (mut stack, mut members) = (vec![start], Vec::new());
        seen[start] = true;
        while let Some(i) = stack.pop() {
            members.push(i);
            let (x, y) = ((i % n) as i64, (i / n) as i64);
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (-1, -1), (1, -1), (-1, 1)].into_iter().take(if diag { 8 } else { 4 }) {
                let (nx, ny) = (x + dx, y + dy);
                if nx >= 0 && ny >= 0 && (nx as usize) < n && (ny as usize) < n {
                    let j = ny as usize * n + nx as usize;
                    if m[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        if !keep(&members) {
            members.into_iter().for_each(|i| m[i] = false);
        }
    }
}

/// Pull the card colour out of the glyph's antialiased edge: each kept pixel touching the card is
/// `a·glyph + (1−a)·card`, so take the glyph colour from nearby interior pixels and solve for `a`.
/// Without this a dark card leaves a grey fringe around the cut-out glyph.
fn unblend_edges(img: &mut RgbaImage, card: &[bool]) {
    let (w, h) = (img.width() as i64, img.height() as i64);
    let src = img.clone();
    let at = |x: i64, y: i64| src.get_pixel(x as u32, y as u32).0;
    let inb = |x: i64, y: i64| x >= 0 && y >= 0 && x < w && y < h;
    let touches = |x: i64, y: i64| (-1..=1).any(|dy| (-1..=1).any(|dx| inb(x + dx, y + dy) && card[((y + dy) * w + x + dx) as usize]));
    let avg = |pts: &[[u8; 4]]| -> [f32; 3] {
        let n = pts.len().max(1) as f32;
        [0, 1, 2].map(|c| pts.iter().map(|p| p[c] as f32).sum::<f32>() / n)
    };
    for y in 0..h {
        for x in 0..w {
            if card[(y * w + x) as usize] || at(x, y)[3] == 0 || !touches(x, y) {
                continue;
            }
            let (mut bg, mut fg) = (Vec::new(), Vec::new());
            for dy in -2..=2 {
                for dx in -2..=2 {
                    let (nx, ny) = (x + dx, y + dy);
                    if !inb(nx, ny) {
                        continue;
                    }
                    let c = at(nx, ny);
                    if card[(ny * w + nx) as usize] {
                        if c[3] >= 250 {
                            bg.push(c);
                        }
                    } else if c[3] >= 250 && !touches(nx, ny) {
                        fg.push(c);
                    }
                }
            }
            let c = at(x, y);
            let px = img.get_pixel_mut(x as u32, y as u32);
            if fg.is_empty() || bg.is_empty() {
                px.0[3] = (c[3] as f32 * 0.6) as u8; // nothing to solve against: just soften
                continue;
            }
            let (b, g) = (avg(&bg), avg(&fg));
            let (num, den) = (0..3).fold((0.0, 0.0), |(n, d), i| (n + (c[i] as f32 - b[i]) * (g[i] - b[i]), d + (g[i] - b[i]).powi(2)));
            let a = if den < 1.0 { 1.0 } else { (num / den).clamp(0.0, 1.0) };
            px.0 = [g[0] as u8, g[1] as u8, g[2] as u8, (c[3] as f32 * a) as u8];
        }
    }
}

/// For icons on a uniform card (e.g. a rounded tile with a coloured rim, transparent outside):
/// the card fill plus its rim, so only the glyph on it survives. None when the area just inside
/// the frame isn't one dominant colour (gradients, photos, plain shapes) or the card is all there is.
fn card_mask(img: &RgbaImage) -> Option<Vec<bool>> {
    let (w, h) = (img.width() as i64, img.height() as i64);
    let px = |x: i64, y: i64| img.get_pixel(x as u32, y as u32).0;
    let diff = |a: [u8; 4], b: [u8; 4]| -> i32 { (0..3).map(|i| (a[i] as i32 - b[i] as i32).abs()).sum() };
    let n = w.min(h);
    // an app card is a near-square tile that fills its bounding box (rounded square / squircle);
    // a folder, a disc or a free-form symbol is the icon itself, not a background to strip
    let (mut x0, mut y0, mut x1, mut y1, mut cnt) = (w, h, 0, 0, 0i64);
    for (x, y, p) in img.enumerate_pixels() {
        if p.0[3] >= 128 {
            let (x, y) = (x as i64, y as i64);
            (x0, y0, x1, y1, cnt) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y), cnt + 1);
        }
    }
    let (bw, bh) = ((x1 - x0 + 1).max(1), (y1 - y0 + 1).max(1));
    let aspect = bw as f32 / bh as f32;
    if !(0.9..=1.11).contains(&aspect) || (cnt as f32) < 0.85 * (bw * bh) as f32 || bw < n / 3 {
        return None;
    }
    let reach = (n as f32 * 0.16) as i64; // how deep a rim may be
                                          // walk inward from each edge: past any soft drop shadow (alpha < 250) and the antialiased
                                          // outline, and past one colour change (a rim)
    let mut samples: Vec<((i64, i64), [u8; 4], i64)> = Vec::new();
    let mut firsts: Vec<[u8; 4]> = Vec::new();
    for t in [0.3, 0.5, 0.7] {
        let (ty, tx) = ((h as f32 * t) as i64, (w as f32 * t) as i64);
        for (x0, y0, dx, dy) in [(0, ty, 1, 0), (w - 1, ty, -1, 0), (tx, 0, 0, 1), (tx, h - 1, 0, -1)] {
            let at = |k: i64| (x0 + dx * k, y0 + dy * k);
            let Some(e) = (0..n / 2).find(|&k| px(at(k).0, at(k).1)[3] >= 250) else { continue };
            let k0 = e + 1;
            let first = px(at(k0).0, at(k0).1);
            // the outer layer's body, a little in from its antialiased/bevelled outer edge
            let kb = (k0 + (n as f32 * 0.025) as i64).min(n / 2);
            firsts.push(px(at(kb).0, at(kb).1));
            let mut k = k0;
            while k < e + reach && diff(px(at(k).0, at(k).1), first) <= 48 {
                k += 1;
            }
            let pick = if k < e + reach { (k + 2).min(n / 2) } else { k0 };
            let (sx, sy) = at(pick);
            samples.push(((sx, sy), px(sx, sy), pick - e + 1));
        }
    }
    if samples.len() < 8 {
        return None;
    }
    // a card's outer layer is one colour all the way round; a metal frame (dark sides, bright top
    // and bottom) or another multi-tone rim is part of the icon, not a background to strip
    if firsts.iter().map(|&c| firsts.iter().filter(|&&o| diff(o, c) <= 60).count()).max().unwrap_or(0) * 4 < firsts.len() * 3 {
        return None;
    }
    // the card colour: the biggest cluster of samples (a median would drift toward the glyph)
    let near = |a: [u8; 4]| samples.iter().filter(|s| diff(s.1, a) <= 60).count();
    let best = samples.iter().max_by_key(|s| near(s.1))?.1;
    let matched: Vec<_> = samples.iter().filter(|s| diff(s.1, best) <= 60).collect();
    let mut med = [0u8; 4];
    for (c, m) in med.iter_mut().enumerate().take(3) {
        *m = (matched.iter().map(|s| s.1[c] as u32).sum::<u32>() / matched.len() as u32) as u8;
    }
    // a majority: the glyph itself may run into the frame on one side (VS Code's ribbon)
    if matched.len() * 2 < samples.len() {
        return None; // no single dominant fill just inside the frame
    }
    // rim depth: the typical one (a ray can pass through the glyph and land on card colour again
    // deep inside, as with VS Code's ribbon, so not the max), capped
    let mut depths: Vec<i64> = matched.iter().map(|s| s.2).collect();
    depths.sort_unstable();
    let rim = depths[depths.len() / 2].clamp(2, (n as f32 * 0.08) as i64);
    // the card colour everywhere, not just connected to the edge: grid lines or the glyph can split
    // the card into cells, and letter counters (the hole in an "A") show the card too
    // a card is flat fill: where the colour swings within 2px it's shading (a metal bevel, a
    // multi-tone rim), which belongs to the icon even when its dark side matches the card colour
    let flat: Vec<bool> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let c = px(x, y);
            [(2, 0), (-2, 0), (0, 2), (0, -2), (2, 2), (-2, -2), (2, -2), (-2, 2)].iter().all(|(dx, dy)| {
                let (nx, ny) = (x + dx, y + dy);
                nx < 0 || ny < 0 || nx >= w || ny >= h || px(nx, ny)[3] < 128 || diff(px(nx, ny), c) <= 24
            })
        })
        .collect();
    let card_px = |c: [u8; 4]| c[3] >= 128 && diff(c, med) <= 60;
    // seeds sit close to the fill colour: a dark metal side within 60 of a dark card is still metal
    let mut card: Vec<bool> = img.pixels().zip(&flat).map(|(p, &f)| f && p.0[3] >= 128 && diff(p.0, med) <= 36).collect();
    // then follow a gradient card (lighter at the top) in small steps, never across a hard edge
    let mut stack: Vec<(i64, i64)> = (0..w * h).filter(|&i| card[i as usize]).map(|i| (i % w, i / w)).collect();
    while let Some((x, y)) = stack.pop() {
        let c = px(x, y);
        for (nx, ny) in [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)] {
            if nx < 0 || ny < 0 || nx >= w || ny >= h || card[(ny * w + nx) as usize] {
                continue;
            }
            let d = px(nx, ny);
            if flat[(ny * w + nx) as usize] && d[3] >= 128 && diff(d, c) <= 9 && diff(d, med) <= 120 {
                card[(ny * w + nx) as usize] = true;
                stack.push((nx, ny));
            }
        }
    }
    // the card's own antialiased edge against the glyph isn't flat: take card-coloured pixels up to
    // 2px from the flat fill (a bevel deeper than that stays)
    for _ in 0..2 {
        let grown: Vec<usize> = (0..w * h)
            .filter(|&i| !card[i as usize] && card_px(px(i % w, i / w)))
            .filter(|&i| {
                [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|(dx, dy)| {
                    let (nx, ny) = (i % w + dx, i / w + dy);
                    nx >= 0 && ny >= 0 && nx < w && ny < h && card[(ny * w + nx) as usize]
                })
            })
            .map(|i| i as usize)
            .collect();
        grown.into_iter().for_each(|i| card[i] = true);
    }
    let opaque = img.pixels().filter(|p| p.0[3] >= 128).count();
    let area = card.iter().filter(|&&c| c).count();
    if area * 4 < opaque || area * 100 > opaque * 97 {
        return None; // not really a card, or nothing but the card (would erase the icon)
    }
    // the rim / outline / drop shadow between the outside and the card: reachable from the
    // transparent outside through non-card pixels within `rim` fully opaque steps
    let mut depth = vec![i64::MAX; (w * h) as usize];
    let mut q = std::collections::VecDeque::new();
    for y in 0..h {
        for x in 0..w {
            if (x == 0 || y == 0 || x == w - 1 || y == h - 1) && px(x, y)[3] < 128 {
                depth[(y * w + x) as usize] = 0;
                q.push_back((x, y));
            }
        }
    }
    while let Some((x, y)) = q.pop_front() {
        let d = depth[(y * w + x) as usize];
        for (nx, ny) in [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)] {
            if nx < 0 || ny < 0 || nx >= w || ny >= h {
                continue;
            }
            let i = (ny * w + nx) as usize;
            if card[i] {
                continue;
            }
            let nd = d + i64::from(px(nx, ny)[3] >= 250);
            if nd <= rim && nd < depth[i] {
                depth[i] = nd;
                q.push_back((nx, ny));
            }
        }
    }
    for (i, d) in depth.iter().enumerate() {
        if *d != i64::MAX {
            card[i] = true;
        }
    }
    // thin decorations printed on the card (grid lines, hairlines) go too: a morphological opening
    // of what's left keeps glyph strokes wider than 2r+1 px and drops anything thinner (r stays at
    // ~1px at 256 so a narrow metal bevel isn't mistaken for a hairline)
    let r = (n / 256).max(1);
    let keep: Vec<bool> = (0..(w * h) as usize).map(|i| !card[i] && img.as_raw()[i * 4 + 3] >= 128).collect();
    let all_in = |m: &[bool], x: i64, y: i64, want: bool| {
        (-r..=r).all(|dy| {
            (-r..=r).all(|dx| {
                let (nx, ny) = (x + dx, y + dy);
                let v = nx >= 0 && ny >= 0 && nx < w && ny < h && m[(ny * w + nx) as usize];
                v == want
            })
        })
    };
    let core: Vec<bool> = (0..w * h).map(|i| keep[i as usize] && all_in(&keep, i % w, i / w, true)).collect();
    for i in 0..w * h {
        if keep[i as usize] && all_in(&core, i % w, i / w, false) {
            card[i as usize] = true;
        }
    }
    // something real must remain (a flat tile with nothing on it is the icon)
    let left = img.pixels().zip(&card).filter(|(p, c)| !**c && p.0[3] >= 128).count();
    if (left as f32) < 0.03 * cnt as f32 {
        return None;
    }
    Some(card)
}

/// Coverage of a rounded-rect or squircle (superellipse) inside box `b`, all in unit coords.
fn mask(u: f32, v: f32, b: (f32, f32, f32, f32), r: f32, squircle: bool, n: f32) -> f32 {
    if squircle {
        let (cx, cy, hx, hy) = ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0, (b.2 - b.0) / 2.0, (b.3 - b.1) / 2.0);
        let (dx, dy) = (((u - cx) / hx).abs(), ((v - cy) / hy).abs());
        let d = (dx.powi(5) + dy.powi(5)).powf(0.2) - 1.0;
        (0.5 - d * hx.min(hy) * n).clamp(0.0, 1.0)
    } else {
        (0.5 - sd_rrect(u, v, b, r) * n).clamp(0.0, 1.0)
    }
}

// ------------------------------------------------------------------ colour + canvas helpers

type C3 = [f32; 3];

fn c3(c: [u8; 3]) -> C3 {
    [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]
}

fn mix(a: C3, b: C3, t: f32) -> C3 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Binary dilate (grow = true) or erode with a square of radius r.
fn morph(m: &[bool], n: usize, r: i64, grow: bool) -> Vec<bool> {
    let get = |x: i64, y: i64| if x < 0 || y < 0 || x >= n as i64 || y >= n as i64 { !grow } else { m[y as usize * n + x as usize] };
    (0..n * n)
        .map(|i| {
            let (x, y) = ((i % n) as i64, (i / n) as i64);
            let mut any = false;
            let mut all = true;
            for dy in -r..=r {
                for dx in -r..=r {
                    let v = get(x + dx, y + dy);
                    any |= v;
                    all &= v;
                }
            }
            if grow {
                any
            } else {
                all
            }
        })
        .collect()
}

fn scale3(a: C3, k: f32) -> C3 {
    [(a[0] * k).min(1.0), (a[1] * k).min(1.0), (a[2] * k).min(1.0)]
}

fn to_hsl(c: C3) -> (f32, f32, f32) {
    let (mx, mn) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    let l = (mx + mn) / 2.0;
    if mx == mn {
        return (0.0, 0.0, l);
    }
    let d = mx - mn;
    let s = if l > 0.5 { d / (2.0 - mx - mn) } else { d / (mx + mn) };
    let h = if mx == c[0] {
        (c[1] - c[2]) / d + if c[1] < c[2] { 6.0 } else { 0.0 }
    } else if mx == c[1] {
        (c[2] - c[0]) / d + 2.0
    } else {
        (c[0] - c[1]) / d + 4.0
    };
    (h * 60.0, s, l)
}

fn from_hsl(h: f32, s: f32, l: f32) -> C3 {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    [r + m, g + m, b + m]
}

fn hue(c: C3, deg: f32, sat: f32, light: f32) -> C3 {
    let (h, _, _) = to_hsl(c);
    from_hsl(h + deg, sat, light)
}

fn hash(x: u32) -> f32 {
    let mut h = x.wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    (h & 0xFFFF) as f32 / 65535.0
}

/// Prompt words nudge colour and variation for the offline shader.
fn tweak(accent: [u8; 3], prompt: &str, seed: u32) -> (C3, u32) {
    let p = prompt.to_lowercase();
    let (mut h, mut s, mut l) = to_hsl(c3(accent));
    let has = |w: &[&str]| w.iter().any(|k| p.contains(k));
    if has(&["warm", "sunset", "fire", "orange"]) {
        h = 22.0;
    }
    if has(&["cool", "ocean", "ice", "blue"]) {
        h = 205.0;
    }
    if has(&["forest", "green", "nature"]) {
        h = 135.0;
    }
    if has(&["pink", "rose", "candy"]) {
        h = 330.0;
    }
    if has(&["neon", "vivid", "bold"]) {
        s = 1.0;
        l = l.clamp(0.5, 0.6);
    }
    if has(&["pastel", "soft"]) {
        s *= 0.6;
        l = 0.78;
    }
    if has(&["dark", "night", "midnight"]) {
        l *= 0.6;
    }
    let ph = p.bytes().fold(seed, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    (from_hsl(h, s, l), ph)
}

/// Premultiplied RGBA float canvas.
struct Canvas {
    n: usize,
    px: Vec<[f32; 4]>,
}

impl Canvas {
    fn new(n: usize) -> Canvas {
        Canvas { n, px: vec![[0.0; 4]; n * n] }
    }
    fn over(&mut self, i: usize, c: C3, a: f32) {
        let a = a.clamp(0.0, 1.0);
        let p = &mut self.px[i];
        for k in 0..3 {
            p[k] = c[k] * a + p[k] * (1.0 - a);
        }
        p[3] = a + p[3] * (1.0 - a);
    }
    /// Blurred copy of the canvas (premultiplied channels), for frosted-glass backdrops.
    fn blurred(&self, r: usize) -> Vec<[f32; 4]> {
        let ch: Vec<Vec<f32>> = (0..4).map(|c| blur(&self.px.iter().map(|p| p[c]).collect::<Vec<_>>(), self.n, r)).collect();
        (0..self.px.len()).map(|i| [ch[0][i], ch[1][i], ch[2][i], ch[3][i]]).collect()
    }
    fn image(&self) -> RgbaImage {
        let mut out = RgbaImage::new(self.n as u32, self.n as u32);
        for (o, p) in out.pixels_mut().zip(&self.px) {
            let a = p[3].max(1e-6);
            let f = |v: f32| ((v / a).clamp(0.0, 1.0) * 255.0).round() as u8;
            o.0 = [f(p[0]), f(p[1]), f(p[2]), (p[3].clamp(0.0, 1.0) * 255.0).round() as u8];
        }
        out
    }
}

fn alpha(img: &RgbaImage) -> Vec<f32> {
    img.pixels().map(|p| p.0[3] as f32 / 255.0).collect()
}

/// Alpha-weighted mean colour and luminance of the visible pixels (black, 0 when empty).
fn mean_color(img: &RgbaImage) -> (C3, f32) {
    let (mut acc, mut w) = ([0.0f32; 3], 0.0f32);
    for p in img.pixels() {
        let a = p.0[3] as f32 / 255.0;
        (0..3).for_each(|k| acc[k] += p.0[k] as f32 / 255.0 * a);
        w += a;
    }
    let c = acc.map(|v| v / w.max(1e-6));
    (c, 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2])
}

/// Three-pass box blur of a single channel (close to a gaussian).
fn blur(v: &[f32], n: usize, r: usize) -> Vec<f32> {
    if r == 0 {
        return v.to_vec();
    }
    let mut a = v.to_vec();
    let (mut line, mut pre) = (vec![0.0; n], vec![0.0; n + 1]);
    for _ in 0..3 {
        for pass in 0..2 {
            for l in 0..n {
                let idx = |k: usize| if pass == 0 { l * n + k } else { k * n + l };
                for k in 0..n {
                    pre[k + 1] = pre[k] + a[idx(k)];
                }
                for (k, out) in line.iter_mut().enumerate() {
                    let (lo, hi) = (k.saturating_sub(r), (k + r + 1).min(n));
                    *out = (pre[hi] - pre[lo]) / (hi - lo) as f32;
                }
                for (k, val) in line.iter().enumerate() {
                    a[idx(k)] = *val;
                }
            }
        }
    }
    a
}

fn shifted(v: &[f32], n: usize, dx: i32, dy: i32) -> impl Fn(usize, usize) -> f32 + '_ {
    move |x, y| {
        let (sx, sy) = (x as i32 - dx, y as i32 - dy);
        if sx < 0 || sy < 0 || sx >= n as i32 || sy >= n as i32 {
            0.0
        } else {
            v[sy as usize * n + sx as usize]
        }
    }
}

/// Scale the symbol by its visible extent (alpha bounding box) so its larger side spans `frac` of
/// the canvas, centred: a stripped card glyph and a full-bleed icon end up the same size.
fn place_fit(src: &RgbaImage, frac: f32) -> RgbaImage {
    let n = src.width();
    let (mut x0, mut y0, mut x1, mut y1) = (n, n, 0, 0);
    for (x, y, p) in src.enumerate_pixels() {
        if p.0[3] > 24 {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return src.clone();
    }
    let (bw, bh) = (x1 - x0 + 1, y1 - y0 + 1);
    let k = n as f32 * frac / bw.max(bh) as f32;
    let (tw, th) = (((bw as f32 * k) as u32).max(1), ((bh as f32 * k) as u32).max(1));
    let crop = imageops::crop_imm(src, x0, y0, bw, bh).to_image();
    let small = resize_premul(&crop, tw, th);
    let mut out = RgbaImage::new(n, n);
    imageops::overlay(&mut out, &small, ((n as i64 - tw as i64) / 2).max(0), ((n as i64 - th as i64) / 2).max(0));
    out
}

fn tile_cov(n: usize, inset: f32, r: f32) -> Vec<f32> {
    let nf = n as f32;
    (0..n * n)
        .map(|i| {
            let (u, v) = (((i % n) as f32 + 0.5) / nf, ((i / n) as f32 + 0.5) / nf);
            (0.5 - sd_rrect(u, v, (inset, inset, 1.0 - inset, 1.0 - inset), r) * nf).clamp(0.0, 1.0)
        })
        .collect()
}

/// Light on the subject's top-left edges, shade on its bottom-right ones (o = edge width in px).
fn edge_light(cv: &mut Canvas, a: &[f32], n: usize, o: i32, light: f32, dark: f32) {
    let at = |x: i32, y: i32| if x < 0 || y < 0 || x >= n as i32 || y >= n as i32 { 0.0 } else { a[y as usize * n + x as usize] };
    for y in 0..n as i32 {
        for x in 0..n as i32 {
            let here = at(x, y);
            if here <= 0.0 {
                continue;
            }
            let i = y as usize * n + x as usize;
            let tl = (here - at(x - o, y - o).min(at(x, y - o)).min(at(x - o, y))).max(0.0);
            let br = (here - at(x + o, y + o).min(at(x, y + o)).min(at(x + o, y))).max(0.0);
            cv.over(i, [1.0; 3], tl * light);
            cv.over(i, [0.0; 3], br * dark);
        }
    }
}

fn drop_shadow(cv: &mut Canvas, a: &[f32], dy: i32, r: usize, op: f32) {
    let n = cv.n;
    let b = blur(a, n, r);
    let g = shifted(&b, n, 0, dy);
    for y in 0..n {
        for x in 0..n {
            cv.over(y * n + x, [0.0; 3], g(x, y) * op);
        }
    }
}

// ------------------------------------------------------------------ the five styles

/// The symbol to style: app icons that arrive on their own card (VS Code, Photoshop...) lose the
/// card first, so the style's tile replaces it instead of nesting a box inside a box.
fn subject(src: &RgbaImage) -> RgbaImage {
    let mut s = src.clone();
    strip_card(&mut s);
    s
}

fn glass(src: &RgbaImage, acc: C3, s: f32, seed: u32, mono: bool) -> RgbaImage {
    let n = src.width() as usize;
    let nf = n as f32;
    let icon = place_fit(&subject(src), 0.58);
    let a = alpha(&icon);
    // light glyphs (a white "Ps", a cloud) get a darker plate and a dimmer light pool behind them
    let dk = smooth(0.45, 0.8, mean_color(&icon).1);
    let mut cv = Canvas::new(n);
    // deep obsidian-sapphire glass (#0B192C for the default accent) with a luminous sapphire rim
    let (h0, _, _) = to_hsl(acc);
    let base = from_hsl(h0, 0.6, 0.11 * (1.0 - 0.45 * dk));
    let rim1 = hue(acc, -14.0, 0.92, 0.6); // #38BDF8-ish, top-left
    let rim2 = acc; // #0A84FF, bottom-right
    let core = hue(acc, -6.0 + hash(seed) * 6.0, 0.95, 0.5);
    let half = 0.45;
    let sq = |u: f32, v: f32| ((((u - 0.5) / half).abs().powi(5) + ((v - 0.5) / half).abs().powi(5)).powf(0.2) - 1.0) * half * nf;
    let uv = |i: usize| (((i % n) as f32 + 0.5) / nf, ((i / n) as f32 + 0.5) / nf);
    let tile: Vec<f32> = (0..n * n)
        .map(|i| {
            let (u, v) = uv(i);
            (0.5 - sq(u, v)).clamp(0.0, 1.0)
        })
        .collect();
    // soft outer halo of the rim light
    let halo = blur(&tile, n, (nf * 0.03) as usize + 1);
    for i in 0..n * n {
        let (u, v) = uv(i);
        cv.over(i, mix(rim1, rim2, (u + v) / 2.0), (halo[i] - tile[i]).max(0.0) * 0.55 * s);
    }
    for i in 0..n * n {
        if tile[i] <= 0.0 {
            continue;
        }
        let (u, v) = uv(i);
        // translucent body: a touch lighter top-left, sapphire light pooling behind the symbol
        let mut c = mix(base, mix(base, rim1, 0.35), (1.0 - (u + v) / 2.0) * 0.6);
        let pool = (1.0 - ((u - 0.5).hypot(v - 0.52) / 0.42)).clamp(0.0, 1.0);
        c = mix(c, core, pool * pool * 0.45 * (1.0 - 0.75 * dk));
        cv.over(i, c, tile[i] * 0.94);
        // curved diagonal gloss sweep across the top-left, crisp lower edge
        let curve = u + v - 0.78 - 0.55 * (u - v).powi(2);
        let sweep = (0.5 - curve * nf * 0.5).clamp(0.0, 1.0) * (1.0 - (u + v) / 1.1).clamp(0.0, 1.0);
        cv.over(i, [1.0; 3], sweep * 0.2 * (0.6 + 0.4 * s) * tile[i]);
        // luminous rim: ~2px gradient line just inside the edge, brightest at the top-left
        let d = sq(u, v);
        let line = (1.0 - (d + 1.2).abs() / 1.2).clamp(0.0, 1.0);
        cv.over(i, mix(mix(rim1, [1.0; 3], 0.35), rim2, (u + v) / 2.0), line * (0.75 + 0.25 * s));
    }
    // glow under the symbol (dark backing for light glyphs), then the symbol as glass
    let glow = blur(&a, n, (nf * 0.04) as usize + 1);
    let backing = blur(&a, n, (nf * 0.025) as usize + 1);
    for i in 0..n * n {
        cv.over(i, rim1, glow[i] * tile[i] * 0.55 * s * (1.0 - 0.6 * dk));
        cv.over(i, [0.0; 3], backing[i] * tile[i] * 0.55 * dk);
    }
    let back = cv.blurred((nf * 0.02) as usize + 1);
    for (i, px) in icon.pixels().enumerate() {
        if a[i] <= 0.0 {
            continue;
        }
        let k = a[i];
        for c in 0..4 {
            cv.px[i][c] = cv.px[i][c] * (1.0 - k) + back[i][c] * k;
        }
        let (u, v) = uv(i);
        let o = c3([px.0[0], px.0[1], px.0[2]]);
        if mono {
            // the symbol's internal shading (folds, letters) as light and depth in sapphire glass
            let l = 0.3 * o[0] + 0.59 * o[1] + 0.11 * o[2];
            cv.over(i, mix(mix(rim2, rim1, 0.3 + 0.5 * l), [1.0; 3], 0.18 + 0.3 * (1.0 - v) * l), k * (0.72 + 0.12 * s));
        } else {
            // its own colours, nearly opaque so they hold at 16px, a touch lighter at the top
            cv.over(i, mix(o, [1.0; 3], 0.1 * (1.0 - v) * s), k * (0.9 + 0.08 * s));
        }
        let t = (u + v - 0.8) / 0.08;
        cv.over(i, [1.0; 3], (-t * t).exp() * 0.25 * k * s);
    }
    // crisp ~2px white specular edge on the top-left, soft shade bottom-right
    edge_light(&mut cv, &a, n, (nf / 128.0).max(1.0) as i32, 0.95, 0.25 * s);
    cv.image()
}

fn mesh(src: &RgbaImage, acc: C3, s: f32, seed: u32) -> RgbaImage {
    let n = src.width() as usize;
    let nf = n as f32;
    let j = |k: u32| hash(seed.wrapping_add(k)) * 30.0;
    // the default blue accent gets the exact Sapphire palette (#0A84FF, #38BDF8, #1D4ED8, #22D3EE)
    let sapphire = (to_hsl(acc).0 - 211.0).abs() < 12.0 && to_hsl(acc).1 > 0.6;
    let cols = if sapphire {
        [c3([10, 132, 255]), c3([56, 189, 248]), c3([29, 78, 216]), c3([34, 211, 238])]
    } else {
        [hue(acc, j(1) * 0.3, 0.9, 0.58), hue(acc, -16.0 + j(2) * 0.3, 0.95, 0.66), hue(acc, 16.0 + j(3) * 0.3, 0.88, 0.46), hue(acc, -34.0 + j(4) * 0.3, 0.9, 0.6)]
    };
    let (p1, p2) = (hash(seed) * 6.0, hash(seed + 9) * 6.0);
    // drop an app tile's own card (as the other styles do) so the mesh lands on the symbol, not a block
    let src = &subject(src);
    let a = alpha(src);
    let ml = mean_color(src).1;
    let glow = blur(&a, n, (nf * 0.04) as usize);
    let mut cv = Canvas::new(n);
    let sm = |t: f32| t * t * (3.0 - 2.0 * t);
    let mesh_at = |u: f32, v: f32| {
        let u2 = (u + 0.08 * (v * 5.0 + p1).sin()).clamp(0.0, 1.0);
        let v2 = (v + 0.08 * (u * 4.0 + p2).sin()).clamp(0.0, 1.0);
        let top = mix(cols[0], cols[1], sm(u2));
        let bot = mix(cols[3], cols[2], sm(u2));
        let c = mix(top, bot, sm(v2));
        scale3(c, 1.0 + 0.15 * (1.0 - v))
    };
    for i in 0..n * n {
        let (u, v) = (((i % n) as f32 + 0.5) / nf, ((i / n) as f32 + 0.5) / nf);
        cv.over(i, mesh_at(u, v), glow[i] * 0.35 * s);
    }
    for (i, px) in src.pixels().enumerate() {
        let (u, v) = (((i % n) as f32 + 0.5) / nf, ((i / n) as f32 + 0.5) / nf);
        let orig = c3([px.0[0], px.0[1], px.0[2]]);
        // light, low-saturation detail (a cloud, a page, a letter) stays as-is so symbols keep their contrast
        let (_, sat, light) = to_hsl(orig);
        let keep = smooth(0.6, 0.85, light) * (1.0 - smooth(0.35, 0.7, sat));
        // carry the source's light/dark pattern into the mesh, so an orange mark on a black folder still reads
        let l = 0.3 * orig[0] + 0.59 * orig[1] + 0.11 * orig[2];
        let m = scale3(mesh_at(u, v), (1.0 + 0.9 * (l - ml)).clamp(0.55, 1.4));
        // blend, then put the saturation back: an RGB mix of red and blue passes through grey
        let (h, bs, bl) = to_hsl(mix(orig, m, s * (1.0 - keep)));
        let c = if keep < 1.0 { from_hsl(h, bs.max(sat.max(to_hsl(m).1) * (1.0 - keep)), bl) } else { orig };
        cv.over(i, c, a[i]);
    }
    cv.image()
}

fn skeuo(src: &RgbaImage, acc: C3, s: f32) -> RgbaImage {
    let n = src.width() as usize;
    let nf = n as f32;
    let icon = place_fit(&subject(src), 0.58);
    let a = alpha(&icon);
    let mut cv = Canvas::new(n);
    let inset = 0.09;
    let tile = tile_cov(n, inset, 0.2);
    drop_shadow(&mut cv, &tile, (nf * 0.035) as i32, (nf * 0.03) as usize, 0.55 * s);
    // light symbols (white cloud, page) would vanish on silver: brushed gunmetal plate instead
    let gun = smooth(0.68, 0.76, mean_color(&icon).1);
    let metal = mix(mix([0.78, 0.79, 0.82], acc, 0.18), mix([0.2, 0.22, 0.25], acc, 0.08), gun);
    for i in 0..n * n {
        if tile[i] <= 0.0 {
            continue;
        }
        let (x, y) = (i % n, i / n);
        let (u, v) = ((x as f32 + 0.5) / nf, (y as f32 + 0.5) / nf);
        let brushed = (hash(y as u32 * 7) - 0.5) * 0.08 + (hash((y * n + x) as u32) - 0.5) * 0.04;
        let k = 1.1 - 0.3 * v + brushed * s;
        let mut c = scale3(metal, k);
        let d = sd_rrect(u, v, (inset, inset, 1.0 - inset, 1.0 - inset), 0.2) * nf;
        // rim: blended in over ~4px (no hard band edge); highlight fades into shade, no seam at mid height
        let t = smooth(0.2, 0.8, v);
        c = mix(c, mix(mix(c, [1.0; 3], 0.5 * s), scale3(c, 1.0 - 0.35 * s), t), smooth(-6.0, -2.0, d));
        cv.over(i, c, tile[i]);
        // studio gloss: one continuous fade down the plate, soft at the sides, no cutoff line
        let gloss = smooth(0.65, 0.2, v) * (1.0 - ((u - 0.5) / 0.62).powi(2)).max(0.0);
        cv.over(i, [1.0; 3], gloss * 0.3 * s * tile[i]);
    }
    // mounted on the plate: a tight, dark contact shadow plus a soft ambient one
    drop_shadow(&mut cv, &a, (nf * 0.006).max(1.0) as i32, (nf * 0.005).max(1.0) as usize, 0.7 * s);
    drop_shadow(&mut cv, &a, (nf * 0.02) as i32, (nf * 0.02) as usize, 0.3 * s);
    // the symbol in its own colours, shaded like polished metal: lighter top, deeper bottom
    for (i, px) in icon.pixels().enumerate() {
        if a[i] <= 0.0 {
            continue;
        }
        let v = ((i / n) as f32 + 0.5) / nf;
        let c = c3([px.0[0], px.0[1], px.0[2]]);
        let c = scale3(mix(c, [1.0; 3], smooth(0.65, 0.2, v) * 0.22 * s), 1.0 - smooth(0.35, 0.95, v) * 0.2 * s);
        cv.over(i, c, a[i]);
    }
    // embossed bevel: broad light/shade on the edges, then a crisp 1px specular line on top
    edge_light(&mut cv, &a, n, (nf / 100.0).max(1.0) as i32, 0.45 * s, 0.45 * s);
    edge_light(&mut cv, &a, n, (nf / 300.0).max(1.0) as i32, 0.85 * s, 0.3 * s);
    for i in 0..n * n {
        if a[i] <= 0.0 {
            continue;
        }
        let (u, v) = (((i % n) as f32 + 0.5) / nf, ((i / n) as f32 + 0.5) / nf);
        let glare = (1.0 - ((u - 0.46) / 0.3).hypot((v - 0.33) / 0.14)).clamp(0.0, 1.0);
        cv.over(i, [1.0; 3], glare.powf(0.7) * 0.28 * s * a[i]);
    }
    cv.image()
}

fn neu(src: &RgbaImage, acc: C3, s: f32) -> RgbaImage {
    let n = src.width() as usize;
    let nf = n as f32;
    let base = hue(acc, 0.0, 0.16, 0.86);
    // a deep shade: soft relief on a light plate fades first when the icon is scaled down
    let dark = scale3(base, 0.5);
    let mut cv = Canvas::new(n);
    let src = subject(src);
    let plate = tile_cov(n, 0.07, 0.22);
    let d = (nf * 0.022 * (0.4 + s)) as i32;
    // one plate only: soft outer relief on the plate itself (light top-left, shade bottom-right)
    let b = blur(&plate, n, (nf * 0.03 * (0.5 + s)) as usize);
    let (gd, gl) = (shifted(&b, n, d, d), shifted(&b, n, -d, -d));
    for i in 0..n * n {
        let (x, y) = (i % n, i / n);
        cv.over(i, dark, gd(x, y) * 0.55);
        cv.over(i, [1.0; 3], gl(x, y) * 0.5);
    }
    for i in 0..n * n {
        let (u, v) = (((i % n) as f32 + 0.5) / nf, ((i / n) as f32 + 0.5) / nf);
        cv.over(i, scale3(base, 1.03 - 0.06 * (u + v) / 2.0), plate[i]);
    }
    // icon pressed into the surface: monochrome fill with inner shadow + inner light
    let icon = place_fit(&src, 0.58);
    let a = alpha(&icon);
    let ba = blur(&a, n, (nf * 0.01) as usize + 1);
    let o = ((d * 3) / 4).max(1); // a wider inset shadow/light band survives the 16px downscale
    let (sd, sl) = (shifted(&ba, n, o, o), shifted(&ba, n, -o, -o));
    let lum: Vec<f32> = icon.pixels().map(|p| (0.3 * p.0[0] as f32 + 0.59 * p.0[1] as f32 + 0.11 * p.0[2] as f32) / 255.0 * (p.0[3] as f32 / 255.0)).collect();
    // interior height: RGB distance from the icon's mean colour, signed by luminance, so a light
    // symbol on a coloured body (white cloud on a blue folder) rises and a dark one sinks
    let (mc, ml) = mean_color(&icon);
    let height: Vec<f32> = icon
        .pixels()
        .zip(&a)
        .map(|(p, &k)| {
            let c = c3([p.0[0], p.0[1], p.0[2]]);
            let dist = ((c[0] - mc[0]).powi(2) + (c[1] - mc[1]).powi(2) + (c[2] - mc[2]).powi(2)).sqrt() / 3f32.sqrt();
            let l = 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
            dist * if l < ml { -1.0 } else { 1.0 } * k
        })
        .collect();
    let r = (nf * 0.004) as usize + 1;
    let (lumb, hb) = (blur(&lum, n, r), blur(&height, n, r));
    let lb = |x: usize, y: usize| 0.5 * lumb[y * n + x] + hb[y * n + x];
    let eo = ((nf * 0.006) as usize).max(1);
    for y in 0..n {
        for x in 0..n {
            let i = y * n + x;
            if a[i] <= 0.0 {
                continue;
            }
            cv.over(i, scale3(base, 0.95), a[i]);
            cv.over(i, dark, a[i] * (1.0 - sd(x, y)) * 0.9);
            cv.over(i, [1.0; 3], a[i] * (1.0 - sl(x, y)) * 0.8);
            // inner detail (e.g. a white cloud on a folder) as raised relief, lit from the top-left
            let e = (lb(x.saturating_sub(eo), y.saturating_sub(eo)) - lb((x + eo).min(n - 1), (y + eo).min(n - 1))) * 5.0 * (0.4 + s);
            // raised areas a shade lighter, recessed ones darker: detail reads even where edges are soft
            let h = height[i];
            if h > 0.0 {
                cv.over(i, [1.0; 3], (h * 1.4).min(0.65) * a[i]);
            } else {
                cv.over(i, dark, (-h * 1.4).min(0.65) * a[i]);
            }
            if e > 0.0 {
                cv.over(i, [1.0; 3], (e * a[i]).min(0.85));
            } else {
                cv.over(i, dark, (-e * a[i]).min(0.85));
            }
        }
    }
    cv.image()
}

fn line(src: &RgbaImage, acc: C3, s: f32) -> RgbaImage {
    let n = src.width() as usize;
    let src = &place_fit(&subject(src), 0.8);
    let a = alpha(src);
    // Sobel on lightly blurred premultiplied R, G, B and alpha; the strongest channel wins, so a
    // colour change at equal brightness (blue on green) still draws a line
    let br = (n / 256).max(1);
    let chans: Vec<Vec<f32>> = (0..4).map(|c| blur(&src.pixels().map(|p| p.0[c] as f32 / 255.0 * if c < 3 { p.0[3] as f32 / 255.0 } else { 1.0 }).collect::<Vec<_>>(), n, br)).collect();
    let at = |v: &[f32], x: i64, y: i64| if x < 0 || y < 0 || x >= n as i64 || y >= n as i64 { 0.0 } else { v[y as usize * n + x as usize] };
    let mut grad = vec![(0.0f32, 0.0f32, 0.0f32); n * n]; // magnitude, gx, gy of the strongest channel
    for y in 0..n as i64 {
        for x in 0..n as i64 {
            for ch in &chans {
                let gx = at(ch, x + 1, y - 1) + 2.0 * at(ch, x + 1, y) + at(ch, x + 1, y + 1) - at(ch, x - 1, y - 1) - 2.0 * at(ch, x - 1, y) - at(ch, x - 1, y + 1);
                let gy = at(ch, x - 1, y + 1) + 2.0 * at(ch, x, y + 1) + at(ch, x + 1, y + 1) - at(ch, x - 1, y - 1) - 2.0 * at(ch, x, y - 1) - at(ch, x + 1, y - 1);
                let g = gx.hypot(gy); // gx, gy weighted equally: horizontal edges count as much as vertical
                let cell = &mut grad[y as usize * n + x as usize];
                if g > cell.0 {
                    *cell = (g, gx, gy);
                }
            }
        }
    }
    // adaptive: 0.28, lower for faint icons so their detail still shows
    let peak = (0..n * n).filter(|&i| a[i] >= 0.5).map(|i| grad[i].0).fold(0.0f32, f32::max);
    let thr = (0.6 * peak).clamp(0.08, 0.28);
    let gm = |x: i64, y: i64| if x < 0 || y < 0 || x >= n as i64 || y >= n as i64 { 0.0 } else { grad[y as usize * n + x as usize].0 };
    let (mut mask, mut sil) = (vec![false; n * n], vec![false; n * n]);
    for y in 0..n as i64 {
        for x in 0..n as i64 {
            if at(&a, x, y) < 0.5 {
                continue;
            }
            // a 2px band inside the silhouette keeps the outline closed
            let outline = [(1, 0), (-1, 0), (0, 1), (0, -1), (2, 0), (-2, 0), (0, 2), (0, -2)].iter().any(|(dx, dy)| at(&a, x + dx, y + dy) < 0.5);
            let (g, gx, gy) = grad[y as usize * n + x as usize];
            // thin to the ridge across the edge: one line per edge instead of a band that bloats into blobs
            let (dx, dy) = if gx.abs() > 2.0 * gy.abs() {
                (1, 0)
            } else if gy.abs() > 2.0 * gx.abs() {
                (0, 1)
            } else if gx * gy > 0.0 {
                (1, 1)
            } else {
                (1, -1)
            };
            let ridge = g >= gm(x + dx, y + dy) && g >= gm(x - dx, y - dy);
            mask[y as usize * n + x as usize] = outline || (g > thr && ridge);
            sil[y as usize * n + x as usize] = outline;
        }
    }
    // a 1px closing bridges hairline gaps without welding neighbouring strokes together
    let k = (n / 256).max(1) as i64;
    let mut mask = morph(&morph(&mask, n, k, true), n, k, false);
    // drop only true specks (tiny islands); thin letters and long arcs stay whole
    let min_span = (n / 40).max(3);
    drop_islands(&mut mask, n, true, |m| {
        let (xs, ys) = (m.iter().map(|i| i % n), m.iter().map(|i| i / n));
        let span = (xs.clone().max().unwrap() - xs.min().unwrap()).max(ys.clone().max().unwrap() - ys.min().unwrap());
        span >= min_span
    });
    let edges: Vec<(usize, usize)> = (0..n * n).filter(|&i| mask[i]).map(|i| (i % n, i / n)).collect();
    // silhouette strokes 2.5-3.5% of the canvas (~8px at 256): still a visible line after the 32/16px
    // downscales; interior detail at 60% so dense marks (a logo's ribbons) stay open instead of a blob
    let w_out = (n as f32 * 0.03 * (0.85 + 0.3 * s)).max(1.5);
    let r = (w_out / 2.0 + 1.0).ceil() as i64;
    let mut cov = vec![0.0f32; n * n];
    for (ex, ey) in edges {
        let w = if sil[ey * n + ex] { w_out } else { (w_out * 0.6).max(1.5) };
        let (ex, ey) = (ex as i64, ey as i64);
        for dy in -r..=r {
            for dx in -r..=r {
                let (x, y) = (ex + dx, ey + dy);
                if x < 0 || y < 0 || x >= n as i64 || y >= n as i64 {
                    continue;
                }
                let c = (w / 2.0 + 0.5 - (dx as f32).hypot(dy as f32)).clamp(0.0, 1.0);
                let i = y as usize * n + x as usize;
                cov[i] = cov[i].max(c);
            }
        }
    }
    let color = hue(acc, 0.0, to_hsl(acc).1.max(0.6), to_hsl(acc).2.clamp(0.55, 0.7));
    let mut cv = Canvas::new(n);
    for (i, c) in cov.iter().enumerate() {
        cv.over(i, color, *c);
    }
    cv.image()
}

#[cfg(test)]
mod tests {
    /// Wraps bytes as a gzip file with one uncompressed deflate block (what .svgz is).
    fn gzip_stored(data: &[u8]) -> Vec<u8> {
        let crc = data.iter().fold(!0u32, |mut c, &b| {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 == 1 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
            }
            c
        }) ^ !0u32;
        let n = data.len() as u16;
        let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff, 1];
        out.extend_from_slice(&n.to_le_bytes());
        out.extend_from_slice(&(!n).to_le_bytes());
        out.extend_from_slice(data);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out
    }

    const RED_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="#f00"/></svg>"##;

    #[test]
    fn svg_without_a_drawable_size_is_an_error() {
        for bad in [r#"<svg xmlns="http://www.w3.org/2000/svg" width="0" height="0"/>"#, r#"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="0.1"><rect width="1000" height="0.1"/></svg>"#] {
            assert!(super::render_svg(bad.as_bytes(), 64).is_err(), "{bad}");
        }
        assert!(super::render_svg(RED_SVG.as_bytes(), 0).is_err());
        let ok = super::render_svg(RED_SVG.as_bytes(), 64).unwrap();
        assert_eq!((ok.width(), ok.height()), (64, 32), "longer side is px, aspect kept");
    }

    #[test]
    fn svgz_files_load_like_svg() {
        let gz = gzip_stored(RED_SVG.as_bytes());
        let img = super::render_svg(&gz, 40).unwrap();
        assert_eq!((img.width(), img.height()), (40, 20));
        assert_eq!(img.get_pixel(20, 10).0, [255, 0, 0, 255]);
        let path = std::env::temp_dir().join(format!("glyph-test-{}.SVGZ", std::process::id()));
        std::fs::write(&path, &gz).unwrap();
        let loaded = super::load_picture(&path.to_string_lossy());
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.unwrap().width(), super::WORK);
    }

    #[test]
    fn drop_shadow_is_not_cut_off_at_the_bottom() {
        let full = RgbaImage::from_pixel(100, 100, image::Rgba([10, 132, 255, 255]));
        let out = super::finish(&full, &super::Prep { shadow: 1.0, ..Default::default() });
        // the icon moved in, so the shadow has room under it and the bottom row is shadow, not icon
        let bottom = out.get_pixel(50, 99).0;
        assert!(bottom[3] < 255 && bottom[2] < 100, "bottom row: {bottom:?}");
        assert!(out.get_pixel(50, 50).0 == [10, 132, 255, 255], "the icon itself is unchanged");
        let below_icon = (50..100).rev().find(|&y| out.get_pixel(50, y).0 == [10, 132, 255, 255]).unwrap();
        assert!(out.get_pixel(50, below_icon + 2).0[3] > 40, "a visible shadow right under the icon");
        // an icon with padding already is left exactly where it was
        let mut padded = RgbaImage::new(100, 100);
        image::imageops::overlay(&mut padded, &RgbaImage::from_pixel(60, 60, image::Rgba([0, 200, 0, 255])), 20, 20);
        let out = super::finish(&padded, &super::Prep { shadow: 1.0, ..Default::default() });
        assert_eq!(out.get_pixel(20, 20).0, [0, 200, 0, 255]);
        assert_eq!(out.get_pixel(79, 79).0, [0, 200, 0, 255]);
    }

    use super::*;

    fn rb(im: &mut RgbaImage) {
        let d = Prep::default();
        remove_background(im, BgRemoveMode::AutoCorners, d.bg_tolerance, d.bg_feather);
    }

    #[test]
    fn soft_key_ramps_edges_and_global_mode_clears_holes() {
        // white bg, black ring with a white hole, one near-white anti-aliased pixel on the edge
        let mut im = RgbaImage::from_pixel(32, 32, image::Rgba([255, 255, 255, 255]));
        for y in 8..24 {
            for x in 8..24 {
                if !(12..20).contains(&x) || !(12..20).contains(&y) {
                    im.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
                }
            }
        }
        im.put_pixel(7, 16, image::Rgba([160, 160, 160, 255])); // dist 0.37: inside the ramp
        let mut a = im.clone();
        remove_background(&mut a, BgRemoveMode::AutoCorners, 0.28, 0.2);
        assert_eq!(a.get_pixel(0, 0).0[3], 0);
        let edge = a.get_pixel(7, 16).0[3];
        assert!(edge > 0 && edge < 255, "edge alpha ramps, got {edge}");
        assert_eq!(a.get_pixel(10, 10).0[3], 255, "ink kept");
        assert_eq!(a.get_pixel(16, 16).0[3], 255, "corner flood keeps the enclosed hole");
        let mut g = im.clone();
        remove_background(&mut g, BgRemoveMode::GlobalKey, 0.28, 0.2);
        assert_eq!(g.get_pixel(16, 16).0[3], 0, "global key clears the hole");
        assert_eq!(g.get_pixel(10, 10).0[3], 255);
        let mut off = im.clone();
        remove_background(&mut off, BgRemoveMode::Off, 0.28, 0.2);
        assert_eq!(off, im);
        // zero feather is a hard step, no NaN
        remove_background(&mut im, BgRemoveMode::GlobalKey, 0.4, 0.0);
        assert_eq!(im.get_pixel(7, 16).0[3], 0);
        assert_eq!(im.get_pixel(10, 10).0[3], 255);
    }

    #[test]
    fn global_key_on_a_cut_out_card_keys_the_card_colour() {
        // transparent corners, rounded orange card, white glyph: corners give nothing to key
        let mut im = card_icon([250, 120, 30], None, [255, 255, 255]);
        remove_background(&mut im, BgRemoveMode::GlobalKey, 0.1, 0.1);
        assert_eq!(im.get_pixel(64, 20).0[3], 0, "card fill keyed out");
        assert_eq!(im.get_pixel(46, 64).0[3], 255, "white glyph kept");
        assert_eq!(perimeter_key(&RgbaImage::new(8, 8)), None, "nothing visible: nothing to key");
    }

    #[test]
    fn jpeg_exif_orientation_6_is_turned_upright() {
        // 8x4 picture, left half red / right half blue, stored with EXIF Orientation=6 (rotate 90° CW)
        let im = image::RgbImage::from_fn(8, 4, |x, _| if x < 4 { image::Rgb([230, 20, 20]) } else { image::Rgb([20, 20, 230]) });
        let mut jpg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, 95).encode_image(&im).unwrap();
        // APP1 Exif segment: little-endian TIFF, one IFD entry 0x0112 (Orientation) SHORT = 6
        let mut tiff = b"II*\0".to_vec();
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&[0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0]);
        tiff.extend_from_slice(&0u32.to_le_bytes());
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        let mut file = jpg[..2].to_vec(); // SOI
        file.extend_from_slice(&[0xFF, 0xE1]);
        file.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
        file.extend_from_slice(&app1);
        file.extend_from_slice(&jpg[2..]);
        let path = std::env::temp_dir().join(format!("glyph-exif6-{}.jpg", std::process::id()));
        std::fs::write(&path, &file).unwrap();
        let got = load_picture(&path.to_string_lossy());
        std::fs::remove_file(&path).ok();
        let got = got.unwrap();
        assert_eq!(got.dimensions(), (4, 8), "portrait after rotating");
        let (top, bottom) = (got.get_pixel(2, 1).0, got.get_pixel(2, 6).0);
        assert!(top[0] > top[2] + 100, "the red (left) half is on top: {top:?}");
        assert!(bottom[2] > bottom[0] + 100, "the blue half is at the bottom: {bottom:?}");
    }

    #[test]
    fn premultiplied_resize_has_no_dark_halo() {
        // opaque white disc on transparent *black*: straight-alpha resizing greys the rim
        let im = RgbaImage::from_fn(64, 64, |x, y| {
            let d = ((x as f32 - 31.5).powi(2) + (y as f32 - 31.5).powi(2)).sqrt();
            if d < 20.0 {
                image::Rgba([255, 255, 255, 255])
            } else {
                image::Rgba([0, 0, 0, 0])
            }
        });
        let r = resize_premul(&im, 23, 23);
        assert!(r.pixels().filter(|p| p.0[3] > 0).all(|p| p.0[0] >= 250), "rim stays white");
    }

    #[test]
    fn bad_buffers_and_empty_images_are_errors() {
        assert!(from_rgba(4, 4, vec![0; 10]).is_err());
        assert!(from_rgba(0, 0, vec![]).is_err());
        assert_eq!(from_rgba(2, 1, vec![9; 8]).unwrap().dimensions(), (2, 1));
        let mut e = RgbaImage::new(0, 0);
        remove_background(&mut e, BgRemoveMode::AutoCorners, 0.28, 0.2);
        remove_background(&mut e, BgRemoveMode::GlobalKey, 0.28, 0.2);
        assert_eq!(preprocess(&e, &Prep { bg_mode: BgRemoveMode::AutoCorners, ..Default::default() }).dimensions(), (WORK, WORK));
    }

    #[test]
    fn ico_load_picks_the_largest_frame_even_when_png_bpp_is_zero() {
        let png = |n: u32, c: u8| {
            let mut v = Vec::new();
            RgbaImage::from_pixel(n, n, image::Rgba([c, c, c, 255])).write_to(&mut std::io::Cursor::new(&mut v), image::ImageFormat::Png).unwrap();
            v
        };
        let (small, big) = (png(16, 10), png(64, 200));
        let mut ico = vec![0, 0, 1, 0, 2, 0];
        let mut off = 6 + 32;
        for (n, bpp, data) in [(16u8, 32u16, &small), (64, 0, &big)] {
            ico.extend_from_slice(&[n, n, 0, 0, 1, 0]);
            ico.extend_from_slice(&bpp.to_le_bytes());
            ico.extend_from_slice(&(data.len() as u32).to_le_bytes());
            ico.extend_from_slice(&(off as u32).to_le_bytes());
            off += data.len();
        }
        ico.extend_from_slice(&small);
        ico.extend_from_slice(&big);
        let path = std::env::temp_dir().join(format!("glyph-test-{}.ico", std::process::id()));
        std::fs::write(&path, &ico).unwrap();
        let im = load_picture(&path.to_string_lossy());
        std::fs::remove_file(&path).ok();
        let im = im.unwrap();
        assert_eq!(im.dimensions(), (64, 64));
        assert_eq!(im.get_pixel(5, 5).0[0], 200);
    }

    #[test]
    fn ico_bmp_frame_over_256_loads_despite_wrapped_directory_size() {
        // a 300px 32-bit BMP frame; the one-byte directory size wraps to 300 & 255 = 44
        let n = 300u32;
        let mut dib = Vec::new();
        for v in [40u32, n, n * 2] {
            dib.extend_from_slice(&v.to_le_bytes());
        }
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&32u16.to_le_bytes());
        dib.extend_from_slice(&[0; 24]);
        for _ in 0..n * n {
            dib.extend_from_slice(&[30, 60, 90, 255]); // BGRA
        }
        dib.extend(std::iter::repeat_n(0u8, (n.div_ceil(32) * 4 * n) as usize)); // AND mask
        let mut ico = vec![0, 0, 1, 0, 1, 0, 44, 44, 0, 0, 1, 0, 32, 0];
        ico.extend_from_slice(&(dib.len() as u32).to_le_bytes());
        ico.extend_from_slice(&22u32.to_le_bytes());
        ico.extend_from_slice(&dib);
        let im = ico_best_frame(&ico).unwrap().to_rgba8();
        assert_eq!(im.dimensions(), (n, n));
        assert_eq!(im.get_pixel(10, 10).0, [90, 60, 30, 255]);
    }

    fn sample() -> RgbaImage {
        // white square on red background: exercises bg removal and every style
        let mut im = RgbaImage::from_pixel(64, 64, image::Rgba([220, 30, 30, 255]));
        for y in 20..44 {
            for x in 20..44 {
                im.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
            }
        }
        im
    }

    /// A 128px app tile: transparent outside a rounded card of `fill` with an optional `rim`,
    /// and an "Ai"-like glyph (two bars) in `ink` in the middle.
    fn card_icon(fill: [u8; 3], rim: Option<[u8; 3]>, ink: [u8; 3]) -> RgbaImage {
        let mut im = RgbaImage::new(128, 128);
        for (x, y, p) in im.enumerate_pixels_mut() {
            let (u, v) = ((x as f32 - 63.5) / 56.0, (y as f32 - 63.5) / 56.0);
            let d = (u.abs().powi(5) + v.abs().powi(5)).powf(0.2);
            if d <= 1.0 {
                let c = match rim {
                    Some(r) if d > 0.88 => r,
                    _ => fill,
                };
                *p = image::Rgba([c[0], c[1], c[2], 255]);
            }
        }
        for y in 44..84 {
            for x in (40..54).chain(66..90) {
                im.put_pixel(x, y, image::Rgba([ink[0], ink[1], ink[2], 255]));
            }
        }
        im
    }

    #[test]
    fn background_removal_lifts_glyph_off_solid_card() {
        // white card, no rim (corners already transparent: the old corner fill did nothing)
        let mut im = card_icon([250, 250, 250], None, [20, 90, 230]);
        rb(&mut im);
        assert_eq!(im.get_pixel(64, 20).0[3], 0, "white card fill removed");
        assert_eq!(im.get_pixel(20, 64).0[3], 0, "card edge removed");
        assert_eq!(im.get_pixel(46, 64).0[3], 255, "glyph kept");
        assert_eq!(im.get_pixel(80, 64).0[3], 255, "glyph kept");
        // Illustrator-style: dark card with an orange rim and orange letters of the same colour
        let mut im = card_icon([51, 0, 0], Some([255, 154, 0]), [255, 154, 0]);
        rb(&mut im);
        assert_eq!(im.get_pixel(64, 22).0[3], 0, "card fill removed");
        assert_eq!(im.get_pixel(64, 10).0[3], 0, "rim removed");
        assert_eq!(im.get_pixel(122, 64).0[3], 0, "rim removed on the other side");
        assert_eq!(im.get_pixel(46, 64).0[3], 255, "glyph in the rim colour kept");
        assert_eq!(im.get_pixel(80, 70).0[3], 255, "glyph in the rim colour kept");
    }

    #[test]
    fn background_removal_strips_shadowed_dark_card() {
        // "WShadow" export: soft drop shadow around a gradient charcoal (#1C1C1F-ish) squircle card,
        // with a blue bar glyph that runs into the card's right edge (like VS Code's ribbon)
        let n = 256u32;
        let mut im = RgbaImage::new(n, n);
        let sq = |x: f32, y: f32, cx: f32, cy: f32| (((x - cx) / 104.0).abs().powi(5) + ((y - cy) / 104.0).abs().powi(5)).powf(0.2);
        for (x, y, p) in im.enumerate_pixels_mut() {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = sq(fx, fy, 128.0, 124.0);
            if d <= 1.0 {
                let g = 22.0 + 20.0 * (1.0 - fy / 256.0); // lighter at the top
                *p = image::Rgba([g as u8, g as u8, (g + 4.0) as u8, 255]);
            } else {
                let sh = sq(fx, fy, 128.0, 132.0); // shadow, offset down
                if sh < 1.12 {
                    *p = image::Rgba([0, 0, 0, ((1.12 - sh) / 0.12 * 90.0) as u8]);
                }
            }
        }
        for y in 80..170 {
            for x in 150..232 {
                if sq(x as f32 + 0.5, y as f32 + 0.5, 128.0, 124.0) <= 1.0 {
                    im.put_pixel(x, y, image::Rgba([40, 150, 240, 255]));
                }
            }
        }
        for y in 110..140 {
            for x in 60..150 {
                im.put_pixel(x, y, image::Rgba([30, 120, 210, 255]));
            }
        }
        rb(&mut im);
        assert_eq!(im.get_pixel(60, 60).0[3], 0, "lighter top of the card removed");
        assert_eq!(im.get_pixel(128, 210).0[3], 0, "darker bottom of the card removed");
        assert_eq!(im.get_pixel(128, 236).0[3], 0, "drop shadow removed");
        assert_eq!(im.get_pixel(190, 125).0[3], 255, "glyph touching the card edge kept");
        assert_eq!(im.get_pixel(100, 125).0[3], 255, "glyph kept");
        // no charcoal fringe: every visible pixel is the glyph's blue
        let fringe = im.pixels().filter(|p| p.0[3] > 40 && p.0[2] < 150).count();
        assert_eq!(fringe, 0, "dark fringe pixels around the glyph");
    }

    #[test]
    fn background_removal_leaves_non_card_cutouts_alone() {
        // already-transparent icon whose body is a gradient, not a flat card: nothing to remove
        let mut im = RgbaImage::new(128, 128);
        for (x, y, p) in im.enumerate_pixels_mut() {
            let (u, v) = (x as f32 - 63.5, y as f32 - 63.5);
            if u * u + v * v < 56.0 * 56.0 {
                *p = image::Rgba([(x * 2) as u8, (y * 2) as u8, 200, 255]);
            }
        }
        let before = im.pixels().filter(|p| p.0[3] > 0).count();
        rb(&mut im);
        assert_eq!(im.pixels().filter(|p| p.0[3] > 0).count(), before);
        // a flat disc with nothing on it stays too (removing it would erase the icon)
        let mut im = card_icon([10, 132, 255], None, [10, 132, 255]);
        rb(&mut im);
        assert_eq!(im.get_pixel(64, 64).0[3], 255);
    }

    #[test]
    fn background_removal_clears_corners_keeps_subject() {
        let mut im = sample();
        rb(&mut im);
        assert_eq!(im.get_pixel(0, 0).0[3], 0);
        assert_eq!(im.get_pixel(32, 32).0[3], 255);
    }

    #[test]
    fn every_style_produces_a_visible_square_image() {
        let pre = preprocess(&sample(), &Prep { bg_mode: BgRemoveMode::AutoCorners, ..Default::default() });
        let small = imageops::resize(&pre, 96, 96, imageops::FilterType::Triangle);
        for st in Style::ALL {
            let req = StyleRequest { style: st, strength: 0.8, accent: [139, 124, 246], prompt: "neon".into(), seed: 3, mono: false };
            let out = LocalShader.stylize(&small, &req).unwrap();
            assert_eq!((out.width(), out.height()), (96, 96));
            assert!(out.pixels().filter(|p| p.0[3] > 200).count() > 50, "{st:?} is empty");
        }
    }

    /// Blue rounded "folder" with a white "cloud" in the middle, like the OneDrive folder icon.
    fn cloud_folder(n: u32) -> RgbaImage {
        let mut im = RgbaImage::new(n, n);
        let nf = n as f32;
        for (x, y, px) in im.enumerate_pixels_mut() {
            let (u, v) = ((x as f32 + 0.5) / nf, (y as f32 + 0.5) / nf);
            if sd_rrect(u, v, (0.12, 0.2, 0.88, 0.85), 0.08) < 0.0 {
                *px = image::Rgba([40, 140, 230, 255]);
                if (u - 0.5).hypot((v - 0.55) * 1.4) < 0.17 {
                    *px = image::Rgba([255, 255, 255, 255]);
                }
            }
        }
        im
    }

    fn req(style: Style) -> StyleRequest {
        StyleRequest { style, strength: 1.0, accent: [10, 132, 255], prompt: String::new(), seed: 1, mono: false }
    }

    fn luma(p: &image::Rgba<u8>) -> f32 {
        0.3 * p.0[0] as f32 + 0.59 * p.0[1] as f32 + 0.11 * p.0[2] as f32
    }

    #[test]
    fn mesh_is_sapphire_and_keeps_white_symbols() {
        let out = LocalShader.stylize(&cloud_folder(128), &req(Style::Mesh)).unwrap();
        let cloud = out.get_pixel(64, 70).0;
        assert!(cloud.iter().take(3).all(|&c| c > 225), "white cloud stays white: {cloud:?}");
        let body = out.get_pixel(30, 40).0;
        assert!(body[2] > body[0] + 80 && body[2] > 180, "folder body is blue, not pink/coral: {body:?}");
    }

    #[test]
    fn neumorphism_keeps_inner_detail_as_relief() {
        let pre = preprocess(&cloud_folder(128), &Prep { scale: 1.0, ..Default::default() });
        let out = LocalShader.stylize(&imageops::resize(&pre, 256, 256, imageops::FilterType::Triangle), &req(Style::Neu)).unwrap();
        // icon is fitted to 58% in the centre; the cloud must still read against the folder
        let (cloud, body) = (luma(out.get_pixel(128, 132)), luma(out.get_pixel(128 - 40, 128 - 20)));
        assert!((cloud - body).abs() > 8.0, "cloud {cloud} vs folder {body} should differ");
    }

    #[test]
    fn skeuomorphism_rim_has_no_mid_height_seam() {
        let out = LocalShader.stylize(&cloud_folder(256), &req(Style::Skeuo)).unwrap();
        let x = (256.0 * 0.09) as u32 + 2; // on the left rim of the metal tile
        let col: Vec<f32> = (90..170).map(|y| luma(out.get_pixel(x, y))).collect();
        let jump = col.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(jump < 30.0, "rim shading jumps by {jump} between rows");
    }

    #[test]
    fn line_closes_gaps_and_drops_specks() {
        let mut im = RgbaImage::new(128, 128);
        for y in 20..108 {
            for x in 20..108 {
                im.put_pixel(x, y, image::Rgba([200, 200, 200, 255]));
            }
        }
        for k in 0..40u32 {
            // speckle noise inside the shape
            let (x, y) = (30 + (k * 37) % 68, 30 + (k * 53) % 68);
            im.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
        }
        let out = LocalShader.stylize(&im, &req(Style::Line)).unwrap();
        let inside = (40..88).flat_map(|y| (40..88).map(move |x| (x, y))).filter(|&(x, y)| out.get_pixel(x, y).0[3] > 60).count();
        assert!(inside < 40, "{inside} stray interior pixels");
        // the shape is re-fitted to 80% of the canvas: walk its left outline wherever it landed
        let left = (0..64u32).find(|&x| (0..128).any(|y| out.get_pixel(x, y).0[3] > 60)).unwrap();
        let (top, bot) = ((0..128u32).find(|&y| out.get_pixel(left + 1, y).0[3] > 60).unwrap(), (0..128u32).rev().find(|&y| out.get_pixel(left + 1, y).0[3] > 60).unwrap());
        let edge = (top..=bot).filter(|&y| (left..left + 3).any(|x| out.get_pixel(x, y).0[3] > 60)).count();
        assert!(edge as u32 > (bot - top) * 9 / 10 && bot - top > 80, "outline is continuous ({edge}/{} rows)", bot - top + 1);
    }

    #[test]
    fn line_strokes_are_as_bold_horizontally_as_vertically() {
        // a "monitor": light bezel, dark screen; top edge must be as thick as the sides
        let mut im = RgbaImage::new(256, 256);
        for y in 60..180 {
            for x in 40..216 {
                let screen = (72..168).contains(&y) && (52..204).contains(&x);
                im.put_pixel(x, y, if screen { image::Rgba([30, 60, 120, 255]) } else { image::Rgba([220, 220, 225, 255]) });
            }
        }
        let out = LocalShader.stylize(&im, &req(Style::Line)).unwrap();
        let thick = |pts: Vec<(u32, u32)>| pts.into_iter().filter(|&(x, y)| out.get_pixel(x, y).0[3] > 128).count() as i32;
        let top = thick((40..90).map(|y| (128, y)).collect());
        let left = thick((20..70).map(|x| (x, 120)).collect());
        assert!(top >= 4 && (top - left).abs() <= 1, "top stroke {top}px vs left {left}px");
    }

    #[test]
    fn glass_is_a_dark_sapphire_squircle_with_a_glowing_symbol_and_bright_rim() {
        let src = cloud_folder(256);
        let out = LocalShader.stylize(&src, &req(Style::Glass)).unwrap();
        let fit = place_fit(&src, 0.58);
        // the tile body away from the symbol is deep obsidian-sapphire, blue-dominant
        let bg = out.get_pixel(128, 236).0;
        assert!(luma(out.get_pixel(128, 236)) < 90.0 && bg[2] > bg[0] + 20, "dark sapphire glass: {bg:?}");
        // the symbol glows: much lighter than the glass around it
        let body = out.get_pixel(128 - 40, 128 + 10);
        assert_eq!(fit.get_pixel(128 - 40, 128 + 10).0[3], 255);
        assert!(luma(body) > luma(out.get_pixel(128, 236)) + 60.0, "glowing symbol {body:?} vs glass {bg:?}");
        // top edge of the symbol carries a near-white specular rim
        let edge = (0..256u32).find(|&yy| fit.get_pixel(128, yy).0[3] > 128).unwrap();
        let rim = (edge..edge + 3).map(|yy| luma(out.get_pixel(128, yy))).fold(0.0, f32::max);
        assert!(rim > 215.0, "specular rim luma {rim}");
        // the corner outside the squircle stays transparent apart from the faint halo
        assert!(out.get_pixel(1, 1).0[3] < 40);
    }

    /// A plain disc of `c` on transparent: a symbol with nothing on it (strip_card leaves it alone).
    fn disc(n: u32, c: [u8; 3]) -> RgbaImage {
        RgbaImage::from_fn(n, n, |x, y| {
            let d = (x as f32 - n as f32 / 2.0 + 0.5).hypot(y as f32 - n as f32 / 2.0 + 0.5);
            if d < n as f32 * 0.4 {
                image::Rgba([c[0], c[1], c[2], 255])
            } else {
                image::Rgba([0, 0, 0, 0])
            }
        })
    }

    #[test]
    fn every_shader_draws_dark_and_light_icons() {
        // dark: charcoal card with an orange mark; light: a white cloud-ish disc
        let dark = card_icon([28, 28, 34], None, [230, 110, 70]);
        let light = disc(128, [250, 250, 252]);
        for (name, icon) in [("dark", &dark), ("light", &light)] {
            for st in Style::ALL {
                let out = LocalShader.stylize(icon, &req(st)).unwrap();
                let solid: Vec<f32> = out.pixels().filter(|p| p.0[3] > 200).map(luma).collect();
                assert!(solid.len() > 128 * 128 / 100, "{st:?} on the {name} icon is (nearly) empty: {} px", solid.len());
                let spread = solid.iter().cloned().fold(0.0, f32::max) - solid.iter().cloned().fold(255.0, f32::min);
                // plate styles must shade; Line is one stroke colour and Mesh keeps a white symbol white
                assert!(matches!(st, Style::Line | Style::Mesh) || spread > 15.0, "{st:?} on the {name} icon is flat (luma spread {spread})");
            }
        }
    }

    #[test]
    fn glass_keeps_symbol_colours_unless_mono() {
        let red = disc(128, [220, 40, 40]);
        let c = LocalShader.stylize(&red, &req(Style::Glass)).unwrap().get_pixel(64, 70).0;
        assert!(c[0] > c[2] + 60, "symbol keeps its red: {c:?}");
        let m = LocalShader.stylize(&red, &StyleRequest { mono: true, ..req(Style::Glass) }).unwrap().get_pixel(64, 70).0;
        assert!(m[2] > m[0] + 40, "monochrome tint turns it sapphire: {m:?}");
    }

    #[test]
    fn glass_darkens_the_plate_behind_light_glyphs() {
        // a point on the plate just outside the fitted disc
        let at = |c: [u8; 3]| luma(LocalShader.stylize(&disc(128, c), &req(Style::Glass)).unwrap().get_pixel(64, 64 + 42));
        let (behind_white, behind_navy) = (at([250, 250, 250]), at([20, 40, 90]));
        assert!(behind_white + 10.0 < behind_navy, "plate behind white {behind_white} vs navy {behind_navy}");
    }

    #[test]
    fn skeuomorphism_uses_gunmetal_under_light_symbols() {
        let plate = |c: [u8; 3]| luma(LocalShader.stylize(&disc(128, c), &req(Style::Skeuo)).unwrap().get_pixel(64, 18)); // open plate above the symbol
        let (white, blue) = (plate([250, 250, 250]), plate([30, 110, 230]));
        assert!(white + 60.0 < blue, "gunmetal {white} vs silver {blue}");
    }

    #[test]
    fn line_draws_colour_edges_of_equal_brightness() {
        // full-bleed tile, blue left, green right, same luminance: a luminance-only Sobel sees nothing
        let im = RgbaImage::from_fn(128, 128, |x, _| if x < 64 { image::Rgba([0, 0, 255, 255]) } else { image::Rgba([0, 48, 0, 255]) });
        let out = LocalShader.stylize(&im, &req(Style::Line)).unwrap();
        let hits = (40..88).filter(|&y| (58..70).any(|x| out.get_pixel(x, y).0[3] > 128)).count();
        assert!(hits > 40, "seam between the colours drawn on {hits}/48 rows");
    }

    #[test]
    fn mesh_drops_the_card_and_keeps_the_white_glyph() {
        let out = LocalShader.stylize(&card_icon([28, 28, 34], None, [255, 255, 255]), &req(Style::Mesh)).unwrap();
        assert!(out.get_pixel(64, 22).0[3] < 30, "card fill is gone, not a gradient block");
        let g = out.get_pixel(46, 64).0;
        assert!(g[3] > 200 && g.iter().take(3).all(|&c| c > 220), "white glyph stays crisp: {g:?}");
    }

    /// Glyph-G-like tile: transparent margin, solid black square backdrop, a metal frame that is
    /// dark grey on the sides and bright silver top and bottom, a dark blue inner card, a blue glyph.
    fn framed_tile() -> RgbaImage {
        RgbaImage::from_fn(128, 128, |x, y| {
            let (x, y) = (x as i32, y as i32);
            if !(8..120).contains(&x) || !(8..120).contains(&y) {
                return image::Rgba([0, 0, 0, 0]);
            }
            let (u, v) = (x as f32 - 63.5, y as f32 - 63.5);
            let sq = |r: f32| ((u / r).abs().powi(5) + (v / r).abs().powi(5)).powf(0.2);
            if sq(46.0) > 1.0 {
                image::Rgba([20, 20, 22, 255])
            } else if sq(36.0) > 1.0 {
                let top = (v.abs() / 46.0).powi(2); // bright where the frame runs horizontally
                let g = (50.0 + 160.0 * top * (1.0 - (u.abs() / 46.0).powi(4))) as u8;
                image::Rgba([g, g, g.saturating_add(4), 255])
            } else if (50..78).contains(&x) && (48..80).contains(&y) {
                image::Rgba([40, 130, 240, 255])
            } else {
                image::Rgba([46, 54, 72, 255])
            }
        })
    }

    #[test]
    fn strip_card_keeps_a_multi_tone_metal_frame_and_drops_the_backdrop() {
        let mut im = framed_tile();
        strip_card(&mut im);
        assert_eq!(im.get_pixel(12, 64).0[3], 0, "solid black backdrop cleared");
        for (x, y, side) in [(22, 64, "left"), (105, 64, "right"), (64, 22, "top"), (64, 105, "bottom")] {
            assert!(im.get_pixel(x, y).0[3] > 200, "{side} side of the metal frame kept");
        }
        assert!(im.get_pixel(64, 64).0[3] > 200, "glyph kept");
    }

    #[test]
    fn line_silhouette_strokes_are_thick_enough_for_16px() {
        let out = LocalShader.stylize(&disc(256, [200, 60, 60]), &req(Style::Line)).unwrap();
        let left = (0..128u32).filter(|&x| out.get_pixel(x, 128).0[3] > 128).count();
        assert!(left as f32 >= 256.0 * 0.025, "outline stroke {left}px, want >= 2.5% of the canvas");
        // 32px keeps a near-solid line; at 16px a 2.5-3.5% stroke is ~half a pixel, so ~50% alpha
        for (px, min) in [(32u32, 200u8), (16, 120)] {
            let t = imageops::resize(&out, px, px, imageops::FilterType::Triangle);
            let top = t.pixels().map(|p| p.0[3]).max().unwrap();
            assert!(top >= min, "outline at {px}px peaks at alpha {top}, want >= {min}");
        }
    }

    #[test]
    fn neumorphism_relief_still_reads_at_16px() {
        let pre = preprocess(&cloud_folder(128), &Prep { scale: 1.0, ..Default::default() });
        let out = LocalShader.stylize(&imageops::resize(&pre, 256, 256, imageops::FilterType::Triangle), &req(Style::Neu)).unwrap();
        let tiny = imageops::resize(&out, 16, 16, imageops::FilterType::Triangle);
        let inner: Vec<f32> = (4..12).flat_map(|y| (4..12).map(move |x| (x, y))).map(|(x, y)| luma(tiny.get_pixel(x, y))).collect();
        let spread = inner.iter().cloned().fold(0.0, f32::max) - inner.iter().cloned().fold(255.0, f32::min);
        assert!(spread > 30.0, "symbol relief at 16px spans only {spread} luma");
    }

    #[test]
    fn tint_recolours_and_shadow_adds_soft_alpha_below() {
        let white = RgbaImage::from_pixel(64, 64, image::Rgba([255, 255, 255, 255]));
        let tinted = preprocess(&white, &Prep { scale: 1.0, tint: 1.0, tint_color: [10, 132, 255], ..Default::default() });
        let c = tinted.get_pixel(WORK / 2, WORK / 2).0;
        assert!(c[2] > c[0] + 100, "white should turn blue: {c:?}");
        let mut img = RgbaImage::new(100, 100);
        for y in 20..60 {
            for x in 20..80 {
                img.put_pixel(x, y, image::Rgba([200, 200, 200, 255]));
            }
        }
        let out = finish(&img, &Prep { shadow: 1.0, ..Default::default() });
        assert_eq!(img.get_pixel(50, 62).0[3], 0);
        assert!(out.get_pixel(50, 62).0[3] > 20, "shadow should appear under the shape");
        assert_eq!(finish(&img, &Prep::default()), img, "no shadow leaves the picture alone");
    }
}
