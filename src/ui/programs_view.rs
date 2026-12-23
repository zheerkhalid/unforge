//! The Programs and Store apps tabs: searchable, sortable list with a details panel.

use super::app::{App, Filter, Msg, SortCol, Tab};
use super::theme::{pal, regular, semibold, Icon};
use super::widgets;
use super::wizard::Wizard;
use crate::model::Program;
use crate::parse::{plan_modify, plan_uninstall, quiet_kind, QuietKind};
use crate::scan::ScanTarget;
use crate::util::{fmt_size, Date};
use crate::{export, sys};
use eframe::egui::{
    self, pos2, vec2, Align, CornerRadius, Key, Layout, Rect, RichText, Sense, Stroke, Ui,
};
use std::collections::HashSet;

const ROW_H: f32 = 46.0;
const LARGE_BYTES: u64 = 500 * 1024 * 1024;
const RECENT_DAYS: i64 = 30;
const OLD_DAYS: i64 = 730;

/// What the right-click menu of a program row can do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RowMenu {
    Uninstall,
    Forced,
    Modify,
    Toggle,
    OpenFolder,
    OpenRegistry,
    SearchOnline,
    CopyName,
    CopyDetails,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ExportFormat {
    Csv,
    Html,
    Json,
}

/// A move of the highlighted row with the keyboard.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Move {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

/// The row the highlight lands on. With nothing highlighted yet, any key
/// starts at the top (or at the bottom for End).
fn next_row(current: Option<usize>, len: usize, page: usize, step: Move) -> usize {
    let last = len.saturating_sub(1);
    let page = page.max(1);
    match (current, step) {
        (_, Move::Home) => 0,
        (_, Move::End) => last,
        (None, _) => 0,
        (Some(i), Move::Up) => i.saturating_sub(1),
        (Some(i), Move::Down) => (i + 1).min(last),
        (Some(i), Move::PageUp) => i.saturating_sub(page),
        (Some(i), Move::PageDown) => (i + page).min(last),
    }
}

/// The scroll offset that brings `row` fully into view, if it is not already.
fn offset_to_show(row: usize, offset: f32, view_height: f32) -> Option<f32> {
    let top = row as f32 * ROW_H;
    if top < offset {
        Some(top)
    } else if view_height > ROW_H && top + ROW_H > offset + view_height {
        Some(top + ROW_H - view_height)
    } else {
        None
    }
}

/// The ticked programs in the order they will be uninstalled: the ones shown
/// in the list first (in list order), then ticked ones that the current search
/// or filter hides, by name. Nothing that is ticked is ever silently skipped.
fn batch_order(visible: &[&Program], all: &[&Program], checked: &HashSet<String>) -> Vec<String> {
    let mut ids: Vec<String> = visible
        .iter()
        .filter(|p| checked.contains(&p.id))
        .map(|p| p.id.clone())
        .collect();
    let mut hidden: Vec<&&Program> = all
        .iter()
        .filter(|p| checked.contains(&p.id) && !ids.contains(&p.id))
        .collect();
    hidden.sort_by_key(|p| p.name.to_lowercase());
    for p in hidden {
        if !ids.contains(&p.id) {
            ids.push(p.id.clone());
        }
    }
    ids
}

/// `https://…/?q=` followed by the percent-encoded name and publisher.
fn search_url(p: &Program) -> String {
    let query: String = format!("{} {}", p.name, p.publisher)
        .trim()
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    format!("https://duckduckgo.com/?q={query}")
}

fn matches_filter(p: &Program, filter: Filter, show_system: bool, today: Date) -> bool {
    let age = p.install_date.map(|d| today.days() - d.days());
    let visible = !p.is_system || show_system;
    match filter {
        Filter::All => !p.is_store() && visible,
        Filter::Large => visible && p.size_bytes.map(|s| s >= LARGE_BYTES).unwrap_or(false),
        Filter::Recent => {
            visible && !p.is_store() && age.map(|a| (0..=RECENT_DAYS).contains(&a)).unwrap_or(false)
        }
        Filter::Old => visible && !p.is_store() && age.map(|a| a >= OLD_DAYS).unwrap_or(false),
        Filter::Store => p.is_store() && visible,
        Filter::System => p.is_system,
    }
}

fn matches_search(p: &Program, needle: &str) -> bool {
    needle.is_empty()
        || p.name.to_lowercase().contains(needle)
        || p.publisher.to_lowercase().contains(needle)
        || p.version.to_lowercase().contains(needle)
}

/// Compares version strings number by number ("10.2" after "9.8").
fn version_key(v: &str) -> Vec<u64> {
    v.split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().unwrap_or(u64::MAX))
        .collect()
}

struct Columns {
    name: f32,
    publisher: f32,
    version: f32,
    size: f32,
    date: f32,
    badge: f32,
}

impl Columns {
    fn for_width(width: f32) -> Columns {
        // Fixed part: checkbox 40 + icon 44 + paddings.
        let fixed = 40.0 + 44.0 + 16.0;
        let mut c = Columns {
            name: 0.0,
            publisher: 190.0,
            version: 120.0,
            size: 88.0,
            date: 104.0,
            badge: 78.0,
        };
        let mut rest = width - fixed - c.publisher - c.version - c.size - c.date - c.badge;
        if rest < 200.0 {
            rest += c.version;
            c.version = 0.0;
        }
        if rest < 200.0 {
            rest += c.badge;
            c.badge = 0.0;
        }
        if rest < 180.0 {
            rest += c.publisher;
            c.publisher = 0.0;
        }
        c.name = rest.max(120.0);
        c
    }
}

impl App {
    fn active_filter(&self) -> Filter {
        if self.tab == Tab::Store {
            Filter::Store
        } else {
            self.filter
        }
    }

