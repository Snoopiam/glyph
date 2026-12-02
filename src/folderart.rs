//! Draws folder icons (back layer, paper, front flap) and saves them as multi-size .ico files.
use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::{ExtendedColorType, RgbaImage};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum Layer {
    Color([u8; 3]),
    Image(String),
}

/// The base folder shape the design is drawn on.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum FolderBase {
    #[default]
    Win11,
    Win10,
    MacOS,
}

impl FolderBase {
    pub const ALL: [FolderBase; 3] = [FolderBase::Win11, FolderBase::Win10, FolderBase::MacOS];
    pub fn name(self) -> &'static str {
        match self {
            FolderBase::Win11 => "Windows 11 Folder",
            FolderBase::Win10 => "Windows 10 Folder",
            FolderBase::MacOS => "macOS Folder",
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            FolderBase::Win11 => "win11",
            FolderBase::Win10 => "win10",
            FolderBase::MacOS => "macos",
        }
    }
    pub fn from_code(s: &str) -> Option<FolderBase> {
        FolderBase::ALL.into_iter().find(|b| b.code() == s.to_lowercase())
    }
}

/// Geometry of one base: back, tab, paper and front boxes (unit coords) and corner radii.
struct Shape {
    back: (f32, f32, f32, f32),
    tab: (f32, f32, f32, f32),
    paper: (f32, f32, f32, f32),
    front: (f32, f32, f32, f32),
    r: f32,
    tab_r: f32,
    /// top-to-bottom light on the front flap (start, drop)
    light: (f32, f32),
    flap_shadow: f32,
    /// engraved highlight along the top of the flap (macOS)
    lip: f32,
}

