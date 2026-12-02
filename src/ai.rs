//! AI image engines for the Icon Editor, next to the built-in offline shader:
//! OpenAI Image Edit and Fal.ai Flux (bring your own key, kept in Windows Credential Manager)
//! and a local ComfyUI server. Each one sends the prepared artboard plus a style prompt and
//! returns a square picture. HTTP goes through the small [`Http`] trait so tests can mock it.
use crate::iconedit::{IconStylizerProvider, LocalShader, Style, StyleRequest};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Engine {
    #[default]
    Local,
    OpenAI,
    Fal,
    Comfy,
}

impl Engine {
    pub const ALL: [Engine; 4] = [Engine::Local, Engine::OpenAI, Engine::Fal, Engine::Comfy];
    pub fn name(self) -> &'static str {
        match self {
            Engine::Local => "Built-in shader (offline)",
            Engine::OpenAI => "OpenAI Image Edit",
            Engine::Fal => "Fal.ai Flux",
            Engine::Comfy => "Local ComfyUI",
        }
    }
    /// Credential Manager entry holding this engine's API key (cloud engines only).
    pub fn key_target(self) -> Option<&'static str> {
        match self {
            Engine::OpenAI => Some("Glyph/openai"),
            Engine::Fal => Some("Glyph/fal"),
            _ => None,
        }
    }
    /// Cloud engines cost money per call, so style cards don't fire them on click.
    pub fn is_local_shader(self) -> bool {
        self == Engine::Local
    }
}

/// Engine settings that aren't secrets (kept in Glyph's settings file).
#[derive(Clone, Debug, Default)]
pub struct Config {
    pub comfy_url: String,
    /// Path to a ComfyUI workflow in API format; empty uses the built-in img2img graph.
    pub comfy_workflow: String,
}

pub const COMFY_DEFAULT_URL: &str = "http://127.0.0.1:8188";

/// The style prompt sent to every AI engine: the style's look, the user's modifier and strength.
pub fn style_prompt(style: Style, modifier: &str, strength: f32) -> String {
    let look = match style {
        Style::Glass => "rendered as premium glassmorphism: a deep obsidian-sapphire (#0B192C) translucent glass squircle tile with a luminous #0A84FF to #38BDF8 rim light, a curved glossy reflection sweeping across the top-left, the symbol itself as glowing translucent sapphire glass with a crisp white specular edge highlight, ray-traced refraction and soft studio lighting",
        Style::Mesh => "rendered with a fluid gradient mesh: smooth multi-colour sapphire, sky and cyan (#0A84FF, #38BDF8, #22D3EE, #1D4ED8) colour fields flowing across the symbol, a soft glow, clean crisp silhouette, modern flat-3D app icon finish",
        Style::Skeuo => "rendered as a skeuomorphic object: a seamless brushed anodized aluminium squircle plate, the symbol mounted on it as an embossed polished metal and glossy enamel badge with a top specular highlight, a tight recessed contact shadow and realistic studio lighting",
        Style::Neu => "rendered in neumorphism: a soft matte light-grey surface, the symbol gently extruded from and pressed into the same material, paired light top-left and dark bottom-right soft shadows, monochrome, calm and tactile",
        Style::Line => "rendered as a minimal line icon: uniform rounded continuous strokes about 3 pixels thick at 256 px in sapphire blue (#0A84FF), no fills, no shading, perfectly clean vector outlines on a transparent background",
    };
    let intensity = match strength {
        s if s < 0.35 => "Keep the restyle subtle, close to the original artwork.",
        s if s < 0.7 => "Apply the style with balanced intensity.",
        _ => "Apply the style boldly and fully.",
    };
    let mut p = format!("A high-quality 1:1 app icon of the symbol in the input image, {look}. {intensity} Keep the symbol's silhouette, proportions and meaning exactly; centred with even padding; no text, letters added, watermark or frame other than described.");
    let m = modifier.trim();
    if !m.is_empty() {
        p.push_str(&format!(" Mood and palette: {m}."));
    }
    p
}

// ------------------------------------------------------------------ HTTP

pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
}

pub trait Http: Send + Sync {
    /// `body` is (content type, bytes) for POST; None sends a GET.
    fn send(&self, url: &str, headers: &[(&str, String)], body: Option<(&str, Vec<u8>)>) -> Result<Reply, String>;
}

