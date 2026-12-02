//! Page bodies: Overview (studio home), the icon browser (list / column / grid), Live Folders and
//! Profiles. The QuickLook pane is in quicklook.rs, Settings tabs in settings.rs.
use crate::app::{App, Confirm, Page};
use crate::catalog::{Item, APP_CATS, FT_CATS, WIN_CATS};
use crate::state::{self, Profile};
use crate::theme::{self, btxt, card, f, p, pill, txt, Kind};
use crate::winsys;
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CornerRadius, Id, Key, Layout, Margin, Rect, Sense, Stroke, StrokeKind, Ui};
use egui_phosphor::regular as ph;

pub const UV: Rect = Rect { min: pos2(0.0, 0.0), max: pos2(1.0, 1.0) };

impl App {
    pub fn page_ui(&mut self, ui: &mut Ui) {
        match self.page {
            Page::Overview => self.overview(ui),
            Page::FileTypes => self.items_page(ui, 0),
            Page::Windows => self.items_page(ui, 1),
            Page::Apps => self.items_page(ui, 2),
            Page::LiveFolders => {
                theme::page_title(ui, ph::FOLDERS, "Live Folders", "Design one folder icon and paint every folder in the places you choose.");
                ui.add_space(10.0);
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    ui.set_max_width((ui.available_width() - 16.0).max(0.0));
                    self.tab_live(ui);
                    ui.add_space(30.0);
                });
            }
            Page::Profiles => self.profiles(ui),
            Page::IconEditor => self.studio_page(ui),
            Page::Settings => self.settings(ui),
        }
    }

    fn list(&self, which: usize) -> &Vec<Item> {
        match which {
            0 => &self.ft,
            1 => &self.win,
            _ => &self.apps,
        }
    }

    // ------------------------------------------------------------------ overview (studio home)

    fn overview(&mut self, ui: &mut Ui) {
        let p = p();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_width((ui.available_width() - 4.0).max(0.0));
            self.hero(ui);
            ui.add_space(22.0);
            let custom = self.store.changes.len();
            let pending = self.pending.len();
            let stats = [
                (ph::PAINT_BRUSH, "Custom icons", custom.to_string(), if pending > 0 { format!("{pending} waiting to apply") } else { "Across files, Windows and apps".into() }, "nav.files"),
                (ph::FOLDERS, "Live Folders", self.store.live.painted.len().to_string(), if self.store.live.enabled { "On · folders painted".into() } else { "Off".into() }, "nav.live"),
                (ph::BOOKMARK_SIMPLE, "Profiles", self.store.profiles.len().to_string(), self.store.active_profile.clone().map(|n| format!("Active: {n}")).unwrap_or_else(|| "None active".into()), "nav.profiles"),
                (
                    ph::SHIELD_CHECK,
                    "Icon Guard",
                    if self.store.settings.guard { custom.to_string() } else { "Off".into() },
                    if !self.store.settings.guard {
                        "Not watching".into()
                    } else if self.guard_issues.is_empty() {
                        "Watched · all good".into()
                    } else {
                        format!("{} need attention", self.guard_issues.len())
                    },
                    "nav.settings tab=guard",
                ),
            ];
            let mut go = None;
            ui.spacing_mut().item_spacing.x = 14.0;
            // 2×2 on a small window: four cards in a row are wider than the page there
            let per_row = if ui.available_width() < 720.0 { 2 } else { 4 };
            for row in stats.chunks(per_row) {
                ui.columns(per_row, |cols| {
                    for (c, (icon, title, big, sub, code)) in cols.iter_mut().zip(row.iter().cloned()) {
                        let r = theme::card_frame().show(c, |ui| {
                            ui.set_width(ui.available_width());
                            // columns lay out justified, which stretches a wrapped caption letter by letter
                            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                ui.horizontal(|ui| {
                                    let (ir, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                                    ui.painter().rect_filled(ir, CornerRadius::same(7), p.accent_soft);
                                    ui.painter().text(ir.center(), Align2::CENTER_CENTER, icon, f(15.0), p.accent);
                                    ui.label(txt(title, 13.5, p.sub));
                                });
                                ui.add_space(4.0);
                                ui.label(btxt(big, 30.0, p.text));
                                ui.label(txt(sub, 12.5, p.faint));
                            });
                        });
                        let resp = c.interact(r.response.rect, Id::new(("stat", title)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        if resp.hovered() {
                            c.painter().rect_stroke(r.response.rect, p.r(), Stroke::new(1.0_f32, p.accent.gamma_multiply(0.6)), StrokeKind::Inside);
                        }
                        if theme::code_hint(resp, code).clicked() {
                            go = Some(code);
                        }
                    }
                });
            }
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add_space(16.0);
            // two columns, 16px gap: Jump in + Recent icons (68%) | Health + Recent activity (32%)
            let gap = 16.0;
            // small windows: one column (a 32% Health card is too narrow for its rows and buttons)
            if ui.available_width() < 900.0 {
                ui.spacing_mut().item_spacing.y = 16.0;
                self.jump_cards(ui);
                self.recent_card(ui);
                self.status_card(ui);
                self.activity_card(ui);
                ui.add_space(24.0);
                if let Some(code) = go {
                    self.exec_ui(code, &ui.ctx().clone());
                }
                return;
            }
            let left_w = ((ui.available_width() - gap) * 0.68).floor();
            let right_w = ui.available_width() - gap - left_w;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.vertical(|ui| {
                    ui.set_width(left_w);
                    ui.spacing_mut().item_spacing.y = 16.0;
                    self.jump_cards(ui);
                    self.recent_card(ui);
                });
                ui.vertical(|ui| {
                    ui.set_width(right_w);
                    ui.spacing_mut().item_spacing.y = 16.0;
                    self.status_card(ui);
                    self.activity_card(ui);
                });
            });
            ui.add_space(24.0);
            if let Some(code) = go {
                self.exec_ui(code, &ui.ctx().clone());
            }
        });
    }

    /// Emblem, name and the restore point, over the same generated wallpaper QuickLook uses.
    fn hero(&mut self, ui: &mut Ui) {
        let p = p();
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 172.0), Sense::hover());
        let wall = self.ql.wallpaper(ui.ctx(), p.dark);
        // crop a band around the ridges so the 640×440 picture isn't stretched
        let band = ((640.0 / 440.0) / (r.width() / r.height())).min(1.0);
        let uv = Rect::from_min_max(pos2(0.0, (0.62 - band / 2.0).max(0.0)), pos2(1.0, (0.62 + band / 2.0).min(1.0)));
        egui::Image::new((wall.id(), r.size())).uv(uv).corner_radius(p.r()).paint_at(ui, r);
        ui.painter().rect_stroke(r, p.r(), Stroke::new(1.0_f32, p.line), StrokeKind::Inside);
        let mut go = None;
        let mut snapshot = false;
        // left block (badge + title) and right block (restore point) both sit on the banner's midline
        let inner = r.shrink2(vec2(28.0, 0.0));
        let card_w = 252.0;
        // the restore point card only when the title's two buttons (~310pt) still fit beside it;
        // otherwise it would cover "Browse Apps" (Settings → Backup has the same action)
        let show_card = inner.width() - card_w - 24.0 >= 330.0;
        let left = if show_card { Rect::from_min_max(inner.min, pos2(inner.max.x - card_w - 24.0, inner.max.y)) } else { inner };
        ui.scope_builder(egui::UiBuilder::new().max_rect(left).layout(Layout::left_to_right(Align::Center)), |ui| {
            // the badge only when there's room: on a small window the buttons would run under the card
            if left.width() >= 450.0 {
                let badge = crate::brand::app_icon_texture(ui.ctx());
                ui.add(egui::Image::new((badge.id(), vec2(112.0, 112.0))));
                ui.add_space(18.0);
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add_space(((left.height() - 118.0) / 2.0).max(0.0)); // title block (~118pt) on the banner's midline
                ui.label(egui::RichText::new(&self.store.personal.name).font(theme::display(36.0)).color(p.text).extra_letter_spacing(-36.0 * 0.03));
                ui.label(txt("Icon Studio & Customizer for Windows", 15.0, p.sub));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if theme::code_hint(theme::button(ui, Kind::Primary, ph::MAGIC_WAND, "Open Icon Editor"), "nav.editor").clicked() {
                        go = Some("nav.editor");
                    }
                    if theme::code_hint(theme::button(ui, Kind::Secondary, ph::SQUARES_FOUR, "Browse Apps"), "nav.apps").clicked() {
                        go = Some("nav.apps");
                    }
                });
            });
        });
        let card = Rect::from_center_size(pos2(inner.max.x - card_w / 2.0, r.center().y), vec2(card_w, 124.0));
        if show_card {
            ui.scope_builder(egui::UiBuilder::new().max_rect(card), |ui| {
                let fill = Color32::from_rgba_unmultiplied(p.card.r(), p.card.g(), p.card.b(), 225);
                egui::Frame::new().fill(fill).corner_radius(p.r()).stroke(Stroke::new(1.0_f32, p.line)).inner_margin(Margin::symmetric(16, 14)).show(ui, |ui| {
                    ui.set_width(card_w - 32.0);
                    ui.set_height(124.0 - 28.0);
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.label(btxt("RESTORE POINT", 11.0, p.faint).extra_letter_spacing(0.8));
                    match self.store.last_backup {
                        Some(t) => {
                            ui.label(btxt(format!("{}  Saved {}", ph::SHIELD_CHECK, state::ago(t)), 15.0, p.ok));
                            ui.label(txt("Every change can be undone.", 12.5, p.sub));
                        }
                        None => {
                            ui.label(btxt(format!("{}  None yet", ph::SHIELD_WARNING), 15.0, p.warn));
                            ui.label(txt("Save one before your first change.", 12.5, p.sub));
                        }
                    }
                    ui.add_space(4.0);
                    let has = self.store.last_backup.is_some();
                    snapshot = theme::button(ui, if has { Kind::Secondary } else { Kind::Warn }, ph::FLOPPY_DISK, if has { "Update" } else { "Create now" }).clicked();
                });
            });
        }
        if snapshot {
            self.backup_snapshot();
            self.toast("Restore point saved", false);
        }
        if let Some(code) = go {
            self.exec_ui(code, &ui.ctx().clone());
        }
    }

    fn jump_cards(&mut self, ui: &mut Ui) {
        let p = p();
        let count = |pre: &[&str]| self.store.changes.keys().filter(|k| pre.iter().any(|p| k.starts_with(p))).count();
        let cards = [
            (ph::MONITOR, "Windows", format!("{} of {} customized", count(&["sys:", "dir:", "shell:", "drive:"]), self.win.len()), "nav.windows"),
            (ph::SQUARES_FOUR, "Apps", format!("{} of {} customized", count(&["app:"]), self.apps.len()), "nav.apps"),
            (ph::FILE_TEXT, "File Types", format!("{} of {} customized", count(&["ft:"]), self.ft.len()), "nav.files"),
            (ph::FOLDERS, "Live Folders", if self.store.live.enabled { "On · painting folders".to_string() } else { "Paint every folder at once".to_string() }, "nav.live"),
            (ph::BOOKMARK_SIMPLE, "Profiles", format!("{} saved looks", self.store.profiles.len()), "nav.profiles"),
            (ph::MAGIC_WAND, "Icon Editor", "Restyle any icon in five styles".to_string(), "nav.editor"),
        ];
        ui.label(btxt("Jump in", 16.0, p.text));
        let mut go = None;
        for row in cards.chunks(3) {
            ui.spacing_mut().item_spacing.x = 14.0;
            ui.columns(3, |cols| {
                for (c, (icon, title, sub, code)) in cols.iter_mut().zip(row) {
                    let (r, resp) = c.allocate_exact_size(vec2(c.available_width(), 84.0), Sense::click());
                    let hov = resp.hovered();
                    let c_painter = c.painter_at(r);
                    c_painter.rect(r, p.r(), if hov { p.card_hi } else { p.card }, Stroke::new(1.0_f32, if hov { p.accent.gamma_multiply(0.6) } else { p.line }), StrokeKind::Inside);
                    let ir = Rect::from_min_size(r.min + vec2(16.0, 21.0), vec2(42.0, 42.0));
                    c_painter.rect_filled(ir, CornerRadius::same(11), p.accent_soft);
                    c_painter.text(ir.center(), Align2::CENTER_CENTER, *icon, f(21.0), p.accent);
                    let (t, sb) = (elide(title, ((r.width() - 96.0) / 7.6).max(5.0) as usize), elide(sub, ((r.width() - 90.0) / 6.6).max(8.0) as usize));
                    let resp = if t != *title || sb != *sub {
                        resp.on_hover_text(format!(
                            "{title}
{sub}"
                        ))
                    } else {
                        resp
                    };
                    c_painter.text(pos2(r.left() + 72.0, r.top() + 32.0), Align2::LEFT_CENTER, t, theme::bf(15.0), p.text);
                    c_painter.text(pos2(r.left() + 72.0, r.top() + 54.0), Align2::LEFT_CENTER, sb, f(12.5), p.sub);
                    c_painter.text(r.right_top() + vec2(-18.0, 18.0), Align2::CENTER_CENTER, ph::ARROW_UP_RIGHT, f(14.0), if hov { p.accent } else { p.faint });
                    if theme::code_hint(resp.on_hover_cursor(egui::CursorIcon::PointingHand), code).clicked() {
                        go = Some(*code);
                    }
                }
            });
        }
        ui.spacing_mut().item_spacing.x = 8.0;
        if let Some(code) = go {
            self.exec_ui(code, &ui.ctx().clone());
        }
    }

    fn recent_card(&mut self, ui: &mut Ui) {
        let p = p();
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(btxt("Recent icons", 16.0, p.text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let has = !self.store.changes.is_empty();
                    if ui.add_enabled_ui(has, |ui| theme::button(ui, Kind::Ghost, ph::BOOKMARK_SIMPLE, "Save as profile")).inner.clicked() {
                        self.page = Page::Profiles;
                        self.new_profile = Some((None, format!("My look {}", self.store.profiles.len() + 1)));
                    }
                });
            });
            ui.add_space(4.0);
            if self.store.changes.is_empty() {
                ui.label(txt(format!("{}   No custom icons yet. Pick a target above to give it a new look.", ph::PAINT_BRUSH), 14.0, p.sub));
                ui.add_space(4.0);
                return;
            }
            let mut recent: Vec<(String, u64)> = self.store.changes.iter().map(|(k, c)| (k.clone(), c.at)).collect();
            recent.sort_by_key(|r| std::cmp::Reverse(r.1));
            let mut reveal = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                for (id, _) in recent.into_iter().take(12) {
                    let Some(it) = self.find(&id).cloned() else { continue };
                    let tex = self.item_tex(&it);
                    let (r, resp) = ui.allocate_exact_size(vec2(78.0, 78.0), Sense::click());
                    self.drop_zones.push((r, id.clone()));
                    ui.painter().rect(r, p.rs(), if resp.hovered() { p.card_hi } else { p.side }, Stroke::new(1.0_f32, p.line), StrokeKind::Inside);
                    if let Some(t) = tex {
                        ui.painter().image(t, Rect::from_center_size(r.center() - vec2(0.0, 9.0), vec2(36.0, 36.0)), UV, Color32::WHITE);
                    }
                    ui.painter().text(pos2(r.center().x, r.bottom() - 13.0), Align2::CENTER_CENTER, elide(&it.name, 10), f(11.5), p.sub);
                    if resp.on_hover_text(&it.name).clicked() {
                        reveal = Some(id);
                    }
                }
            });
            if let Some(id) = reveal {
                self.reveal(&id);
            }
        });
    }

    fn status_card(&mut self, ui: &mut Ui) {
        let p = p();
        card(ui, |ui| {
            let need = self.guard_issues.len();
            ui.horizontal(|ui| {
                ui.label(txt(ph::PULSE, 19.0, p.accent));
                ui.label(btxt("Health", 16.0, p.text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if need > 0 {
                        pill(ui, &format!("{need} need attention"), p.warn, Color32::from_rgb(40, 28, 0));
                    } else {
                        pill(ui, "All good", p.ok.gamma_multiply(0.25), p.ok);
                    }
                });
            });
            ui.add_space(4.0);
            if !self.guard_issues.is_empty() && status_row(ui, "Icon Guard", &format!("{} icons were changed back", self.guard_issues.len()), "Fix") {
                self.guard_fix();
            }
            if status_row(ui, "Icon cache", "Refresh it if an icon looks stuck", "Refresh") {
                winsys::refresh_icon_cache();
                self.icons.clear();
                self.store.log(ph::ARROWS_CLOCKWISE, "Refreshed the icon cache");
                self.store.save();
                self.toast("Icon cache refreshed", false);
            }
            let sc = self.store.shortcuts_checked.map(|t| format!("Checked {}", state::ago(t))).unwrap_or_else(|| "Not checked yet".into());
            if status_row(ui, "Shortcuts", &sc, "Check") {
                self.repair_shortcuts();
            }
        });
    }

    fn activity_card(&mut self, ui: &mut Ui) {
        let p = p();
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(txt(ph::CLOCK_COUNTER_CLOCKWISE, 19.0, p.accent));
                ui.label(btxt("Recent activity", 16.0, p.text));
            });
            if self.store.activity.is_empty() {
                ui.label(txt("Changes, profiles and Icon Guard fixes show up here.", 12.5, p.sub));
            }
            for a in self.store.activity.iter().take(5) {
                ui.horizontal(|ui| {
                    ui.label(txt(&a.glyph, 14.0, p.accent));
                    ui.label(txt(elide(&a.text, 26), 12.5, p.text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(txt(state::ago(a.at), 11.5, p.faint)));
                });
            }
        });
    }

    /// Icon Guard "Fix": re-apply each changed-back icon. Failures stay listed (and are reported)
    /// instead of being cleared as if they'd worked.
    pub fn guard_fix(&mut self) {
        let issues = std::mem::take(&mut self.guard_issues);
        let total = issues.len();
        let mut failed: Vec<String> = vec![];
        let mut first_err = None;
        for id in issues {
            // an icon no longer customised has nothing to restore
            if let Some(c) = self.store.changes.get(&id).cloned() {
                if let Err(e) = winsys::apply(&c.target, &c.icon) {
                    first_err.get_or_insert(e);
                    failed.push(id);
                }
            }
        }
        let bad = failed.len();
        self.guard_issues = failed;
        match first_err {
            None => self.toast(format!("Fixed {total} icon{}", if total == 1 { "" } else { "s" }), false),
            Some(e) => self.toast(format!("Fixed {} of {total}. {bad} couldn't be re-applied: {e}", total - bad), true),
        }
    }

    pub fn repair_shortcuts(&mut self) {
        let dirs: Vec<_> = crate::catalog::app_dirs().into_iter().map(|d| d.1).collect();
        let (fixed, failed) = winsys::repair_shortcuts(&dirs);
        self.store.shortcuts_checked = Some(state::now());
        self.store.log(ph::WRENCH, format!("Checked shortcuts: {fixed} repaired"));
        self.store.save();
        if failed > 0 {
            self.toast(format!("Repaired {fixed}. {failed} need administrator rights."), true);
        } else {
            self.toast(if fixed == 0 { "All shortcuts look fine".to_string() } else { format!("Repaired {fixed} shortcuts") }, false);
        }
    }

    // ------------------------------------------------------------------ icon browser (center pane)

    /// True while any dialog is up: page keyboard shortcuts stay quiet underneath it.
    pub fn any_modal_open(&self) -> bool {
        self.editor.is_some() || self.confirm.is_some() || self.new_profile.is_some() || self.ext_preview.is_some() || self.studio.apply_open
    }

    /// Indexes into `list(which)` shown under the current category tab and status filter.
    fn visible_idx(&self, which: usize) -> Vec<usize> {
        let tab = self.tabs[which];
        self.list(which)
            .iter()
            .enumerate()
            .filter(|(_, it)| tab == 0 || it.cat == tab - 1)
            .filter(|(_, it)| match self.status {
                1 => self.store.changes.contains_key(&it.id),
                2 => !self.store.changes.contains_key(&it.id) && !self.pending.contains_key(&it.id),
                3 => self.pending.contains_key(&it.id),
                _ => true,
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn items_page(&mut self, ui: &mut Ui, which: usize) {
        let p = p();
        if self.catalog_loading() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.add(egui::Spinner::new().size(28.0).color(p.accent));
                ui.add_space(8.0);
                ui.label(txt("Finding the icons on this PC…", 14.0, p.sub));
            });
            return;
        }
        let cats: &[&str] = match which {
            0 => &FT_CATS,
            1 => &WIN_CATS,
            _ => &APP_CATS,
        };
        let pre: &[&str] = match which {
            0 => &["ft:"],
            1 => &["sys:", "dir:", "shell:", "drive:"],
            _ => &["app:"],
        };
        let custom = self.store.changes.keys().filter(|k| pre.iter().any(|p| k.starts_with(p))).count();
        let total = self.list(which).len();
        let view = self.store.settings.browse.min(2);
        // toolbar: category tabs (column view shows them as the first column), filters, counts
        let mut labels: Vec<(String, Option<String>)> = vec![("All".into(), None)];
        labels.extend(cats.iter().map(|c| (c.to_string(), None)));
        // the filters' width (status menu, counts, Add a program on Apps)
        let right_w = if which == 2 { 600.0 } else { 430.0 };
        // too narrow for the tabs beside the filters (small window, QuickLook open): filters get their
        // own row and the tabs take the full width below, instead of a sliver that clips "Taskbar"
        let stacked = view != 1 && ui.available_width() < right_w + 300.0;
        let tab_strip = |ui: &mut Ui, tab: &mut usize| {
            // the tabs wrap inside this width instead of scrolling out of sight
            let w = (ui.available_width() - if stacked { 0.0 } else { right_w }).max(80.0);
            ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::left_to_right(Align::Min), |ui| {
                ui.set_max_width(w);
                theme::tabs(ui, tab, &labels, &[]);
            });
        };
        let mut tab = self.tabs[which];
        ui.horizontal(|ui| {
            if view != 1 && !stacked {
                tab_strip(ui, &mut tab);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.items_filters(ui, which, custom, total));
        });
        if stacked {
            ui.add_space(6.0);
            tab_strip(ui, &mut tab);
        }
        self.tabs[which] = tab;
        ui.add_space(10.0);
        let status = self.status;
        let mut idx = self.visible_idx(which);

        // geometry first: keyboard steps depend on the column count
        let list_w = ui.available_width() - if view == 1 { 216.0 } else { 0.0 };
        let isz = [40.0, 52.0, 64.0][self.store.settings.icon_size.min(2)];
        let cols = if view == 2 { ((list_w - 8.0) / (isz + 66.0)).floor().max(1.0) as usize } else { 1 };
        let row_h = match view {
            0 => 44.0,
            1 => 38.0,
            _ => isz + 78.0,
        };

        // keyboard: arrows move the selection, Enter changes the icon
        let mut acts = Acts::default();
        let mut offset = None;
        let quiet = ui.ctx().wants_keyboard_input() || self.any_modal_open();
        if !quiet {
            let (dx, dy, enter) = ui.input(|i| {
                let k = |key| i.key_pressed(key) as isize;
                (k(Key::ArrowRight) - k(Key::ArrowLeft), k(Key::ArrowDown) - k(Key::ArrowUp), i.key_pressed(Key::Enter))
            });
            if view == 1 && dx != 0 {
                self.tabs[which] = (self.tabs[which] as isize + dx).clamp(0, cats.len() as isize) as usize;
                // the category changed: arrows and Enter below act on the new list
                idx = self.visible_idx(which);
            }
            let mut cur = self.sel[which].as_ref().and_then(|s| idx.iter().position(|&i| &self.list(which)[i].id == s));
            let step = if view == 2 { dx + dy * cols as isize } else { dy };
            if step != 0 && !idx.is_empty() {
                let k = cur.map_or(0, |c| (c as isize + step).clamp(0, idx.len() as isize - 1) as usize);
                cur = Some(k);
                self.sel[which] = Some(self.list(which)[idx[k]].id.clone());
                let row = k / cols;
                let (first, end) = self.vis_rows;
                let view_h = ui.available_height() - if view == 0 { 30.0 } else { 0.0 };
                if row <= first {
                    offset = Some(row as f32 * row_h);
                } else if row + 1 >= end {
                    offset = Some(((row + 1) as f32 * row_h - view_h).max(0.0));
                }
            }
            if enter {
                acts.open = cur.map(|c| self.list(which)[idx[c]].id.clone());
            }
        }

        let sel = self.sel[which].clone();
        match view {
            1 => {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(200.0);
                        self.category_column(ui, which, cats);
                    });
                    let x = ui.cursor().left() + 7.0;
                    ui.painter().vline(x, ui.max_rect().top()..=ui.max_rect().bottom(), Stroke::new(1.0_f32, p.line));
                    ui.add_space(14.0);
                    ui.vertical(|ui| {
                        if idx.is_empty() {
                            empty_state(ui, status);
                        } else {
                            self.rows(ui, which, &idx, cats, row_h, true, offset, &sel, &mut acts);
                        }
                    });
                });
            }
            0 => {
                if idx.is_empty() {
                    empty_state(ui, status);
                } else {
                    let (hr, _) = ui.allocate_exact_size(vec2(list_w, 26.0), Sense::hover());
                    let y = hr.center().y - 3.0;
                    ui.painter().text(pos2(hr.left() + 50.0, y), Align2::LEFT_CENTER, "Name", theme::bf(12.0), p.faint);
                    ui.painter().text(pos2(hr.left() + hr.width() * 0.5, y), Align2::LEFT_CENTER, "Kind", theme::bf(12.0), p.faint);
                    ui.painter().text(pos2(hr.right() - 16.0, y), Align2::RIGHT_CENTER, "Icon status", theme::bf(12.0), p.faint);
                    ui.painter().hline(hr.x_range(), hr.bottom() - 1.0, Stroke::new(1.0_f32, p.line));
                    self.rows(ui, which, &idx, cats, row_h, false, offset, &sel, &mut acts);
                }
            }
            _ => {
                if idx.is_empty() {
                    empty_state(ui, status);
                } else {
                    self.grid(ui, which, &idx, cols, list_w - 8.0, row_h, isz, offset, &sel, &mut acts);
                }
            }
        }

        if let Some(id) = acts.select {
            self.sel[which] = Some(id);
        }
        if let Some(id) = acts.edit {
            if let Err(e) = self.send_to_editor(&id) {
                self.toast(e, true);
            }
        } else if let Some(id) = acts.open {
            self.sel[which] = Some(id.clone());
            self.open_editor(&id);
        }
        if let Some(id) = acts.reset {
            if self.reset_item(&id) {
                self.toast("Back to the Windows default", false);
            }
        }
    }

    /// Column view's first column: All + categories with item counts.
    /// Status menu, item / custom counts and (Apps) Add a program, laid out right to left.
    fn items_filters(&mut self, ui: &mut Ui, which: usize, custom: usize, total: usize) {
        let p = p();
        // a right-to-left row wider than the column spills past its left edge and drags the whole
        // page with it: on narrow columns drop the item count and shorten Add a program to "+"
        let compact = ui.available_width() < if which == 2 { 470.0 } else { 340.0 };
        pill(ui, &format!("{custom} custom"), p.accent_soft, p.accent);
        if !compact {
            pill(ui, &format!("{total} items"), p.card_hi, p.sub);
        }
        let names = ["All statuses", "Custom", "Default", "Pending"];
        egui::ComboBox::from_id_salt(("status", which)).selected_text(txt(names[self.status], 13.5, p.text)).width(124.0).show_ui(ui, |ui| {
            for (i, n) in names.iter().enumerate() {
                ui.selectable_value(&mut self.status, i, *n);
            }
        });
        if which == 2 && theme::button(ui, Kind::Secondary, ph::PLUS, if compact { "" } else { "Add a program" }).on_hover_text("Add a program").clicked() {
            self.add_program();
        }
    }

    fn category_column(&mut self, ui: &mut Ui, which: usize, cats: &[&str]) {
        let p = p();
        let mut counts = vec![0usize; cats.len()];
        for it in self.list(which) {
            if let Some(c) = counts.get_mut(it.cat) {
                *c += 1;
            }
        }
        let total = self.list(which).len();
        ui.spacing_mut().item_spacing.y = 2.0;
        for (k, (name, n)) in std::iter::once(("All", total)).chain(cats.iter().copied().zip(counts)).enumerate() {
            let on = self.tabs[which] == k;
            let (r, resp) = ui.allocate_exact_size(vec2(200.0, 32.0), Sense::click());
            if on {
                ui.painter().rect_filled(r, p.rs(), p.accent_soft);
            } else if resp.hovered() {
                ui.painter().rect_filled(r, p.rs(), p.card_hi);
            }
            ui.painter().text(pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, elide(name, 20), if on { theme::bf(13.5) } else { f(13.5) }, if on { p.accent } else { p.text });
            ui.painter().text(pos2(r.right() - 26.0, r.center().y), Align2::RIGHT_CENTER, n.to_string(), f(12.0), p.faint);
            ui.painter().text(pos2(r.right() - 12.0, r.center().y), Align2::CENTER_CENTER, ph::CARET_RIGHT, f(11.0), if on { p.accent } else { p.faint });
            if resp.clicked() {
                self.tabs[which] = k;
            }
        }
    }

    /// List rows (list view) or compact rows (column view's second column).
    #[allow(clippy::too_many_arguments)]
    fn rows(&mut self, ui: &mut Ui, which: usize, idx: &[usize], cats: &[&str], row_h: f32, compact: bool, offset: Option<f32>, sel: &Option<String>, acts: &mut Acts) {
        let p = p();
        let mut sa = egui::ScrollArea::vertical().id_salt(("rows", which, compact)).auto_shrink(false);
        if let Some(o) = offset {
            sa = sa.vertical_scroll_offset(o);
        }
        sa.show_rows(ui, row_h, idx.len(), |ui, range| {
            self.vis_rows = (range.start, range.end);
            ui.spacing_mut().item_spacing.y = 0.0;
            let w = ui.available_width();
            for i in range {
                let it = self.list(which)[idx[i]].clone();
                let (r, resp) = ui.allocate_exact_size(vec2(w, row_h), Sense::click());
                self.drop_zones.push((r.intersect(ui.clip_rect()), it.id.clone()));
                let on = sel.as_deref() == Some(it.id.as_str());
                let inner = r.shrink2(vec2(0.0, 1.5));
                if on {
                    ui.painter().rect_filled(inner, p.rs(), p.accent_soft);
                } else if resp.hovered() {
                    ui.painter().rect_filled(inner, p.rs(), p.card_hi);
                } else if !compact && i % 2 == 1 {
                    ui.painter().rect_filled(inner, p.rs(), p.card.gamma_multiply(0.55));
                }
                let s = if compact { 22.0 } else { 26.0 };
                if let Some(t) = self.item_tex(&it) {
                    ui.painter().image(t, Rect::from_center_size(pos2(inner.left() + 12.0 + s / 2.0, inner.center().y), vec2(s, s)), UV, Color32::WHITE);
                }
                let name_w = if compact { inner.width() - 150.0 } else { inner.width() * 0.5 - 60.0 };
                let shown = elide(&it.name, (name_w / 7.4).max(8.0) as usize);
                // cut names show in full on hover
                let resp = if shown != it.name { resp.on_hover_text(&it.name) } else { resp };
                ui.painter().text(pos2(inner.left() + s + 24.0, inner.center().y), Align2::LEFT_CENTER, shown, if on { theme::bf(13.5) } else { f(13.5) }, p.text);
                if !compact {
                    ui.painter().text(pos2(inner.left() + inner.width() * 0.5, inner.center().y), Align2::LEFT_CENTER, cats.get(it.cat).copied().unwrap_or(""), f(13.0), p.sub);
                    if it.admin {
                        ui.painter().text(pos2(inner.right() - 130.0, inner.center().y), Align2::RIGHT_CENTER, format!("{} admin", ph::SHIELD), f(12.0), p.faint);
                    }
                }
                let (label, color) = self.status_of(&it.id);
                ui.painter().text(pos2(inner.right() - 16.0, inner.center().y), Align2::RIGHT_CENTER, label, theme::bf(12.0), color);
                if label != "Default" {
                    let g = ui.painter().layout_no_wrap(label.to_string(), theme::bf(12.0), color);
                    ui.painter().circle_filled(pos2(inner.right() - 26.0 - g.size().x, inner.center().y), 3.5, color);
                }
                self.item_menu(&resp, &it, &mut acts.reset, &mut acts.edit);
                acts.take(&resp, &it.id);
            }
        });
    }

    /// Finder-style icon grid: soft hover spotlight, selection box + accent name pill.
    #[allow(clippy::too_many_arguments)]
    fn grid(&mut self, ui: &mut Ui, which: usize, idx: &[usize], cols: usize, w: f32, row_h: f32, isz: f32, offset: Option<f32>, sel: &Option<String>, acts: &mut Acts) {
        let p = p();
        let cw = w / cols as f32;
        let mut sa = egui::ScrollArea::vertical().id_salt(("grid", which)).auto_shrink(false);
        if let Some(o) = offset {
            sa = sa.vertical_scroll_offset(o);
        }
        sa.show_rows(ui, row_h, idx.len().div_ceil(cols), |ui, range| {
            self.vis_rows = (range.start, range.end);
            ui.spacing_mut().item_spacing.y = 0.0;
            for rw in range {
                let (rr, _) = ui.allocate_exact_size(vec2(w, row_h), Sense::hover());
                for c in 0..cols {
                    let Some(&ix) = idx.get(rw * cols + c) else { break };
                    let it = self.list(which)[ix].clone();
                    let cr = Rect::from_min_size(pos2(rr.left() + c as f32 * cw, rr.top()), vec2(cw, row_h));
                    let resp = ui.interact(cr.shrink(3.0), Id::new(("cell", &it.id)), Sense::click());
                    self.drop_zones.push((cr.shrink(3.0).intersect(ui.clip_rect()), it.id.clone()));
                    let on = sel.as_deref() == Some(it.id.as_str());
                    let hov = resp.hovered();
                    let bs = isz + 26.0;
                    let ib = Rect::from_center_size(pos2(cr.center().x, cr.top() + 8.0 + bs / 2.0), vec2(bs, bs));
                    if on {
                        ui.painter().rect(ib, p.rs(), p.accent_soft, Stroke::new(1.0_f32, p.accent.gamma_multiply(0.85)), StrokeKind::Inside);
                    } else if hov {
                        ui.painter().rect_filled(ib.expand(5.0), CornerRadius::same(p.radius.saturating_add(5)), p.card_hi.gamma_multiply(0.35));
                        ui.painter().rect_filled(ib, p.rs(), p.card_hi);
                    }
                    match self.item_tex(&it) {
                        Some(t) => {
                            ui.painter().image(t, Rect::from_center_size(ib.center(), vec2(isz, isz)), UV, Color32::WHITE);
                        }
                        None => {
                            ui.painter().rect_filled(Rect::from_center_size(ib.center(), vec2(isz, isz) * 0.7), CornerRadius::same(8), p.card_hi);
                        }
                    }
                    let (label, color) = self.status_of(&it.id);
                    if label != "Default" {
                        let dot = ib.right_top() + vec2(-8.0, 8.0);
                        ui.painter().circle(dot, 4.5, color, Stroke::new(2.0_f32, p.bg));
                    }
                    if it.admin && hov {
                        ui.painter().text(ib.left_top() + vec2(10.0, 10.0), Align2::CENTER_CENTER, ph::SHIELD, f(11.0), p.faint);
                    }
                    let g = ui.painter().layout_no_wrap(elide(&it.name, ((cw - 14.0) / 6.9).max(6.0) as usize), f(12.5), if on { p.on_accent } else { p.text });
                    let at = pos2(cr.center().x - g.size().x / 2.0, ib.bottom() + 9.0);
                    if on {
                        ui.painter().rect_filled(Rect::from_min_size(at, g.size()).expand2(vec2(7.0, 2.5)), CornerRadius::same(6), p.accent);
                    }
                    ui.painter().galley(at, g, p.text);
                    let resp = resp.on_hover_text(format!("{}  ·  {label}", it.name));
                    self.item_menu(&resp, &it, &mut acts.reset, &mut acts.edit);
                    acts.take(&resp, &it.id);
                }
            }
        });
    }

    fn status_of(&self, id: &str) -> (&'static str, Color32) {
        let p = p();
        if self.pending.contains_key(id) {
            ("Pending", theme::lerp(p.warn, Color32::BLACK, 0.15))
        } else if self.guard_issues.iter().any(|g| g == id) {
            ("Undone", p.danger)
        } else if self.store.changes.contains_key(id) {
            ("Custom", p.accent)
        } else {
            ("Default", p.faint)
        }
    }

    fn item_menu(&self, resp: &egui::Response, it: &Item, reset: &mut Option<String>, edit: &mut Option<String>) {
        let custom = self.store.changes.contains_key(&it.id) || self.pending.contains_key(&it.id);
        resp.context_menu(|ui| {
            if ui.button(format!("{}  Copy target ID ({})", ph::COPY, elide(&it.id, 24))).clicked() {
                ui.ctx().copy_text(it.id.clone());
                ui.close_menu();
            }
            let view = match it.id.split(':').next() {
                Some("ft") => "files",
                Some("app") => "apps",
                _ => "windows",
            };
            if ui.button(format!("{}  Copy glyph:// link", ph::LINK)).clicked() {
                ui.ctx().copy_text(crate::actions::Cmd::new("nav.open").with("view", view).with("item", it.id.clone()).uri());
                ui.close_menu();
            }
            if ui.button(format!("{}  Edit in Icon Editor", ph::MAGIC_WAND)).clicked() {
                *edit = Some(it.id.clone());
                ui.close_menu();
            }
            if ui.add_enabled(custom, egui::Button::new(format!("{}  Reset to default", ph::ARROW_COUNTER_CLOCKWISE))).clicked() {
                *reset = Some(it.id.clone());
                ui.close_menu();
            }
            if let Some(loc) = self.icon_of(&it.id) {
                if ui.button(format!("{}  Copy icon location", ph::COPY)).clicked() {
                    ui.ctx().copy_text(loc);
                    ui.close_menu();
                }
            }
        });
    }

    fn add_program(&mut self) {
        let Some(exe) = rfd::FileDialog::new().add_filter("Programs", &["exe", "lnk"]).pick_file() else { return };
        let Some(dir) = dirs::data_dir().map(|d| d.join(r"Microsoft\Windows\Start Menu\Programs")) else { return };
        let name = exe.file_stem().unwrap_or_default().to_string_lossy().to_string();
        let dst = dir.join(format!("{name}.lnk"));
        let ok = if exe.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
            std::fs::copy(&exe, &dst).is_ok()
        } else {
            let ps = format!("$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}'); $s.TargetPath='{}'; $s.Save()", dst.display().to_string().replace('\'', "''"), exe.display().to_string().replace('\'', "''"));
            std::process::Command::new("powershell").args(["-NoProfile", "-Command", &ps]).status().is_ok_and(|s| s.success())
        };
        if ok {
            self.apps = crate::catalog::apps();
            self.store.log(ph::PLUS, format!("Added {name} to Apps"));
            self.store.save();
            self.toast(format!("{name} added to your Start menu and Apps"), false);
            let id = format!("app:{}", dst.display());
            if self.find(&id).is_some() {
                self.open_editor(&id);
            }
        } else {
            self.toast("Couldn't add that program", true);
        }
    }

    // ------------------------------------------------------------------ profiles

    fn profiles(&mut self, ui: &mut Ui) {
        let p = p();
        // the title and three buttons need ~620pt; narrower, the buttons drop to their own row
        // (right to left over the title they'd draw on top of it)
        let narrow = ui.available_width() < 620.0;
        let (mut new, mut file, mut pack) = (false, false, false);
        let mut buttons = |ui: &mut Ui| {
            new = theme::button(ui, Kind::Secondary, ph::PLUS, "New profile").clicked();
            file = theme::button(ui, Kind::Secondary, ph::FILE_ARROW_DOWN, "Import file").on_hover_text("A profile exported from Glyph (.json)").clicked();
            pack = theme::button(ui, Kind::Secondary, ph::PACKAGE, "Import pack").on_hover_text("A folder of .ico or .png files named after what they replace, e.g. pdf.ico, Recycle Bin (Empty).png").clicked();
        };
        ui.horizontal(|ui| {
            theme::icon_box(ui, ph::BOOKMARK_SIMPLE, 40.0);
            ui.add_space(6.0);
            ui.label(btxt("Profiles", 28.0, p.text));
            if !narrow {
                ui.with_layout(Layout::right_to_left(Align::Center), &mut buttons);
            }
        });
        if narrow {
            ui.add_space(8.0);
            ui.horizontal_wrapped(&mut buttons);
        }
        if new {
            self.new_profile = Some((None, format!("My look {}", self.store.profiles.len() + 1)));
        }
        if file {
            self.import_profile_file();
        }
        if pack {
            self.import_pack();
        }
        ui.add_space(18.0);
        if self.new_profile.is_some() {
            let mut save = false;
            let mut cancel = false;
            let n_changes = self.store.changes.len();
            let (over, name) = self.new_profile.as_mut().unwrap();
            let renaming = over.is_some();
            card(ui, |ui| {
                ui.label(btxt(if renaming { "Rename profile" } else { "Save your current icons as a profile" }, 15.5, p.text));
                if !renaming {
                    ui.label(txt(format!("{n_changes} custom icons will be saved."), 13.0, p.sub));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let te = ui.add(egui::TextEdit::singleline(name).desired_width(320.0).font(f(15.0)).margin(Margin::symmetric(10, 8)));
                    if te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        save = true;
                    }
                    if theme::button(ui, Kind::Primary, ph::CHECK, "Save").clicked() {
                        save = true;
                    }
                    if theme::button(ui, Kind::Secondary, "", "Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
            ui.add_space(14.0);
            if save {
                let (over, name) = self.new_profile.take().unwrap();
                let name = if name.trim().is_empty() { "Untitled".into() } else { name.trim().to_string() };
                match over {
                    Some(i) if i < self.store.profiles.len() => {
                        if self.store.active_profile.as_deref() == Some(self.store.profiles[i].name.as_str()) {
                            self.store.active_profile = Some(name.clone());
                        }
                        self.store.profiles[i].name = name;
                        self.store.save();
                    }
                    _ => self.save_profile(name, None),
                }
            } else if cancel {
                self.new_profile = None;
            }
        }
        if self.store.profiles.is_empty() {
            card(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(50.0);
                    let (r, _) = ui.allocate_exact_size(vec2(84.0, 64.0), Sense::hover());
                    let c = p.card_hi;
                    ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(36.0, 14.0)), CornerRadius::same(5), c);
                    ui.painter().rect_filled(Rect::from_min_max(r.min + vec2(0.0, 8.0), r.max), CornerRadius::same(7), c);
                    ui.add_space(20.0);
                    ui.label(btxt("No profiles yet", 20.0, p.text));
                    ui.add_space(4.0);
                    ui.label(txt("A profile saves a whole look so you can switch back\nin one click. Press New profile to save your current icons.", 14.5, p.sub));
                    ui.add_space(50.0);
                });
            });
            return;
        }
        let mut act: Option<(u8, usize)> = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            for (i, pr) in self.store.profiles.clone().iter().enumerate() {
                let active = self.store.active_profile.as_deref() == Some(pr.name.as_str());
                let rect = card(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(120.0, 40.0), Sense::hover());
                        for (k, loc) in pr.icons.values().take(4).enumerate() {
                            let (fp, fi) = winsys::split_loc(loc);
                            let ir = Rect::from_min_size(r.min + vec2(k as f32 * 28.0, 4.0), vec2(32.0, 32.0));
                            ui.painter().rect_filled(ir.expand(2.0), CornerRadius::same(8), p.card_hi);
                            if let Some(t) = self.icons.get(&format!("f:{loc}"), &winsys::Src::File(fp, fi)) {
                                ui.painter().image(t.id(), ir.shrink(3.0), UV, Color32::WHITE);
                            }
                        }
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(btxt(&pr.name, 16.5, p.text));
                                if active {
                                    pill(ui, "Active", p.accent_soft, p.accent);
                                }
                            });
                            ui.label(txt(format!("{} icons  ·  saved {}", pr.icons.len(), state::ago(pr.created)), 13.0, p.sub));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::button(ui, Kind::Ghost, ph::TRASH, "").on_hover_text("Delete").clicked() {
                                act = Some((4, i));
                            }
                            if theme::button(ui, Kind::Ghost, ph::EXPORT, "").on_hover_text("Export to a file").clicked() {
                                act = Some((3, i));
                            }
                            if theme::button(ui, Kind::Ghost, ph::PENCIL_SIMPLE, "").on_hover_text("Rename").clicked() {
                                act = Some((2, i));
                            }
                            if theme::button(ui, Kind::Secondary, ph::ARROWS_CLOCKWISE, "Update").on_hover_text("Save your current icons into this profile").clicked() {
                                act = Some((1, i));
                            }
                            if !active && theme::button(ui, Kind::Primary, ph::PLAY, "Apply").clicked() {
                                act = Some((0, i));
                            }
                        });
                    });
                    ui.min_rect()
                })
                .expand2(vec2(20.0, 18.0));
                if self.sel_profile == Some(i) {
                    ui.painter().rect_stroke(rect, p.r(), Stroke::new(1.5_f32, p.accent), StrokeKind::Inside);
                }
                if act.is_none() && ui.input(|i| i.pointer.primary_clicked()) && ui.rect_contains_pointer(rect) {
                    self.sel_profile = Some(i);
                }
            }
        });
        match act {
            Some((0, i)) => self.confirm = Some(Confirm::ApplyProfile(i)),
            Some((1, i)) => {
                let n = self.store.profiles[i].name.clone();
                self.save_profile(n, Some(i));
            }
            Some((2, i)) => self.new_profile = Some((Some(i), self.store.profiles[i].name.clone())),
            Some((3, i)) => {
                let pr = &self.store.profiles[i];
                if let Some(path) = rfd::FileDialog::new().set_file_name(format!("{}.json", pr.name)).add_filter("Profile", &["json"]).save_file() {
                    let ok = serde_json::to_string_pretty(pr).ok().and_then(|s| std::fs::write(&path, s).ok()).is_some();
                    self.toast(if ok { "Profile exported" } else { "Couldn't write that file" }, !ok);
                }
            }
            Some((4, i)) => self.confirm = Some(Confirm::DeleteProfile(i)),
            _ => {}
        }
    }

    fn import_profile_file(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("Profile", &["json"]).pick_file() else { return };
        match std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str::<Profile>(&s).ok()) {
            Some(pr) => {
                let n = pr.name.clone();
                self.store.profiles.push(pr);
                self.store.save();
                self.toast(format!("Imported profile {n}"), false);
            }
            None => self.toast("That file isn't a Glyph profile", true),
        }
    }

    fn import_pack(&mut self) {
        let Some(dir) = rfd::FileDialog::new().pick_folder() else { return };
        let norm = |s: &str| s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>();
        // (normalized id without its prefix, normalized name, id): ids are unique, names may repeat
        let targets: Vec<(String, String, String)> = self.ft.iter().chain(&self.win).chain(&self.apps).map(|i| (norm(i.id.split_once(':').map_or(&i.id, |x| x.1)), norm(&i.name), i.id.clone())).collect();
        let mut pr = Profile { name: format!("Pack: {}", dir.file_name().unwrap_or_default().to_string_lossy()), created: state::now(), icons: Default::default() };
        let (mut files, mut ambiguous) = (0, 0);
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = e.path();
            let ext = path.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
            if !["ico", "png"].contains(&ext.as_str()) {
                continue;
            }
            files += 1;
            let stem = norm(&path.file_stem().unwrap_or_default().to_string_lossy());
            // the stable id first ("pdf.ico" is ft:.pdf), then a name that is unique ("downloads.ico" is "Downloads Folder")
            let by_name = |want: &str| targets.iter().filter(|t| t.1 == want).map(|t| &t.2).collect::<Vec<_>>();
            let hit = match targets.iter().find(|t| t.0 == stem) {
                Some(t) => Some(&t.2),
                None => match (by_name(&stem), by_name(&format!("{stem}folder"))) {
                    (a, _) if a.len() == 1 => Some(a[0]),
                    (a, b) if a.is_empty() && b.len() == 1 => Some(b[0]),
                    (a, b) => {
                        ambiguous += (a.len() > 1 || b.len() > 1) as usize;
                        None
                    }
                },
            };
            if let Some(id) = hit {
                if let Ok(loc) = self.import_icon(&path.to_string_lossy()) {
                    pr.icons.insert(id.clone(), loc);
                }
            }
        }
        let n = pr.icons.len();
        let amb = if ambiguous > 0 { format!(" {ambiguous} matched several targets by name and were skipped: name them by id, like pdf.ico.") } else { String::new() };
        if n == 0 {
            self.toast(format!("No matches among {files} icons. Name files after what they replace, like pdf.ico.{amb}"), true);
            return;
        }
        self.store.profiles.push(pr);
        self.store.log(ph::PACKAGE, format!("Imported an icon pack ({n} icons)"));
        self.store.save();
        self.toast(format!("Pack imported: {n} of {files} icons matched. Press Apply to use it.{amb}"), false);
    }
}

