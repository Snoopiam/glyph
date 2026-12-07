//! The App side of the unified command layer: [`App::run`] is the single dispatcher behind the
//! Ctrl+K bar, `glyph://` links, `--run` scripts and the MCP bridge. The catalog of codes and
//! their typed arguments lives in registry.rs.
use crate::app::{App, Page};
use crate::iconedit::{self, Style};
pub use crate::registry::*;
use crate::state;
use crate::winsys;
use eframe::egui;
use serde_json::{json, Value};

pub fn style_code(s: Style) -> &'static str {
    match s {
        Style::Glass => "glass",
        Style::Mesh => "mesh",
        Style::Skeuo => "skeuo",
        Style::Neu => "neu",
        Style::Line => "line",
    }
}

impl App {
    /// Handle requests from the bridge (MCP, links, scripts). Read-only actions and previews run
    /// at once; anything that writes to Windows waits for the user's Allow unless they opted out.
    pub fn pump_bridge(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.bridge_rx {
            while let Ok(r) = rx.try_recv() {
                self.ext.push_back(r);
            }
        }
        if self.catalog_loading() {
            return; // target ids can't be checked yet; the catalog thread repaints when it lands
        }
        while let Some(front) = self.ext.front() {
            if needs_prompt(&front.cmd, front.link, self.store.settings.ai_autoapprove) {
                break;
            }
            let req = self.ext.pop_front().unwrap();
            let res = self.run(&req.cmd, ctx);
            if req.cmd.needs_confirm() {
                self.log_ext(&req.cmd, res.is_ok());
            }
            let _ = req.reply.send(res);
        }
        let Some(front) = self.ext.front() else { return };
        let (cmd, link) = (front.cmd.clone(), front.link);
        if self.ext_preview.is_none() {
            let mut dry = cmd.clone();
            dry.args.insert("dry_run".into(), "true".into());
            let what = match self.run(&dry, ctx) {
                Ok(v) => serde_json::to_string_pretty(&v["would"]).unwrap_or_default(),
                Err(e) => format!("Problem: {e}"),
            };
            self.ext_preview = Some(what);
        }
        let p = crate::theme::p();
        let title = def(&cmd.code).map(|d| d.title).unwrap_or("Unknown action");
        let mut answer = None;
        let m =
            egui::Modal::new(egui::Id::new("ext_confirm")).frame(egui::Frame::new().fill(p.card).corner_radius(p.r()).inner_margin(egui::Margin::same(24)).stroke(egui::Stroke::new(1.0_f32, p.accent))).show(ctx, |ui| {
                ui.set_width(480.0);
                ui.horizontal(|ui| {
                    let (icon, head) = if link { (egui_phosphor::regular::LINK, "A glyph:// link wants to make a change") } else { (egui_phosphor::regular::ROBOT, "An assistant wants to make a change") };
                    ui.label(crate::theme::txt(icon, 26.0, p.accent));
                    ui.label(crate::theme::btxt(head, 18.0, p.text));
                });
                ui.add_space(6.0);
                ui.label(crate::theme::btxt(title, 15.0, p.text));
                ui.label(crate::theme::txt(cmd.text(), 12.5, p.faint));
                ui.add_space(6.0);
                egui::Frame::new().fill(p.bg).corner_radius(p.rs()).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                        ui.label(egui::RichText::new(self.ext_preview.as_deref().unwrap_or("")).monospace().size(12.0).color(p.sub));
                    });
                });
                ui.add_space(4.0);
                if self.ext.len() > 1 {
                    ui.label(crate::theme::txt(format!("{} more request(s) waiting", self.ext.len() - 1), 12.5, p.sub));
                }
                ui.add_space(10.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::theme::button(ui, crate::theme::Kind::Primary, egui_phosphor::regular::CHECK, "Allow").clicked() {
                        answer = Some(true);
                    }
                    if crate::theme::button(ui, crate::theme::Kind::Secondary, "", "Deny").clicked() {
                        answer = Some(false);
                    }
                });
            });
        if m.should_close() {
            answer = Some(false);
        }
        if let Some(yes) = answer {
            let req = self.ext.pop_front().unwrap();
            self.ext_preview = None;
            let res = if yes { self.run(&req.cmd, ctx) } else { Err("The user declined this change in Glyph.".into()) };
            self.log_ext(&req.cmd, yes && res.is_ok());
            let _ = req.reply.send(res);
        }
    }

    fn log_ext(&mut self, c: &Cmd, ok: bool) {
        let t = def(&c.code).map(|d| d.title).unwrap_or(&c.code);
        self.store.log(egui_phosphor::regular::ROBOT, format!("Assistant: {t}{}", if ok { "" } else { " (not done)" }));
        self.store.save();
    }

    /// Run an action typed or clicked inside the app (the user is right there, so no confirmation).
    pub fn exec_ui(&mut self, text: &str, ctx: &egui::Context) {
        match Cmd::parse(text).and_then(|c| {
            let quiet = c.code.starts_with("nav.");
            self.run(&c, ctx).map(|v| (quiet, c, v))
        }) {
            Ok((true, ..)) => {}
            Ok((false, c, _)) => {
                let t = def(&c.code).map(|d| d.title).unwrap_or("Done");
                self.toast(format!("Done: {t}"), false);
            }
            Err(e) => self.toast(e, true),
        }
    }

    /// Artboards a command targets: `scope` = focused (default), selected or all.
    fn scope(&self, c: &Cmd) -> Result<Vec<usize>, String> {
        let st = &self.studio;
        if st.boards.is_empty() {
            return Err("The Icon Editor is empty (use editor.load)".into());
        }
        let idx: Vec<usize> = match c.get("scope").unwrap_or("focused") {
            "all" => (0..st.boards.len()).collect(),
            "selected" => (0..st.boards.len()).filter(|&i| st.boards[i].sel).collect(),
            "focused" => vec![st.focus.min(st.boards.len() - 1)],
            s => return Err(format!("Unknown scope `{s}` (focused, selected or all)")),
        };
        if idx.is_empty() {
            return Err("No artboards are selected (use editor.select)".into());
        }
        Ok(idx)
    }

    fn artboard(&self, c: &Cmd) -> Result<usize, String> {
        let n = self.studio.boards.len();
        if n == 0 {
            return Err("The Icon Editor is empty (use editor.load)".into());
        }
        match c.int("artboard").transpose()? {
            Some(i) if i < n => Ok(i),
            Some(i) => Err(format!("No artboard {i} (there are {n})")),
            None => Ok(self.studio.focus.min(n - 1)),
        }
    }

    pub fn artboards_json(&self) -> Value {
        let st = &self.studio;
        json!(st.boards.iter().enumerate().map(|(i, b)| json!({"index": i, "name": b.name, "target": b.target, "selected": b.sel, "focused": i == st.focus, "styled": b.after.is_some()})).collect::<Vec<_>>())
    }

    fn go(&mut self, page: Page, tab: usize) -> Result<Value, String> {
        self.page = page;
        self.set_tab = tab;
        Ok(json!({"page": format!("{page:?}"), "tab": crate::app::SET_TABS.get(tab)}))
    }

    fn take_error(&mut self, fallback: &str) -> String {
        self.toast.take().filter(|t| t.1).map(|t| t.0).unwrap_or_else(|| fallback.into())
    }

    fn describe(&self, id: &str) -> Result<Value, String> {
        let it = self.find(id).ok_or(format!("No target `{id}`. Use targets.list to find ids."))?;
        Ok(json!({"id": it.id, "name": it.name, "current_icon": self.icon_of(id).unwrap_or_else(|| "Windows default".into()), "needs_admin": it.admin}))
    }

    /// The single dispatcher every entry point uses.
    pub fn run(&mut self, c: &Cmd, _ctx: &egui::Context) -> Result<Value, String> {
        let c = &c.clone().resolved();
        let dry = c.flag("dry_run");
        let preview = |what: Value| Ok(json!({"dry_run": true, "would": what}));
        match c.code.as_str() {
            "nav.open" => {
                let view = c.need("view")?.to_lowercase();
                if let Some(id) = c.get("item") {
                    self.describe(id)?;
                    self.reveal(id);
                    return Ok(json!({"page": format!("{:?}", self.page), "selected": id}));
                }
                match view.as_str() {
                    "overview" => self.go(Page::Overview, 0),
                    "editor" => self.go(Page::IconEditor, 0),
                    "windows" => self.go(Page::Windows, 0),
                    "apps" => self.go(Page::Apps, 0),
                    "files" => self.go(Page::FileTypes, 0),
                    "live" => self.go(Page::LiveFolders, 0),
                    "profiles" => self.go(Page::Profiles, 0),
                    "personalize" => self.run(&Cmd::new("nav.personalize"), _ctx),
                    "troubleshoot" => self.run(&Cmd::new("nav.troubleshoot"), _ctx),
                    "settings" => self.run(&Cmd::new("nav.settings").with("tab", c.get("tab").unwrap_or("preferences")), _ctx),
                    v => Err(format!("Unknown view `{v}`")),
                }
            }
            "nav.overview" => self.go(Page::Overview, 0),
            "nav.files" => self.go(Page::FileTypes, 0),
            "nav.windows" => self.go(Page::Windows, 0),
            "nav.apps" => self.go(Page::Apps, 0),
            "nav.editor" => self.go(Page::IconEditor, 0),
            "nav.profiles" => self.go(Page::Profiles, 0),
            "nav.personalize" => self.go(Page::Settings, 1),
            "nav.live" => self.go(Page::LiveFolders, 0),
            "nav.troubleshoot" => self.go(Page::Settings, 3),
            "nav.settings" => {
                // `tab=live` still works for old links: Live Folders is its own page now
                if c.get("tab").is_some_and(|t| t.eq_ignore_ascii_case("live")) {
                    return self.go(Page::LiveFolders, 0);
                }
                let names = ["preferences", "personalize", "guard", "troubleshoot", "backup", "ai", "about"];
                let tab = c.get("tab").map(|t| names.iter().position(|n| t.eq_ignore_ascii_case(n)).ok_or(format!("Unknown tab `{t}`"))).transpose()?.unwrap_or(0);
                self.go(Page::Settings, tab)
            }
            "state.summary" => Ok(json!({
                "page": format!("{:?}", self.page),
                "custom_icons": self.store.changes.len(),
                "pending_changes": self.pending.len(),
                "profiles": self.store.profiles.len(),
                "active_profile": self.store.active_profile,
                "live_folders": {"enabled": self.store.live.enabled, "painted": self.store.live.painted.len(), "places": self.store.live.places},
                "icon_guard_issues": self.guard_issues,
                "targets": {"files": self.ft.len(), "windows": self.win.len(), "apps": self.apps.len()},
                "editor": {"artboards": self.artboards_json(), "style": style_code(self.studio.style)},
                "assistant_changes_need_confirmation": !self.store.settings.ai_autoapprove,
            })),
            "targets.list" => {
                let kind = c.get("kind").unwrap_or("all").to_lowercase();
                let q = c.get("query").unwrap_or("").to_lowercase();
                let only = c.flag("custom");
                let limit = c.get("limit").and_then(|l| l.parse().ok()).unwrap_or(50usize).min(500);
                if !matches!(kind.as_str(), "files" | "windows" | "apps" | "all") {
                    return Err(format!("Unknown kind `{kind}`: use files, windows, apps or all"));
                }
                let mut src: Vec<(&crate::catalog::Item, &str, &[&str])> = vec![];
                if matches!(kind.as_str(), "all" | "files") {
                    src.extend(self.ft.iter().map(|i| (i, "file type", &crate::catalog::FT_CATS[..])));
                }
                if matches!(kind.as_str(), "all" | "windows") {
                    src.extend(self.win.iter().map(|i| (i, "windows", &crate::catalog::WIN_CATS[..])));
                }
                if matches!(kind.as_str(), "all" | "apps") {
                    src.extend(self.apps.iter().map(|i| (i, "app", &crate::catalog::APP_CATS[..])));
                }
                let rows: Vec<Value> = src
                    .into_iter()
                    .filter(|(i, ..)| q.is_empty() || i.name.to_lowercase().contains(&q))
                    .filter(|(i, ..)| !only || self.store.changes.contains_key(&i.id))
                    .take(limit)
                    .map(|(i, k, cats)| json!({"id": i.id, "name": i.name, "kind": k, "category": cats.get(i.cat), "custom": self.store.changes.contains_key(&i.id), "icon": self.icon_of(&i.id), "needs_admin": i.admin}))
                    .collect();
                Ok(json!({"count": rows.len(), "targets": rows}))
            }
            "icons.custom" => Ok(Value::Array(self.store.changes.iter().map(|(k, ch)| json!({"id": k, "name": ch.name, "icon": ch.icon, "applied_at": ch.at})).collect())),
            "styles.list" => Ok(Value::Array(Style::ALL.iter().map(|s| json!({"name": style_code(*s), "title": s.name(), "description": s.blurb()})).collect())),
            "profiles.list" => Ok(Value::Array(self.store.profiles.iter().map(|p| json!({"name": p.name, "icons": p.icons.len(), "active": self.store.active_profile.as_deref() == Some(p.name.as_str())})).collect())),
            "actions.list" => Ok(actions_json()),
            "icon.apply" => {
                let id = c.need("id")?;
                let icon = c.need("icon")?;
                let mut d = self.describe(id)?;
                let (path, _) = winsys::split_loc(icon);
                if !std::path::Path::new(&path).exists() {
                    return Err(format!("Icon file not found: {path}"));
                }
                if dry {
                    d["new_icon"] = json!(icon);
                    return preview(d);
                }
                let low = path.to_lowercase();
                let loc = if [".exe", ".dll", ".icl"].iter().any(|e| low.ends_with(e)) { icon.to_string() } else { self.import_icon(&path)? };
                if self.apply_now(id, &loc) {
                    Ok(json!({"applied": true, "id": id, "icon": loc}))
                } else {
                    Err(self.take_error("Couldn't apply that icon"))
                }
            }
            "icon.restore" => {
                let id = c.need("id")?;
                let d = self.describe(id)?;
                if dry {
                    return preview(json!({"reset": d}));
                }
                if !self.store.changes.contains_key(id) {
                    return Ok(json!({"reset": false, "reason": "Already the Windows default"}));
                }
                if self.reset_item(id) {
                    Ok(json!({"reset": true, "id": id}))
                } else {
                    Err(self.take_error("Couldn't reset that icon"))
                }
            }
            "icon.reset_all" => {
                if dry {
                    return preview(json!({"reset_count": self.store.changes.len(), "live_folders_off": self.store.live.enabled}));
                }
                let n = self.store.changes.len();
                self.reset_all();
                Ok(json!({"reset": n}))
            }
            "editor.load" => {
                let before: std::collections::HashSet<u64> = self.studio.boards.iter().map(|b| b.id).collect();
                let mut loaded = vec![];
                for id in c.get("id").unwrap_or("").split('|').map(str::trim).filter(|s| !s.is_empty()) {
                    self.describe(id)?;
                    self.send_to_editor(id).map_err(|e| format!("{id}: {e}"))?;
                    loaded.push(id.to_string());
                }
                for path in c.get("path").unwrap_or("").split('|').map(str::trim).filter(|s| !s.is_empty()) {
                    let img = load_path(path)?;
                    let name = std::path::Path::new(path).file_stem().unwrap_or_default().to_string_lossy().to_string();
                    self.studio.set_source(img, name, None);
                    loaded.push(path.to_string());
                }
                if loaded.is_empty() {
                    return Err("Give `id` (target ids) and/or `path` (picture files), several separated by |".into());
                }
                // everything just loaded is the selection, so a following editor.stylize scope=selected hits it
                for b in self.studio.boards.iter_mut() {
                    b.sel = !before.contains(&b.id) || loaded.iter().any(|l| b.target.as_deref() == Some(l.as_str()));
                }
                self.page = Page::IconEditor;
                self.studio.ensure_before();
                Ok(json!({"loaded": loaded, "artboards": self.artboards_json()}))
            }
            "editor.list" => Ok(self.artboards_json()),
            "editor.close" => {
                let mut gone = board_picks(c.need("artboards")?, self.studio.boards.len())?;
                gone.sort_unstable();
                gone.dedup();
                for &i in gone.iter().rev() {
                    self.studio.remove(i);
                }
                Ok(json!({"closed": gone, "artboards": self.artboards_json()}))
            }
            "editor.select" => {
                let n = self.studio.boards.len();
                let want = board_picks(c.need("artboards")?, n)?;
                for (k, b) in self.studio.boards.iter_mut().enumerate() {
                    b.sel = want.contains(&k);
                }
                if let Some(f) = c.int("focus") {
                    let f = f?;
                    if f >= n {
                        return Err(format!("No artboard {f}"));
                    }
                    self.studio.focus = f;
                } else if let Some(&f) = want.first() {
                    self.studio.focus = f;
                }
                Ok(self.artboards_json())
            }
            "editor.adjust" => {
                let idx = self.scope(c)?;
                let mut prep = self.studio.boards[idx[0]].prep.clone();
                let old = prep.clone();
                if let Some(v) = c.num("scale") {
                    prep.scale = v?.clamp(0.5, 1.0);
                }
                if let Some(v) = c.num("radius") {
                    prep.radius = v?.clamp(0.0, 1.0);
                }
                if let Some(v) = c.num("shadow") {
                    prep.shadow = v?.clamp(0.0, 1.0);
                }
                if let Some(v) = c.num("tint") {
                    prep.tint = v?.clamp(0.0, 1.0);
                }
                if c.get("squircle").is_some() {
                    prep.squircle = c.flag("squircle");
                }
                if c.get("remove_bg").is_some() {
                    prep.bg_mode = if c.flag("remove_bg") { iconedit::BgRemoveMode::AutoCorners } else { iconedit::BgRemoveMode::Off };
                }
                if let Some(m) = c.get("bg_mode") {
                    prep.bg_mode = match m.to_lowercase().as_str() {
                        "off" => iconedit::BgRemoveMode::Off,
                        "corners" => iconedit::BgRemoveMode::AutoCorners,
                        "global" => iconedit::BgRemoveMode::GlobalKey,
                        _ => return Err("bg_mode must be off, corners or global".into()),
                    };
                }
                if let Some(v) = c.num("bg_tolerance") {
                    prep.bg_tolerance = v?;
                }
                if let Some(v) = c.num("bg_feather") {
                    prep.bg_feather = v?;
                }
                if let Some(hex) = c.get("accent") {
                    let h = hex.trim_start_matches('#');
                    let v = u32::from_str_radix(h, 16).ok().filter(|_| h.len() == 6).ok_or("accent must look like #0a84ff")?;
                    let a = [(v >> 16) as u8, (v >> 8) as u8, v as u8];
                    self.studio.accent = a;
                    prep.tint_color = a;
                }
                // only the fields this call named change, on every artboard in scope
                for &i in &idx {
                    let b = &mut self.studio.boards[i];
                    let mut p = b.prep.clone();
                    crate::studio::spread_fields(&old, &prep, &mut p);
                    b.prep = p;
                }
                self.studio.ensure_before();
                let pr = &self.studio.boards[idx[0]].prep;
                Ok(
                    json!({"artboards": idx, "scale": pr.scale, "radius": pr.radius, "squircle": pr.squircle, "remove_bg": pr.bg_mode != iconedit::BgRemoveMode::Off, "bg_mode": format!("{:?}", pr.bg_mode), "bg_tolerance": pr.bg_tolerance, "bg_feather": pr.bg_feather, "shadow": pr.shadow, "tint": pr.tint, "accent": format!("#{:02x}{:02x}{:02x}", self.studio.accent[0], self.studio.accent[1], self.studio.accent[2])}),
                )
            }
            "editor.stylize" => {
                let name = c.get("style").or(c.get("name")).ok_or("Missing `style` (glass, mesh, skeuo, neu or line)")?;
                let style = Style::ALL.into_iter().find(|s| style_code(*s) == name.to_lowercase() || s.name().eq_ignore_ascii_case(name)).ok_or(format!("Unknown style `{name}` (see styles.list)"))?;
                let idx = self.scope(c)?;
                self.studio.style = style;
                if let Some(s) = c.num("strength") {
                    self.studio.strength = s?;
                }
                if let Some(pr) = c.args.get("prompt") {
                    self.studio.prompt = pr.clone();
                }
                self.studio.stylize_boards(&idx)?;
                self.page = Page::IconEditor;
                Ok(json!({"style": style_code(style), "styled": idx, "variation": self.studio.seed, "tip": "editor.preview shows a result; editor.apply or editor.export uses it."}))
            }
            "editor.preview" => {
                let i = self.artboard(c)?;
                self.studio.ensure_before();
                let img = self.studio.boards[i].out.as_ref().ok_or("That artboard has no picture yet")?;
                // registry range keeps it in 16..=1024
                let s = c.int("size").transpose()?.unwrap_or(256).clamp(16, 1024) as u32;
                let small = image::imageops::resize(img, s, s, image::imageops::FilterType::Lanczos3);
                let mut png = std::io::Cursor::new(vec![]);
                small.write_to(&mut png, image::ImageFormat::Png).map_err(|e| e.to_string())?;
                Ok(json!({"mime": "image/png", "width": s, "height": s, "artboard": i, "name": self.studio.boards[i].name, "png_base64": base64(png.get_ref())}))
            }
            "editor.export" => {
                let fmt = c.need("format")?.to_lowercase();
                if fmt != "ico" && fmt != "png" {
                    return Err("format must be ico or png".into());
                }
                let path = std::path::PathBuf::from(c.need("path")?);
                if !path.is_absolute() {
                    return Err("path must be a full path, like C:\\Users\\you\\Desktop\\icon.ico".into());
                }
                let idx = self.scope(c)?;
                self.studio.ensure_before();
                let names: Vec<&str> = idx.iter().map(|&i| self.studio.boards[i].name.as_str()).collect();
                let batch = export_batch(&path, c.get("scope").unwrap_or("focused"), idx.len())?;
                let files: Vec<(usize, std::path::PathBuf)> = if batch { idx.iter().copied().zip(export_names(&names, &fmt)).map(|(i, n)| (i, path.join(n))).collect() } else { vec![(idx[0], path.clone())] };
                if dry {
                    return preview(json!({"write": files.iter().map(|f| json!({"artboard": f.0, "file": f.1, "overwrites": f.1.exists()})).collect::<Vec<_>>(), "format": fmt}));
                }
                if batch {
                    std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
                }
                for (i, f) in &files {
                    let img = self.studio.boards[*i].out.as_ref().ok_or("An artboard has no picture yet")?;
                    if fmt == "ico" {
                        iconedit::export_ico(img, f)?
                    } else {
                        iconedit::export_png(img, f)?
                    }
                }
                Ok(json!({"saved": files.iter().map(|f| &f.1).collect::<Vec<_>>()}))
            }
            "editor.apply" => {
                let id = c.need("id")?;
                let mut d = self.describe(id)?;
                let i = self.artboard(c)?;
                self.studio.ensure_before();
                let img = self.studio.boards[i].out.clone().ok_or("That artboard has no picture yet")?;
                if dry {
                    d["new_icon"] = json!(format!("Icon Editor artboard {i} ({})", self.studio.boards[i].name));
                    return preview(d);
                }
                let path = state::data_dir().join("icons").join(format!("styled-{}-{}.ico", state::now(), self.studio.seed));
                iconedit::export_ico(&img, &path)?;
                let loc = format!("{},0", path.display());
                if self.apply_now(id, &loc) {
                    Ok(json!({"applied": true, "id": id, "icon": loc}))
                } else {
                    Err(self.take_error("Couldn't apply that icon"))
                }
            }
            "folder.live_set" => {
                let enabled = c.get("enabled").map(|_| c.flag("enabled"));
                let preset = c.int("preset").transpose()?;
                let base = c.get("base").map(|b| crate::folderart::FolderBase::from_code(b).ok_or("base must be win11, win10 or macos")).transpose()?;
                if enabled.is_none() && preset.is_none() && base.is_none() {
                    return Err("Give `enabled` (true/false), `preset` (0 to 9) and/or `base` (win11/win10/macos)".into());
                }
                let colors = preset.map(|i| crate::folderart::PRESETS.get(i).copied().ok_or("preset must be 0 to 9")).transpose()?;
                if dry {
                    return preview(
                        json!({"enabled": enabled.unwrap_or(self.store.live.enabled), "preset": preset, "base": base.map(|b| b.code()), "paint_folders_in": self.store.live.places, "put_back": if enabled == Some(false) { self.store.live.painted.len() } else { 0 }}),
                    );
                }
                if let Some((b, f)) = colors {
                    self.store.live.design.back = crate::folderart::Layer::Color(b);
                    self.store.live.design.front = crate::folderart::Layer::Color(f);
                }
                if let Some(b) = base {
                    self.store.live.design.base = b;
                }
                if colors.is_some() || base.is_some() {
                    self.store.save();
                }
                match enabled {
                    Some(false) => {
                        let n = self.store.live.painted.len();
                        self.live_off();
                        let left = self.store.live.painted.len();
                        if left > 0 {
                            return Err(self.take_error(&format!("{left} folder(s) couldn't be put back")));
                        }
                        Ok(json!({"enabled": false, "restored": n}))
                    }
                    Some(true) => {
                        self.store.live.enabled = true;
                        let n = self.live_paint();
                        self.store.save();
                        Ok(json!({"enabled": true, "painted": n, "preset": preset}))
                    }
                    None => {
                        let n = if self.store.live.enabled { self.live_paint() } else { 0 };
                        Ok(json!({"preset": preset, "repainted": n}))
                    }
                }
            }
            "profile.apply" => {
                let name = c.need("name")?;
                let i = self.store.profiles.iter().position(|p| p.name.eq_ignore_ascii_case(name)).ok_or(format!("No profile named `{name}` (see profiles.list)"))?;
                if dry {
                    return preview(json!({"profile": self.store.profiles[i].name, "icons": self.store.profiles[i].icons.len()}));
                }
                self.apply_profile(i);
                Ok(json!({"active_profile": self.store.active_profile}))
            }
            "profile.save" => {
                let name = c.need("name")?.to_string();
                let over = self.store.profiles.iter().position(|p| p.name.eq_ignore_ascii_case(&name));
                self.save_profile(name.clone(), over);
                Ok(json!({"saved": name, "icons": self.store.changes.len()}))
            }
            "settings.theme" => {
                self.store.settings.theme = match c.need("value")?.to_lowercase().as_str() {
                    "light" => 0,
                    "dark" => 1,
                    "system" => 2,
                    v => return Err(format!("Unknown theme `{v}`")),
                };
                self.store.save();
                Ok(json!({"theme": c.get("value")}))
            }
            "cache.refresh" => {
                winsys::refresh_icon_cache();
                self.icons.clear();
                Ok(json!({"refreshed": true}))
            }
            "shortcuts.repair" => {
                if dry {
                    return preview(json!({"repair": "shortcuts whose icon file is missing"}));
                }
                self.repair_shortcuts();
                Ok(json!({"checked": true}))
            }
            other => Err(format!("Unknown action `{other}`. Use actions.list to see them all.")),
        }
    }
}

