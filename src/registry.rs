//! The self-describing Action Code registry: every code, its typed arguments and whether it
//! changes Windows. App-free on purpose, so the small `glyph-mcp` program can build it too.
//! Action Codes read like `icon.apply id=ft:.pdf icon="C:\Icons\pdf.ico"` or, as a link,
//! `glyph://icon.apply?id=ft:.pdf&icon=C%3A%5CIcons%5Cpdf.ico`.
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const SCHEME: &str = "glyph://";

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Text,
    Num(f64, f64),
    Bool,
    Choice(&'static [&'static str]),
}

/// (name, description, required, kind)
pub type Arg = (&'static str, &'static str, bool, Kind);

pub struct Def {
    pub code: &'static str,
    pub title: &'static str,
    pub args: &'static [Arg],
    /// Writes to Windows (registry, folders, shortcuts or files): needs the user's OK when an assistant asks.
    pub mutating: bool,
}

const ID: Arg = ("id", "Target id from targets.list, e.g. ft:.pdf, sys:thispc, dir:downloads, app:<shortcut path>", true, Kind::Text);
const SCOPE: Arg = ("scope", "Which artboards: focused (default), selected or all", false, Kind::Choice(&["focused", "selected", "all"]));
const ARTBOARD: Arg = ("artboard", "Artboard index from editor.list (default: the focused one)", false, Kind::Num(0.0, 23.0));
const VIEWS: &[&str] = &["overview", "editor", "settings", "windows", "apps", "files", "live", "profiles", "personalize", "troubleshoot"];
const STYLES: &[&str] = &["glass", "mesh", "skeuo", "neu", "line"];
// "live" stays accepted for old links: it opens the Live Folders page (no longer a Settings tab)
const TABS: &[&str] = &["preferences", "personalize", "guard", "live", "troubleshoot", "backup", "ai", "about"];