/// The real network: ureq with the Windows TLS stack (system certificates).
pub struct Net(ureq::Agent);

impl Net {
    pub fn new() -> Net {
        use ureq::tls::{TlsConfig, TlsProvider};
        let cfg = ureq::Agent::config_builder()
            .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).build())
            .timeout_global(Some(Duration::from_secs(240)))
            .http_status_as_error(false)
            .build();
        Net(cfg.into())
    }
}

impl Http for Net {
    fn send(&self, url: &str, headers: &[(&str, String)], body: Option<(&str, Vec<u8>)>) -> Result<Reply, String> {
        let res = match body {
            Some((ct, bytes)) => {
                let mut rq = self.0.post(url).header("Content-Type", ct);
                for (k, v) in headers {
                    rq = rq.header(*k, v.as_str());
                }
                rq.send(&bytes[..])
            }
            None => {
                let mut rq = self.0.get(url);
                for (k, v) in headers {
                    rq = rq.header(*k, v.as_str());
                }
                rq.call()
            }
        };
        let mut r = res.map_err(|e| format!("Couldn't reach {}: {e}", host(url)))?;
        let status = r.status().as_u16();
        let body = r.body_mut().with_config().limit(64 << 20).read_to_vec().map_err(|e| e.to_string())?;
        Ok(Reply { status, body })
    }
}

fn host(url: &str) -> &str {
    url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or(url)
}

/// JSON body of a reply, or the service's own error message for non-2xx answers.
fn json_of(r: Reply, who: &str) -> Result<Value, String> {
    let v: Option<Value> = serde_json::from_slice(&r.body).ok();
    if !(200..300).contains(&r.status) {
        let msg = v
            .as_ref()
            .and_then(|v| v.pointer("/error/message").or_else(|| v.get("detail")).or_else(|| v.pointer("/error/type")).or_else(|| v.get("error")).cloned())
            .map(|m| m.as_str().map(str::to_string).unwrap_or_else(|| m.to_string()))
            .unwrap_or_else(|| String::from_utf8_lossy(&r.body).chars().take(200).collect());
        let hint = match r.status {
            401 | 403 => " Check the API key in Settings → AI Engines.",
            429 => " The service is rate-limiting or out of credit.",
            _ => "",
        };
        return Err(format!("{who} answered {}: {msg}.{hint}", r.status));
    }
    v.ok_or_else(|| format!("{who} sent something that isn't JSON"))
}

enum Part<'a> {
    Text(&'a str),
    File(&'a str, &'a [u8]),
}

fn multipart(fields: &[(&str, Part)]) -> (String, Vec<u8>) {
    let b = "----glyph7d1f0c2a9b";
    let mut out = Vec::new();
    for (name, part) in fields {
        out.extend_from_slice(format!("--{b}\r\n").as_bytes());
        match part {
            Part::Text(t) => out.extend_from_slice(format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n{t}\r\n").as_bytes()),
            Part::File(file, data) => {
                out.extend_from_slice(format!("Content-Disposition: form-data; name=\"{name}\"; filename=\"{file}\"\r\nContent-Type: image/png\r\n\r\n").as_bytes());
                out.extend_from_slice(data);
                out.extend_from_slice(b"\r\n");
            }
        }
    }
    out.extend_from_slice(format!("--{b}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={b}"), out)
}

fn png(img: &RgbaImage) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    let _ = img.write_to(&mut buf, image::ImageFormat::Png);
    buf.into_inner()
}

/// Diffusion models have no alpha: lay the artboard on white first.
fn flatten(img: &RgbaImage) -> RgbaImage {
    let mut out = img.clone();
    for p in out.pixels_mut() {
        let a = p.0[3] as f32 / 255.0;
        for v in &mut p.0[..3] {
            *v = (*v as f32 * a + 255.0 * (1.0 - a)).round() as u8;
        }
        p.0[3] = 255;
    }
    out
}