fn shape(b: FolderBase) -> Shape {
    match b {
        // rounded, soft-shadowed Fluent folder
        FolderBase::Win11 => Shape {
            back: (0.06, 0.14, 0.94, 0.86),
            tab: (0.06, 0.10, 0.44, 0.30),
            paper: (0.13, 0.22, 0.87, 0.70),
            front: (0.06, 0.34, 0.94, 0.88),
            r: 0.06,
            tab_r: 0.04,
            light: (1.04, 0.1),
            flap_shadow: 0.18,
            lip: 0.0,
        },
        // flat, square-cornered folder with a low tab and a tall flap
        FolderBase::Win10 => Shape {
            back: (0.04, 0.16, 0.96, 0.86),
            tab: (0.04, 0.11, 0.38, 0.24),
            paper: (0.10, 0.20, 0.90, 0.62),
            front: (0.04, 0.29, 0.96, 0.86),
            r: 0.012,
            tab_r: 0.01,
            light: (1.0, 0.0),
            flap_shadow: 0.08,
            lip: 0.0,
        },
        // generous radius, short wide flap with a bright engraved lip
        FolderBase::MacOS => Shape {
            back: (0.05, 0.19, 0.95, 0.84),
            tab: (0.05, 0.14, 0.40, 0.30),
            paper: (0.11, 0.24, 0.89, 0.62),
            front: (0.05, 0.31, 0.95, 0.84),
            r: 0.075,
            tab_r: 0.05,
            light: (1.08, 0.16),
            flap_shadow: 0.12,
            lip: 0.45,
        },
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Design {
    pub back: Layer,
    pub front: Layer,
    pub paper: bool,
    pub emblem: Option<String>,
    /// older saved designs have no base: they keep the Windows 11 shape
    #[serde(default)]
    pub base: FolderBase,
}

pub const PRESETS: [([u8; 3], [u8; 3]); 10] = [
    ([10, 96, 214], [56, 152, 255]), // Glyph sapphire (default)
    ([92, 78, 200], [134, 120, 232]),
    ([22, 146, 160], [70, 196, 206]),
    ([30, 140, 92], [72, 196, 132]),
    ([196, 60, 120], [236, 116, 168]),
    ([214, 92, 36], [246, 146, 84]),
    ([72, 70, 92], [118, 116, 140]),
    ([226, 160, 18], [252, 204, 64]),
    ([190, 40, 48], [236, 92, 96]),
    ([30, 30, 36], [70, 70, 82]),
];

impl Default for Design {
    fn default() -> Self {
        Design { back: Layer::Color(PRESETS[0].0), front: Layer::Color(PRESETS[0].1), paper: true, emblem: None, base: FolderBase::Win11 }
    }
}

struct Fill {
    color: [u8; 3],
    img: Option<RgbaImage>,
}

impl Fill {
    fn new(l: &Layer) -> Fill {
        match l {
            Layer::Color(c) => Fill { color: *c, img: None },
            Layer::Image(p) => Fill { color: [128, 128, 128], img: image::open(p).ok().map(|i| i.to_rgba8()) },
        }
    }
    /// Colour at unit coords inside the layer's box (u,v in 0..1), image cover-fitted.
    fn at(&self, u: f32, v: f32) -> [u8; 4] {
        match &self.img {
            None => [self.color[0], self.color[1], self.color[2], 255],
            Some(im) => {
                let (w, h) = (im.width() as f32, im.height() as f32);
                let s = w.min(h);
                let x = ((w - s) / 2.0 + u.clamp(0.0, 0.999) * s) as u32;
                let y = ((h - s) / 2.0 + v.clamp(0.0, 0.999) * s) as u32;
                im.get_pixel(x.min(im.width() - 1), y.min(im.height() - 1)).0
            }
        }
    }
}

/// Signed distance to a rounded rectangle (x0,y0)-(x1,y1) with radius r.
pub fn sd_rrect(x: f32, y: f32, b: (f32, f32, f32, f32), r: f32) -> f32 {
    let (cx, cy) = ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0);
    let (hx, hy) = ((b.2 - b.0) / 2.0 - r, (b.3 - b.1) / 2.0 - r);
    let qx = (x - cx).abs() - hx;
    let qy = (y - cy).abs() - hy;
    (qx.max(0.0).hypot(qy.max(0.0))) + qx.max(qy).min(0.0) - r
}

fn over(dst: &mut [f32; 4], c: [u8; 4], a: f32) {
    let a = a * c[3] as f32 / 255.0;
    for i in 0..3 {
        dst[i] = dst[i] * (1.0 - a) + c[i] as f32 * a;
    }
    dst[3] = dst[3] + a * (1.0 - dst[3]);
}

pub fn render(d: &Design, n: u32) -> RgbaImage {
    let back = Fill::new(&d.back);
    let front = Fill::new(&d.front);
    let emblem = d.emblem.as_ref().and_then(|p| image::open(p).ok()).map(|i| i.to_rgba8());
    let shade = |c: [u8; 4], k: f32| [(c[0] as f32 * k) as u8, (c[1] as f32 * k) as u8, (c[2] as f32 * k) as u8, c[3]];
    let nf = n as f32;
    let mut img = RgbaImage::new(n, n);
    let sh = shape(d.base);
    let (back_box, tab_box, paper_box, front_box) = (sh.back, sh.tab, sh.paper, sh.front);
    for py in 0..n {
        for px in 0..n {
            let (x, y) = ((px as f32 + 0.5) / nf, (py as f32 + 0.5) / nf);
            let cov = |d: f32| (0.5 - d * nf).clamp(0.0, 1.0);
            let mut acc = [0.0f32; 4];
            let uv = |b: (f32, f32, f32, f32)| ((x - b.0) / (b.2 - b.0), (y - b.1) / (b.3 - b.1));
            let (u, v) = uv(back_box);
            let bc = back.at(u, v);
            over(&mut acc, shade(bc, 0.92), cov(sd_rrect(x, y, tab_box, sh.tab_r)));
            over(&mut acc, bc, cov(sd_rrect(x, y, back_box, sh.r)));
            if d.paper {
                let pc = [246, 246, 252, 255];
                over(&mut acc, pc, cov(sd_rrect(x, y, paper_box, 0.025)));
            }
            // soft shadow of the front flap
            let fs = sd_rrect(x, y - 0.012, front_box, sh.r);
            over(&mut acc, [0, 0, 0, 255], (0.5 - fs * 18.0).clamp(0.0, 1.0) * sh.flap_shadow);
            let (u, v) = uv(front_box);
            let fc = front.at(u, v);
            // gentle top-to-bottom light on the flap
            let k = sh.light.0 - sh.light.1 * v.clamp(0.0, 1.0);
            let fc = [(fc[0] as f32 * k).min(255.0) as u8, (fc[1] as f32 * k).min(255.0) as u8, (fc[2] as f32 * k).min(255.0) as u8, fc[3]];
            let fd = sd_rrect(x, y, front_box, sh.r);
            over(&mut acc, fc, cov(fd));
            if sh.lip > 0.0 {
                // thin bright lip just under the flap's top edge
                let lip = (1.0 - ((y - front_box.1) * nf - 1.5).abs() / 1.0).clamp(0.0, 1.0) * cov(fd);
                over(&mut acc, [255, 255, 255, 255], lip * sh.lip);
            }
            if let Some(e) = &emblem {
                let eb = (0.36, 0.44, 0.64, 0.80);
                if x >= eb.0 && x < eb.2 && y >= eb.1 && y < eb.3 {
                    let (u, v) = uv(eb);
                    let s = e.width().max(e.height()) as f32;
                    let ex = (u * s - (s - e.width() as f32) / 2.0) as i64;
                    let ey = (v * s - (s - e.height() as f32) / 2.0) as i64;
                    if ex >= 0 && ey >= 0 && (ex as u32) < e.width() && (ey as u32) < e.height() {
                        over(&mut acc, e.get_pixel(ex as u32, ey as u32).0, 1.0);
                    }
                }
            }
            let a = acc[3].max(1e-6);
            // acc holds colour composited over black; un-premultiply
            let c = |i: usize| (acc[i] / a).clamp(0.0, 255.0) as u8;
            img.put_pixel(px, py, image::Rgba([c(0), c(1), c(2), (acc[3] * 255.0) as u8]));
        }
    }
    img
}

pub fn save_ico(d: &Design, path: &std::path::Path) -> Result<(), String> {
    let frames: Vec<IcoFrame> = [256u32, 64, 48, 32, 16]
        .iter()
        .map(|&s| {
            let im = render(d, s);
            IcoFrame::as_png(im.as_raw(), s, s, ExtendedColorType::Rgba8).map_err(|e| e.to_string())
        })
        .collect::<Result<_, _>>()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let f = std::fs::File::create(path).map_err(|e| e.to_string())?;
    IcoEncoder::new(f).encode_images(&frames).map_err(|e| e.to_string())
}

/// Turn any picture (PNG/JPG/...) into a multi-size .ico Windows can use.
pub fn image_to_ico(src: &str, dst: &std::path::Path) -> Result<(), String> {
    // the editor's loader: SVG (rendered), the best .ico frame, photos turned upright
    let im = crate::iconedit::load_picture(src)?;
    let s = im.width().max(im.height());
    let mut sq = RgbaImage::new(s, s);
    image::imageops::overlay(&mut sq, &im, ((s - im.width()) / 2) as i64, ((s - im.height()) / 2) as i64);
    save_ico_sizes(&sq, &[256, 48, 32, 16], dst)
}

/// Write a square picture as a multi-resolution .ico (one PNG frame per size).
pub fn save_ico_sizes(sq: &RgbaImage, sizes: &[u32], dst: &std::path::Path) -> Result<(), String> {
    let frames: Vec<IcoFrame> = sizes
        .iter()
        .map(|&n| {
            let r = image::imageops::resize(sq, n, n, image::imageops::FilterType::Lanczos3);
            IcoFrame::as_png(r.as_raw(), n, n, ExtendedColorType::Rgba8).map_err(|e| e.to_string())
        })
        .collect::<Result<_, _>>()?;
    if let Some(dir) = dst.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let f = std::fs::File::create(dst).map_err(|e| e.to_string())?;
    IcoEncoder::new(f).encode_images(&frames).map_err(|e| e.to_string())
}

/// Short stable hash so each design gets its own file name (Explorer caches by path).
pub fn design_hash(d: &Design) -> String {
    let s = serde_json::to_string(d).unwrap_or_default();
    let mut h: u64 = 1469598103934665603;
    for b in s.bytes() {
        h = (h ^ b as u64).wrapping_mul(1099511628211);
    }
    format!("{h:016x}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn renders_opaque_center_and_clear_corner() {
        let im = super::render(&super::Design::default(), 64);
        assert_eq!(im.get_pixel(0, 0).0[3], 0);
        assert_eq!(im.get_pixel(32, 50).0[3], 255);
    }

    #[test]
    fn folder_styles_draw_distinct_shapes_and_files() {
        use super::*;
        let mut seen = std::collections::HashSet::new();
        let mut imgs = Vec::new();
        for b in FolderBase::ALL {
            let d = Design { base: b, ..Default::default() };
            assert!(seen.insert(design_hash(&d)), "{b:?} gets its own icon file");
            assert_eq!(FolderBase::from_code(b.code()), Some(b));
            let im = render(&d, 128);
            assert_eq!(im.get_pixel(0, 0).0[3], 0);
            assert_eq!(im.get_pixel(64, 100).0[3], 255, "{b:?} has a solid front flap");
            imgs.push(im);
        }
        let differ = |a: &RgbaImage, b: &RgbaImage| a.pixels().zip(b.pixels()).filter(|(p, q)| p.0[3].abs_diff(q.0[3]) > 64).count();
        assert!(differ(&imgs[0], &imgs[1]) > 100 && differ(&imgs[0], &imgs[2]) > 100 && differ(&imgs[1], &imgs[2]) > 100);
        // designs saved before Folder Styles existed load as Windows 11
        let old = r#"{"back":{"Color":[10,96,214]},"front":{"Color":[56,152,255]},"paper":true,"emblem":null}"#;
        assert_eq!(serde_json::from_str::<Design>(old).unwrap().base, FolderBase::Win11);
    }
}