pub const ACTIONS: &[Def] = &[
    // navigation
    Def {
        code: "nav.open",
        title: "Open a view, optionally with a target selected in QuickLook",
        args: &[("view", "Which view", true, Kind::Choice(VIEWS)), ("item", "Target id to select (windows, apps, files views)", false, Kind::Text), ("tab", "Settings tab", false, Kind::Choice(TABS))],
        mutating: false,
    },
    Def { code: "nav.overview", title: "Go to Overview", args: &[], mutating: false },
    Def { code: "nav.files", title: "Go to File Types", args: &[], mutating: false },
    Def { code: "nav.windows", title: "Go to Windows icons", args: &[], mutating: false },
    Def { code: "nav.apps", title: "Go to Apps", args: &[], mutating: false },
    Def { code: "nav.editor", title: "Go to Icon Editor", args: &[], mutating: false },
    Def { code: "nav.profiles", title: "Go to Profiles", args: &[], mutating: false },
    Def { code: "nav.live", title: "Go to Live Folders", args: &[], mutating: false },
    Def { code: "nav.personalize", title: "Go to Personalize", args: &[], mutating: false },
    Def { code: "nav.troubleshoot", title: "Go to Troubleshoot", args: &[], mutating: false },
    Def { code: "nav.settings", title: "Go to Settings", args: &[("tab", "Settings tab", false, Kind::Choice(TABS))], mutating: false },
    // discovery
    Def { code: "state.summary", title: "Summary of the app's current state, including Icon Editor artboards", args: &[], mutating: false },
    Def {
        code: "targets.list",
        title: "List icons you can change (file types, Windows icons, apps)",
        args: &[
            ("kind", "Which list (default all)", false, Kind::Choice(&["files", "windows", "apps", "all"])),
            ("query", "Filter by name", false, Kind::Text),
            ("custom", "Only customized ones", false, Kind::Bool),
            ("limit", "Max results (default 50)", false, Kind::Num(1.0, 500.0)),
        ],
        mutating: false,
    },
    Def { code: "icons.custom", title: "List icons that are currently customized", args: &[], mutating: false },
    Def { code: "styles.list", title: "List Icon Editor styles", args: &[], mutating: false },
    Def { code: "profiles.list", title: "List saved profiles", args: &[], mutating: false },
    Def { code: "actions.list", title: "List every Action Code with its arguments", args: &[], mutating: false },
    // icons
    Def { code: "icon.apply", title: "Set a target's icon from a file", args: &[ID, ("icon", "Icon file: .ico/.png/.jpg, or an .exe/.dll with ,index", true, Kind::Text)], mutating: true },
    Def { code: "icon.restore", title: "Put a target's original icon back", args: &[ID], mutating: true },
    Def { code: "icon.reset_all", title: "Put every changed icon back", args: &[], mutating: true },
    // icon editor (multi-artboard canvas)
    Def {
        code: "editor.load",
        title: "Add icons or pictures to the Icon Editor as artboards",
        args: &[("id", "Target id, or several separated by |", false, Kind::Text), ("path", "Picture file (PNG, SVG, ICO, JPG), or several separated by |", false, Kind::Text)],
        mutating: false,
    },
    Def { code: "editor.list", title: "List the Icon Editor's artboards (index, name, target, selected, styled)", args: &[], mutating: false },
    Def {
        code: "editor.select",
        title: "Choose which artboards are selected (and focused)",
        args: &[("artboards", "all, none, or indexes like 0,2", true, Kind::Text), ("focus", "Index to focus", false, Kind::Num(0.0, 23.0))],
        mutating: false,
    },
    Def { code: "editor.close", title: "Close artboards in the Icon Editor (the targets' icons are not touched)", args: &[("artboards", "all, or indexes like 0,2", true, Kind::Text)], mutating: false },
    Def {
        code: "editor.adjust",
        title: "Change adjustments on artboards",
        args: &[
            ("scale", "Padding / scale", false, Kind::Num(0.5, 1.0)),
            ("radius", "Corner radius", false, Kind::Num(0.0, 1.0)),
            ("squircle", "Squircle mask", false, Kind::Bool),
            ("remove_bg", "Remove a solid background", false, Kind::Bool),
            ("bg_mode", "Background removal: off, corners or global", false, Kind::Text),
            ("bg_tolerance", "Background colour tolerance", false, Kind::Num(0.0, 1.0)),
            ("bg_feather", "Background edge feather", false, Kind::Num(0.0, 1.0)),
            ("shadow", "Drop shadow", false, Kind::Num(0.0, 1.0)),
            ("tint", "Accent tint strength", false, Kind::Num(0.0, 1.0)),
            ("accent", "Accent colour like #0a84ff", false, Kind::Text),
            SCOPE,
        ],
        mutating: false,
    },
    Def {
        code: "editor.stylize",
        title: "Restyle artboards (focused, selected or all)",
        args: &[("style", "Style", true, Kind::Choice(STYLES)), ("strength", "Style strength", false, Kind::Num(0.0, 1.0)), ("prompt", "Prompt modifier, e.g. warm, neon, pastel", false, Kind::Text), SCOPE],
        mutating: false,
    },
    Def { code: "editor.preview", title: "Get an artboard's result as a PNG picture", args: &[("size", "Pixels (default 256)", false, Kind::Num(16.0, 1024.0)), ARTBOARD], mutating: false },
    Def {
        code: "editor.export",
        title: "Save artboards as .ico or .png (focused: path is a file; selected/all: path is a folder)",
        args: &[("format", "File format", true, Kind::Choice(&["ico", "png"])), ("path", "Full file path (focused) or folder (selected/all)", true, Kind::Text), SCOPE],
        mutating: true,
    },
    Def { code: "editor.apply", title: "Apply an artboard's result to a target", args: &[ID, ARTBOARD], mutating: true },
    // live folders, profiles, misc
    Def {
        code: "folder.live_set",
        title: "Set Live Folders: turn on/off, pick a colour preset and/or a folder style",
        args: &[
            ("enabled", "Paint folders (true) or put them back (false)", false, Kind::Bool),
            ("preset", "Colour preset 0 to 9", false, Kind::Num(0.0, 9.0)),
            ("base", "Folder style the icon is drawn on", false, Kind::Choice(&["win11", "win10", "macos"])),
        ],
        mutating: true,
    },
    Def { code: "profile.apply", title: "Switch to a saved profile", args: &[("name", "Profile name", true, Kind::Text)], mutating: true },
    Def { code: "profile.save", title: "Save current icons as a profile", args: &[("name", "Profile name", true, Kind::Text)], mutating: false },
    Def { code: "settings.theme", title: "Change the app theme", args: &[("value", "Theme", true, Kind::Choice(&["light", "dark", "system"]))], mutating: false },
    Def { code: "cache.refresh", title: "Refresh the Windows icon cache", args: &[], mutating: false },
    Def { code: "shortcuts.repair", title: "Repair shortcuts with missing icons", args: &[], mutating: true },
];