    /// Indices into the combined list (desktop programs first, then Store apps).
    fn visible_programs(&self) -> Vec<&Program> {
        let today = sys::today();
        let filter = self.active_filter();
        let needle = self.search.trim().to_lowercase();
        let mut list: Vec<&Program> = self
            .programs
            .iter()
            .chain(self.store.iter())
            .filter(|p| {
                matches_filter(p, filter, self.settings.show_system, today)
                    && matches_search(p, &needle)
            })
            .collect();
        let (col, asc) = self.sort;
        list.sort_by(|a, b| {
            let by_name = || a.name.to_lowercase().cmp(&b.name.to_lowercase());
            let ord = match col {
                SortCol::Name => by_name(),
                SortCol::Publisher => a
                    .publisher
                    .to_lowercase()
                    .cmp(&b.publisher.to_lowercase())
                    .then_with(by_name),
                SortCol::Version => version_key(&a.version)
                    .cmp(&version_key(&b.version))
                    .then_with(by_name),
                SortCol::Size => a
                    .size_bytes
                    .unwrap_or(0)
                    .cmp(&b.size_bytes.unwrap_or(0))
                    .then_with(by_name),
                SortCol::Date => a.install_date.cmp(&b.install_date).then_with(by_name),
            };
            if asc {
                ord
            } else {
                ord.reverse()
            }
        });
        list
    }

    fn count_for(&self, filter: Filter) -> usize {
        let today = sys::today();
        self.programs
            .iter()
            .chain(self.store.iter())
            .filter(|p| matches_filter(p, filter, self.settings.show_system, today))
            .count()
    }

    /// Starts the uninstall wizard for the ticked programs, or the highlighted one.
    pub(super) fn uninstall_current_selection(&mut self) {
        let ids: Vec<String> = if !self.checked.is_empty() {
            let all: Vec<&Program> = self.programs.iter().chain(self.store.iter()).collect();
            batch_order(&self.visible_programs(), &all, &self.checked)
        } else {
            self.selected.iter().cloned().collect()
        };
        self.start_wizard(&ids, false);
    }

    pub(super) fn start_wizard(&mut self, ids: &[String], forced: bool) {
        let items: Vec<Program> = ids
            .iter()
            .filter_map(|id| self.find_program(id).cloned())
            .collect();
        if items.is_empty() {
            self.toast("Select a program first.", false);
            return;
        }
        self.selected = None;
        let mut wizard = Wizard::new(items, forced, &self.settings, self.elevated);
        self.wizard_check_running(&mut wizard);
        self.wizard = Some(wizard);
    }

    /// "Forced uninstall" of a folder or program file chosen by the user.
    fn forced_browse(&mut self, pick_file: bool) {
        let picked = if pick_file {
            rfd::FileDialog::new()
                .set_title("Choose the program's main file")
                .add_filter("Programs", &["exe"])
                .pick_file()
        } else {
            rfd::FileDialog::new()
                .set_title("Choose the program's folder")
                .pick_folder()
        };
        let Some(path) = picked else { return };
        let (folder, exe) = if path.is_file() {
            (
                path.parent().map(|p| p.to_path_buf()).unwrap_or_default(),
                Some(path.clone()),
            )
        } else {
            (path.clone(), None)
        };
        let shown = folder.to_string_lossy().into_owned();
        if self.env.rules.is_protected(&shown) {
            self.toast(
                format!("{shown} is a shared or system folder, so UnForge will not remove it. Choose the program's own folder."),
                true,
            );
            return;
        }
        if self.programs.iter().any(|p| {
            !p.install_location.is_empty()
                && crate::util::path_within(&p.install_location, &shown)
                && crate::util::norm_path(&p.install_location) != crate::util::norm_path(&shown)
        }) {
            self.toast(
                "That folder contains other installed programs. Choose the program's own folder.",
                true,
            );
            return;
        }
        let target = ScanTarget::from_folder(&folder, exe.as_deref());
        self.selected = None;
        let mut wizard = Wizard::new_for_folder(target, &self.settings, self.elevated);
        self.wizard_check_running(&mut wizard);
        self.wizard = Some(wizard);
    }

    fn export_list(&mut self, format: ExportFormat) {
        let list: Vec<Program> = self.visible_programs().into_iter().cloned().collect();
        let (ext, name, kind) = match format {
            ExportFormat::Csv => ("csv", "installed-programs.csv", "CSV spreadsheet"),
            ExportFormat::Html => ("html", "installed-programs.html", "Web page"),
            ExportFormat::Json => ("json", "installed-programs.json", "JSON data"),
        };
        let Some(path) = rfd::FileDialog::new()
            .set_title("Export the program list")
            .set_file_name(name)
            .add_filter(kind, &[ext])
            .save_file()
        else {
            return;
        };
        let content = match format {
            ExportFormat::Csv => export::to_csv(&list),
            ExportFormat::Html => export::to_html(&list, &sys::timestamp()),
            ExportFormat::Json => export::to_json(&list, &sys::timestamp()),
        };
        match std::fs::write(&path, content) {
            Ok(()) => self.toast(
                format!("Exported {} programs to {}", list.len(), path.display()),
                false,
            ),
            Err(e) => self.toast(format!("Could not save the file: {e}"), true),
        }
    }

