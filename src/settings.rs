//! Settings page and its tabs (Preferences, Personalize, Icon Guard, Live folders,
//! Troubleshoot, Backup, About). Sidebar items Personalize / Live Folders / Troubleshoot
//! open the matching tab.
use crate::app::{App, Confirm, SET_TABS};
use crate::folderart::{self, Layer, PRESETS};
use crate::pages::UV;
use crate::state::{self, Profile};
use crate::theme::{self, btxt, card, p, pill, row, section, toggle, txt, Kind};
use crate::winsys;
use eframe::egui::{self, pos2, vec2, Align, Color32, CornerRadius, Layout, Margin, Rect, Sense, Stroke, StrokeKind, Ui};
use egui_phosphor::regular as ph;

impl App {
    pub fn settings(&mut self, ui: &mut Ui) {
        theme::page_title(ui, ph::GEAR_SIX, "Settings", &format!("Make {} work your way.", self.store.personal.name));
        ui.add_space(18.0);
        let labels: Vec<(String, Option<String>)> = SET_TABS.iter().map(|t| (t.to_string(), None)).collect();
        let codes: Vec<String> = ["preferences", "personalize", "guard", "troubleshoot", "backup", "ai", "about"].iter().map(|t| format!("nav.settings tab={t}")).collect();
        theme::tabs(ui, &mut self.set_tab, &labels, &codes);
        ui.add_space(4.0);
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            // never wider than the page: a 640pt floor pushed every card past the right edge at ~820px
            ui.set_max_width((ui.available_width() - 330.0).max(640.0).min(ui.available_width()));
            match self.set_tab {
                0 => self.tab_prefs(ui),
                1 => self.tab_personalize(ui),
                2 => self.tab_guard(ui),
                3 => self.tab_troubleshoot(ui),
                4 => self.tab_backup(ui),
                5 => self.tab_ai(ui),
                _ => self.tab_about(ui),
            }
            ui.add_space(30.0);
        });
    }

    fn tab_prefs(&mut self, ui: &mut Ui) {
        let mut dirty = false;
        let mut ctx_err: Option<String> = None;
        section(ui, ph::PALETTE, "Appearance");
        card(ui, |ui| {
            let s = &mut self.store.settings;
            row(ui, "Theme", "Light, dark, or match Windows.", |ui| {
                dirty |= theme::segmented(ui, &mut s.theme, &[(ph::SUN, "Light"), (ph::MOON, "Dark"), (ph::DESKTOP, "System")]);
            });
            row(ui, "Default icon size", "How big icons look in the lists.", |ui| {
                let names = ["Small", "Medium", "Large"];
                egui::ComboBox::from_id_salt("isz").selected_text(names[s.icon_size.min(2)]).show_ui(ui, |ui| {
                    for (i, n) in names.iter().enumerate() {
                        dirty |= ui.selectable_value(&mut s.icon_size, i, *n).changed();
                    }
                });
            });
            row(ui, "Scale App", "Make all text and buttons bigger or smaller.", |ui| {
                let opts = [0.9f32, 1.0, 1.1, 1.25, 1.5];
                let label = format!("{}%{}", (s.scale * 100.0).round(), if s.scale == 1.0 { " (default)" } else { "" });
                egui::ComboBox::from_id_salt("scale").selected_text(label).show_ui(ui, |ui| {
                    for o in opts {
                        dirty |= ui.selectable_value(&mut s.scale, o, format!("{}%", (o * 100.0).round())).changed();
                    }
                });
            });
            row(ui, "Language", "Translations are welcome on the project page.", |ui| {
                egui::ComboBox::from_id_salt("lang").selected_text("English").show_ui(ui, |ui| {
                    let _ = ui.selectable_label(true, "English");
                });
            });
        });
        section(ui, ph::SLIDERS_HORIZONTAL, "Behaviour");
        card(ui, |ui| {
            let s = &mut self.store.settings;
            row(ui, "Auto-apply on change", "Change icons right away. Off: collect changes and press Apply all.", |ui| {
                dirty |= toggle(ui, &mut s.auto_apply).changed();
            });
            let mut startup_changed = false;
            row(ui, "Launch on startup", "Open Glyph when your PC starts.", |ui| {
                startup_changed |= toggle(ui, &mut s.launch_startup).changed();
            });
            row(ui, "Start minimized", "When starting with Windows, open minimized instead of showing the window.", |ui| {
                startup_changed |= toggle(ui, &mut s.launch_tray).changed();
            });
            row(ui, "Confirm before reset", "Ask before putting icons back.", |ui| {
                dirty |= toggle(ui, &mut s.confirm_reset).changed();
            });
            let mut ctx_changed = false;
            row(ui, "Context Menu", "Show 'Edit with Glyph' in Windows Explorer context menu.", |ui| {
                ctx_changed = toggle(ui, &mut s.context_menu).changed();
            });
            if ctx_changed {
                if let Err(e) = winsys::register_context_menu(s.context_menu) {
                    s.context_menu = winsys::context_menu_registered();
                    ctx_err = Some(e);
                }
                dirty = true;
            }
            if startup_changed {
                winsys::set_launch_on_startup(s.launch_startup, s.launch_tray);
                dirty = true;
            }
        });
        if let Some(e) = ctx_err {
            self.toast(format!("Couldn't change the Explorer menu: {e}"), true);
        }
        self.ai_section(ui, &mut dirty);
        if dirty {
            self.store.save();
        }
    }

    /// Settings › AI Engines: API keys (Credential Manager) and the local ComfyUI server.
    pub fn tab_ai(&mut self, ui: &mut Ui) {
        let p = p();
        let engines = [crate::ai::Engine::OpenAI, crate::ai::Engine::Fal];
        let saved = self.ai_key_saved.get_or_insert_with(|| engines.map(|e| winsys::cred_get(e.key_target().unwrap_or_default()).map(|k| k.chars().rev().take(4).collect::<String>().chars().rev().collect())));
        let mut saved = saved.clone();
        let mut changed = false;
        let mut err = None;
        section(ui, ph::SPARKLE, "AI Engines");
        ui.label(txt("The built-in shader works offline with no setup. For true 3D renders, add a key for a cloud engine or point Glyph at your own ComfyUI. Pick the engine in the Icon Editor.", 13.5, p.sub));
        ui.add_space(8.0);
        card(ui, |ui| {
            for (k, (e, hint, url)) in [(engines[0], "sk-…", "platform.openai.com/api-keys"), (engines[1], "fal key id:secret", "fal.ai/dashboard/keys")].into_iter().enumerate() {
                let desc = match &saved[k] {
                    Some(last) => format!("Key saved in Windows Credential Manager (••••{last})."),
                    None => format!("No key yet. Create one at {url}."),
                };
                row(ui, e.name(), &desc, |ui| {
                    if saved[k].is_some() && theme::button(ui, Kind::Ghost, ph::X, "Clear").clicked() {
                        match winsys::cred_clear(e.key_target().unwrap_or_default()) {
                            Ok(()) => saved[k] = None,
                            Err(m) => err = Some(m),
                        }
                        changed = true;
                    }
                    let input = &mut self.ai_key_input[k];
                    let can = !input.trim().is_empty();
                    if ui
                        .add_enabled(can, egui::Button::new(btxt(format!("{}  Save", ph::LOCK_KEY), 13.5, if can { p.on_accent } else { p.faint })).fill(if can { p.accent } else { p.card_hi }).min_size(vec2(84.0, 32.0)))
                        .clicked()
                    {
                        match winsys::cred_set(e.key_target().unwrap_or_default(), input.trim()) {
                            Ok(()) => {
                                let t = input.trim();
                                saved[k] = Some(t[t.len().saturating_sub(4)..].to_string());
                                input.clear();
                            }
                            Err(m) => err = Some(m),
                        }
                        changed = true;
                    }
                    ui.add(egui::TextEdit::singleline(input).password(true).hint_text(if saved[k].is_some() { "Paste a new key to replace" } else { hint }).desired_width(230.0).margin(Margin::symmetric(8, 6)));
                });
            }
        });
        card(ui, |ui| {
            let s = &mut self.store.settings;
            row(ui, "OpenAI model", &format!("Which GPT Image model renders styles. Empty uses {}. Newer models may not support transparent backgrounds.", crate::ai::OPENAI_DEFAULT_MODEL), |ui| {
                if ui.add(egui::TextEdit::singleline(&mut s.openai_model).hint_text(crate::ai::OPENAI_DEFAULT_MODEL).desired_width(230.0).margin(Margin::symmetric(8, 6))).lost_focus() {
                    changed = true;
                }
            });
        });
        section(ui, ph::DESKTOP_TOWER, "Local ComfyUI");
        card(ui, |ui| {
            let s = &mut self.store.settings;
            row(ui, "Server address", "Where ComfyUI is running on this PC or your network.", |ui| {
                if ui.add(egui::TextEdit::singleline(&mut s.comfy_url).hint_text(crate::ai::COMFY_DEFAULT_URL).desired_width(230.0).margin(Margin::symmetric(8, 6))).lost_focus() {
                    changed = true;
                }
            });
            let wf = if s.comfy_workflow.is_empty() {
                "Optional. Without one, Glyph uses a built-in img2img graph with your first checkpoint. Use {{image}}, {{prompt}}, {{denoise}}, {{seed}} in your own (API format).".to_string()
            } else {
                format!("Using {}", std::path::Path::new(&s.comfy_workflow).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default())
            };
            row(ui, "Workflow", &wf, |ui| {
                if !s.comfy_workflow.is_empty() && theme::button(ui, Kind::Ghost, ph::X, "Remove").clicked() {
                    s.comfy_workflow.clear();
                    changed = true;
                }
                if theme::button(ui, Kind::Secondary, ph::FILE_CODE, "Choose JSON…").clicked() {
                    if let Some(f) = rfd::FileDialog::new().add_filter("ComfyUI workflow (API format)", &["json"]).pick_file() {
                        s.comfy_workflow = f.to_string_lossy().to_string();
                        changed = true;
                    }
                }
            });
        });
        ui.label(txt(format!("{}  Keys never leave this PC except to the engine you pick, and are stored as Windows credentials (Glyph/openai, Glyph/fal), not in Glyph's files.", ph::SHIELD_CHECK), 12.5, p.faint));
        self.ai_key_saved = Some(saved);
        if let Some(m) = err {
            self.toast(format!("Couldn't update the key: {m}"), true);
        }
        if changed {
            self.store.save();
            self.studio.engine_checked = None;
        }
    }

    fn ai_section(&mut self, ui: &mut Ui, dirty: &mut bool) {
        let p = p();
        if std::env::args().any(|a| a == "--scroll-end") {
            ui.scroll_to_cursor(Some(Align::TOP)); // check pictures of this section
        }
        section(ui, ph::ROBOT, "Developer / AI Action Codes");
        let mut copy: Option<String> = None;
        card(ui, |ui| {
            let s = &mut self.store.settings;
            row(ui, "Developer / AI Action Codes", "Hover any tab or button to see its Action Code and glyph:// link. Right-click copies the code, Shift+right-click the link. Ctrl+K runs codes too.", |ui| {
                *dirty |= toggle(ui, &mut s.show_codes).changed();
            });
            row(ui, "Let assistants apply changes without asking", "Off: Glyph asks you before an assistant changes any icon or folder. glyph:// links always ask.", |ui| {
                *dirty |= toggle(ui, &mut s.ai_autoapprove).changed();
            });
            let (status, col) = if self.bridge_on {
                (format!("Listening on 127.0.0.1:{} (this PC only, token protected)", crate::bridge::PORT), p.ok)
            } else {
                ("Off: another copy of Glyph already has it, or this is a test run".to_string(), p.warn)
            };
            row(ui, "Assistant bridge", &status, |ui| {
                ui.label(txt(ph::CIRCLE, 12.0, col));
            });
            let on = winsys::uri_registered();
            row(ui, "glyph:// links", "Lets links and scripts run Action Codes, e.g. glyph://nav.editor", |ui| {
                let label = if on { "Turn off" } else { "Turn on" };
                if theme::button(ui, Kind::Secondary, ph::LINK, label).clicked() {
                    winsys::register_uri(!on);
                }
            });
        });
        section(ui, ph::PLUGS_CONNECTED, "Connect Claude or Cursor (MCP)");
        card(ui, |ui| {
            ui.label(txt("Claude Desktop: Settings → Developer → Edit Config, paste, restart Claude. Cursor: Settings → MCP → Add, or paste into .cursor/mcp.json.", 13.5, p.sub));
            ui.add_space(4.0);
            let cfg = crate::bridge::mcp_config();
            egui::Frame::new().fill(p.bg).corner_radius(p.rs()).inner_margin(Margin::same(12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(egui::RichText::new(&cfg).monospace().size(12.5).color(p.text));
            });
            ui.horizontal(|ui| {
                if theme::button(ui, Kind::Primary, ph::COPY, "Copy claude_desktop_config.json").clicked() {
                    copy = Some(cfg.clone());
                }
                if theme::button(ui, Kind::Secondary, ph::COPY, "Copy for Cursor (mcp.json)").clicked() {
                    copy = Some(cfg.clone());
                }
            });
            ui.label(txt("Scripts can also run:  glyph.exe --run \"targets.list kind=apps\"   or open  glyph://nav.open?view=editor", 12.5, p.faint));
        });
        section(ui, ph::LIGHTNING, "Action Codes");
        card(ui, |ui| {
            egui::CollapsingHeader::new(btxt(format!("All {} Action Codes", crate::actions::ACTIONS.len()), 14.0, p.text)).id_salt("all_codes").show(ui, |ui| {
                for d in crate::actions::ACTIONS {
                    ui.horizontal(|ui| {
                        let args: Vec<String> = d.args.iter().map(|a| if a.2 { format!("{}=…", a.0) } else { format!("[{}]", a.0) }).collect();
                        let code = if args.is_empty() { d.code.to_string() } else { format!("{} {}", d.code, args.join(" ")) };
                        ui.add_sized(vec2(300.0, 20.0), egui::Label::new(egui::RichText::new(&code).monospace().size(12.0).color(p.accent)).truncate());
                        ui.label(txt(d.title, 13.0, if d.mutating { p.text } else { p.sub }));
                        if d.mutating {
                            ui.label(txt(ph::SHIELD_WARNING, 13.0, p.warn)).on_hover_text("Changes Windows: assistants need your OK");
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::button(ui, Kind::Ghost, ph::COPY, "").on_hover_text("Copy code").clicked() {
                                copy = Some(d.code.to_string());
                            }
                        });
                    });
                }
            });
        });
        if let Some(c) = copy {
            ui.ctx().copy_text(c);
            self.toast("Copied", false);
        }
    }

    fn tab_personalize(&mut self, ui: &mut Ui) {
        let p = p();
        let mut dirty = false;
        section(ui, ph::PAINT_BRUSH_BROAD, "Personalize");
        card(ui, |ui| {
            let pe = &mut self.store.personal;
            row(ui, "App name", "Shown in the sidebar and the welcome message.", |ui| {
                dirty |= ui.add(egui::TextEdit::singleline(&mut pe.name).desired_width(220.0).char_limit(24).margin(Margin::symmetric(10, 7))).changed();
            });
            row(ui, "Accent color", "Used for highlights, buttons and toggles.", |ui| {
                let mut c = Color32::from_rgb(pe.accent[0], pe.accent[1], pe.accent[2]);
                if egui::color_picker::color_edit_button_srgba(ui, &mut c, egui::color_picker::Alpha::Opaque).changed() {
                    pe.accent = [c.r(), c.g(), c.b()];
                    dirty = true;
                }
                for a in theme::ACCENTS.iter().rev() {
                    let (r, resp) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
                    ui.painter().circle_filled(r.center(), 11.0, Color32::from_rgb(a[0], a[1], a[2]));
                    if pe.accent == *a {
                        ui.painter().circle_stroke(r.center(), 13.0, Stroke::new(2.0_f32, p.text));
                    }
                    if resp.clicked() {
                        pe.accent = *a;
                        dirty = true;
                    }
                }
            });
            row(ui, "Corners", "From sharp to extra round.", |ui| {
                ui.set_max_width(220.0);
                dirty |= theme::slider(ui, &mut pe.radius, 0..=20, false).changed();
            });
            row(ui, "Start fresh", "Put the name, color and corners back to the defaults.", |ui| {
                if theme::button(ui, Kind::Secondary, ph::ARROW_COUNTER_CLOCKWISE, "Reset look").clicked() {
                    *pe = Default::default();
                    dirty = true;
                }
            });
        });
        section(ui, ph::EYE, "Preview");
        card(ui, |ui| {
            ui.horizontal(|ui| {
                crate::app::logo(ui, 46.0);
                ui.label(btxt(&self.store.personal.name, 19.0, p.text));
                ui.add_space(20.0);
                let _ = theme::button(ui, Kind::Primary, ph::CHECK, "Apply");
                let _ = theme::button(ui, Kind::Secondary, ph::PLUS, "New profile");
                let mut on = true;
                toggle(ui, &mut on);
                pill(ui, "Custom", p.accent, p.on_accent);
            });
        });
        if dirty {
            self.store.save();
        }
    }

    fn tab_guard(&mut self, ui: &mut Ui) {
        let p = p();
        let mut dirty = false;
        section(ui, ph::SHIELD_CHECK, "Icon Guard");
        card(ui, |ui| {
            let s = &mut self.store.settings;
            row(ui, "Watch my icons", "Every minute, checks that Windows updates or other apps haven't undone your icons.", |ui| {
                dirty |= toggle(ui, &mut s.guard).changed();
            });
            row(ui, "Fix automatically", "Put your icon back right away instead of just telling you.", |ui| {
                dirty |= toggle(ui, &mut s.guard_autofix).changed();
            });
        });
        let mut check = false;
        let mut fix = None;
        section(ui, ph::LIST_CHECKS, "Status");
        card(ui, |ui| {
            row(ui, "Check now", &format!("{} custom icons are watched.", self.store.changes.len()), |ui| {
                check = theme::button(ui, Kind::Secondary, ph::MAGNIFYING_GLASS, "Check now").clicked();
            });
            if self.guard_issues.is_empty() {
                ui.label(txt(format!("{}  Everything looks right.", ph::CHECK_CIRCLE), 14.0, p.ok));
            }
            for id in &self.guard_issues {
                let name = self.store.changes.get(id).map(|c| c.name.clone()).unwrap_or_default();
                ui.horizontal(|ui| {
                    ui.label(txt(format!("{}  {name} was changed back", ph::WARNING), 14.0, p.warn));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::button(ui, Kind::Secondary, "", "Fix").clicked() {
                            fix = Some(id.clone());
                        }
                    });
                });
            }
        });
        if check {
            self.check_guard();
            let n = self.guard_issues.len();
            self.toast(if n == 0 { "All icons look right".to_string() } else { format!("{n} icons were changed back") }, n > 0);
        }
        if let Some(id) = fix {
            if let Some(c) = self.store.changes.get(&id).cloned() {
                if winsys::apply(&c.target, &c.icon).is_ok() {
                    self.guard_issues.retain(|g| *g != id);
                }
            }
        }
        if dirty {
            self.store.save();
        }
    }

    pub fn tab_live(&mut self, ui: &mut Ui) {
        let p = p();
        let mut dirty = false;
        let mut repaint = false;
        section(ui, ph::FOLDERS, "Live folders");
        let hash = folderart::design_hash(&self.store.live.design);
        if self.live_tex.as_ref().is_none_or(|t| t.0 != hash) {
            let im = folderart::render(&self.store.live.design, 192);
            let ci = egui::ColorImage::from_rgba_unmultiplied([192, 192], im.as_raw());
            self.live_tex = Some((hash.clone(), ui.ctx().load_texture("live", ci, egui::TextureOptions::LINEAR)));
        }
        let tex = self.live_tex.as_ref().unwrap().1.id();
        let mut want = self.store.live.enabled;
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(130.0, 130.0), Sense::hover());
                ui.painter().image(tex, r, UV, Color32::WHITE);
                ui.add_space(14.0);
                ui.vertical(|ui| {
                    // never negative: egui panics on a negative width (a narrow window crashed this page)
                    ui.set_max_width((ui.available_width() - 80.0).max(120.0));
                    ui.add_space(10.0);
                    ui.label(btxt("Your own folder design, with a live preview", 17.0, p.text));
                    ui.label(txt("Folders in the places below get your design. New folders get it too while Glyph is open.", 14.0, p.sub));
                    ui.add_space(6.0);
                    let n = self.store.live.painted.len();
                    let np = self.store.live.places.len();
                    if self.store.live.enabled {
                        let s = |k: usize| if k == 1 { "" } else { "s" };
                        ui.label(btxt(format!("{}  On. {n} folder{} changed in {np} place{}.", ph::CHECK_CIRCLE, s(n), s(np)), 14.0, p.ok));
                    } else {
                        ui.label(txt(format!("{}  Off.", ph::CIRCLE), 14.0, p.faint));
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    toggle(ui, &mut want);
                });
            });
        });
        if want != self.store.live.enabled {
            if want {
                self.store.live.enabled = true;
                let n = self.live_paint();
                self.store.log(ph::FOLDERS, format!("Live folders on: {n} folders painted"));
                self.store.save();
                self.toast(format!("{n} folders painted"), false);
            } else {
                self.confirm = Some(Confirm::LiveOff);
            }
        }
        section(ui, ph::PALETTE, "Design");
        card(ui, |ui| {
            let d = &mut self.store.live.design;
            row(ui, "Folder Styles", "Choose the base folder style used for generated icons.", |ui| {
                let names: Vec<&str> = folderart::FolderBase::ALL.iter().map(|b| b.name()).collect();
                let cur = folderart::FolderBase::ALL.iter().position(|b| *b == d.base).unwrap_or(0);
                if let Some(i) = theme::select(ui, "folder_base", cur, &names, 190.0) {
                    d.base = folderart::FolderBase::ALL[i];
                    dirty = true;
                }
            });
            row(ui, "Folder color", "Pick a ready-made pair.", |ui| {
                for (b, fr) in PRESETS.iter().rev() {
                    let (r, resp) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
                    let on = d.back == Layer::Color(*b) && d.front == Layer::Color(*fr);
                    let top = Rect::from_min_max(r.min, pos2(r.max.x, r.center().y));
                    ui.painter().rect_filled(r, CornerRadius::same(7), Color32::from_rgb(fr[0], fr[1], fr[2]));
                    ui.painter().rect_filled(top, CornerRadius { nw: 7, ne: 7, sw: 0, se: 0 }, Color32::from_rgb(b[0], b[1], b[2]));
                    if on {
                        ui.painter().rect_stroke(r.expand(3.0), CornerRadius::same(9), Stroke::new(2.0_f32, p.accent), StrokeKind::Inside);
                    }
                    if resp.clicked() {
                        d.back = Layer::Color(*b);
                        d.front = Layer::Color(*fr);
                        dirty = true;
                    }
                }
            });
            for (front, title, desc) in [(false, "Back layer", "The back of the folder. For your own image, a square PNG works best."), (true, "Front layer", "The front flap of the folder.")] {
                row(ui, title, desc, |ui| {
                    let layer = if front { &mut d.front } else { &mut d.back };
                    if theme::button(ui, Kind::Secondary, ph::IMAGE, "Image…").clicked() {
                        if let Some(f) = rfd::FileDialog::new().add_filter("Pictures", &["png", "jpg", "jpeg", "bmp", "webp"]).pick_file() {
                            *layer = Layer::Image(f.to_string_lossy().to_string());
                            dirty = true;
                        }
                    }
                    let mut c = match layer {
                        Layer::Color(c) => Color32::from_rgb(c[0], c[1], c[2]),
                        Layer::Image(_) => Color32::GRAY,
                    };
                    if egui::color_picker::color_edit_button_srgba(ui, &mut c, egui::color_picker::Alpha::Opaque).changed() {
                        *layer = Layer::Color([c.r(), c.g(), c.b()]);
                        dirty = true;
                    }
                    ui.label(txt("Own color or image", 13.5, p.sub));
                });
            }
            row(ui, "Paper sheet", "A white page peeking out of the folder.", |ui| {
                dirty |= toggle(ui, &mut d.paper).changed();
            });
            row(ui, "Emblem", "A small picture on the front, like a logo or symbol.", |ui| {
                if theme::button(ui, Kind::Secondary, ph::IMAGE, "Choose…").clicked() {
                    if let Some(f) = rfd::FileDialog::new().add_filter("Pictures", &["png", "jpg", "jpeg", "ico", "bmp", "webp"]).pick_file() {
                        d.emblem = Some(f.to_string_lossy().to_string());
                        dirty = true;
                    }
                }
                if d.emblem.is_some() && theme::button(ui, Kind::Ghost, ph::X, "Remove").clicked() {
                    d.emblem = None;
                    dirty = true;
                }
            });
        });
        if dirty && self.store.live.enabled {
            repaint = true;
        }
        section(ui, ph::MAP_PIN, "Places");
        let mut remove_place = None;
        let mut remove_skip = None;
        card(ui, |ui| {
            ui.label(txt("Every folder directly inside these places gets your design.", 13.5, p.sub));
            ui.add_space(6.0);
            for (i, pl) in self.store.live.places.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(txt(format!("{}  {pl}", ph::FOLDER), 14.0, p.text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::button(ui, Kind::Ghost, ph::X, "").clicked() {
                            remove_place = Some(i);
                        }
                    });
                });
            }
            ui.horizontal(|ui| {
                if theme::button(ui, Kind::Secondary, ph::PLUS, "Add a place").clicked() {
                    if let Some(f) = rfd::FileDialog::new().pick_folder() {
                        self.store.live.places.push(f.to_string_lossy().to_string());
                        dirty = true;
                        repaint = self.store.live.enabled;
                    }
                }
                if theme::button(ui, Kind::Secondary, ph::PROHIBIT, "Skip a folder").clicked() {
                    if let Some(f) = rfd::FileDialog::new().pick_folder() {
                        self.store.live.skip.push(f.to_string_lossy().to_string());
                        dirty = true;
                    }
                }
                ui.add_space(10.0);
                ui.label(txt("Watch for new folders", 13.5, p.sub));
                dirty |= toggle(ui, &mut self.store.live.watch).changed();
            });
            if !self.store.live.skip.is_empty() {
                ui.add_space(6.0);
                ui.label(btxt("Skipped", 13.5, p.sub));
                for (i, s) in self.store.live.skip.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(txt(format!("{}  {s}", ph::PROHIBIT), 13.5, p.sub));
                        if theme::button(ui, Kind::Ghost, ph::X, "").clicked() {
                            remove_skip = Some(i);
                        }
                    });
                }
            }
        });
        if let Some(i) = remove_place {
            self.store.live.places.remove(i);
            dirty = true;
        }
        if let Some(i) = remove_skip {
            self.store.live.skip.remove(i);
            dirty = true;
        }
        if dirty {
            self.store.save();
        }
        if repaint {
            let n = self.live_paint();
            self.toast(format!("Design applied to {n} folders"), false);
        }
    }

    fn tab_troubleshoot(&mut self, ui: &mut Ui) {
        let p = p();
        section(ui, ph::ARROWS_CLOCKWISE, "Cache");
        let mut act = 0;
        card(ui, |ui| {
            row(ui, "Clear icon cache", "Refreshes icons that aren't updating.", |ui| {
                if theme::code_hint(theme::button(ui, Kind::Secondary, ph::ARROWS_CLOCKWISE, "Clear cache"), "cache.refresh").clicked() {
                    act = 1;
                }
            });
            row(ui, "Deep clean", "Deletes the icon cache files and restarts Explorer. Use it when Clear cache isn't enough.", |ui| {
                if theme::button(ui, Kind::Secondary, ph::BROOM, "Restart Explorer").clicked() {
                    act = 2;
                }
            });
            let mut io = winsys::icons_only();
            row(ui, "Always show folder icons", "Shows your folder icon instead of a preview of what's inside. Also turns off photo and video thumbnails.", |ui| {
                if toggle(ui, &mut io).changed() {
                    winsys::set_icons_only(io);
                }
            });
        });
        section(ui, ph::LINK, "Shortcuts");
        card(ui, |ui| {
            row(ui, "Repair shortcuts", "Fixes shortcuts whose icon file was moved or deleted.", |ui| {
                if theme::code_hint(theme::button(ui, Kind::Secondary, ph::WRENCH, "Repair shortcuts"), "shortcuts.repair").clicked() {
                    act = 3;
                }
            });
        });
        section(ui, ph::SHIELD, "Permissions");
        card(ui, |ui| {
            let admin = winsys::is_admin();
            let desc = if admin { "Running as administrator: drive and every-folder icons can be changed." } else { "Drive icons and the icon for every folder need administrator rights." };
            row(ui, "Administrator mode", desc, |ui| {
                if admin {
                    pill(ui, "Active", p.ok.gamma_multiply(0.25), p.ok);
                } else if theme::button(ui, Kind::Secondary, ph::SHIELD_CHECK, "Restart as administrator").clicked() {
                    act = 5;
                }
            });
        });
        section(ui, ph::ARROW_COUNTER_CLOCKWISE, "Reset");
        card(ui, |ui| {
            row(ui, "Reset all icons", "Puts every icon you changed back to the Windows default.", |ui| {
                if theme::code_hint(theme::button(ui, Kind::Danger, ph::ARROW_COUNTER_CLOCKWISE, "Reset all icons"), "icon.reset_all").clicked() {
                    act = 4;
                }
            });
            row(ui, "Confirm before reset", "Asks before resetting your icons.", |ui| {
                if toggle(ui, &mut self.store.settings.confirm_reset).changed() {
                    self.store.save();
                }
            });
        });
        match act {
            1 => {
                winsys::refresh_icon_cache();
                self.icons.clear();
                self.store.log(ph::ARROWS_CLOCKWISE, "Refreshed the icon cache");
                self.store.save();
                self.toast("Icon cache refreshed", false);
            }
            2 => self.confirm = Some(Confirm::DeepClean),
            3 => self.repair_shortcuts(),
            4 => {
                if self.store.settings.confirm_reset {
                    self.confirm = Some(Confirm::ResetAll);
                } else {
                    self.reset_all();
                }
            }
            5 if winsys::restart_as_admin() => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
            _ => {}
        }
    }

    fn tab_backup(&mut self, ui: &mut Ui) {
        let p = p();
        let mut act = 0;
        section(ui, ph::CLOUD_ARROW_UP, "Backup");
        card(ui, |ui| {
            let last = self.store.last_backup.map(|t| format!("Last one {}.", state::ago(t))).unwrap_or_else(|| "No snapshot yet.".into());
            row(ui, "Snapshot", &format!("Saves your icons, profiles and settings on this PC. {last}"), |ui| {
                if theme::button(ui, Kind::Primary, ph::FLOPPY_DISK, "Save snapshot").clicked() {
                    act = 1;
                }
            });
            row(ui, "Export", "Everything in one file, to move to another PC.", |ui| {
                if theme::button(ui, Kind::Secondary, ph::EXPORT, "Export…").clicked() {
                    act = 2;
                }
            });
            row(ui, "Import", "Bring in profiles and settings from an export. Your icons stay until you apply a profile.", |ui| {
                if theme::button(ui, Kind::Secondary, ph::FILE_ARROW_DOWN, "Import…").clicked() {
                    act = 3;
                }
            });
        });
        section(ui, ph::CLOCK_COUNTER_CLOCKWISE, "Snapshots");
        let dir = state::data_dir().join("backups");
        let mut snaps: Vec<_> = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
        snaps.sort();
        snaps.reverse();
        let mut restore = None;
        card(ui, |ui| {
            if snaps.is_empty() {
                ui.label(txt("Snapshots you save show up here.", 14.0, p.sub));
            }
            for s in snaps.iter().take(10) {
                let t: u64 = s.file_stem().unwrap_or_default().to_string_lossy().trim_start_matches("snapshot-").parse().unwrap_or(0);
                ui.horizontal(|ui| {
                    ui.label(txt(format!("{}  Snapshot from {}", ph::ARCHIVE, state::ago(t)), 14.0, p.text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::button(ui, Kind::Secondary, ph::ARROW_COUNTER_CLOCKWISE, "Restore").on_hover_text("Adds its icons as a profile and applies it").clicked() {
                            restore = Some(s.clone());
                        }
                    });
                });
            }
            ui.add_space(4.0);
            if theme::button(ui, Kind::Ghost, ph::FOLDER_OPEN, "Open backups folder").clicked() {
                let _ = std::fs::create_dir_all(&dir);
                winsys::open_url(&dir.to_string_lossy());
            }
        });
        match act {
            1 => {
                if self.backup_snapshot().is_some() {
                    self.toast("Snapshot saved", false);
                }
            }
            2 => {
                if let Some(path) = rfd::FileDialog::new().set_file_name("glyph-export.json").add_filter("Export", &["json"]).save_file() {
                    let ok = serde_json::to_string_pretty(&self.store).ok().and_then(|s| std::fs::write(path, s).ok()).is_some();
                    self.toast(if ok { "Exported" } else { "Couldn't write that file" }, !ok);
                }
            }
            3 => {
                if let Some(path) = rfd::FileDialog::new().add_filter("Export", &["json"]).pick_file() {
                    self.import_store(&path);
                }
            }
            _ => {}
        }
        if let Some(s) = restore {
            if self.import_store(&s) {
                if let Some(i) = self.store.profiles.iter().rposition(|p| p.name.starts_with("Restored")) {
                    self.apply_profile(i);
                }
            }
        }
    }

    fn import_store(&mut self, path: &std::path::Path) -> bool {
        match std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str::<state::Store>(&s).ok()) {
            Some(other) => {
                for pr in other.profiles {
                    if !self.store.profiles.iter().any(|x| x.name == pr.name) {
                        self.store.profiles.push(pr);
                    }
                }
                if !other.changes.is_empty() {
                    let icons = other.changes.iter().map(|(k, c)| (k.clone(), c.icon.clone())).collect();
                    self.store.profiles.push(Profile { name: format!("Restored ({})", state::ago(other.last_backup.unwrap_or(0))), created: state::now(), icons });
                }
                self.store.settings = other.settings;
                self.store.personal = other.personal;
                self.store.save();
                self.toast("Imported", false);
                true
            }
            None => {
                self.toast("That file isn't a Glyph export", true);
                false
            }
        }
    }

    fn tab_about(&mut self, ui: &mut Ui) {
        let p = p();
        section(ui, ph::INFO, "About");
        card(ui, |ui| {
            ui.horizontal(|ui| {
                crate::app::logo(ui, 64.0);
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.label(btxt("Glyph", 22.0, p.text));
                    ui.label(txt(concat!("Version ", env!("CARGO_PKG_VERSION"), "  ·  MIT license"), 13.5, p.sub));
                    ui.label(txt("Free and open source. Made with Rust and egui. No account, no tracking, nothing locked.", 14.0, p.text));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(txt(format!("Created by {}", env!("CARGO_PKG_AUTHORS")), 13.5, p.sub));
                        ui.label(txt("·", 13.5, p.faint));
                        let link = ui.add(egui::Label::new(txt(format!("{}  {}", ph::GITHUB_LOGO, env!("CARGO_PKG_REPOSITORY").trim_start_matches("https://")), 13.5, p.accent)).sense(Sense::click()));
                        if link.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Open on GitHub").clicked() {
                            winsys::open_url(env!("CARGO_PKG_REPOSITORY"));
                        }
                    });
                });
            });
        });
        section(ui, ph::QUESTION, "Help");
        card(ui, |ui| {
            for (k, d) in [
                ("Click an icon", "Pick a new one from a file or the Windows icon libraries."),
                ("Right-click an icon", "Reset it or copy where its icon comes from."),
                ("Ctrl + K", "Search every icon."),
                ("Profiles", "Save your whole look and switch back in one click."),
                ("Shield badge", "This icon needs administrator rights (see Troubleshoot)."),
            ] {
                ui.horizontal(|ui| {
                    ui.add_sized(vec2(170.0, 22.0), egui::Label::new(btxt(k, 14.0, p.text)));
                    ui.label(txt(d, 14.0, p.sub));
                });
            }
        });
        section(ui, ph::FOLDER, "Your data");
        card(ui, |ui| {
            row(ui, "Data folder", "Settings, profiles, backups and your imported icons.", |ui| {
                if theme::button(ui, Kind::Secondary, ph::FOLDER_OPEN, "Open").clicked() {
                    let d = state::data_dir();
                    let _ = std::fs::create_dir_all(&d);
                    winsys::open_url(&d.to_string_lossy());
                }
            });
        });
    }
}
