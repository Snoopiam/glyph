//! Icon Editor engine: picture loading (PNG/JPG/ICO/SVG...), pre-processing, the pluggable
//! stylizer interface, the built-in offline shader for the five styles, and export.
// the shaders walk several same-sized pixel buffers with one index; an iterator per buffer reads worse
#![allow(clippy::needless_range_loop)]
use crate::folderart::sd_rrect;
use image::{imageops, RgbaImage};

/// Working resolution of the editor canvas (exports are scaled down from this).
pub const WORK: u32 = 512;
pub const ICO_SIZES: [u32; 6] = [256, 128, 64, 48, 32, 16];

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
            Style::Glass => glass(src, accent, s, seed),
            Style::Mesh => mesh(src, accent, s, seed),
            Style::Skeuo => skeuo(src, accent, s),
            Style::Neu => neu(src, accent, s),
            Style::Line => line(src, accent, s),
        })
    }
}

// ------------------------------------------------------------------ loading & export

pub fn from_rgba(w: usize, h: usize, px: Vec<u8>) -> RgbaImage {
    RgbaImage::from_raw(w as u32, h as u32, px).unwrap_or_else(|| RgbaImage::new(1, 1))
}

pub fn load_picture(path: &str) -> Result<RgbaImage, String> {
    if path.to_lowercase().ends_with(".svg") {
        return render_svg(&std::fs::read(path).map_err(|e| e.to_string())?, WORK);
    }
    Ok(image::open(path).map_err(|e| e.to_string())?.to_rgba8())
}

/// Renders SVG data so its longer side is `px` pixels.
pub fn render_svg(data: &[u8], px: u32) -> Result<RgbaImage, String> {
    let tree = resvg::usvg::Tree::from_data(data, &resvg::usvg::Options::default()).map_err(|e| e.to_string())?;
    let sz = tree.size();
    let k = px as f32 / sz.width().max(sz.height()).max(1.0);
    let (w, h) = (((sz.width() * k).ceil() as u32).max(1), ((sz.height() * k).ceil() as u32).max(1));
    let mut pm = resvg::tiny_skia::Pixmap::new(w, h).ok_or("That SVG has no size")?;
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(k, k), &mut pm.as_mut());
    let px = pm.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    });
    Ok(from_rgba(w as usize, h as usize, px.collect()))
}

pub fn export_ico(img: &RgbaImage, path: &std::path::Path) -> Result<(), String> {
    crate::folderart::save_ico_sizes(img, &ICO_SIZES, path)
}