/// Whether an outside request waits for the user's Allow. Links (which any web page or file can
/// open) always do when they'd change Windows; the "let assistants apply changes" setting covers
/// only assistants and scripts talking to the bridge.
fn needs_prompt(c: &Cmd, link: bool, autoapprove: bool) -> bool {
    c.needs_confirm() && (link || !autoapprove)
}

/// Whether an export writes into a folder: several artboards always do (a path that names an
/// .ico/.png file is refused instead of becoming a folder), one artboard does only when the path has
/// no file extension and scope isn't `focused`.
fn export_batch(path: &std::path::Path, scope: &str, count: usize) -> Result<bool, String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase());
    match (count, ext.as_deref()) {
        (1, Some(_)) => Ok(false),
        (1, None) => Ok(scope != "focused"),
        (n, Some("ico" | "png")) => Err(format!("{n} artboards need a folder for `path`, not a .{} file", ext.unwrap_or_default())),
        _ => Ok(true),
    }
}

/// `<name>-styled.<fmt>` per artboard, with `-2`, `-3`… where names (case-insensitively) collide.
fn export_names(names: &[&str], fmt: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    names
        .iter()
        .map(|n| {
            let base = format!("{}-styled", crate::studio::safe_name(n));
            let mut name = format!("{base}.{fmt}");
            let mut k = 2;
            while !seen.insert(name.to_lowercase()) {
                name = format!("{base}-{k}.{fmt}");
                k += 1;
            }
            name
        })
        .collect()
}

