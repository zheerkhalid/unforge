//! The Extensions and Changes tabs.

use super::app::{App, Confirm, ConfirmAction};
use super::theme::{pal, regular, semibold, Icon, Palette};
use super::widgets;
use crate::extensions::{Browser, Extension};
use crate::snapshot::{Change, ChangeKind, ChangeSet};
use crate::sys;
use crate::util::fmt_size;
use eframe::egui::{self, pos2, vec2, Color32, CornerRadius, Rect, RichText, Sense, Stroke, Ui};

fn extension_matches(e: &Extension, filter: Option<Browser>, needle: &str) -> bool {
    filter.map(|b| e.browser == b).unwrap_or(true)
        && (needle.is_empty()
            || e.name.to_lowercase().contains(needle)
            || e.description.to_lowercase().contains(needle)
            || e.browser.label().to_lowercase().contains(needle)
            || e.profile.to_lowercase().contains(needle)
            || e.id.to_lowercase().contains(needle))
}

fn change_matches(c: &Change, needle: &str) -> bool {
    needle.is_empty()
        || c.name.to_lowercase().contains(needle)
        || c.publisher.to_lowercase().contains(needle)
        || c.kind.label().to_lowercase().contains(needle)
}

/// `2026-01-31 14:05:09` → `2026-01-31 14:05`.
fn short_time(time: &str) -> &str {
    time.get(..16).unwrap_or(time)
}

/// What the version column shows for a change.
fn version_text(c: &Change) -> String {
    match c.kind {
        ChangeKind::Installed => c.new_version.clone(),
        ChangeKind::Removed => c.old_version.clone(),
        ChangeKind::Updated => format!("{} → {}", c.old_version, c.new_version),
    }
}

/// `3 installed · 1 updated`, leaving out what did not happen.
fn count_text(changes: &[&Change]) -> String {
    let count = |k: ChangeKind| changes.iter().filter(|c| c.kind == k).count();
    let mut parts = Vec::new();
    for (kind, word) in [
        (ChangeKind::Installed, "installed"),
        (ChangeKind::Updated, "updated"),
        (ChangeKind::Removed, "removed"),
    ] {
        let n = count(kind);
        if n > 0 {
            parts.push(format!("{n} {word}"));
        }
    }
    parts.join(" · ")
}

fn browser_color(p: &Palette, b: Browser) -> Color32 {
    match b {
        Browser::Chrome => p.accent,
        Browser::Edge => p.info,
        Browser::Firefox => p.warn,
        _ => p.muted,
    }
}

fn kind_color(p: &Palette, k: ChangeKind) -> Color32 {
    match k {
        ChangeKind::Installed => p.accent,
        ChangeKind::Updated => p.info,
        ChangeKind::Removed => p.danger,
    }
}

impl App {
    // ----------------------------------------------------------------------------------
    // Browser extensions
    // ----------------------------------------------------------------------------------