    pub(super) fn programs_ui(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let store_tab = self.tab == Tab::Store;
        let visible: Vec<Program> = self.visible_programs().into_iter().cloned().collect();
        let total_size: u64 = visible.iter().filter_map(|x| x.size_bytes).sum();
        let loading = if store_tab {
            self.store_loading
        } else {
            self.programs_loading
        };

        // ---- Title row --------------------------------------------------------------
        let subtitle = if loading && visible.is_empty() {
            "Reading the list of installed programs…".to_string()
        } else {
            let kind = if store_tab { "Store apps" } else { "programs" };
            if total_size > 0 {
                format!(
                    "{} {kind} · {} on disk",
                    visible.len(),
                    fmt_size(total_size)
                )
            } else {
                format!("{} {kind}", visible.len())
            }
        };
        let has_target = !self.checked.is_empty() || self.selected.is_some();
        let mut do_export: Option<ExportFormat> = None;
        let mut do_forced: Option<bool> = None;
        let mut do_uninstall = false;
        Self::page_header(
            ui,
            if store_tab { "Store apps" } else { "Programs" },
            &subtitle,
            |ui| {
                let label = if self.checked.len() > 1 {
                    format!("Uninstall {} programs", self.checked.len())
                } else {
                    "Uninstall".to_string()
                };
                if widgets::danger_button(ui, &Icon::DELETE.with(&label), has_target)
                    .on_hover_text("Uninstall the selected program (Del)")
                    .on_disabled_hover_text("Select a program in the list first")
                    .clicked()
                {
                    do_uninstall = true;
                }
                if !store_tab {
                    ui.menu_button(RichText::new(Icon::FORCE.with("Forced uninstall")), |ui| {
                        ui.set_min_width(250.0);
                        ui.label(
                            RichText::new("For programs that have no working uninstaller")
                                .size(12.0)
                                .color(p.muted),
                        );
                        if ui.button("Choose a program folder…").clicked() {
                            do_forced = Some(false);
                            ui.close_menu();
                        }
                        if ui.button("Choose a program file (.exe)…").clicked() {
                            do_forced = Some(true);
                            ui.close_menu();
                        }
                    });
                }
                ui.menu_button(RichText::new(Icon::EXPORT.with("Export")), |ui| {
                    ui.set_min_width(200.0);
                    for (label, format) in [
                        ("As CSV spreadsheet…", ExportFormat::Csv),
                        ("As web page (HTML)…", ExportFormat::Html),
                        ("As JSON data…", ExportFormat::Json),
                    ] {
                        if ui.button(label).clicked() {
                            do_export = Some(format);
                            ui.close_menu();
                        }
                    }
                });
            },
        );
        if do_uninstall {
            self.uninstall_current_selection();
            return;
        }
        if let Some(format) = do_export {
            self.export_list(format);
        }
        if let Some(file) = do_forced {
            self.forced_browse(file);
            if self.wizard.is_some() {
                return;
            }
        }

        // ---- Filter chips -----------------------------------------------------------
        if !store_tab {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                // Shorter labels when the details panel leaves less room.
                let narrow = ui.available_width() < 900.0;
                let chips = [
                    (Filter::All, "All", "All", "Desktop programs"),
                    (
                        Filter::Large,
                        "Large",
                        "Large",
                        "Programs that use 500 MB or more",
                    ),
                    (
                        Filter::Recent,
                        "Recently installed",
                        "Recent",
                        "Installed in the last 30 days",
                    ),
                    (
                        Filter::Old,
                        "Installed long ago",
                        "Old",
                        "Installed more than two years ago",
                    ),
                    (
                        Filter::Store,
                        "Store apps",
                        "Store",
                        "Apps from the Microsoft Store",
                    ),
                    (
                        Filter::System,
                        "System components",
                        "System",
                        "Runtimes, updates and other parts installed by Windows or other programs",
                    ),
                ];
                for (f, long, short, hint) in chips {
                    let label = if narrow { short } else { long };
                    let count = self.count_for(f);
                    if widgets::chip(ui, label, Some(count), self.filter == f)
                        .on_hover_text(hint)
                        .clicked()
                    {
                        self.filter = f;
                    }
                }
                let room = ui.available_width() >= 210.0;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let mut show = self.settings.show_system;
                    if room && widgets::checkbox(ui, &mut show, "Show system components").changed()
                    {
                        self.settings.show_system = show;
                        if let Err(e) = self.settings.save(&self.env) {
                            if !self.demo {
                                self.toast(e, true);
                            }
                        }
                    }
                });
            });
            ui.add_space(2.0);
        }

        // ---- States -----------------------------------------------------------------
        if visible.is_empty() {
            if loading {
                widgets::busy_state(
                    ui,
                    if store_tab {
                        "Asking Windows for your Store apps"
                    } else {
                        "Reading installed programs"
                    },
                    "This takes a moment the first time.",
                );
            } else if store_tab && self.store_error.is_some() {
                let err = self.store_error.clone().unwrap_or_default();
                widgets::empty_state(
                    ui,
                    Icon::ERROR,
                    p.danger,
                    "Store apps could not be listed",
                    &err,
                );
                ui.vertical_centered(|ui| {
                    if widgets::ghost_button(ui, &Icon::REFRESH.with("Try again")).clicked() {
                        self.reload_programs(ui.ctx());
                    }
                });
            } else if !self.search.trim().is_empty() {
                let text = format!(
                    "Nothing matches \"{}\". Check the spelling or try the publisher's name.",
                    self.search.trim()
                );
                widgets::empty_state(ui, Icon::SEARCH, p.muted, "No matches", &text);
                ui.vertical_centered(|ui| {
                    if widgets::ghost_button(ui, "Clear search").clicked() {
                        self.search.clear();
                    }
                });
            } else {
                let text = match self.active_filter() {
                    Filter::Large => "No program uses 500 MB or more.",
                    Filter::Recent => "Nothing was installed in the last 30 days.",
                    Filter::Old => "Nothing here was installed more than two years ago.",
                    Filter::Store => "No Microsoft Store apps were found for this user.",
                    Filter::System => "No system components were found.",
                    Filter::All => "Windows did not report any installed programs.",
                };
                widgets::empty_state(ui, Icon::APPS, p.muted, "Nothing to show", text);
            }
            return;
        }

        // ---- Table ------------------------------------------------------------------
        let batch_bar = self.checked.len() > 1;
        let table_height = ui.available_height() - if batch_bar { 58.0 } else { 0.0 };
        egui::Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(egui::Margin::symmetric(6, 6))
            .show(ui, |ui| {
                ui.set_height(table_height - 14.0);
                ui.set_width(ui.available_width());
                let width = ui.available_width();
                let cols = Columns::for_width(width);
                self.table_header(ui, &cols, &visible);
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut clicked: Option<String> = None;
                let mut double: Option<String> = None;
                let mut toggled: Option<String> = None;
                let mut menu: Option<(RowMenu, String)> = None;
                let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
                if let Some(offset) = self.scroll_to.take() {
                    area = area.vertical_scroll_offset(offset);
                }
                let scrolled = area.show_rows(ui, ROW_H, visible.len(), |ui, range| {
                    for prog in &visible[range] {
                        let (rect, resp) =
                            ui.allocate_exact_size(vec2(width, ROW_H), Sense::click());
                        let is_selected = self.selected.as_deref() == Some(prog.id.as_str());
                        let is_checked = self.checked.contains(&prog.id);
                        if is_selected || is_checked {
                            ui.painter().rect_filled(
                                rect.shrink2(vec2(0.0, 1.0)),
                                CornerRadius::same(8),
                                p.selected,
                            );
                        } else if resp.hovered() {
                            ui.painter().rect_filled(
                                rect.shrink2(vec2(0.0, 1.0)),
                                CornerRadius::same(8),
                                p.hover,
                            );
                        }
                        // Checkbox
                        let cb = Rect::from_min_size(rect.min, vec2(40.0, ROW_H));
                        let cb_resp =
                            ui.interact(cb, ui.id().with(("cb", &prog.id)), Sense::click());
                        widgets::paint_checkbox(ui, cb, Some(is_checked), cb_resp.hovered());
                        if cb_resp.clicked() {
                            toggled = Some(prog.id.clone());
                        }
                        // Icon
                        let mut x = rect.left() + 44.0;
                        let icon = Rect::from_center_size(
                            pos2(x + 16.0, rect.center().y),
                            vec2(30.0, 30.0),
                        );
                        widgets::program_icon(ui, icon, &prog.name, self.icons.get(&prog.id));
                        x += 44.0;
                        // Name
                        let cell = |x: f32, w: f32| {
                            Rect::from_min_max(
                                pos2(x, rect.top()),
                                pos2(x + w - 12.0, rect.bottom()),
                            )
                        };
                        let name_rect = cell(x, cols.name);
                        let cut =
                            widgets::text_in(ui, name_rect, &prog.name, semibold(14.5), p.text);
                        if cut && resp.hovered() {
                            resp.clone().on_hover_text(&prog.name);
                        }
                        x += cols.name;
                        if cols.publisher > 0.0 {
                            widgets::text_in(
                                ui,
                                cell(x, cols.publisher),
                                &prog.publisher,
                                regular(13.5),
                                p.muted,
                            );
                            x += cols.publisher;
                        }
                        if cols.version > 0.0 {
                            widgets::text_in(
                                ui,
                                cell(x, cols.version),
                                &prog.version,
                                regular(13.5),
                                p.muted,
                            );
                            x += cols.version;
                        }
                        let size_text = match prog.size_bytes {
                            Some(s) => fmt_size(s),
                            None => "—".to_string(),
                        };
                        widgets::text_in_right(
                            ui,
                            cell(x, cols.size),
                            &size_text,
                            regular(13.5),
                            if prog.size_bytes.is_some() {
                                p.text
                            } else {
                                p.faint
                            },
                        );
                        x += cols.size + 12.0;
                        let date_text = prog
                            .install_date
                            .map(|d| d.iso())
                            .unwrap_or_else(|| "—".to_string());
                        widgets::text_in(
                            ui,
                            cell(x, cols.date - 12.0),
                            &date_text,
                            regular(13.5),
                            p.muted,
                        );
                        x += cols.date - 12.0;
                        if cols.badge > 0.0 {
                            if let Some(src) = prog.source {
                                let color = match src {
                                    crate::model::Source::Store => p.info,
                                    crate::model::Source::User => p.accent,
                                    _ => p.muted,
                                };
                                let text = if prog.is_system {
                                    "System"
                                } else {
                                    src.badge()
                                };
                                widgets::paint_badge(
                                    ui,
                                    cell(x, cols.badge),
                                    text,
                                    if prog.is_system { p.warn } else { color },
                                );
                            }
                        }
                        resp.context_menu(|ui| {
                            ui.set_min_width(220.0);
                            let mut item = |ui: &mut Ui, icon: Icon, text: &str, m: RowMenu| {
                                if ui.button(icon.with(text)).clicked() {
                                    menu = Some((m, prog.id.clone()));
                                    ui.close_menu();
                                }
                            };
                            if prog.has_uninstaller() {
                                item(ui, Icon::DELETE, "Uninstall", RowMenu::Uninstall);
                            }
                            if !prog.is_store() {
                                item(ui, Icon::FORCE, "Forced uninstall", RowMenu::Forced);
                            }
                            if plan_modify(prog).is_some() {
                                item(ui, Icon::SETTINGS, "Change or repair…", RowMenu::Modify);
                            }
                            let tick = if is_checked {
                                "Remove from the selection"
                            } else {
                                "Add to the selection"
                            };
                            item(ui, Icon::CHECK, tick, RowMenu::Toggle);
                            ui.separator();
                            if !prog.install_location.trim().is_empty() {
                                item(
                                    ui,
                                    Icon::FOLDER_OPEN,
                                    "Open install folder",
                                    RowMenu::OpenFolder,
                                );
                            }
                            if !prog.is_store() && !prog.reg_keys.is_empty() {
                                item(
                                    ui,
                                    Icon::REGISTRY,
                                    "Open in Registry Editor",
                                    RowMenu::OpenRegistry,
                                );
                            }
                            item(ui, Icon::GLOBE, "Search online", RowMenu::SearchOnline);
                            ui.separator();
                            item(ui, Icon::COPY, "Copy name", RowMenu::CopyName);
                            item(ui, Icon::COPY, "Copy details", RowMenu::CopyDetails);
                        });
                        if resp.double_clicked() {
                            double = Some(prog.id.clone());
                        } else if resp.clicked() {
                            clicked = Some(prog.id.clone());
                        }
                    }
                });
                self.list_scroll = (scrolled.state.offset.y, scrolled.inner_rect.height());
                if let Some((action, id)) = menu {
                    self.row_menu(ui.ctx(), action, &id);
                }
                if let Some(id) = toggled {
                    if !self.checked.remove(&id) {
                        self.checked.insert(id);
                    }
                }
                if let Some(id) = clicked {
                    self.selected = if self.selected.as_deref() == Some(id.as_str()) {
                        None
                    } else {
                        Some(id)
                    };
                }
                if let Some(id) = double {
                    self.checked.clear();
                    self.start_wizard(&[id], false);
                }
            });

        // ---- Batch bar --------------------------------------------------------------
        if batch_bar {
            ui.add_space(6.0);
            // Everything that is ticked counts, also what the search or filter hides.
            let chosen: Vec<&Program> = self
                .programs
                .iter()
                .chain(self.store.iter())
                .filter(|x| self.checked.contains(&x.id))
                .collect();
            let size: u64 = chosen.iter().filter_map(|x| x.size_bytes).sum();
            let hidden = chosen
                .iter()
                .filter(|x| !visible.iter().any(|v| v.id == x.id))
                .count();
            let mut clear = false;
            let mut go = false;
            egui::Frame::new()
                .fill(p.card)
                .stroke(Stroke::new(1.0_f32, p.accent.gamma_multiply(0.5)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::symmetric(16, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("{} programs selected", self.checked.len()))
                                .font(semibold(14.5)),
                        );
                        let note = if hidden > 0 {
                            format!(
                                "· {} · {hidden} not shown by the current search or filter",
                                fmt_size(size)
                            )
                        } else {
                            format!(
                                "· {} · they will be uninstalled one after another",
                                fmt_size(size)
                            )
                        };
                        ui.label(RichText::new(note).color(p.muted));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if widgets::danger_button(ui, "Uninstall selected", true).clicked() {
                                go = true;
                            }
                            if widgets::ghost_button(ui, "Clear selection").clicked() {
                                clear = true;
                            }
                        });
                    });
                });
            if clear {
                self.checked.clear();
            }
            if go {
                self.uninstall_current_selection();
            }
        }
    }

    fn table_header(&mut self, ui: &mut Ui, cols: &Columns, visible: &[Program]) {
        let p = pal(ui);
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
        ui.painter().hline(
            rect.x_range().shrink(6.0),
            rect.bottom() - 1.0,
            Stroke::new(1.0_f32, p.border),
        );

        // Select-all checkbox
        let all_checked =
            !visible.is_empty() && visible.iter().all(|x| self.checked.contains(&x.id));
        let any_checked = visible.iter().any(|x| self.checked.contains(&x.id));
        let cb = Rect::from_min_size(rect.min, vec2(40.0, rect.height()));
        let cb_resp = ui
            .interact(cb, ui.id().with("cb-all"), Sense::click())
            .on_hover_text("Select all shown programs");
        let state = if all_checked {
            Some(true)
        } else if any_checked {
            None
        } else {
            Some(false)
        };
        widgets::paint_checkbox(ui, cb, state, cb_resp.hovered());
        if cb_resp.clicked() {
            if all_checked {
                for x in visible {
                    self.checked.remove(&x.id);
                }
            } else {
                for x in visible {
                    self.checked.insert(x.id.clone());
                }
            }
        }

        let mut x = rect.left() + 88.0;
        let header = |ui: &mut Ui,
                      x: &mut f32,
                      label: &str,
                      col: SortCol,
                      w: f32,
                      right: bool,
                      sort: &mut (SortCol, bool)| {
            if w <= 0.0 {
                return;
            }
            let r = Rect::from_min_max(pos2(*x, rect.top()), pos2(*x + w - 12.0, rect.bottom()));
            let resp = ui
                .interact(r, ui.id().with(("hdr", label)), Sense::click())
                .on_hover_text(format!("Sort by {}", label.to_lowercase()));
            let active = sort.0 == col;
            let color = if active {
                p.text
            } else if resp.hovered() {
                p.muted
            } else {
                p.faint
            };
            let arrow = if !active {
                ""
            } else if sort.1 {
                Icon::SORT_UP.glyph()
            } else {
                Icon::SORT_DOWN.glyph()
            };
            let text = if right {
                format!("{arrow} {label}")
            } else {
                format!("{label} {arrow}")
            };
            if right {
                widgets::text_in_right(ui, r, text.trim(), semibold(12.0), color);
            } else {
                widgets::text_in(ui, r, text.trim(), semibold(12.0), color);
            }
            if resp.clicked() {
                *sort = if active {
                    (col, !sort.1)
                } else {
                    (col, !matches!(col, SortCol::Size | SortCol::Date))
                };
            }
            *x += w;
        };
        let mut sort = self.sort;
        header(
            ui,
            &mut x,
            "NAME",
            SortCol::Name,
            cols.name,
            false,
            &mut sort,
        );
        header(
            ui,
            &mut x,
            "PUBLISHER",
            SortCol::Publisher,
            cols.publisher,
            false,
            &mut sort,
        );
        header(
            ui,
            &mut x,
            "VERSION",
            SortCol::Version,
            cols.version,
            false,
            &mut sort,
        );
        header(
            ui,
            &mut x,
            "SIZE",
            SortCol::Size,
            cols.size,
            true,
            &mut sort,
        );
        x += 12.0;
        header(
            ui,
            &mut x,
            "INSTALLED",
            SortCol::Date,
            cols.date - 12.0,
            false,
            &mut sort,
        );
        self.sort = sort;
        if cols.badge > 0.0 {
            let r = Rect::from_min_max(
                pos2(x, rect.top()),
                pos2(x + cols.badge - 12.0, rect.bottom()),
            );
            widgets::text_in(ui, r, "TYPE", semibold(12.0), p.faint);
        }
    }

    /// Opens the program's own setup window, where it can be changed or repaired.
    fn modify_program(&mut self, ctx: &egui::Context, prog: &Program) {
        if self.demo {
            self.toast("Demo mode: nothing is started.", false);
            return;
        }
        let Some(launch) = plan_modify(prog) else {
            return;
        };
        self.toast(format!("Opening the setup of {}…", prog.name), false);
        let (tx, c, name) = (self.tx.clone(), ctx.clone(), prog.name.clone());
        std::thread::spawn(move || {
            let stop = std::sync::atomic::AtomicBool::new(false);
            let msg = match crate::runner::run_and_wait(&launch.exe, &launch.args, &stop) {
                Ok(_) => Msg::Reload,
                Err(e) => Msg::Toast(format!("The setup of {name} did not open: {e}"), true),
            };
            let _ = tx.send(msg);
            c.request_repaint();
        });
    }

    fn open_install_folder(&mut self, prog: &Program) {
        let location = sys::expand_env(&prog.install_location);
        if self.demo {
            self.toast("Demo mode: folders are not opened.", false);
        } else if location.is_empty() || !std::path::Path::new(&location).is_dir() {
            self.toast("The install folder is not there any more.", true);
        } else if let Err(e) = sys::open_path(&location) {
            self.toast(e, true);
        }
    }

    fn open_registry(&mut self, prog: &Program) {
        let Some(key) = prog.reg_keys.first() else {
            return;
        };
        if self.demo {
            self.toast("Demo mode: Registry Editor is not opened.", false);
        } else if let Err(e) = sys::open_regedit(&key.display()) {
            self.toast(e, true);
        }
    }

    fn search_online(&mut self, prog: &Program) {
        if self.demo {
            self.toast("Demo mode: the browser is not opened.", false);
        } else if let Err(e) = sys::open_path(&search_url(prog)) {
            self.toast(e, true);
        }
    }

    /// Runs an entry of a program row's right-click menu.
    fn row_menu(&mut self, ctx: &egui::Context, action: RowMenu, id: &str) {
        let Some(prog) = self.find_program(id).cloned() else {
            return;
        };
        match action {
            RowMenu::Uninstall => {
                self.checked.clear();
                self.start_wizard(&[prog.id], false);
            }
            RowMenu::Forced => {
                self.checked.clear();
                self.start_wizard(&[prog.id], true);
            }
            RowMenu::Modify => self.modify_program(ctx, &prog),
            RowMenu::Toggle => {
                if !self.checked.remove(&prog.id) {
                    self.checked.insert(prog.id);
                }
            }
            RowMenu::OpenFolder => self.open_install_folder(&prog),
            RowMenu::OpenRegistry => self.open_registry(&prog),
            RowMenu::SearchOnline => self.search_online(&prog),
            RowMenu::CopyName => {
                ctx.copy_text(prog.name.clone());
                self.toast("Name copied.", false);
            }
            RowMenu::CopyDetails => {
                ctx.copy_text(export::details_text(&prog));
                self.toast("Details copied.", false);
            }
        }
    }

    /// Keyboard control of the list: arrows move the highlight, Space ticks,
    /// Enter starts the uninstall, Ctrl+A ticks everything that is shown.
    pub(super) fn list_keys(&mut self, ctx: &egui::Context) {
        let (step, enter, space, all) = ctx.input(|i| {
            let step = if i.key_pressed(Key::ArrowDown) {
                Some(Move::Down)
            } else if i.key_pressed(Key::ArrowUp) {
                Some(Move::Up)
            } else if i.key_pressed(Key::PageDown) {
                Some(Move::PageDown)
            } else if i.key_pressed(Key::PageUp) {
                Some(Move::PageUp)
            } else if i.key_pressed(Key::Home) {
                Some(Move::Home)
            } else if i.key_pressed(Key::End) {
                Some(Move::End)
            } else {
                None
            };
            (
                step,
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::Space),
                i.modifiers.command && i.key_pressed(Key::A),
            )
        });
        if step.is_none() && !enter && !space && !all {
            return;
        }
        let ids: Vec<String> = self
            .visible_programs()
            .iter()
            .map(|p| p.id.clone())
            .collect();
        if ids.is_empty() {
            return;
        }
        let current = self
            .selected
            .as_ref()
            .and_then(|s| ids.iter().position(|id| id == s));
        if all {
            self.checked.extend(ids);
        } else if enter {
            if current.is_some() || !self.checked.is_empty() {
                self.uninstall_current_selection();
            }
        } else if space {
            if let Some(i) = current {
                if !self.checked.remove(&ids[i]) {
                    self.checked.insert(ids[i].clone());
                }
            }
        } else if let Some(step) = step {
            let (offset, view) = self.list_scroll;
            let page = (view / ROW_H) as usize;
            let row = next_row(current, ids.len(), page, step);
            self.selected = Some(ids[row].clone());
            self.scroll_to = offset_to_show(row, offset, view);
        }
    }

    /// The details side panel for the highlighted program.
    pub(super) fn details_ui(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let full = ui.max_rect();
        ui.painter().vline(
            full.left() - 18.0,
            full.y_range().expand(18.0),
            Stroke::new(1.0_f32, p.border),
        );
        let Some(prog) = self
            .selected
            .as_deref()
            .and_then(|id| self.find_program(id))
            .cloned()
        else {
            self.selected = None;
            return;
        };
        let mut close = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Details").font(semibold(13.0)).color(p.faint));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::icon_button(ui, Icon::CLOSE, "Close (Esc)").clicked() {
                    close = true;
                }
            });
        });
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(52.0, 52.0), Sense::hover());
            widgets::program_icon(ui, rect, &prog.name, self.icons.get(&prog.id));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if super::bidi::needs_native(&prog.name) {
                    super::bidi::label(ui, &prog.name, 17.0, true, p.text);
                } else {
                    ui.add(egui::Label::new(RichText::new(&prog.name).font(semibold(17.0))).wrap());
                }
                let publisher = if prog.publisher.is_empty() {
                    "Unknown publisher"
                } else {
                    &prog.publisher
                };
                if super::bidi::needs_native(publisher) {
                    super::bidi::label(ui, publisher, 14.0, false, p.muted);
                } else {
                    ui.add(egui::Label::new(RichText::new(publisher).color(p.muted)).wrap());
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            if let Some(src) = prog.source {
                widgets::badge(ui, src.describe(), if prog.is_store() { p.info } else { p.muted });
            }
            if prog.is_system {
                widgets::badge(ui, "System component", p.warn)
                    .on_hover_text("Other programs or Windows may depend on this. Remove it only if you know what it is.");
            }
            if !prog.has_uninstaller() {
                widgets::badge(ui, "No uninstaller", p.danger);
            }
        });
        ui.add_space(4.0);

        let mut act_uninstall = false;
        let mut act_forced = false;
        ui.horizontal(|ui| {
            if widgets::danger_button(ui, &Icon::DELETE.with("Uninstall"), prog.has_uninstaller()).clicked() {
                act_uninstall = true;
            }
            if !prog.is_store()
                && widgets::ghost_button(ui, "Forced uninstall")
                    .on_hover_text("Skip the program's own uninstaller and remove its files and registry entries directly.")
                    .clicked()
            {
                act_forced = true;
            }
        });
        ui.add_space(6.0);
        widgets::divider(ui);

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.spacing_mut().item_spacing.y = 8.0;
                widgets::field(ui, "Version", &prog.version);
                let size = match prog.size_bytes {
                    Some(s) if prog.size_measured => format!("{} (measured on disk)", fmt_size(s)),
                    Some(s) => format!("{} (reported by the program)", fmt_size(s)),
                    None => String::new(),
                };
                widgets::field(ui, "Size", &size);
                let date = match prog.install_date {
                    Some(d) if prog.date_approximate => {
                        format!("{} (last change of its entry)", d.iso())
                    }
                    Some(d) => d.iso(),
                    None => String::new(),
                };
                widgets::field(ui, "Installed", &date);
                widgets::field(ui, "Install location", &prog.install_location);
                if prog.is_store() {
                    widgets::field(ui, "Package", prog.appx_full_name.as_deref().unwrap_or(""));
                } else {
                    let command = plan_uninstall(&prog, false)
                        .map(|l| l.display())
                        .unwrap_or_default();
                    widgets::field(ui, "Uninstall command", &command);
                    let quiet = match quiet_kind(&prog) {
                        QuietKind::None => {
                            "Not available: the program's own uninstaller window will appear"
                        }
                        QuietKind::QuietString => {
                            "Available (the program provides a silent command)"
                        }
                        QuietKind::Msi => "Available (Windows Installer package)",
                        QuietKind::Inno => "Available (standard silent switch)",
                    };
                    widgets::field(ui, "Silent uninstall", quiet);
                    let keys: Vec<String> = prog.reg_keys.iter().map(|k| k.display()).collect();
                    widgets::field(
                        ui,
                        if keys.len() > 1 {
                            "Registry keys"
                        } else {
                            "Registry key"
                        },
                        &keys.join("\n"),
                    );
                }

                ui.add_space(4.0);
                ui.spacing_mut().item_spacing.y = 6.0;
                let location = sys::expand_env(&prog.install_location);
                let has_folder =
                    !location.is_empty() && std::path::Path::new(&location).is_dir() && !self.demo;
                if widgets::ghost_button_enabled(
                    ui,
                    &Icon::FOLDER_OPEN.with("Open install folder"),
                    has_folder || (self.demo && !location.is_empty()),
                )
                .clicked()
                {
                    self.open_install_folder(&prog);
                }
                if plan_modify(&prog).is_some()
                    && widgets::ghost_button(ui, &Icon::SETTINGS.with("Change or repair…"))
                        .on_hover_text("Opens the program's own setup, where you can add or remove parts or repair it.")
                        .clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.modify_program(&ctx, &prog);
                }
                if !prog.is_store()
                    && !prog.reg_keys.is_empty()
                    && widgets::ghost_button(ui, &Icon::REGISTRY.with("Open in Registry Editor"))
                        .clicked()
                {
                    self.open_registry(&prog);
                }
                if widgets::ghost_button(ui, &Icon::GLOBE.with("Search online")).clicked() {
                    self.search_online(&prog);
                }
                if !prog.url.is_empty() && prog.url.starts_with("http") {
                    ui.hyperlink_to(Icon::LINK.with("Publisher's website"), &prog.url);
                }
            });

        if close {
            self.selected = None;
        }
        if act_uninstall {
            self.checked.clear();
            self.start_wizard(std::slice::from_ref(&prog.id), false);
        } else if act_forced {
            self.checked.clear();
            self.start_wizard(&[prog.id], true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Source;

    fn prog(name: &str, size_mb: u64, date: Option<Date>, source: Source, system: bool) -> Program {
        Program {
            id: name.into(),
            name: name.into(),
            size_bytes: Some(size_mb * 1024 * 1024),
            install_date: date,
            source: Some(source),
            is_system: system,
            ..Default::default()
        }
    }

    #[test]
    fn filters() {
        let today = Date {
            y: 2026,
            m: 6,
            d: 15,
        };
        let recent = prog(
            "Recent",
            10,
            Date::new(2026, 6, 1),
            Source::Machine64,
            false,
        );
        let old = prog("Old", 900, Date::new(2020, 1, 1), Source::Machine64, false);
        let store = prog("StoreApp", 600, None, Source::Store, false);
        let system = prog(
            "Runtime",
            5,
            Date::new(2026, 6, 10),
            Source::Machine64,
            true,
        );

        assert!(matches_filter(&recent, Filter::All, false, today));
        assert!(!matches_filter(&store, Filter::All, false, today));
        assert!(!matches_filter(&system, Filter::All, false, today));
        assert!(matches_filter(&system, Filter::All, true, today));
        assert!(matches_filter(&system, Filter::System, false, today));

        assert!(matches_filter(&old, Filter::Large, false, today));
        assert!(matches_filter(&store, Filter::Large, false, today));
        assert!(!matches_filter(&recent, Filter::Large, false, today));

        assert!(matches_filter(&recent, Filter::Recent, false, today));
        assert!(!matches_filter(&old, Filter::Recent, false, today));
        assert!(!matches_filter(&system, Filter::Recent, false, today));
        assert!(matches_filter(&old, Filter::Old, false, today));
        assert!(!matches_filter(&recent, Filter::Old, false, today));

        assert!(matches_filter(&store, Filter::Store, false, today));
        assert!(!matches_filter(&old, Filter::Store, false, today));
    }

    #[test]
    fn search_and_versions() {
        let mut p = prog("Photo Studio", 1, None, Source::Machine64, false);
        p.publisher = "Northwind Labs".into();
        p.version = "6.4.1".into();
        assert!(matches_search(&p, ""));
        assert!(matches_search(&p, "photo"));
        assert!(matches_search(&p, "northwind"));
        assert!(matches_search(&p, "6.4"));
        assert!(!matches_search(&p, "editor"));
        assert!(version_key("10.2.0") > version_key("9.8.7"));
        assert!(version_key("1.92.0") > version_key("1.9.3"));
        assert_eq!(version_key("v2.0-beta3"), vec![2, 0, 3]);
    }

    #[test]
    fn ticked_programs_hidden_by_a_filter_are_still_uninstalled() {
        let d = Date::new(2026, 1, 1);
        let a = prog("Alpha", 1, d, Source::User, false);
        let b = prog("Beta", 1, d, Source::User, false);
        let c = prog("Gamma", 1, d, Source::User, false);
        let z = prog("Zeta", 1, d, Source::User, false);
        let all = [&a, &b, &c, &z];
        let checked: HashSet<String> = [&z, &a, &c].iter().map(|p| p.id.clone()).collect();
        // The search currently shows Gamma and Beta only (in that order).
        let visible = [&c, &b];
        assert_eq!(
            batch_order(&visible, &all, &checked),
            [c.id.clone(), a.id.clone(), z.id.clone()]
        );
        // Everything visible: plain list order, no duplicates.
        let visible = [&z, &c, &b, &a];
        assert_eq!(
            batch_order(&visible, &all, &checked),
            [z.id.clone(), c.id.clone(), a.id.clone()]
        );
        assert!(batch_order(&visible, &all, &HashSet::new()).is_empty());
    }

    #[test]
    fn keyboard_moves_stay_inside_the_list() {
        assert_eq!(next_row(None, 10, 5, Move::Down), 0);
        assert_eq!(next_row(None, 10, 5, Move::Up), 0);
        assert_eq!(next_row(None, 10, 5, Move::End), 9);
        assert_eq!(next_row(Some(0), 10, 5, Move::Up), 0);
        assert_eq!(next_row(Some(0), 10, 5, Move::Down), 1);
        assert_eq!(next_row(Some(9), 10, 5, Move::Down), 9);
        assert_eq!(next_row(Some(3), 10, 5, Move::PageDown), 8);
        assert_eq!(next_row(Some(8), 10, 5, Move::PageDown), 9);
        assert_eq!(next_row(Some(3), 10, 5, Move::PageUp), 0);
        assert_eq!(next_row(Some(3), 10, 0, Move::PageDown), 4);
        assert_eq!(next_row(Some(7), 10, 5, Move::Home), 0);
        assert_eq!(next_row(Some(0), 1, 5, Move::End), 0);

        // Scrolling only happens when the row is outside the visible part.
        let view = ROW_H * 5.0;
        assert_eq!(offset_to_show(2, 0.0, view), None);
        assert_eq!(offset_to_show(4, 0.0, view), None);
        assert_eq!(offset_to_show(5, 0.0, view), Some(ROW_H));
        assert_eq!(offset_to_show(1, ROW_H * 3.0, view), Some(ROW_H));
        // Before the first frame the height is unknown: do not jump around.
        assert_eq!(offset_to_show(3, 0.0, 0.0), None);
    }

    #[test]
    fn online_search_link_is_encoded() {
        let mut p = prog("Photo & Studio/2", 1, None, Source::User, false);
        p.publisher = "Northwind Labs".into();
        assert_eq!(
            search_url(&p),
            "https://duckduckgo.com/?q=Photo%20%26%20Studio%2F2%20Northwind%20Labs"
        );
        p.publisher.clear();
        assert_eq!(
            search_url(&p),
            "https://duckduckgo.com/?q=Photo%20%26%20Studio%2F2"
        );
    }

    #[test]
    fn columns_always_fit() {
        for width in [420.0, 600.0, 760.0, 900.0, 1040.0, 1400.0] {
            let c = Columns::for_width(width);
            let total = 100.0 + c.name + c.publisher + c.version + c.size + c.date + c.badge;
            assert!(c.name >= 120.0);
            assert!(
                total <= width + 0.5 || c.publisher == 0.0,
                "width {width}: {total}"
            );
        }
    }
}