pub fn export_png(img: &RgbaImage, path: &std::path::Path) -> Result<(), String> {
    img.save(path).map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ pre-processing

#[derive(Clone, PartialEq, Debug)]
pub struct Prep {
    pub scale: f32,
    pub radius: f32,
    pub squircle: bool,
    pub remove_bg: bool,
    /// 0..1 soft drop shadow, added after styling (see [`finish`]).
    pub shadow: f32,
    /// 0..1 recolour toward `tint_color`, keeping the icon's light and shade.
    pub tint: f32,
    pub tint_color: [u8; 3],
}

impl Default for Prep {
    fn default() -> Self {
        Prep { scale: 0.9, radius: 0.0, squircle: false, remove_bg: false, shadow: 0.0, tint: 0.0, tint_color: [10, 132, 255] }
    }
}

/// Fit the source into the square work canvas, with optional background removal and corner mask.
pub fn preprocess(src: &RgbaImage, p: &Prep) -> RgbaImage {
    let mut img = src.clone();
    if p.remove_bg {
        remove_background(&mut img);
    }
    let n = WORK;
    let side = (n as f32 * p.scale.clamp(0.5, 1.0)).round();
    let k = side / img.width().max(img.height()).max(1) as f32;
    let (w, h) = (((img.width() as f32 * k).round() as u32).max(1), ((img.height() as f32 * k).round() as u32).max(1));
    let small = imageops::resize(&img, w, h, imageops::FilterType::CatmullRom);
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
    let mut sh = RgbaImage::new(w, h);
    for (x, y, px) in img.enumerate_pixels() {
        if y + off < h {
            sh.put_pixel(x, y + off, image::Rgba([0, 0, 0, (px.0[3] as f32 * p.shadow.clamp(0.0, 1.0) * 0.75) as u8]));
        }
    }
    let mut out = imageops::fast_blur(&sh, w as f32 * 0.025);
    imageops::overlay(&mut out, img, 0, 0);
    out
}

/// Clear the solid background touching the corners (flood fill with a colour tolerance).
pub fn remove_background(img: &mut RgbaImage) {
    let (w, h) = (img.width() as i64, img.height() as i64);
    let mut seen = vec![false; (w * h) as usize];
    let corners = [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)];
    if corners.iter().all(|&(x, y)| img.get_pixel(x as u32, y as u32).0[3] < 128) {
        // already cut out: the "background" is a solid card (rounded tile) inside the frame
        if let Some(card) = card_mask(img) {
            seen = card;
        }
    }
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
            let d: i32 = (0..3).map(|i| (c[i] as i32 - refc[i] as i32).abs()).sum();
            if d > 60 || c[3] < 8 {
                continue;
            }
            seen[(y * w + x) as usize] = true;
            stack.extend([(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]);
        }
    }
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            if seen[i] {
                img.get_pixel_mut(x as u32, y as u32).0[3] = 0;
            } else {
                // soften the cut edge
                let near = [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|(dx, dy)| {
                    let (nx, ny) = (x + dx, y + dy);
                    nx >= 0 && ny >= 0 && nx < w && ny < h && seen[(ny * w + nx) as usize]
                });
                if near {
                    let a = &mut img.get_pixel_mut(x as u32, y as u32).0[3];
                    *a = (*a as f32 * 0.6) as u8;
                }
            }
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
    let reach = (n as f32 * 0.16) as i64; // how deep a rim may be
    // walk inward from each edge: past the antialiased outline, and past one colour change (a rim)
    let mut samples: Vec<((i64, i64), [u8; 4])> = Vec::new();
    let mut rim = 2;
    for t in [0.3, 0.5, 0.7] {
        let (ty, tx) = ((h as f32 * t) as i64, (w as f32 * t) as i64);
        for (x0, y0, dx, dy) in [(0, ty, 1, 0), (w - 1, ty, -1, 0), (tx, 0, 0, 1), (tx, h - 1, 0, -1)] {
            let at = |k: i64| (x0 + dx * k, y0 + dy * k);
            let Some(e) = (0..n / 2).find(|&k| px(at(k).0, at(k).1)[3] >= 200) else { continue };
            let k0 = e + 1;
            let first = px(at(k0).0, at(k0).1);
            let mut k = k0;
            while k < e + reach && diff(px(at(k).0, at(k).1), first) <= 48 {
                k += 1;
            }
            let pick = if k < e + reach { (k + 2).min(n / 2) } else { k0 };
            rim = rim.max(pick - e + 1);
            let (sx, sy) = at(pick);
            samples.push(((sx, sy), px(sx, sy)));
        }
    }
    if samples.len() < 8 {
        return None;
    }
    let mut med = [0u8; 4];
    for (c, m) in med.iter_mut().enumerate().take(3) {
        let mut v: Vec<u8> = samples.iter().map(|s| s.1[c]).collect();
        v.sort_unstable();
        *m = v[v.len() / 2];
    }
    if samples.iter().filter(|s| diff(s.1, med) <= 48).count() * 4 < samples.len() * 3 {
        return None; // no single dominant fill just inside the frame
    }
    // the card colour everywhere, not just connected to the edge: grid lines or the glyph can split
    // the card into cells, and letter counters (the hole in an "A") show the card too
    let card_px = |c: [u8; 4]| c[3] >= 128 && diff(c, med) <= 60;
    let mut card: Vec<bool> = img.pixels().map(|p| card_px(p.0)).collect();
    let opaque = img.pixels().filter(|p| p.0[3] >= 128).count();
    let area = card.iter().filter(|&&c| c).count();
    if area * 4 < opaque || area * 100 > opaque * 97 {
        return None; // not really a card, or nothing but the card (would erase the icon)
    }
    // the rim / outline between the outside and the card: reachable from the transparent outside
    // through non-card pixels within `rim` opaque steps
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
            let nd = d + i64::from(px(nx, ny)[3] >= 128);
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
    // of what's left keeps glyph strokes wider than 2r+1 px and drops anything thinner
    let r = (n / 128).max(1);
    let keep: Vec<bool> = (0..(w * h) as usize).map(|i| !card[i] && img.as_raw()[i * 4 + 3] >= 128).collect();
    let all_in = |m: &[bool], x: i64, y: i64, want: bool| {
        (-r..=r).all(|dy| (-r..=r).all(|dx| {
            let (nx, ny) = (x + dx, y + dy);
            let v = nx >= 0 && ny >= 0 && nx < w && ny < h && m[(ny * w + nx) as usize];
            v == want
        }))
    };
    let core: Vec<bool> = (0..w * h).map(|i| keep[i as usize] && all_in(&keep, i % w, i / w, true)).collect();
    for i in 0..w * h {
        if keep[i as usize] && all_in(&core, i % w, i / w, false) {
            card[i as usize] = true;
        }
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
            if grow { any } else { all }
        })
        .collect()
}