/// Old names keep working: (alias, canonical code, extra args).
/// (alias, canonical code, extra args)
pub type Alias = (&'static str, &'static str, &'static [(&'static str, &'static str)]);

pub const ALIASES: &[Alias] = &[
    ("editor.open", "editor.load", &[]),
    ("editor.style", "editor.stylize", &[]),
    ("icon.reset", "icon.restore", &[]),
    ("live.on", "folder.live_set", &[("enabled", "true")]),
    ("live.off", "folder.live_set", &[("enabled", "false")]),
    ("live.color", "folder.live_set", &[]),
];

pub fn def(code: &str) -> Option<&'static Def> {
    let code = ALIASES.iter().find(|a| a.0 == code).map(|a| a.1).unwrap_or(code);
    ACTIONS.iter().find(|d| d.code == code)
}

/// JSON Schema for one action's arguments (MCP `inputSchema`).
pub fn schema(d: &Def) -> Value {
    let mut props = serde_json::Map::new();
    for (n, desc, _, kind) in d.args {
        let p = match kind {
            Kind::Text => json!({"type": "string", "description": desc}),
            Kind::Bool => json!({"type": "boolean", "description": desc}),
            Kind::Num(lo, hi) => json!({"type": "number", "minimum": lo, "maximum": hi, "description": desc}),
            Kind::Choice(c) => json!({"type": "string", "enum": c, "description": desc}),
        };
        props.insert(n.to_string(), p);
    }
    if d.mutating {
        props.insert("preview_only".into(), json!({"type": "boolean", "description": "Show what would change without changing anything (same as dry_run)"}));
        props.insert("dry_run".into(), json!({"type": "boolean", "description": "Same as preview_only"}));
    }
    let req: Vec<&str> = d.args.iter().filter(|a| a.2).map(|a| a.0).collect();
    json!({"type": "object", "properties": props, "required": req, "additionalProperties": false})
}