/// Clicks collected while drawing the browser, acted on afterwards.
#[derive(Default)]
struct Acts {
    select: Option<String>,
    open: Option<String>,
    reset: Option<String>,
    edit: Option<String>,
}

impl Acts {
    /// Click selects (QuickLook follows), double-click changes the icon.
    fn take(&mut self, resp: &egui::Response, id: &str) {
        if resp.double_clicked() {
            self.open = Some(id.to_string());
        } else if resp.clicked() {
            self.select = Some(id.to_string());
        }
    }
}

fn empty_state(ui: &mut Ui, status: usize) {
    let p = p();
    card(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(30.0);
            ui.label(txt(ph::MAGNIFYING_GLASS, 40.0, p.faint));
            ui.label(btxt("Nothing here", 18.0, p.text));
            ui.label(txt(if status == 1 { "You haven't changed any of these yet. Select an icon to start." } else { "Try another category or status." }, 14.0, p.sub));
            ui.add_space(30.0);
        });
    });
}

pub fn elide(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n.saturating_sub(1)).collect::<String>() + "…"
    }
}

/// Label + description + button row for the Icon status card. Returns true on click.
fn status_row(ui: &mut Ui, title: &str, desc: &str, btn: &str) -> bool {
    let p = p();
    let mut clicked = false;
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        // text gets what the button leaves, and wraps there instead of running under it
        let text_w = (ui.available_width() - 96.0).max(90.0);
        ui.vertical(|ui| {
            ui.set_max_width(text_w);
            ui.label(btxt(title, 14.5, p.text));
            ui.add(egui::Label::new(txt(desc, 12.5, p.sub)).wrap());
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            clicked = theme::button(ui, Kind::Primary, "", btn).clicked();
        });
    });
    clicked
}