/// Edge pixels with at least `min` neighbours inside a (2r+1)² window; isolated dots are dropped.
fn despeckle(m: &[bool], n: usize, r: i64, min: usize) -> Vec<(usize, usize)> {
    let mut out = vec![];
    for y in 0..n as i64 {
        for x in 0..n as i64 {
            if !m[y as usize * n + x as usize] {
                continue;
            }
            let mut c = 0;
            for dy in -r..=r {
                for dx in -r..=r {
                    let (xx, yy) = (x + dx, y + dy);
                    if xx >= 0 && yy >= 0 && xx < n as i64 && yy < n as i64 && m[yy as usize * n + xx as usize] {
                        c += 1;
                    }
                }
            }
            if c > min {
                out.push((x as usize, y as usize));
            }
        }
    }
    out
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
    /// Composite a straight-alpha image on top.
    /// Blurred copy of the canvas (premultiplied channels), for frosted-glass backdrops.
    fn blurred(&self, r: usize) -> Vec<[f32; 4]> {
        let ch: Vec<Vec<f32>> = (0..4).map(|c| blur(&self.px.iter().map(|p| p[c]).collect::<Vec<_>>(), self.n, r)).collect();
        (0..self.px.len()).map(|i| [ch[0][i], ch[1][i], ch[2][i], ch[3][i]]).collect()
    }
    fn over_img(&mut self, img: &RgbaImage, op: f32) {
        for (i, px) in img.pixels().enumerate() {
            let c = px.0;
            self.over(i, c3([c[0], c[1], c[2]]), c[3] as f32 / 255.0 * op);
        }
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

/// Shrink the (already padded) source and centre it, so it sits inside a tile.
fn place(src: &RgbaImage, frac: f32) -> RgbaImage {
    let n = src.width();
    let s = ((n as f32 * frac) as u32).max(1);
    let small = imageops::resize(src, s, s, imageops::FilterType::CatmullRom);
    let mut out = RgbaImage::new(n, n);
    imageops::overlay(&mut out, &small, ((n - s) / 2) as i64, ((n - s) / 2) as i64);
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

fn glass(src: &RgbaImage, acc: C3, s: f32, seed: u32) -> RgbaImage {
    let n = src.width() as usize;
    let nf = n as f32;
    let mut cv = Canvas::new(n);
    let c1 = hue(acc, 0.0, 0.85, 0.55);
    // analogous to the accent (sapphire -> sky / indigo), not complementary violet-pink
    let c2 = hue(acc, -14.0 - hash(seed) * 8.0, 0.92, 0.66);
    let c3b = hue(acc, 12.0 + hash(seed + 1) * 8.0, 0.85, 0.5);
    let (bx, by) = (0.2 + hash(seed + 2) * 0.2, 0.2 + hash(seed + 3) * 0.2);
    let tile = tile_cov(n, 0.04, 0.22);
    let panel_b = (0.15, 0.15, 0.85, 0.85);
    for i in 0..n * n {
        let (u, v) = (((i % n) as f32 + 0.5) / nf, ((i / n) as f32 + 0.5) / nf);
        if tile[i] <= 0.0 {
            continue;
        }
        let mut c = mix(c1, c2, (u + v) / 2.0);
        let blob = (1.0 - ((u - bx).hypot(v - by) / 0.45)).clamp(0.0, 1.0);
        c = mix(c, c3b, blob * blob * 0.9);
        let blob2 = (1.0 - ((u - 0.85).hypot(v - 0.85) / 0.4)).clamp(0.0, 1.0);
        c = mix(c, [1.0; 3], blob2 * blob2 * 0.35);
        cv.over(i, c, tile[i]);
        // outer rim
        let d = sd_rrect(u, v, (0.04, 0.04, 0.96, 0.96), 0.22) * nf;
        cv.over(i, [1.0; 3], (1.0 - d.abs()).clamp(0.0, 1.0) * 0.25);
        // frosted panel with specular 1px rim
        let pd = sd_rrect(u, v, panel_b, 0.16) * nf;
        let pc = (0.5 - pd).clamp(0.0, 1.0);
        cv.over(i, [1.0; 3], pc * (0.08 + 0.2 * s + 0.12 * (1.0 - v)));
        cv.over(i, [1.0; 3], (1.0 - pd.abs()).clamp(0.0, 1.0) * (0.35 + 0.4 * (1.0 - v)));
    }
    let icon = place(src, 0.56);
    let a = alpha(&icon);
    drop_shadow(&mut cv, &a, (nf * 0.02) as i32, (nf * 0.025) as usize, 0.28 * s);
    // frosted acrylic: blur what's behind the symbol, then lay a translucent milky body over it
    let back = cv.blurred((nf * 0.025) as usize + 1);
    for (i, px) in icon.pixels().enumerate() {
        if a[i] <= 0.0 {
            continue;
        }
        let k = a[i];
        for c in 0..4 {
            cv.px[i][c] = cv.px[i][c] * (1.0 - k) + back[i][c] * k;
        }
        let orig = c3([px.0[0], px.0[1], px.0[2]]);
        let l = 0.3 * orig[0] + 0.59 * orig[1] + 0.11 * orig[2];
        // the symbol's own colour, washed toward frosted white; lighter parts read more opaque
        let body = mix(mix(orig, [1.0; 3], 0.36), mix(c2, [1.0; 3], 0.6), 0.2);
        cv.over(i, body, k * (0.66 + 0.12 * l) * (0.6 + 0.4 * s));
        // diagonal glass reflection across the symbol
        let (u, v) = (((i % n) as f32 + 0.5) / nf, ((i / n) as f32 + 0.5) / nf);
        let t = (u + v - 0.78) / 0.07;
        cv.over(i, [1.0; 3], (-t * t).exp() * 0.28 * k * s);
    }
    // crisp ~1.5px specular rim on the top-left edges, faint shade bottom-right
    edge_light(&mut cv, &a, n, (nf / 340.0).max(1.0) as i32, 0.95 * s, 0.22 * s);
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
    let a = alpha(src);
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
        // near-white, low-saturation detail (a cloud, a page) stays white so symbols keep their contrast
        let (_, sat, light) = to_hsl(orig);
        let keep = smooth(0.72, 0.9, light) * (1.0 - smooth(0.25, 0.5, sat));
        cv.over(i, mix(orig, mesh_at(u, v), s * (1.0 - keep)), a[i]);
    }
    cv.image()
}

fn skeuo(src: &RgbaImage, acc: C3, s: f32) -> RgbaImage {
    let n = src.width() as usize;
    let nf = n as f32;
    let mut cv = Canvas::new(n);
    let inset = 0.09;
    let tile = tile_cov(n, inset, 0.2);
    drop_shadow(&mut cv, &tile, (nf * 0.035) as i32, (nf * 0.03) as usize, 0.55 * s);
    let metal = mix([0.78, 0.79, 0.82], acc, 0.18);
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
        if d > -4.0 {
            // rim: highlight fades smoothly into shade, no seam at mid height
            let t = smooth(0.2, 0.8, v);
            c = mix(mix(c, [1.0; 3], 0.5 * s), scale3(c, 1.0 - 0.35 * s), t);
        }
        cv.over(i, c, tile[i]);
        // studio gloss on the top half
        let gloss = (1.0 - ((u - 0.5) / 0.55).hypot((v - 0.18) / 0.32)).clamp(0.0, 1.0);
        cv.over(i, [1.0; 3], gloss * 0.35 * s * tile[i]);
    }
    let icon = place(src, 0.58);
    let a = alpha(&icon);
    drop_shadow(&mut cv, &a, (nf * 0.015) as i32, (nf * 0.012) as usize, 0.55 * s);
    cv.over_img(&icon, 1.0);
    // the subject as a physical object: micro-bevel plus a glassy glare over its upper part
    edge_light(&mut cv, &a, n, (nf / 300.0).max(1.0) as i32, 0.6 * s, 0.4 * s);
    for i in 0..n * n {
        if a[i] <= 0.0 {
            continue;
        }
        let (u, v) = (((i % n) as f32 + 0.5) / nf, ((i / n) as f32 + 0.5) / nf);
        let glare = (1.0 - ((u - 0.46) / 0.3).hypot((v - 0.33) / 0.14)).clamp(0.0, 1.0);
        cv.over(i, [1.0; 3], glare.powf(0.7) * 0.32 * s * a[i]);
    }
    cv.image()
}

fn neu(src: &RgbaImage, acc: C3, s: f32) -> RgbaImage {
    let n = src.width() as usize;
    let nf = n as f32;
    let base = hue(acc, 0.0, 0.16, 0.86);
    let dark = scale3(base, 0.74);
    let mut cv = Canvas::new(n);
    let plate = tile_cov(n, 0.02, 0.24);
    for i in 0..n * n {
        cv.over(i, base, plate[i]);
    }
    let tile = tile_cov(n, 0.16, 0.2);
    let d = (nf * 0.022 * (0.4 + s)) as i32;
    let b = blur(&tile, n, (nf * 0.035 * (0.5 + s)) as usize);
    let (gd, gl) = (shifted(&b, n, d, d), shifted(&b, n, -d, -d));
    for y in 0..n {
        for x in 0..n {
            let i = y * n + x;
            cv.over(i, dark, gd(x, y) * 0.9 * plate[i]);
            cv.over(i, [1.0; 3], gl(x, y) * 0.9 * plate[i]);
        }
    }
    for i in 0..n * n {
        let (u, v) = (((i % n) as f32 + 0.5) / nf, ((i / n) as f32 + 0.5) / nf);
        cv.over(i, scale3(base, 1.03 - 0.05 * (u + v) / 2.0), tile[i]);
    }
    // icon pressed into the surface: monochrome fill with inner shadow + inner light
    let icon = place(src, 0.46);
    let a = alpha(&icon);
    let ba = blur(&a, n, (nf * 0.01) as usize + 1);
    let o = (d / 2).max(1);
    let (sd, sl) = (shifted(&ba, n, o, o), shifted(&ba, n, -o, -o));
    let lum: Vec<f32> = icon.pixels().map(|p| (0.3 * p.0[0] as f32 + 0.59 * p.0[1] as f32 + 0.11 * p.0[2] as f32) / 255.0 * (p.0[3] as f32 / 255.0)).collect();
    let lumb = blur(&lum, n, (nf * 0.004) as usize + 1);
    let lb = |x: usize, y: usize| lumb[y * n + x];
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
            let e = (lb(x.saturating_sub(eo), y.saturating_sub(eo)) - lb((x + eo).min(n - 1), (y + eo).min(n - 1))) * 2.4 * (0.4 + s);
            cv.over(i, [1.0; 3], (lum[i] - 0.55).max(0.0) * 0.35 * a[i]);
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
    let a = alpha(src);
    // Sobel on a lightly blurred luminance: fewer stray interior dots from noise and dithering
    let lum: Vec<f32> = src.pixels().map(|p| (0.3 * p.0[0] as f32 + 0.59 * p.0[1] as f32 + 0.11 * p.0[2] as f32) / 255.0).collect();
    let lum = blur(&lum, n, (n / 256).max(1));
    let at = |v: &[f32], x: i64, y: i64| if x < 0 || y < 0 || x >= n as i64 || y >= n as i64 { 0.0 } else { v[y as usize * n + x as usize] };
    let mut mask = vec![false; n * n];
    for y in 0..n as i64 {
        for x in 0..n as i64 {
            if at(&a, x, y) < 0.5 {
                continue;
            }
            let outline = [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|(dx, dy)| at(&a, x + dx, y + dy) < 0.5);
            let gx = at(&lum, x + 1, y - 1) + 2.0 * at(&lum, x + 1, y) + at(&lum, x + 1, y + 1) - at(&lum, x - 1, y - 1) - 2.0 * at(&lum, x - 1, y) - at(&lum, x - 1, y + 1);
            let gy = at(&lum, x - 1, y + 1) + 2.0 * at(&lum, x, y + 1) + at(&lum, x + 1, y + 1) - at(&lum, x - 1, y - 1) - 2.0 * at(&lum, x, y - 1) - at(&lum, x + 1, y - 1);
            mask[y as usize * n + x as usize] = outline || gx.hypot(gy) > 0.5; // gx, gy weighted equally: horizontal edges count as much as vertical
        }
    }
    // morphological closing bridges small gaps, then lone specks are dropped
    let k = (n / 128).max(1) as i64;
    let mask = morph(&morph(&mask, n, k, true), n, k, false);
    let edges = despeckle(&mask, n, (n / 64).max(2) as i64, 6);
    // fuller strokes (~2.5px at 256) so thin top/bottom edges survive the 64/32/16px downscales
    let w = n as f32 * (0.0098 + 0.008 * s);
    let r = (w / 2.0 + 1.0).ceil() as i64;
    let mut cov = vec![0.0f32; n * n];
    for (ex, ey) in edges {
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
    use super::*;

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
                let c = match rim { Some(r) if d > 0.88 => r, _ => fill };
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
        remove_background(&mut im);
        assert_eq!(im.get_pixel(64, 20).0[3], 0, "white card fill removed");
        assert_eq!(im.get_pixel(20, 64).0[3], 0, "card edge removed");
        assert_eq!(im.get_pixel(46, 64).0[3], 255, "glyph kept");
        assert_eq!(im.get_pixel(80, 64).0[3], 255, "glyph kept");
        // Illustrator-style: dark card with an orange rim and orange letters of the same colour
        let mut im = card_icon([51, 0, 0], Some([255, 154, 0]), [255, 154, 0]);
        remove_background(&mut im);
        assert_eq!(im.get_pixel(64, 22).0[3], 0, "card fill removed");
        assert_eq!(im.get_pixel(64, 10).0[3], 0, "rim removed");
        assert_eq!(im.get_pixel(122, 64).0[3], 0, "rim removed on the other side");
        assert_eq!(im.get_pixel(46, 64).0[3], 255, "glyph in the rim colour kept");
        assert_eq!(im.get_pixel(80, 70).0[3], 255, "glyph in the rim colour kept");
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
        remove_background(&mut im);
        assert_eq!(im.pixels().filter(|p| p.0[3] > 0).count(), before);
        // a flat disc with nothing on it stays too (removing it would erase the icon)
        let mut im = card_icon([10, 132, 255], None, [10, 132, 255]);
        remove_background(&mut im);
        assert_eq!(im.get_pixel(64, 64).0[3], 255);
    }

    #[test]
    fn background_removal_clears_corners_keeps_subject() {
        let mut im = sample();
        remove_background(&mut im);
        assert_eq!(im.get_pixel(0, 0).0[3], 0);
        assert_eq!(im.get_pixel(32, 32).0[3], 255);
    }

    #[test]
    fn every_style_produces_a_visible_square_image() {
        let pre = preprocess(&sample(), &Prep { remove_bg: true, ..Default::default() });
        let small = imageops::resize(&pre, 96, 96, imageops::FilterType::Triangle);
        for st in Style::ALL {
            let req = StyleRequest { style: st, strength: 0.8, accent: [139, 124, 246], prompt: "neon".into(), seed: 3 };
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
        StyleRequest { style, strength: 1.0, accent: [10, 132, 255], prompt: String::new(), seed: 1 }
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
        // icon is placed at 46% size in the centre; the cloud must still read against the folder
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
        let edge = (20..108).filter(|&y| out.get_pixel(20, y).0[3] > 60).count();
        assert!(edge > 80, "outline is continuous ({edge}/88 rows)");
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
    fn glass_turns_the_symbol_translucent_with_a_bright_rim() {
        let out = LocalShader.stylize(&cloud_folder(256), &req(Style::Glass)).unwrap();
        let src = place(&cloud_folder(256), 0.56);
        // a pixel inside the (originally opaque mid-blue) folder body is no longer that flat blue
        let (x, y) = (128 - 40, 128 + 10);
        assert_eq!(src.get_pixel(x, y).0[3], 255);
        let (o, g) = (src.get_pixel(x, y).0, out.get_pixel(x, y).0);
        assert!(g[0] as i32 > o[0] as i32 + 40, "frosted body is lighter and milkier: {o:?} -> {g:?}");
        // top-left edge of the symbol carries a near-white specular rim
        let edge = (0..256u32).find(|&yy| src.get_pixel(128, yy).0[3] > 128).unwrap();
        let rim = (edge..edge + 3).map(|yy| luma(out.get_pixel(128, yy))).fold(0.0, f32::max);
        assert!(rim > 215.0, "specular rim luma {rim}");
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