/// Decode the engine's picture and bring it to the artboard's square size.
fn fit(bytes: &[u8], n: u32) -> Result<RgbaImage, String> {
    let im = image::load_from_memory(bytes).map_err(|e| format!("The engine's picture couldn't be read: {e}"))?.to_rgba8();
    let s = im.width().min(im.height());
    let sq = image::imageops::crop_imm(&im, (im.width() - s) / 2, (im.height() - s) / 2, s, s).to_image();
    Ok(image::imageops::resize(&sq, n, n, image::imageops::FilterType::Lanczos3))
}

pub fn b64_decode(s: &str) -> Result<Vec<u8>, String> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        acc = (acc << 6) | val(c).ok_or("bad base64")?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Ok(out)
}

fn url_enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

// ------------------------------------------------------------------ engines

pub struct OpenAi {
    pub key: String,
    pub http: Arc<dyn Http>,
}

impl IconStylizerProvider for OpenAi {
    fn name(&self) -> &'static str {
        Engine::OpenAI.name()
    }
    fn stylize(&self, src: &RgbaImage, req: &StyleRequest) -> Result<RgbaImage, String> {
        let prompt = style_prompt(req.style, &req.prompt, req.strength);
        let img = png(src);
        let (ct, body) = multipart(&[
            ("model", Part::Text("gpt-image-1")),
            ("prompt", Part::Text(&prompt)),
            ("size", Part::Text("1024x1024")),
            ("background", Part::Text("transparent")),
            ("image", Part::File("artboard.png", &img)),
        ]);
        let r = self.http.send("https://api.openai.com/v1/images/edits", &[("Authorization", format!("Bearer {}", self.key))], Some((&ct, body)))?;
        let v = json_of(r, "OpenAI")?;
        let b64 = v.pointer("/data/0/b64_json").and_then(Value::as_str).ok_or("OpenAI returned no image")?;
        fit(&b64_decode(b64)?, src.width())
    }
}

pub struct Fal {
    pub key: String,
    pub http: Arc<dyn Http>,
}

pub const FAL_URL: &str = "https://fal.run/fal-ai/flux/dev/image-to-image";

impl IconStylizerProvider for Fal {
    fn name(&self) -> &'static str {
        Engine::Fal.name()
    }
    fn stylize(&self, src: &RgbaImage, req: &StyleRequest) -> Result<RgbaImage, String> {
        let body = json!({
            "image_url": format!("data:image/png;base64,{}", crate::registry::base64(&png(&flatten(src)))),
            "prompt": style_prompt(req.style, &req.prompt, req.strength),
            "strength": denoise(req.strength),
            "num_images": 1,
            "output_format": "png",
            "seed": req.seed,
        });
        let auth = [("Authorization", format!("Key {}", self.key))];
        let r = self.http.send(FAL_URL, &auth, Some(("application/json", body.to_string().into_bytes())))?;
        let v = json_of(r, "Fal.ai")?;
        let url = v.pointer("/images/0/url").and_then(Value::as_str).ok_or("Fal.ai returned no image")?;
        let bytes = match url.strip_prefix("data:") {
            Some(d) => b64_decode(d.split_once(',').map(|x| x.1).unwrap_or(""))?,
            None => {
                let r = self.http.send(url, &[], None)?;
                if r.status != 200 {
                    return Err(format!("Couldn't download the Fal.ai image ({})", r.status));
                }
                r.body
            }
        };
        fit(&bytes, src.width())
    }
}

/// How far image-to-image may move from the artboard (keeps the symbol at low strength).
fn denoise(strength: f32) -> f64 {
    ((0.3 + 0.55 * strength.clamp(0.0, 1.0) as f64) * 100.0).round() / 100.0
}

pub struct Comfy {
    pub url: String,
    pub workflow: Option<String>,
    pub http: Arc<dyn Http>,
    pub poll: Duration,
    pub timeout: Duration,
}