    pub(super) fn extensions_ui(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let needle = self.search.trim().to_lowercase();
        let mut browsers: Vec<Browser> = self.extensions.iter().map(|e| e.browser).collect();
        browsers.sort();
        browsers.dedup();
        if self
            .ext_filter
            .map(|b| !browsers.contains(&b))
            .unwrap_or(false)
        {
            self.ext_filter = None;
        }
        let visible: Vec<Extension> = self
            .extensions
            .iter()
            .filter(|e| extension_matches(e, self.ext_filter, &needle))
            .cloned()
            .collect();
        let total: u64 = self.extensions.iter().map(|e| e.size).sum();
        let subtitle = if self.extensions_loading && self.extensions.is_empty() {
            "Looking through your browsers…".to_string()
        } else {
            format!(
                "{} extensions in {} {} · {}",
                self.extensions.len(),
                browsers.len(),
                if browsers.len() == 1 {
                    "browser"
                } else {
                    "browsers"
                },
                fmt_size(total)
            )
        };
        let mut refresh = false;
        Self::page_header(ui, "Browser extensions", &subtitle, |ui| {
            if widgets::ghost_button(ui, &Icon::REFRESH.with("Refresh")).clicked() {
                refresh = true;
            }
        });
        if refresh {
            self.reload_extensions(ui.ctx());
        }
        ui.label(
            RichText::new("Add-ons installed in Chrome, Edge, Brave, Vivaldi, Opera and Firefox, for every profile. UnForge only lists them: to remove one, open its store page or the browser's own extensions page.")
                .color(p.muted),
        );
        ui.add_space(4.0);

        if browsers.len() > 1 {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if widgets::chip(
                    ui,
                    "All",
                    Some(self.extensions.len()),
                    self.ext_filter.is_none(),
                )
                .clicked()
                {
                    self.ext_filter = None;
                }
                for b in &browsers {
                    let count = self.extensions.iter().filter(|e| e.browser == *b).count();
                    if widgets::chip(ui, b.label(), Some(count), self.ext_filter == Some(*b))
                        .clicked()
                    {
                        self.ext_filter = Some(*b);
                    }
                }
            });
            ui.add_space(2.0);
        }

        if visible.is_empty() {
            if self.extensions_loading {
                widgets::busy_state(ui, "Reading browser extensions", "");
            } else if !needle.is_empty() {
                widgets::empty_state(
                    ui,
                    Icon::SEARCH,
                    p.muted,
                    "No matches",
                    "No extension matches your search.",
                );
            } else {
                widgets::empty_state(
                    ui,
                    Icon::PUZZLE,
                    p.accent,
                    "No extensions found",
                    "None of the supported browsers has an extension installed for this user.",
                );
            }
            return;
        }

        const ROW: f32 = 58.0;
        let mut open_folder: Option<Extension> = None;
        let mut open_store: Option<String> = None;
        let mut copied: Option<&'static str> = None;
        egui::Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(egui::Margin::symmetric(6, 6))
            .show(ui, |ui| {
                ui.set_height(ui.available_height() - 14.0);
                ui.set_width(ui.available_width());
                let width = ui.available_width();
                let (hrect, _) = ui.allocate_exact_size(vec2(width, 32.0), Sense::hover());
                ui.painter().hline(
                    hrect.x_range().shrink(6.0),
                    hrect.bottom() - 1.0,
                    Stroke::new(1.0_f32, p.border),
                );
                let browser_w = 96.0;
                let profile_w = if width > 860.0 { 150.0 } else { 0.0 };
                let version_w = 110.0;
                let size_w = 86.0;
                let actions_w = 84.0;
                let name_x = hrect.left() + 16.0;
                let name_w = width - 16.0 - browser_w - profile_w - version_w - size_w - actions_w;
                let head = |x: f32, w: f32, text: &str| {
                    let r = Rect::from_min_max(
                        pos2(x, hrect.top()),
                        pos2(x + w - 12.0, hrect.bottom()),
                    );
                    widgets::text_in(ui, r, text, semibold(12.0), p.faint);
                };
                let mut x = name_x;
                head(x, name_w, "EXTENSION");
                x += name_w;
                head(x, browser_w, "BROWSER");
                x += browser_w;
                if profile_w > 0.0 {
                    head(x, profile_w, "PROFILE");
                    x += profile_w;
                }
                head(x, version_w, "VERSION");
                x += version_w;
                widgets::text_in_right(
                    ui,
                    Rect::from_min_max(pos2(x, hrect.top()), pos2(x + size_w, hrect.bottom())),
                    "SIZE",
                    semibold(12.0),
                    p.faint,
                );

                ui.spacing_mut().item_spacing.y = 0.0;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show_rows(ui, ROW, visible.len(), |ui, range| {
                        for (n, e) in visible[range.clone()].iter().enumerate() {
                            let row_id = (range.start + n, e.id.as_str());
                            let (rect, resp) =
                                ui.allocate_exact_size(vec2(width, ROW), Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(
                                    rect.shrink2(vec2(0.0, 1.0)),
                                    CornerRadius::same(8),
                                    p.hover,
                                );
                            }
                            let off = e.enabled == Some(false);
                            let top = Rect::from_min_max(
                                pos2(name_x, rect.top() + 9.0),
                                pos2(name_x + name_w - 16.0, rect.center().y + 2.0),
                            );
                            let bottom = Rect::from_min_max(
                                pos2(name_x, rect.center().y + 1.0),
                                pos2(name_x + name_w - 16.0, rect.bottom() - 8.0),
                            );
                            let mut name_rect = top;
                            if off {
                                let used = widgets::paint_badge(ui, top, "Switched off", p.muted);
                                name_rect.min.x += used + 8.0;
                            }
                            widgets::text_in(
                                ui,
                                name_rect,
                                &e.name,
                                semibold(14.5),
                                if off { p.muted } else { p.text },
                            );
                            let second = if e.description.trim().is_empty() {
                                e.id.as_str()
                            } else {
                                e.description.as_str()
                            };
                            let cut = widgets::text_in(ui, bottom, second, regular(12.5), p.faint);
                            if cut && resp.hovered() {
                                resp.clone().on_hover_text(second);
                            }
                            let cell = |x: f32, w: f32| {
                                Rect::from_min_max(
                                    pos2(x, rect.top()),
                                    pos2(x + w - 12.0, rect.bottom()),
                                )
                            };
                            let mut x = name_x + name_w;
                            widgets::paint_badge(
                                ui,
                                cell(x, browser_w),
                                e.browser.label(),
                                browser_color(&p, e.browser),
                            );
                            x += browser_w;
                            if profile_w > 0.0 {
                                widgets::text_in(
                                    ui,
                                    cell(x, profile_w),
                                    &e.profile,
                                    regular(13.0),
                                    p.muted,
                                );
                                x += profile_w;
                            }
                            widgets::text_in(
                                ui,
                                cell(x, version_w),
                                &e.version,
                                regular(13.0),
                                p.muted,
                            );
                            x += version_w;
                            if e.size > 0 {
                                widgets::text_in_right(
                                    ui,
                                    Rect::from_min_max(
                                        pos2(x, rect.top()),
                                        pos2(x + size_w, rect.bottom()),
                                    ),
                                    &fmt_size(e.size),
                                    regular(13.0),
                                    p.text,
                                );
                            }
                            // Actions
                            let slot = |ui: &mut Ui, from_right: f32, salt: &str| {
                                ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(Rect::from_center_size(
                                            pos2(rect.right() - from_right, rect.center().y),
                                            vec2(32.0, 32.0),
                                        ))
                                        .id_salt((salt, row_id)),
                                )
                            };
                            let mut child = slot(ui, 30.0, "ext-folder");
                            if widgets::icon_button(&mut child, Icon::FOLDER_OPEN, "Show its files")
                                .clicked()
                            {
                                open_folder = Some(e.clone());
                            }
                            if let Some(url) = &e.store_url {
                                let mut child = slot(ui, 66.0, "ext-store");
                                if widgets::icon_button(
                                    &mut child,
                                    Icon::GLOBE,
                                    "Open its page in the browser's add-on store",
                                )
                                .clicked()
                                {
                                    open_store = Some(url.clone());
                                }
                            }
                            resp.context_menu(|ui| {
                                ui.set_min_width(200.0);
                                if ui
                                    .button(Icon::FOLDER_OPEN.with("Show its files"))
                                    .clicked()
                                {
                                    open_folder = Some(e.clone());
                                    ui.close_menu();
                                }
                                if let Some(url) = &e.store_url {
                                    if ui.button(Icon::GLOBE.with("Open store page")).clicked() {
                                        open_store = Some(url.clone());
                                        ui.close_menu();
                                    }
                                }
                                ui.separator();
                                if ui.button(Icon::COPY.with("Copy name")).clicked() {
                                    ui.ctx().copy_text(e.name.clone());
                                    copied = Some("Name copied.");
                                    ui.close_menu();
                                }
                                if ui.button(Icon::COPY.with("Copy ID")).clicked() {
                                    ui.ctx().copy_text(e.id.clone());
                                    copied = Some("ID copied.");
                                    ui.close_menu();
                                }
                            });
                        }
                    });
            });

        if let Some(text) = copied {
            self.toast(text, false);
        }
        if let Some(e) = open_folder {
            if self.demo {
                self.toast("Demo mode: folders are not opened.", false);
            } else {
                // Firefox keeps an add-on as one .xpi file: show the folder it is in.
                let folder = if e.path.is_dir() {
                    Some(e.path.clone())
                } else {
                    e.path.parent().map(|d| d.to_path_buf())
                };
                match folder.filter(|f| f.is_dir()) {
                    Some(f) => {
                        if let Err(err) = sys::open_path(&f.to_string_lossy()) {
                            self.toast(err, true);
                        }
                    }
                    None => self.toast("The extension's files are not there any more.", true),
                }
            }
        }
        if let Some(url) = open_store {
            if self.demo {
                self.toast("Demo mode: the browser is not opened.", false);
            } else if let Err(err) = sys::open_path(&url) {
                self.toast(err, true);
            }
        }
    }

    // ----------------------------------------------------------------------------------
    // Changes
    // ----------------------------------------------------------------------------------

    pub(super) fn changes_ui(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let needle = self.search.trim().to_lowercase();
        let sets: Vec<ChangeSet> = self.changes.clone();
        let all: Vec<&Change> = sets.iter().flat_map(|s| s.changes.iter()).collect();
        let subtitle = match sets.last() {
            Some(oldest) if !all.is_empty() => {
                format!("{} since {}", count_text(&all), short_time(&oldest.from))
            }
            _ => "Nothing has changed yet".to_string(),
        };
        let mut clear = false;
        let has_any = !sets.is_empty();
        Self::page_header(ui, "Changes", &subtitle, |ui| {
            if has_any
                && widgets::ghost_button(ui, "Clear")
                    .on_hover_text("Forget the recorded changes and start again from now")
                    .clicked()
            {
                clear = true;
            }
        });
        if clear {
            self.confirm = Some(Confirm {
                title: "Clear the list of changes?".into(),
                intro: "This only empties this page. No program is touched.".into(),
                lines: vec![
                    "The recorded changes are forgotten".into(),
                    "UnForge starts again from the programs that are installed now".into(),
                ],
                button: "Clear".into(),
                action: ConfirmAction::ClearChanges,
            });
        }
        ui.label(
            RichText::new("UnForge notes the list of installed programs every time it is opened. Here is what was installed, updated or removed in between: handy for spotting what a setup program brought along.")
                .color(p.muted),
        );
        ui.add_space(4.0);

        let shown: Vec<(&ChangeSet, Vec<&Change>)> = sets
            .iter()
            .map(|s| {
                let list: Vec<&Change> = s
                    .changes
                    .iter()
                    .filter(|c| change_matches(c, &needle))
                    .collect();
                (s, list)
            })
            .filter(|(_, list)| !list.is_empty())
            .collect();
        if shown.is_empty() {
            if !needle.is_empty() && has_any {
                widgets::empty_state(
                    ui,
                    Icon::SEARCH,
                    p.muted,
                    "No matches",
                    "No recorded change matches your search.",
                );
            } else {
                widgets::empty_state(
                    ui,
                    Icon::CHANGES,
                    p.accent,
                    "No changes recorded yet",
                    "When programs are installed, updated or removed between two starts of UnForge, they are listed here.",
                );
            }
            return;
        }

        const ROW: f32 = 36.0;
        let mut uninstall: Option<String> = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                for (set_index, (set, list)) in shown.iter().enumerate() {
                    widgets::card(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(short_time(&set.to)).font(semibold(15.0)));
                            ui.label(
                                RichText::new(format!(
                                    "· since {} · {}",
                                    short_time(&set.from),
                                    count_text(list)
                                ))
                                .color(p.muted),
                            );
                        });
                        ui.add_space(6.0);
                        let width = ui.available_width();
                        let badge_w = 92.0;
                        let action_w = 104.0;
                        let version_w = (width * 0.24).clamp(120.0, 260.0);
                        let rest = width - badge_w - action_w - version_w;
                        let name_w = rest * 0.58;
                        let publisher_w = rest - name_w;
                        for (row, c) in list.iter().enumerate() {
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
                            if row > 0 {
                                ui.painter().hline(
                                    rect.x_range(),
                                    rect.top(),
                                    Stroke::new(1.0_f32, p.border.gamma_multiply(0.6)),
                                );
                            }
                            let cell = |x: f32, w: f32| {
                                Rect::from_min_max(
                                    pos2(x, rect.top()),
                                    pos2(x + w - 12.0, rect.bottom()),
                                )
                            };
                            let mut x = rect.left();
                            widgets::paint_badge(
                                ui,
                                cell(x, badge_w),
                                c.kind.label(),
                                kind_color(&p, c.kind),
                            );
                            x += badge_w;
                            let mut name_rect = cell(x, name_w);
                            if c.store {
                                let used = widgets::paint_badge(ui, name_rect, "Store", p.info);
                                name_rect.min.x += used + 8.0;
                            }
                            widgets::text_in(ui, name_rect, &c.name, semibold(14.0), p.text);
                            x += name_w;
                            widgets::text_in(
                                ui,
                                cell(x, publisher_w),
                                &c.publisher,
                                regular(13.0),
                                p.muted,
                            );
                            x += publisher_w;
                            widgets::text_in(
                                ui,
                                cell(x, version_w),
                                &version_text(c),
                                regular(13.0),
                                p.muted,
                            );
                            // Still installed? Then it can be uninstalled from here.
                            if c.kind != ChangeKind::Removed {
                                let id = self
                                    .programs
                                    .iter()
                                    .chain(self.store.iter())
                                    .find(|x| x.name == c.name && x.is_store() == c.store)
                                    .map(|x| x.id.clone());
                                if let Some(id) = id {
                                    let mut child = ui.new_child(
                                        egui::UiBuilder::new()
                                            .max_rect(Rect::from_min_max(
                                                pos2(
                                                    rect.right() - action_w + 8.0,
                                                    rect.top() + 3.0,
                                                ),
                                                pos2(rect.right(), rect.bottom() - 3.0),
                                            ))
                                            .layout(egui::Layout::right_to_left(
                                                egui::Align::Center,
                                            ))
                                            .id_salt(("chg-un", set_index, row)),
                                    );
                                    if widgets::ghost_button(&mut child, "Uninstall")
                                        .on_hover_text("Open the uninstall steps for this program")
                                        .clicked()
                                    {
                                        uninstall = Some(id);
                                    }
                                }
                            }
                        }
                    });
                }
            });
        if let Some(id) = uninstall {
            self.checked.clear();
            self.start_wizard(&[id], false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn change(kind: ChangeKind, name: &str, old: &str, new: &str) -> Change {
        Change {
            kind,
            name: name.into(),
            publisher: "Northwind Labs".into(),
            old_version: old.into(),
            new_version: new.into(),
            store: false,
        }
    }

    #[test]
    fn change_texts() {
        let i = change(ChangeKind::Installed, "Photo Studio", "", "4.2");
        let u = change(ChangeKind::Updated, "Code Editor", "1.0", "1.1");
        let r = change(ChangeKind::Removed, "Old Tool", "0.9", "");
        assert_eq!(version_text(&i), "4.2");
        assert_eq!(version_text(&u), "1.0 → 1.1");
        assert_eq!(version_text(&r), "0.9");
        assert_eq!(
            count_text(&[&i, &u, &r, &i]),
            "2 installed · 1 updated · 1 removed"
        );
        assert_eq!(count_text(&[&r]), "1 removed");
        assert_eq!(count_text(&[]), "");
        assert_eq!(short_time("2026-01-31 14:05:09"), "2026-01-31 14:05");
        assert_eq!(short_time("short"), "short");
    }

    #[test]
    fn search_filters() {
        let u = change(ChangeKind::Updated, "Code Editor", "1.0", "1.1");
        assert!(change_matches(&u, ""));
        assert!(change_matches(&u, "editor"));
        assert!(change_matches(&u, "northwind"));
        assert!(change_matches(&u, "updated"));
        assert!(!change_matches(&u, "removed"));

        let e = Extension {
            id: "abcdefghijklmnopabcdefghijklmnop".into(),
            name: "Tab Tidy".into(),
            version: "1.2".into(),
            description: "Keeps tabs in order".into(),
            browser: Browser::Edge,
            profile: "Default".into(),
            path: PathBuf::from("C:\\Users\\Alex\\x"),
            size: 1,
            enabled: None,
            store_url: None,
        };
        assert!(extension_matches(&e, None, ""));
        assert!(extension_matches(&e, None, "tidy"));
        assert!(extension_matches(&e, None, "edge"));
        assert!(extension_matches(&e, Some(Browser::Edge), "order"));
        assert!(!extension_matches(&e, Some(Browser::Chrome), ""));
        assert!(!extension_matches(&e, None, "nothing"));
    }
}