/// A picture file as itself; any other file or folder (an .exe, a document, a folder from
/// Explorer's "Edit with Glyph") as the icon Windows shows for it.
/// `all`, `none` or `0,2` → artboard indexes, each checked against `n`.
fn board_picks(pick: &str, n: usize) -> Result<Vec<usize>, String> {
    match pick.trim().to_lowercase().as_str() {
        "all" => Ok((0..n).collect()),
        "none" => Ok(vec![]),
        list => list.split(',').map(|x| x.trim().parse::<usize>().ok().filter(|&i| i < n).ok_or(format!("No artboard `{}` (there are {n}, see editor.list)", x.trim()))).collect(),
    }
}

fn load_path(path: &str) -> Result<image::RgbaImage, String> {
    let p = std::path::Path::new(path);
    let (ok, _) = crate::studio::droppable(&[p.to_path_buf()]);
    if !ok.is_empty() {
        return iconedit::load_picture(path).map_err(|e| format!("{path}: {e}"));
    }
    if !p.exists() {
        return Err(format!("{path}: no such file or folder"));
    }
    let r = crate::winsys::load_icon_large(&crate::winsys::Src::Path(path.to_string())).ok_or(format!("{path}: Windows has no icon for it"))?;
    let img = image::RgbaImage::from_raw(r.w as u32, r.h as u32, r.px).ok_or("bad icon bitmap")?;
    Ok(image::imageops::resize(&img, iconedit::WORK, iconedit::WORK, image::imageops::FilterType::Lanczos3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_always_ask_before_changing_windows() {
        let reset = Cmd::parse("glyph://icon.reset_all").unwrap();
        assert!(needs_prompt(&reset, true, true), "auto-approve never covers links");
        assert!(needs_prompt(&reset, true, false));
        assert!(!needs_prompt(&reset, false, true), "assistants follow the setting");
        assert!(needs_prompt(&reset, false, false));
        let nav = Cmd::parse("glyph://nav.editor").unwrap();
        assert!(!needs_prompt(&nav, true, false), "read-only links run at once");
        let preview = Cmd::parse("glyph://icon.reset_all?preview_only=true").unwrap();
        assert!(!needs_prompt(&preview, true, false), "a preview changes nothing");
    }

    #[test]
    fn artboard_picks() {
        assert_eq!(board_picks("ALL", 3).unwrap(), vec![0, 1, 2]);
        assert_eq!(board_picks("none", 3).unwrap(), Vec::<usize>::new());
        assert_eq!(board_picks("2, 0", 3).unwrap(), vec![2, 0]);
        assert!(board_picks("3", 3).is_err());
        assert!(board_picks("x", 3).is_err());
    }
    use std::path::Path;

    #[test]
    fn one_artboard_to_a_file_never_makes_a_folder() {
        assert_eq!(export_batch(Path::new(r"C:\out\out.ico"), "selected", 1), Ok(false));
        assert_eq!(export_batch(Path::new(r"C:\out\out.ico"), "all", 1), Ok(false));
        assert_eq!(export_batch(Path::new(r"C:\out\icon"), "focused", 1), Ok(false));
        assert_eq!(export_batch(Path::new(r"C:\out\pack"), "selected", 1), Ok(true));
        assert_eq!(export_batch(Path::new(r"C:\out\pack"), "all", 3), Ok(true));
        assert!(export_batch(Path::new(r"C:\out\out.ICO"), "all", 3).is_err(), "several boards into a .ico file");
    }

    #[test]
    fn colliding_export_names_get_suffixes() {
        assert_eq!(export_names(&["PDF", "pdf", "a:b", "a?b", "Zip"], "ico"), ["PDF-styled.ico", "pdf-styled-2.ico", "a_b-styled.ico", "a_b-styled-2.ico", "Zip-styled.ico"]);
    }

    #[test]
    fn index_args_are_validated_before_casting() {
        for (code, k) in [("editor.apply", "artboard"), ("editor.preview", "artboard"), ("editor.select", "focus"), ("folder.live_set", "preset")] {
            for bad in ["-1", "1.5", "NaN", "inf", "1e9"] {
                assert!(Cmd::new(code).with(k, bad).int(k).unwrap().is_err(), "{code} {k}={bad}");
            }
            assert_eq!(Cmd::new(code).with(k, "2").int(k), Some(Ok(2)));
        }
        for bad in ["8", "2000", "16.5", "-256"] {
            assert!(Cmd::new("editor.preview").with("size", bad).int("size").unwrap().is_err(), "size={bad}");
        }
        assert!(Cmd::new("editor.adjust").with("scale", "0.1").num("scale").unwrap().is_err());
        assert!(Cmd::new("editor.adjust").with("tint", "150%").num("tint").unwrap().is_err());
    }
}