/// Built-in img2img graph (API format) used when no workflow file is picked; `{{…}}` are filled in.
const COMFY_IMG2IMG: &str = r#"{
 "1": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "{{ckpt}}"}},
 "2": {"class_type": "LoadImage", "inputs": {"image": "{{image}}"}},
 "3": {"class_type": "VAEEncode", "inputs": {"pixels": ["2", 0], "vae": ["1", 2]}},
 "4": {"class_type": "CLIPTextEncode", "inputs": {"text": "{{prompt}}", "clip": ["1", 1]}},
 "5": {"class_type": "CLIPTextEncode", "inputs": {"text": "{{negative}}", "clip": ["1", 1]}},
 "6": {"class_type": "KSampler", "inputs": {"model": ["1", 0], "positive": ["4", 0], "negative": ["5", 0], "latent_image": ["3", 0], "seed": "{{seed}}", "steps": 24, "cfg": 6.5, "sampler_name": "euler", "scheduler": "normal", "denoise": "{{denoise}}"}},
 "7": {"class_type": "VAEDecode", "inputs": {"samples": ["6", 0], "vae": ["1", 2]}},
 "8": {"class_type": "SaveImage", "inputs": {"images": ["7", 0], "filename_prefix": "glyph"}}
}"#;

/// Replace `{{name}}` placeholders: a string that is exactly a placeholder takes the value's
/// type (numbers stay numbers); placeholders inside longer text are substituted as text.
fn fill(v: &mut Value, vars: &[(&str, Value)]) {
    match v {
        Value::String(s) => {
            for (k, val) in vars {
                let tok = format!("{{{{{k}}}}}");
                if *s == tok {
                    *v = val.clone();
                    return;
                }
                if s.contains(&tok) {
                    *s = s.replace(&tok, &val.as_str().map(str::to_string).unwrap_or_else(|| val.to_string()));
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| fill(x, vars)),
        Value::Object(o) => o.values_mut().for_each(|x| fill(x, vars)),
        _ => {}
    }
}

impl Comfy {
    fn base(&self) -> String {
        let u = if self.url.trim().is_empty() { COMFY_DEFAULT_URL } else { self.url.trim() };
        u.trim_end_matches('/').to_string()
    }
}

impl IconStylizerProvider for Comfy {
    fn name(&self) -> &'static str {
        Engine::Comfy.name()
    }
    fn stylize(&self, src: &RgbaImage, req: &StyleRequest) -> Result<RgbaImage, String> {
        let base = self.base();
        let mut wf: Value = serde_json::from_str(self.workflow.as_deref().unwrap_or(COMFY_IMG2IMG)).map_err(|e| format!("The ComfyUI workflow isn't valid JSON: {e}"))?;
        let text = wf.to_string();
        // 1. upload the artboard
        let img = png(&flatten(src));
        let (ct, body) = multipart(&[("image", Part::File("glyph_artboard.png", &img)), ("overwrite", Part::Text("true"))]);
        let up = json_of(self.http.send(&format!("{base}/upload/image"), &[], Some((&ct, body)))?, "ComfyUI")?;
        let name = up.get("name").and_then(Value::as_str).ok_or("ComfyUI didn't accept the upload")?;
        let image = match up.get("subfolder").and_then(Value::as_str) {
            Some(sub) if !sub.is_empty() => format!("{sub}/{name}"),
            _ => name.to_string(),
        };
        // 2. a checkpoint for the built-in graph: the first one ComfyUI has
        let mut vars = vec![
            ("image", json!(image)),
            ("prompt", json!(style_prompt(req.style, &req.prompt, req.strength))),
            ("negative", json!("blurry, low quality, text, watermark, extra symbols, distorted shape, jpeg artifacts")),
            ("denoise", json!(denoise(req.strength))),
            ("seed", json!(req.seed)),
        ];
        if text.contains("{{ckpt}}") {
            let info = json_of(self.http.send(&format!("{base}/object_info/CheckpointLoaderSimple"), &[], None)?, "ComfyUI")?;
            let ckpt = info.pointer("/CheckpointLoaderSimple/input/required/ckpt_name/0/0").and_then(Value::as_str).ok_or("ComfyUI has no checkpoint models installed")?;
            vars.push(("ckpt", json!(ckpt)));
        }
        fill(&mut wf, &vars);
        // 3. queue it and wait for the result
        let q = json_of(self.http.send(&format!("{base}/prompt"), &[], Some(("application/json", json!({"prompt": wf, "client_id": "glyph"}).to_string().into_bytes())))?, "ComfyUI")?;
        let id = q.get("prompt_id").and_then(Value::as_str).ok_or("ComfyUI didn't queue the workflow")?.to_string();
        let start = std::time::Instant::now();
        let out = loop {
            let h = json_of(self.http.send(&format!("{base}/history/{id}"), &[], None)?, "ComfyUI")?;
            if let Some(job) = h.get(&id) {
                if job.pointer("/status/status_str").and_then(Value::as_str) == Some("error") {
                    return Err("ComfyUI reported an error running the workflow (see its console)".into());
                }
                let imgs = job.get("outputs").and_then(Value::as_object).and_then(|o| o.values().find_map(|n| n.get("images").and_then(|i| i.get(0)).cloned()));
                if let Some(i) = imgs {
                    break i;
                }
            }
            if start.elapsed() > self.timeout {
                return Err("ComfyUI took too long (no image after the timeout)".into());
            }
            std::thread::sleep(self.poll);
        };
        let g = |k: &str| url_enc(out.get(k).and_then(Value::as_str).unwrap_or(""));
        let r = self.http.send(&format!("{base}/view?filename={}&subfolder={}&type={}", g("filename"), g("subfolder"), g("type")), &[], None)?;
        if r.status != 200 {
            return Err(format!("Couldn't download the ComfyUI image ({})", r.status));
        }
        fit(&r.body, src.width())
    }
}

/// The provider for an engine, or a short reason it isn't ready yet (missing key, bad workflow).
pub fn provider(engine: Engine, cfg: &Config, key: impl Fn(&str) -> Option<String>, http: Arc<dyn Http>) -> Result<Arc<dyn IconStylizerProvider>, String> {
    let need_key = |e: Engine| -> Result<String, String> {
        key(e.key_target().unwrap_or_default()).filter(|k| !k.trim().is_empty()).ok_or_else(|| format!("{} needs an API key.", e.name()))
    };
    Ok(match engine {
        Engine::Local => Arc::new(LocalShader),
        Engine::OpenAI => Arc::new(OpenAi { key: need_key(engine)?, http }),
        Engine::Fal => Arc::new(Fal { key: need_key(engine)?, http }),
        Engine::Comfy => {
            let workflow = if cfg.comfy_workflow.trim().is_empty() {
                None
            } else {
                Some(std::fs::read_to_string(&cfg.comfy_workflow).map_err(|e| format!("Couldn't read the ComfyUI workflow: {e}"))?)
            };
            Arc::new(Comfy { url: cfg.comfy_url.clone(), workflow, http, poll: Duration::from_millis(800), timeout: Duration::from_secs(300) })
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// One recorded request: URL, headers, (content type, body).
    type Seen = (String, Vec<(String, String)>, Option<(String, Vec<u8>)>);

    /// Canned replies by URL substring; records every request.
    struct Mock {
        routes: Vec<(&'static str, u16, Vec<u8>)>,
        seen: Mutex<Vec<Seen>>,
        hist_calls: Mutex<u32>,
    }

    impl Mock {
        fn new(routes: Vec<(&'static str, u16, Vec<u8>)>) -> Arc<Mock> {
            Arc::new(Mock { routes, seen: Mutex::new(vec![]), hist_calls: Mutex::new(0) })
        }
        fn req(&self, part: &str) -> Seen {
            self.seen.lock().unwrap().iter().find(|r| r.0.contains(part)).cloned().unwrap_or_else(|| panic!("no request to {part}"))
        }
    }

    impl Http for Mock {
        fn send(&self, url: &str, headers: &[(&str, String)], body: Option<(&str, Vec<u8>)>) -> Result<Reply, String> {
            self.seen.lock().unwrap().push((url.into(), headers.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(), body.map(|(c, b)| (c.into(), b))));
            if url.contains("/history/") {
                // the first poll finds the job still running
                let mut n = self.hist_calls.lock().unwrap();
                *n += 1;
                if *n == 1 {
                    return Ok(Reply { status: 200, body: b"{}".to_vec() });
                }
            }
            let (_, status, body) = self.routes.iter().find(|r| url.contains(r.0)).ok_or(format!("unexpected request {url}"))?;
            Ok(Reply { status: *status, body: body.clone() })
        }
    }

    fn src() -> RgbaImage {
        RgbaImage::from_pixel(64, 64, image::Rgba([10, 132, 255, 255]))
    }
    fn out_png() -> Vec<u8> {
        png(&RgbaImage::from_pixel(32, 32, image::Rgba([200, 30, 30, 255])))
    }
    fn req() -> StyleRequest {
        StyleRequest { style: Style::Glass, strength: 0.75, accent: [10, 132, 255], prompt: "ocean night".into(), seed: 7, mono: false }
    }
    fn red(im: &RgbaImage) -> bool {
        let p = im.get_pixel(32, 32).0;
        p[0] > 150 && p[2] < 80
    }

    #[test]
    fn prompts_describe_each_style_with_modifier_and_strength() {
        for s in Style::ALL {
            let p = style_prompt(s, " neon ", 0.9);
            assert!(p.contains("Mood and palette: neon.") && p.contains("boldly"), "{p}");
        }
        assert!(style_prompt(Style::Glass, "", 0.5).contains("glassmorphism"));
        assert!(style_prompt(Style::Line, "", 0.2).contains("subtle") && !style_prompt(Style::Line, "", 0.2).contains("Mood"));
        assert!(style_prompt(Style::Skeuo, "", 0.5).contains("brushed anodized aluminium"));
    }

    #[test]
    fn openai_sends_multipart_edit_and_decodes_the_image() {
        let resp = json!({"data": [{"b64_json": crate::registry::base64(&out_png())}]}).to_string().into_bytes();
        let m = Mock::new(vec![("api.openai.com/v1/images/edits", 200, resp)]);
        let out = OpenAi { key: "sk-test".into(), http: m.clone() }.stylize(&src(), &req()).unwrap();
        assert_eq!((out.width(), out.height()), (64, 64), "scaled to the artboard size");
        assert!(red(&out));
        let (_, headers, body) = m.req("images/edits");
        assert!(headers.contains(&("Authorization".into(), "Bearer sk-test".into())));
        let (ct, body) = body.unwrap();
        assert!(ct.starts_with("multipart/form-data; boundary="));
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("gpt-image-1") && text.contains("glassmorphism") && text.contains("ocean night") && text.contains("filename=\"artboard.png\""));
        assert!(body.windows(4).any(|w| w == b"\x89PNG"), "the artboard goes up as a PNG file");
    }

    #[test]
    fn service_errors_come_back_readable() {
        let m = Mock::new(vec![("images/edits", 401, br#"{"error":{"message":"Incorrect API key provided"}}"#.to_vec())]);
        let e = OpenAi { key: "bad".into(), http: m }.stylize(&src(), &req()).unwrap_err();
        assert!(e.contains("401") && e.contains("Incorrect API key") && e.contains("Settings → AI Engines"), "{e}");
    }

    #[test]
    fn fal_posts_json_with_data_uri_and_downloads_the_result() {
        let resp = json!({"images": [{"url": "https://v3.fal.media/files/out.png"}]}).to_string().into_bytes();
        let m = Mock::new(vec![("fal.run/fal-ai/flux", 200, resp), ("fal.media/files/out.png", 200, out_png())]);
        let out = Fal { key: "fal-test".into(), http: m.clone() }.stylize(&src(), &req()).unwrap();
        assert!(red(&out) && out.width() == 64);
        let (_, headers, body) = m.req("fal.run");
        assert!(headers.contains(&("Authorization".into(), "Key fal-test".into())));
        let v: Value = serde_json::from_slice(&body.unwrap().1).unwrap();
        assert!(v["image_url"].as_str().unwrap().starts_with("data:image/png;base64,iVBOR"));
        let s = v["strength"].as_f64().unwrap();
        assert!((0.3..=0.85).contains(&s), "strength {s}");
        assert_eq!(v["seed"], 7);
    }

    #[test]
    fn comfy_uploads_queues_polls_and_fetches() {
        let m = Mock::new(vec![
            ("/upload/image", 200, br#"{"name":"glyph_artboard.png","subfolder":"","type":"input"}"#.to_vec()),
            ("/object_info/CheckpointLoaderSimple", 200, br#"{"CheckpointLoaderSimple":{"input":{"required":{"ckpt_name":[["sdxl_base.safetensors","other.ckpt"]]}}}}"#.to_vec()),
            ("/prompt", 200, br#"{"prompt_id":"abc-1"}"#.to_vec()),
            ("/history/abc-1", 200, br#"{"abc-1":{"status":{"status_str":"success"},"outputs":{"8":{"images":[{"filename":"glyph_00001_.png","subfolder":"","type":"output"}]}}}}"#.to_vec()),
            ("/view?", 200, out_png()),
        ]);
        let c = Comfy { url: "http://127.0.0.1:8188/".into(), workflow: None, http: m.clone(), poll: Duration::ZERO, timeout: Duration::from_secs(5) };
        let out = c.stylize(&src(), &req()).unwrap();
        assert!(red(&out));
        let (_, _, body) = m.req("/prompt");
        let v: Value = serde_json::from_slice(&body.unwrap().1).unwrap();
        let g = &v["prompt"];
        assert_eq!(g["1"]["inputs"]["ckpt_name"], "sdxl_base.safetensors");
        assert_eq!(g["2"]["inputs"]["image"], "glyph_artboard.png");
        assert!(g["6"]["inputs"]["denoise"].is_f64() && g["6"]["inputs"]["seed"] == 7, "placeholders keep their number types");
        assert!(g["4"]["inputs"]["text"].as_str().unwrap().contains("glassmorphism"));
        assert!(m.req("/view?").0.ends_with("filename=glyph_00001_.png&subfolder=&type=output"));
        assert_eq!(*m.hist_calls.lock().unwrap(), 2, "polled until the image was ready");
    }

    #[test]
    fn comfy_uses_a_custom_workflow_without_asking_for_checkpoints() {
        let wf = r#"{"9":{"class_type":"LoadImage","inputs":{"image":"{{image}}"}},"10":{"class_type":"X","inputs":{"text":"icon: {{prompt}}"}}}"#;
        let m = Mock::new(vec![
            ("/upload/image", 200, br#"{"name":"a.png","subfolder":"glyph"}"#.to_vec()),
            ("/prompt", 200, br#"{"prompt_id":"p2"}"#.to_vec()),
            ("/history/p2", 200, br#"{"p2":{"outputs":{"11":{"images":[{"filename":"o.png","subfolder":"","type":"output"}]}}}}"#.to_vec()),
            ("/view?", 200, out_png()),
        ]);
        Comfy { url: String::new(), workflow: Some(wf.into()), http: m.clone(), poll: Duration::ZERO, timeout: Duration::from_secs(5) }.stylize(&src(), &req()).unwrap();
        assert!(m.req("/upload").0.starts_with(COMFY_DEFAULT_URL), "empty URL falls back to the local default");
        let v: Value = serde_json::from_slice(&m.req("/prompt").2.unwrap().1).unwrap();
        assert_eq!(v["prompt"]["9"]["inputs"]["image"], "glyph/a.png");
        assert!(v["prompt"]["10"]["inputs"]["text"].as_str().unwrap().starts_with("icon: A high-quality"));
        assert!(m.seen.lock().unwrap().iter().all(|r| !r.0.contains("object_info")));
    }

    #[test]
    fn engines_without_a_key_explain_what_is_missing() {
        let http: Arc<dyn Http> = Mock::new(vec![]);
        let cfg = Config::default();
        assert!(provider(Engine::Local, &cfg, |_| None, http.clone()).is_ok());
        let e = provider(Engine::OpenAI, &cfg, |_| None, http.clone()).err().unwrap();
        assert_eq!(e, "OpenAI Image Edit needs an API key.");
        assert!(provider(Engine::Fal, &cfg, |_| Some("  ".into()), http.clone()).is_err(), "blank key counts as missing");
        let p = provider(Engine::Fal, &cfg, |t| (t == "Glyph/fal").then(|| "k".into()), http.clone()).unwrap();
        assert_eq!(p.name(), "Fal.ai Flux");
        assert!(provider(Engine::Comfy, &cfg, |_| None, http).is_ok(), "ComfyUI needs no key");
    }

    #[test]
    fn base64_round_trips() {
        for data in [&b""[..], b"M", b"Ma", b"Man", b"\x00\xff\x10binary\x89PNG"] {
            assert_eq!(b64_decode(&crate::registry::base64(data)).unwrap(), data);
        }
    }
}