pub fn actions_json() -> Value {
    json!({
        "actions": ACTIONS.iter().map(|d| json!({"code": d.code, "title": d.title, "changes_system": d.mutating, "uri": format!("{SCHEME}{}", d.code), "schema": schema(d)})).collect::<Vec<_>>(),
        "aliases": ALIASES.iter().map(|a| json!({"alias": a.0, "code": a.1})).collect::<Vec<_>>(),
    })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cmd {
    pub code: String,
    pub args: BTreeMap<String, String>,
}

impl Cmd {
    pub fn new(code: &str) -> Cmd {
        Cmd { code: code.into(), args: BTreeMap::new() }
    }

    pub fn with(mut self, k: &str, v: impl Into<String>) -> Cmd {
        self.args.insert(k.into(), v.into());
        self
    }

    /// Old names to their current code; `preview_only` is the friendly name for `dry_run`.
    pub fn resolved(mut self) -> Cmd {
        if let Some((_, code, extra)) = ALIASES.iter().find(|a| a.0 == self.code) {
            self.code = code.to_string();
            for (k, v) in extra.iter() {
                self.args.entry(k.to_string()).or_insert(v.to_string());
            }
        }
        if let Some(v) = self.args.remove("preview_only") {
            self.args.entry("dry_run".into()).or_insert(v);
        }
        self
    }

    /// Parses `code key=value key="quoted value"` or a `glyph://` link.
    pub fn parse(s: &str) -> Result<Cmd, String> {
        let s = s.trim();
        if s.len() >= SCHEME.len() && s[..SCHEME.len()].eq_ignore_ascii_case(SCHEME) {
            return Self::parse_uri(&s[SCHEME.len()..]).map(Cmd::resolved);
        }
        let mut toks = vec![];
        let (mut cur, mut quoted, mut any, mut slashes) = (String::new(), false, false, 0usize);
        for c in s.chars() {
            if c == '\\' {
                slashes += 1;
                continue;
            }
            // Windows quoting: backslashes are literal (C:\Icons) unless they precede a quote, where
            // 2n of them are n plus a closing/opening quote and 2n+1 are n plus a literal quote
            if c == '"' {
                cur.extend(std::iter::repeat_n('\\', slashes / 2));
                if slashes % 2 == 1 {
                    cur.push('"');
                    slashes = 0;
                    continue;
                }
            } else {
                cur.extend(std::iter::repeat_n('\\', slashes));
            }
            slashes = 0;
            match c {
                '"' => {
                    quoted = !quoted;
                    any = true;
                }
                c if c.is_whitespace() && !quoted => {
                    if any || !cur.is_empty() {
                        toks.push(std::mem::take(&mut cur));
                    }
                    any = false;
                }
                c => cur.push(c),
            }
        }
        cur.extend(std::iter::repeat_n('\\', slashes));
        if any || !cur.is_empty() {
            toks.push(cur);
        }
        let mut it = toks.into_iter();
        let code = it.next().filter(|c| !c.is_empty()).ok_or("Empty action")?.to_lowercase();
        let mut cmd = Cmd::new(&code);
        for t in it {
            let (k, v) = t.split_once('=').ok_or(format!("Expected key=value, got `{t}`"))?;
            cmd.args.insert(k.to_lowercase(), v.to_string());
        }
        Ok(cmd.resolved())
    }

    fn parse_uri(rest: &str) -> Result<Cmd, String> {
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let code = decode(path.trim_matches('/')).replace('/', ".").to_lowercase();
        if code.is_empty() {
            return Err("Empty action in link".into());
        }
        let mut cmd = Cmd::new(&code);
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, "true"));
            cmd.args.insert(decode(k).to_lowercase(), decode(v));
        }
        Ok(cmd)
    }

    /// Arguments from a JSON object (bridge / MCP), stringified the way typed args expect.
    pub fn from_json(code: &str, args: &Value) -> Result<Cmd, String> {
        if code.is_empty() {
            return Err("Missing action code".into());
        }
        let mut cmd = Cmd::new(&code.to_lowercase());
        if let Some(m) = args.as_object() {
            for (k, v) in m {
                let s = match v {
                    Value::String(s) => s.clone(),
                    Value::Null => continue,
                    other => other.to_string(),
                };
                cmd.args.insert(k.to_lowercase(), s);
            }
        }
        Ok(cmd.resolved())
    }

    pub fn text(&self) -> String {
        let mut s = self.code.clone();
        for (k, v) in &self.args {
            if v.contains(char::is_whitespace) || v.is_empty() || v.contains('"') {
                s += &format!(" {k}=\"{}\"", quote(v));
            } else {
                s += &format!(" {k}={v}");
            }
        }
        s
    }

    pub fn uri(&self) -> String {
        let q: Vec<String> = self.args.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect();
        if q.is_empty() {
            format!("{SCHEME}{}", self.code)
        } else {
            format!("{SCHEME}{}?{}", self.code, q.join("&"))
        }
    }

    pub fn get(&self, k: &str) -> Option<&str> {
        self.args.get(k).map(String::as_str).filter(|v| !v.is_empty())
    }

    pub fn need(&self, k: &str) -> Result<&str, String> {
        self.get(k).ok_or(format!("Missing `{k}` (see actions.list)"))
    }

    pub fn flag(&self, k: &str) -> bool {
        self.get(k).is_some_and(|v| ["true", "1", "yes", "on"].iter().any(|t| v.eq_ignore_ascii_case(t)))
    }

    /// A number argument, checked against the registry's range (accepts 75% for 0.75 on 0..1 args).
    pub fn num(&self, k: &str) -> Option<Result<f32, String>> {
        let v = self.get(k)?.trim();
        let range = def(&self.code).and_then(|d| d.args.iter().find(|a| a.0 == k)).and_then(|a| if let Kind::Num(lo, hi) = a.3 { Some((lo as f32, hi as f32)) } else { None });
        let pct = v.ends_with('%');
        Some(v.trim_end_matches('%').trim().parse::<f32>().ok().filter(|x| x.is_finite()).ok_or(format!("`{k}` must be a number")).and_then(|x| {
            let x = match (pct, range) {
                (false, _) => x,
                (true, Some((_, hi))) if hi <= 1.0 => x / 100.0,
                (true, _) => return Err(format!("`{k}` doesn't take a percentage")),
            };
            match range {
                Some((lo, hi)) if x < lo || x > hi => Err(format!("`{k}` must be between {lo} and {hi}")),
                _ => Ok(x),
            }
        }))
    }

    /// A whole-number argument (an index or a size): range-checked like [`Cmd::num`], and
    /// fractions are refused rather than truncated.
    pub fn int(&self, k: &str) -> Option<Result<usize, String>> {
        self.num(k).map(|r| r.and_then(|x| if x >= 0.0 && x.fract() == 0.0 { Ok(x as usize) } else { Err(format!("`{k}` must be a whole number, 0 or more")) }))
    }

    pub fn needs_confirm(&self) -> bool {
        def(&self.code).is_some_and(|d| d.mutating) && !self.flag("dry_run")
    }
}

