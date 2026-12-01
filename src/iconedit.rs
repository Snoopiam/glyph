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
    if strip_card(img) {
        return;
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
    if !seen.iter().any(|&v| v) {
        return;
    }
    let keep: Vec<bool> = img.pixels().zip(&seen).map(|(p, v)| !*v && p.0[3] >= 128).collect();
    feather(img, &keep);
}

/// If the icon is already cut out (transparent corners) but sits on a solid card (rounded tile,
/// maybe with a rim or a soft drop shadow), clear the card and keep only the glyph. True if it did.
pub fn strip_card(img: &mut RgbaImage) -> bool {
    let (w, h) = (img.width(), img.height());
    if [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)].iter().any(|&(x, y)| img.get_pixel(x, y).0[3] >= 128) {
        return false;
    }
    let Some(card) = card_mask(img) else { return false };
    unblend_edges(img, &card);
    let keep: Vec<bool> = img.pixels().zip(&card).map(|(p, c)| !*c && p.0[3] >= 128).collect();
    feather(img, &keep);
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
    let mut comp = vec![usize::MAX; n * n];
    for start in 0..n * n {
        if !keep[start] || comp[start] != usize::MAX {
            continue;
        }
        let (mut stack, mut members) = (vec![start], Vec::new());
        comp[start] = start;
        while let Some(i) = stack.pop() {
            members.push(i);
            let (x, y) = (i % n, i / n);
            for (nx, ny) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)] {
                if nx < n && ny < n && keep[ny * n + nx] && comp[ny * n + nx] == usize::MAX {
                    comp[ny * n + nx] = start;
                    stack.push(ny * n + nx);
                }
            }
        }
        if members.len() < min {
            for i in members {
                keep[i] = false;
            }
        }
    }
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
    for t in [0.3, 0.5, 0.7] {
        let (ty, tx) = ((h as f32 * t) as i64, (w as f32 * t) as i64);
        for (x0, y0, dx, dy) in [(0, ty, 1, 0), (w - 1, ty, -1, 0), (tx, 0, 0, 1), (tx, h - 1, 0, -1)] {
            let at = |k: i64| (x0 + dx * k, y0 + dy * k);
            let Some(e) = (0..n / 2).find(|&k| px(at(k).0, at(k).1)[3] >= 250) else { continue };
            let k0 = e + 1;
            let first = px(at(k0).0, at(k0).1);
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
    let card_px = |c: [u8; 4]| c[3] >= 128 && diff(c, med) <= 60;
    let mut card: Vec<bool> = img.pixels().map(|p| card_px(p.0)).collect();
    // then follow a gradient card (lighter at the top) in small steps, never across a hard edge
    let mut stack: Vec<(i64, i64)> = (0..w * h).filter(|&i| card[i as usize]).map(|i| (i % w, i / w)).collect();
    while let Some((x, y)) = stack.pop() {
        let c = px(x, y);
        for (nx, ny) in [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)] {
            if nx < 0 || ny < 0 || nx >= w || ny >= h || card[(ny * w + nx) as usize] {
                continue;
            }
            let d = px(nx, ny);
            if d[3] >= 128 && diff(d, c) <= 9 && diff(d, med) <= 120 {
                card[(ny * w + nx) as usize] = true;
                stack.push((nx, ny));
            }
        }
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
    let small = imageops::resize(&crop, tw, th, imageops::FilterType::CatmullRom);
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

fn glass(src: &RgbaImage, acc: C3, s: f32, seed: u32) -> RgbaImage {
    let n = src.width() as usize;
    let nf = n as f32;
    let src = subject(src);
    let mut cv = Canvas::new(n);
    // deep obsidian-sapphire glass (#0B192C for the default accent) with a luminous sapphire rim
    let (h0, _, _) = to_hsl(acc);
    let base = from_hsl(h0, 0.6, 0.11);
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
        c = mix(c, core, pool * pool * 0.45);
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
    let icon = place_fit(&src, 0.58);
    let a = alpha(&icon);
    // glow under the symbol, then the symbol as glowing translucent sapphire glass
    let glow = blur(&a, n, (nf * 0.04) as usize + 1);
    for i in 0..n * n {
        cv.over(i, rim1, glow[i] * tile[i] * 0.55 * s);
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
        let o = px.0;
        let l = (0.3 * o[0] as f32 + 0.59 * o[1] as f32 + 0.11 * o[2] as f32) / 255.0;
        // keep the symbol's internal shading (folds, letters) as light and depth in sapphire glass
        let body = mix(mix(rim2, rim1, 0.3 + 0.5 * l), [1.0; 3], 0.18 + 0.3 * (1.0 - v) * l);
        cv.over(i, body, k * (0.72 + 0.12 * s));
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
    let src = subject(src);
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
    let icon = place_fit(&src, 0.58);
    let a = alpha(&icon);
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
        let shade = 0.5 - v; // positive at the top
        let c = if shade > 0.0 { mix(c, [1.0; 3], shade * 0.45 * s) } else { scale3(c, 1.0 + shade * 0.4 * s) };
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
    let dark = scale3(base, 0.74);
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
            cv.over(i, [1.0; 3], (lum[i] - 0.55).max(0.0) * 0.5 * a[i]);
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
            // a 2px band inside the silhouette, so the speck filter never mistakes it for noise
            let outline = [(1, 0), (-1, 0), (0, 1), (0, -1), (2, 0), (-2, 0), (0, 2), (0, -2)].iter().any(|(dx, dy)| at(&a, x + dx, y + dy) < 0.5);
            let gx = at(&lum, x + 1, y - 1) + 2.0 * at(&lum, x + 1, y) + at(&lum, x + 1, y + 1) - at(&lum, x - 1, y - 1) - 2.0 * at(&lum, x - 1, y) - at(&lum, x - 1, y + 1);
            let gy = at(&lum, x - 1, y + 1) + 2.0 * at(&lum, x, y + 1) + at(&lum, x + 1, y + 1) - at(&lum, x - 1, y - 1) - 2.0 * at(&lum, x, y - 1) - at(&lum, x + 1, y - 1);
            mask[y as usize * n + x as usize] = outline || gx.hypot(gy) > 0.5; // gx, gy weighted equally: horizontal edges count as much as vertical
        }
    }
    // morphological closing bridges small gaps, then lone specks are dropped
    let k = (n / 96).max(1) as i64;
    let mask = morph(&morph(&mask, n, k, true), n, k, false);
    let edges = despeckle(&mask, n, (n / 64).max(2) as i64, 6);
    // solid ~3px strokes at 256: continuous contours that survive the 64/32/16px downscales
    let w = n as f32 * 0.0117 * (0.85 + 0.3 * s);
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
        remove_background(&mut im);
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