/// The inside of a quoted value for [`Cmd::text`], so [`Cmd::parse`] reads it back unchanged.
fn quote(v: &str) -> String {
    let mut out = String::with_capacity(v.len() + 2);
    let mut slashes = 0;
    for c in v.chars() {
        if c == '"' {
            // the n backslashes already written become 2n+1: n literal ones and an escaped quote
            out.extend(std::iter::repeat_n('\\', slashes + 1));
        }
        slashes = if c == '\\' { slashes + 1 } else { 0 };
        out.push(c);
    }
    // backslashes right before the closing quote are doubled so they stay literal
    out.extend(std::iter::repeat_n('\\', slashes));
    out
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => match std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()).ok_or(()) {
                Ok(v) => {
                    out.push(v);
                    i += 2;
                }
                Err(_) => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn encode(s: &str) -> String {
    s.bytes().map(|c| if c.is_ascii_alphanumeric() || b"-_.~:".contains(&c) { (c as char).to_string() } else { format!("%{c:02X}") }).collect()
}

pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            if k <= c.len() {
                out.push(T[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_text_and_links_the_same_way() {
        let a = Cmd::parse(r#"icon.apply id=ft:.pdf icon="C:\My Icons\pdf.ico,0""#).unwrap();
        assert_eq!(a.code, "icon.apply");
        assert_eq!(a.get("icon"), Some(r"C:\My Icons\pdf.ico,0"));
        assert_eq!(Cmd::parse(&a.uri()).unwrap(), a);
        assert_eq!(Cmd::parse(&a.text()).unwrap(), a);
        let n = Cmd::parse("glyph://nav/settings?tab=live").unwrap();
        assert_eq!((n.code.as_str(), n.get("tab")), ("nav.settings", Some("live")));
        assert!(Cmd::parse("icon.apply oops").is_err());
        assert!(Cmd::parse("icon.restore id=x").unwrap().needs_confirm());
        assert!(!Cmd::parse("icon.restore id=x preview_only=true").unwrap().needs_confirm());
    }

    #[test]
    fn old_names_still_work() {
        assert_eq!(Cmd::parse("icon.reset id=ft:.pdf").unwrap().code, "icon.restore");
        let l = Cmd::parse("glyph://live.on").unwrap();
        assert_eq!((l.code.as_str(), l.get("enabled")), ("folder.live_set", Some("true")));
        assert_eq!(Cmd::parse("editor.style name=glass").unwrap().code, "editor.stylize");
        assert!(def("editor.open").is_some_and(|d| d.code == "editor.load"));
        for (alias, code, _) in ALIASES {
            assert!(def(code).is_some(), "{alias} points at unknown {code}");
            assert!(ACTIONS.iter().all(|d| d.code != *alias), "{alias} is both an alias and a code");
        }
    }

    #[test]
    fn every_code_round_trips_as_a_link_and_has_a_valid_schema() {
        let mut seen = std::collections::HashSet::new();
        for d in ACTIONS {
            assert!(seen.insert(d.code), "duplicate {}", d.code);
            assert!(d.code.chars().all(|c| c.is_ascii_lowercase() || c == '.' || c == '_'));
            let mut c = Cmd::new(d.code);
            for a in d.args {
                c.args.insert(a.0.into(), "C:\\A b\\c&d=e.ico".into());
            }
            assert_eq!(Cmd::parse(&c.uri()).unwrap(), c, "{}", d.code);
            let s = schema(d);
            assert_eq!(s["type"], "object");
            for r in s["required"].as_array().unwrap() {
                assert!(s["properties"].get(r.as_str().unwrap()).is_some(), "{}: required arg missing", d.code);
            }
        }
    }

    #[test]
    fn numbers_are_range_checked() {
        let c = Cmd::parse("editor.stylize style=glass strength=75%").unwrap();
        assert_eq!(c.num("strength"), Some(Ok(0.75)));
        // out of range is refused, never silently divided by 100
        assert!(Cmd::parse("editor.stylize style=glass strength=80").unwrap().num("strength").unwrap().is_err());
        assert!(Cmd::parse("editor.preview size=50%").unwrap().num("size").unwrap().is_err(), "% only on 0..1 args");
        for bad in ["NaN", "nan", "inf", "-inf", "infinity", "abc", ""] {
            let c = Cmd::new("editor.stylize").with("strength", bad);
            assert!(c.num("strength").is_none_or(|r| r.is_err()), "{bad} accepted");
        }
        assert!(Cmd::parse("editor.preview size=1024").unwrap().num("size").unwrap().is_ok());
        assert!(Cmd::parse("editor.preview size=2048").unwrap().num("size").unwrap().is_err());
        assert!(Cmd::parse("editor.adjust scale=0.2").unwrap().num("scale").unwrap().is_err());
        assert!(Cmd::parse("folder.live_set preset=12").unwrap().num("preset").unwrap().is_err());
    }

    #[test]
    fn whole_numbers_refuse_fractions_and_negatives() {
        assert_eq!(Cmd::parse("editor.apply id=x artboard=23").unwrap().int("artboard"), Some(Ok(23)));
        assert!(Cmd::parse("editor.apply id=x artboard=24").unwrap().int("artboard").unwrap().is_err());
        assert!(Cmd::parse("editor.apply id=x artboard=1.5").unwrap().int("artboard").unwrap().is_err());
        assert!(Cmd::parse("editor.apply id=x artboard=-1").unwrap().int("artboard").unwrap().is_err());
        assert!(Cmd::parse("folder.live_set preset=NaN").unwrap().int("preset").unwrap().is_err());
        assert_eq!(Cmd::parse("folder.live_set preset=9").unwrap().int("preset"), Some(Ok(9)));
    }

    #[test]
    fn flags_ignore_case() {
        for t in ["true", "True", "YES", "ON", "1"] {
            assert!(Cmd::new("x").with("f", t).flag("f"), "{t}");
        }
        for f in ["false", "No", "off", "0", "maybe"] {
            assert!(!Cmd::new("x").with("f", f).flag("f"), "{f}");
        }
    }

    #[test]
    fn escaped_quotes_round_trip() {
        let c = Cmd::parse(r#"profile.save name="My \"best\" set""#).unwrap();
        assert_eq!(c.get("name"), Some(r#"My "best" set"#));
        for v in [r#"say "hi""#, r"C:\My Icons\", r"C:\Icons\pdf.ico", r#"a\"b"#, r#"""#, r"\\server\share x\"] {
            let c = Cmd::new("profile.save").with("name", v);
            assert_eq!(Cmd::parse(&c.text()).unwrap(), c, "{v} via {}", c.text());
        }
        // backslashes that don't precede a quote stay literal, unquoted too
        assert_eq!(Cmd::parse(r"icon.apply id=x icon=C:\a\b.ico").unwrap().get("icon"), Some(r"C:\a\b.ico"));
    }

    #[test]
    fn views_cover_every_nav_page() {
        for v in ["personalize", "troubleshoot"] {
            assert!(VIEWS.contains(&v));
        }
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }
}
