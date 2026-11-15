//! The Startup, Broken entries, History and Settings tabs.

use super::app::{App, Confirm, ConfirmAction, Msg};
use super::theme::{self, pal, regular, semibold, Icon};
use super::widgets;
use crate::backup::{self, BackupSet};
use crate::matcher::Depth;
use crate::settings::ThemeChoice;
use crate::startup::{self, Origin, StartupEntry};
use crate::util::fmt_size;
use crate::{reg, sys};
use eframe::egui::{
    self, pos2, vec2, Align, CornerRadius, Layout, Rect, RichText, Sense, Stroke, Ui,
};

impl App {
    // ----------------------------------------------------------------------------------
    // Startup
    // ----------------------------------------------------------------------------------

    pub(super) fn startup_ui(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let needle = self.search.trim().to_lowercase();
        let visible: Vec<StartupEntry> = self
            .startup
            .iter()
            .filter(|e| {
                needle.is_empty()
                    || e.name.to_lowercase().contains(&needle)
                    || e.publisher.to_lowercase().contains(&needle)
                    || e.command.to_lowercase().contains(&needle)
            })
            .cloned()
            .collect();
        let enabled = self.startup.iter().filter(|e| e.enabled).count();
        let missing = self.startup.iter().filter(|e| e.file_missing).count();
        let mut subtitle = format!("{} entries · {enabled} switched on", self.startup.len());
        if missing > 0 {
            subtitle.push_str(&format!(" · {missing} point to a missing file"));
        }
        let mut refresh = false;
        Self::page_header(ui, "Startup", &subtitle, |ui| {
            if widgets::ghost_button(ui, &Icon::REFRESH.with("Refresh")).clicked() {
                refresh = true;
            }
        });
        if refresh {
            self.reload_startup(ui.ctx());
        }
        ui.label(
            RichText::new("Programs that start with Windows. Switching one off keeps it installed and can be undone at any time, here or in Task Manager.")
                .color(p.muted),
        );
        ui.add_space(4.0);

        if visible.is_empty() {
            if self.startup_loading {
                widgets::busy_state(ui, "Reading startup entries", "");
            } else if !needle.is_empty() {
                widgets::empty_state(
                    ui,
                    Icon::SEARCH,
                    p.muted,
                    "No matches",
                    "No startup entry matches your search.",
                );
            } else {
                widgets::empty_state(
                    ui,
                    Icon::POWER,
                    p.accent,
                    "Nothing starts with Windows",
                    "No program has registered itself to start automatically.",
                );
            }
            return;
        }

        const ROW: f32 = 58.0;
        let mut toggle: Option<(String, bool)> = None;
        let mut delete: Option<String> = None;
        egui::Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(egui::Margin::symmetric(6, 6))
            .show(ui, |ui| {
                ui.set_height(ui.available_height() - 14.0);
                ui.set_width(ui.available_width());
                let width = ui.available_width();
                // Header
                let (hrect, _) = ui.allocate_exact_size(vec2(width, 32.0), Sense::hover());
                ui.painter().hline(
                    hrect.x_range().shrink(6.0),
                    hrect.bottom() - 1.0,
                    Stroke::new(1.0_f32, p.border),
                );
                let publisher_w = if width > 820.0 { 180.0 } else { 0.0 };
                let location_w = 210.0;
                let name_x = hrect.left() + 70.0;
                let actions_w = 56.0;
                let name_w = width - 70.0 - publisher_w - location_w - actions_w;
                let head = |x: f32, w: f32, text: &str| {
                    let r = Rect::from_min_max(
                        pos2(x, hrect.top()),
                        pos2(x + w - 12.0, hrect.bottom()),
                    );
                    widgets::text_in(ui, r, text, semibold(12.0), p.faint);
                };
                head(hrect.left() + 14.0, 56.0, "ON");
                head(name_x, name_w, "PROGRAM");
                if publisher_w > 0.0 {
                    head(name_x + name_w, publisher_w, "PUBLISHER");
                }
                head(name_x + name_w + publisher_w, location_w, "REGISTERED IN");

                ui.spacing_mut().item_spacing.y = 0.0;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show_rows(ui, ROW, visible.len(), |ui, range| {
                        for e in &visible[range] {
                            let (rect, resp) =
                                ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
                            if resp.hovered() {
                                ui.painter().rect_filled(
                                    rect.shrink2(vec2(0.0, 1.0)),
                                    CornerRadius::same(8),
                                    p.hover,
                                );
                            }
                            // Toggle
                            let mut child = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(Rect::from_min_size(
                                        pos2(rect.left() + 14.0, rect.center().y - 11.0),
                                        vec2(40.0, 22.0),
                                    ))
                                    .id_salt(("toggle", &e.id)),
                            );
                            let can_toggle = e.approved.is_some();
                            let t = widgets::toggle(&mut child, e.enabled, can_toggle);
                            let t = if can_toggle {
                                t.on_hover_text(if e.enabled {
                                    "Starts with Windows. Click to switch off."
                                } else {
                                    "Switched off. Click to switch on."
                                })
                            } else {
                                t.on_hover_text(
                                    "\"Run once\" entries cannot be switched off, only deleted.",
                                )
                            };
                            if t.clicked() {
                                toggle = Some((e.id.clone(), !e.enabled));
                            }
                            // Name + file
                            let top = Rect::from_min_max(
                                pos2(name_x, rect.top() + 9.0),
                                pos2(name_x + name_w - 16.0, rect.center().y + 2.0),
                            );
                            let bottom = Rect::from_min_max(
                                pos2(name_x, rect.center().y + 1.0),
                                pos2(name_x + name_w - 16.0, rect.bottom() - 8.0),
                            );
                            let name_color = if e.enabled { p.text } else { p.muted };
                            let mut name_rect = top;
                            if e.file_missing {
                                let used = widgets::paint_badge(
                                    ui,
                                    Rect::from_min_max(top.min, top.max),
                                    "File missing",
                                    p.danger,
                                );
                                name_rect.min.x += used + 8.0;
                            }
                            widgets::text_in(ui, name_rect, &e.name, semibold(14.5), name_color);
                            let file_line = if !e.file.is_empty() {
                                e.file.as_str()
                            } else if e.command.trim().trim_matches('"').trim().is_empty() {
                                "The entry has no command"
                            } else {
                                e.command.as_str()
                            };
                            let cut = widgets::text_in(
                                ui,
                                bottom,
                                file_line,
                                regular(12.5),
                                if e.file_missing { p.danger } else { p.faint },
                            );
                            if resp.hovered() && (cut || e.command != e.file) {
                                resp.clone()
                                    .on_hover_text(format!("Command:\n{}", e.command));
                            }
                            let mut x = name_x + name_w;
                            if publisher_w > 0.0 {
                                let r = Rect::from_min_max(
                                    pos2(x, rect.top()),
                                    pos2(x + publisher_w - 12.0, rect.bottom()),
                                );
                                let (text, color) = if e.publisher.is_empty() {
                                    ("Unknown", p.faint)
                                } else {
                                    (e.publisher.as_str(), p.muted)
                                };
                                widgets::text_in(ui, r, text, regular(13.5), color);
                                x += publisher_w;
                            }
                            let r = Rect::from_min_max(
                                pos2(x, rect.top()),
                                pos2(x + location_w - 12.0, rect.bottom()),
                            );
                            widgets::text_in(ui, r, &e.location, regular(13.0), p.muted);
                            // Delete
                            let mut child = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(Rect::from_center_size(
                                        pos2(rect.right() - 30.0, rect.center().y),
                                        vec2(32.0, 32.0),
                                    ))
                                    .id_salt(("del", &e.id)),
                            );
                            if widgets::icon_button(
                                &mut child,
                                Icon::DELETE,
                                "Delete this startup entry",
                            )
                            .clicked()
                            {
                                delete = Some(e.id.clone());
                            }
                        }
                    });
            });

        if let Some((id, on)) = toggle {
            self.startup_toggle(ui.ctx(), &id, on);
        }
        if let Some(id) = delete {
            if let Some(e) = self.startup.iter().find(|e| e.id == id) {
                let what = match &e.origin {
                    Origin::Value { key, name } => {
                        format!("Delete the value \"{name}\" from {}", key.display())
                    }
                    Origin::File { path } => format!("Move {} to the Recycle Bin", path.display()),
                };
                let mut lines = vec![what];
                if matches!(e.origin, Origin::Value { .. }) {
                    lines.push(
                        "A registry backup is saved first (see History → Open backups folder)"
                            .into(),
                    );
                }
                lines.push(format!("{} itself stays installed", e.name));
                self.confirm = Some(Confirm {
                    title: format!("Delete the startup entry \"{}\"?", e.name),
                    intro:
                        "To only stop it from starting, switch it off instead. Deleting does this:"
                            .into(),
                    lines,
                    button: "Delete entry".into(),
                    action: ConfirmAction::DeleteStartup(id),
                });
            }
        }
    }

    fn startup_toggle(&mut self, ctx: &egui::Context, id: &str, on: bool) {
        let Some(i) = self.startup.iter().position(|e| e.id == id) else {
            return;
        };
        if self.demo {
            self.startup[i].enabled = on;
            return;
        }
        match startup::set_enabled(&self.startup[i], on) {
            Ok(()) => {
                self.startup[i].enabled = on;
                let name = self.startup[i].name.clone();
                self.toast(
                    format!("{name} is now switched {}.", if on { "on" } else { "off" }),
                    false,
                );
            }
            Err(e) => {
                let hint = if self.startup[i].all_users && !self.elevated {
                    " Entries for all users need administrator rights."
                } else {
                    ""
                };
                self.toast(format!("{e}{hint}"), true);
            }
        }
        let _ = ctx;
    }

    pub(super) fn startup_delete(&mut self, ctx: &egui::Context, id: &str) {
        let Some(i) = self.startup.iter().position(|e| e.id == id) else {
            return;
        };
        if self.demo {
            self.startup.remove(i);
            self.toast(
                "Demo mode: the entry was only removed from this list.",
                false,
            );
            return;
        }
        let entry = self.startup[i].clone();
        // Back up the Run key before touching it.
        if let Origin::Value { key, .. } = &entry.origin {
            let backed_up = BackupSet::create(&self.env, &format!("startup {}", entry.name))
                .and_then(|mut set| set.export_key(key));
            if let Err(e) = backed_up {
                self.toast(format!("Not deleted, because the backup failed: {e}"), true);
                return;
            }
        }
        match startup::delete(&self.env, &entry) {
            Ok(()) => {
                self.startup.remove(i);
                self.toast(
                    format!("Deleted the startup entry \"{}\".", entry.name),
                    false,
                );
            }
            Err(e) => self.toast(e, true),
        }
        self.reload_startup(ctx);
    }

    // ----------------------------------------------------------------------------------
    // Broken entries
    // ----------------------------------------------------------------------------------

    pub(super) fn broken_ui(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let needle = self.search.trim().to_lowercase();
        let visible: Vec<crate::programs::Broken> = self
            .broken
            .iter()
            .filter(|b| needle.is_empty() || b.program.name.to_lowercase().contains(&needle))
            .cloned()
            .collect();
        Self::page_header(
            ui,
            "Broken entries",
            &format!(
                "{} entries in the installed programs list point to things that no longer exist",
                self.broken.len()
            ),
            |_| {},
        );
        ui.label(
            RichText::new("These programs were probably deleted by hand or only half uninstalled. You can remove just the dead entry, or let UnForge look for what else was left behind.")
                .color(p.muted),
        );
        ui.add_space(4.0);
        if visible.is_empty() {
            if self.programs_loading {
                widgets::busy_state(ui, "Checking installed programs", "");
            } else if !needle.is_empty() {
                widgets::empty_state(
                    ui,
                    Icon::SEARCH,
                    p.muted,
                    "No matches",
                    "No broken entry matches your search.",
                );
            } else {
                widgets::empty_state(
                    ui,
                    Icon::DONE,
                    p.accent,
                    "No broken entries",
                    "Every program in the list still has its files and its uninstaller.",
                );
            }
            return;
        }
        let mut remove: Option<String> = None;
        let mut forced: Option<String> = None;
        let mut regedit: Option<String> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            for b in &visible {
                widgets::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
                        widgets::program_icon(ui, rect, &b.program.name, self.icons.get(&b.program.id));
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&b.program.name).font(semibold(15.5)));
                                ui.label(RichText::new(&b.program.version).color(p.muted));
                                if !b.program.publisher.is_empty() {
                                    ui.label(RichText::new(format!("· {}", b.program.publisher)).color(p.muted));
                                }
                            });
                            for reason in &b.reasons {
                                ui.horizontal_top(|ui| {
                                    ui.label(RichText::new(Icon::WARNING.glyph()).color(p.warn));
                                    ui.add(egui::Label::new(RichText::new(reason).color(p.text)).wrap());
                                });
                            }
                            if let Some(k) = b.program.reg_keys.first() {
                                ui.add(egui::Label::new(RichText::new(k.display()).size(12.0).color(p.faint)).truncate());
                            }
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                if widgets::danger_button(ui, "Remove entry", true)
                                    .on_hover_text("Deletes only this dead entry from the list, after a registry backup.")
                                    .clicked()
                                {
                                    remove = Some(b.program.id.clone());
                                }
                                if widgets::ghost_button(ui, &Icon::BROOM.with("Find leftovers"))
                                    .on_hover_text("Forced uninstall: scan for files and registry entries this program left behind.")
                                    .clicked()
                                {
                                    forced = Some(b.program.id.clone());
                                }
                                if widgets::ghost_button(ui, "Open in Registry Editor").clicked() {
                                    regedit = b.program.reg_keys.first().map(|k| k.display());
                                }
                            });
                        });
                    });
                });
            }
        });
        if let Some(id) = forced {
            self.start_wizard(&[id], true);
        }
        if let Some(key) = regedit {
            if let Err(e) = sys::open_regedit(&key) {
                self.toast(e, !self.demo);
            }
        }
        if let Some(id) = remove {
            if let Some(b) = self.broken.iter().find(|b| b.program.id == id) {
                let mut lines: Vec<String> = b
                    .program
                    .reg_keys
                    .iter()
                    .map(|k| format!("Delete {}", k.display()))
                    .collect();
                lines.push(format!(
                    "A backup is saved first in {}",
                    self.env.backups_dir().display()
                ));
                lines.push("No files are touched".into());
                self.confirm = Some(Confirm {
                    title: format!("Remove the entry of {}?", b.program.name),
                    intro: "The program disappears from the installed programs list. Exactly this will happen:".into(),
                    lines,
                    button: "Remove entry".into(),
                    action: ConfirmAction::RemoveBroken(id),
                });
            }
        }
    }

    pub(super) fn broken_remove(&mut self, ctx: &egui::Context, id: &str) {
        let Some(i) = self.broken.iter().position(|b| b.program.id == id) else {
            return;
        };
        if self.demo {
            let b = self.broken.remove(i);
            self.programs.retain(|p| p.id != b.program.id);
            self.toast(
                "Demo mode: the entry was only removed from this list.",
                false,
            );
            return;
        }
        let program = self.broken[i].program.clone();
        let (tx, env, c) = (self.tx.clone(), self.env.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = (|| -> Result<BackupSet, String> {
                let mut set = BackupSet::create(&env, &format!("entry {}", program.name))?;
                for key in &program.reg_keys {
                    if reg::exists(key) {
                        set.export_key(key)?;
                        reg::delete_key(key)?;
                    }
                }
                Ok(set)
            })();
            let msg = match result {
                Ok(set) => {
                    let entry = backup::HistoryEntry {
                        time: sys::timestamp(),
                        programs: vec![program.name.clone()],
                        forced: true,
                        removed: set.files.len(),
                        backup_dir: Some(set.dir.to_string_lossy().into_owned()),
                        registry_keys_backed_up: set.files.len(),
                        details: set
                            .files
                            .iter()
                            .map(|f| format!("Removed broken entry: {}", f.key))
                            .collect(),
                        ..Default::default()
                    };
                    let _ = backup::append_history(&env, entry);
                    Msg::Toast(
                        format!(
                            "Removed the entry of {}. A backup is in History.",
                            program.name
                        ),
                        false,
                    )
                }
                Err(e) => Msg::Toast(format!("The entry was not removed: {e}"), true),
            };
            let _ = tx.send(msg);
            let _ = tx.send(Msg::Reload);
            c.request_repaint();
        });
    }

    // ----------------------------------------------------------------------------------
    // History
    // ----------------------------------------------------------------------------------

    pub(super) fn history_ui(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let needle = self.search.trim().to_lowercase();
        let freed: u64 = self.history.iter().map(|h| h.bytes_freed).sum();
        let mut open_backups = false;
        Self::page_header(
            ui,
            "History",
            &format!(
                "{} past uninstalls · {} freed in total",
                self.history.len(),
                fmt_size(freed)
            ),
            |ui| {
                if widgets::ghost_button(ui, &Icon::FOLDER_OPEN.with("Open backups folder"))
                    .clicked()
                {
                    open_backups = true;
                }
            },
        );
        if open_backups {
            let dir = self.env.backups_dir();
            if self.demo {
                self.toast("Demo mode: folders are not opened.", false);
            } else if !dir.exists() {
                self.toast("There are no backups yet.", false);
            } else if let Err(e) = sys::open_path(&dir.to_string_lossy()) {
                self.toast(e, true);
            }
        }
        let visible: Vec<usize> = (0..self.history.len())
            .filter(|i| {
                needle.is_empty()
                    || self.history[*i]
                        .programs
                        .iter()
                        .any(|n| n.to_lowercase().contains(&needle))
            })
            .collect();
        if visible.is_empty() {
            if needle.is_empty() {
                widgets::empty_state(
                    ui,
                    Icon::HISTORY,
                    p.muted,
                    "No uninstalls yet",
                    "Every program you remove with UnForge is logged here, together with a registry backup you can restore.",
                );
            } else {
                widgets::empty_state(
                    ui,
                    Icon::SEARCH,
                    p.muted,
                    "No matches",
                    "No past uninstall matches your search.",
                );
            }
            return;
        }
        let mut restore: Option<String> = None;
        let mut open: Option<String> = None;
        let mut toggle: Option<usize> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            for i in visible {
                let h = &self.history[i];
                let expanded = self.history_open == Some(i);
                widgets::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.horizontal(|ui| {
                                ui.add(egui::Label::new(RichText::new(h.programs.join(", ")).font(semibold(15.5))).truncate());
                                if h.forced {
                                    widgets::badge(ui, "Forced", p.warn);
                                }
                                if h.failed > 0 {
                                    widgets::badge(ui, &format!("{} not removed", h.failed), p.danger);
                                }
                            });
                            ui.label(
                                RichText::new(format!(
                                    "{} · {} items removed · {} freed · {} registry keys backed up",
                                    h.time,
                                    h.removed,
                                    fmt_size(h.bytes_freed),
                                    h.registry_keys_backed_up
                                ))
                                .color(p.muted),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let label = if expanded { "Hide details" } else { "Details" };
                            if !h.details.is_empty() && widgets::ghost_button(ui, label).clicked() {
                                toggle = Some(i);
                            }
                            if let Some(dir) = &h.backup_dir {
                                if widgets::ghost_button(ui, &Icon::FOLDER_OPEN.with("Open backup folder")).clicked() {
                                    open = Some(dir.clone());
                                }
                                if h.registry_keys_backed_up > 0
                                    && widgets::ghost_button(ui, &Icon::UNDO.with("Restore registry backup"))
                                        .on_hover_text("Puts the deleted registry keys back. Deleted files are not restored by this.")
                                        .clicked()
                                {
                                    restore = Some(dir.clone());
                                }
                            }
                        });
                    });
                    if expanded {
                        ui.add_space(4.0);
                        widgets::divider(ui);
                        ui.add_space(4.0);
                        for line in h.details.iter().take(400) {
                            let color = if line.starts_with("Not removed") || line.contains("did not run") { p.warn } else { p.muted };
                            ui.add(egui::Label::new(RichText::new(line).size(12.5).color(color)).wrap());
                        }
                        if h.details.len() > 400 {
                            ui.label(RichText::new(format!("…and {} more", h.details.len() - 400)).color(p.faint));
                        }
                    }
                });
            }
        });
        if let Some(i) = toggle {
            self.history_open = if self.history_open == Some(i) {
                None
            } else {
                Some(i)
            };
        }
        if let Some(dir) = open {
            if self.demo {
                self.toast("Demo mode: folders are not opened.", false);
            } else if !std::path::Path::new(&dir).exists() {
                self.toast("That backup folder no longer exists.", true);
            } else if let Err(e) = sys::open_path(&dir) {
                self.toast(e, true);
            }
        }
        if let Some(dir) = restore {
            let lines = match backup::read_manifest(std::path::Path::new(&dir)) {
                Ok(files) => files.iter().map(|f| format!("Restore {}", f.key)).collect(),
                Err(_) if self.demo => {
                    vec!["Restore the registry keys that were deleted in this run".to_string()]
                }
                Err(e) => {
                    self.toast(e, true);
                    return;
                }
            };
            self.confirm = Some(Confirm {
                title: "Restore this registry backup?".into(),
                intro: "The saved registry keys are written back. Files that were deleted are not restored. Exactly this will happen:".into(),
                lines,
                button: "Restore".into(),
                action: ConfirmAction::RestoreBackup(dir),
            });
        }
    }

    pub(super) fn history_restore(&mut self, ctx: &egui::Context, dir: String) {
        if self.demo {
            self.toast("Demo mode: nothing was restored.", false);
            return;
        }
        let (tx, c) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let msg = match backup::restore(std::path::Path::new(&dir)) {
                Ok(n) => Msg::Toast(
                    format!("Restored {n} registry keys from the backup."),
                    false,
                ),
                Err(e) => Msg::Toast(format!("Restore failed: {e}"), true),
            };
            let _ = tx.send(msg);
            let _ = tx.send(Msg::Reload);
            c.request_repaint();
        });
    }

    // ----------------------------------------------------------------------------------
    // Settings
    // ----------------------------------------------------------------------------------

    pub(super) fn settings_ui(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        Self::page_header(ui, "Settings", "Saved automatically", |_| {});
        let before = self.settings.clone();
        let mut open_data = false;
        let mut about = false;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(820.0);
            ui.spacing_mut().item_spacing.y = 12.0;

            let row = |ui: &mut Ui, title: &str, text: &str, control: &mut dyn FnMut(&mut Ui)| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 330.0).max(200.0));
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(RichText::new(title).font(regular(14.5)));
                        ui.add(egui::Label::new(RichText::new(text).size(12.5).color(p.muted)).wrap());
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| control(ui));
                });
            };

            widgets::card(ui, |ui| {
                widgets::section(ui, "Appearance");
                ui.add_space(2.0);
                let mut theme_choice = self.settings.theme;
                row(ui, "Theme", "\"System\" follows the Windows light or dark setting.", &mut |ui| {
                    let options = [ThemeChoice::Dark, ThemeChoice::Light, ThemeChoice::System];
                    let current = options.iter().position(|t| *t == theme_choice).unwrap_or(0);
                    if let Some(i) = widgets::segmented(ui, &["Dark", "Light", "System"], current) {
                        theme_choice = options[i];
                    }
                });
                self.settings.theme = theme_choice;
            });

            widgets::card(ui, |ui| {
                widgets::section(ui, "Uninstalling");
                ui.add_space(2.0);
                let elevated = self.elevated;
                let mut restore = self.settings.restore_point;
                let note = if elevated {
                    "Lets you roll Windows back if an uninstall goes wrong. Windows makes at most one per day."
                } else {
                    "Lets you roll Windows back if an uninstall goes wrong. Only works when UnForge runs as administrator."
                };
                row(ui, "Create a System Restore point first", note, &mut |ui| {
                    if widgets::toggle(ui, restore, true).clicked() {
                        restore = !restore;
                    }
                });
                self.settings.restore_point = restore;
                widgets::divider(ui);
                let mut quiet = self.settings.prefer_quiet;
                row(
                    ui,
                    "Uninstall silently where possible",
                    "Skips the uninstaller's questions for programs that support it. You can still change this per uninstall.",
                    &mut |ui| {
                        if widgets::toggle(ui, quiet, true).clicked() {
                            quiet = !quiet;
                        }
                    },
                );
                self.settings.prefer_quiet = quiet;
                widgets::divider(ui);
                let mut recycle = self.settings.recycle;
                row(
                    ui,
                    "Leftover files",
                    "The Recycle Bin lets you get files back. Permanent deletion frees the space at once.",
                    &mut |ui| {
                        if let Some(i) = widgets::segmented(ui, &["Recycle Bin", "Delete permanently"], if recycle { 0 } else { 1 }) {
                            recycle = i == 0;
                        }
                    },
                );
                self.settings.recycle = recycle;
            });

            widgets::card(ui, |ui| {
                widgets::section(ui, "Leftover scan");
                ui.add_space(2.0);
                let mut depth = self.settings.depth;
                row(ui, "Default depth", depth.describe(), &mut |ui| {
                    let labels: Vec<&str> = Depth::ALL.iter().map(|d| d.label()).collect();
                    let current = Depth::ALL.iter().position(|d| *d == depth).unwrap_or(1);
                    if let Some(i) = widgets::segmented(ui, &labels, current) {
                        depth = Depth::ALL[i];
                    }
                });
                self.settings.depth = depth;
                ui.label(
                    RichText::new("Whatever the depth: Windows folders, shared folders, and folders that still hold other installed programs are never offered for deletion.")
                        .size(12.5)
                        .color(p.faint),
                );
            });

            widgets::card(ui, |ui| {
                widgets::section(ui, "Program list");
                ui.add_space(2.0);
                let mut show = self.settings.show_system;
                row(
                    ui,
                    "Show system components and updates",
                    "Runtimes, drivers and updates that Windows normally hides. Remove them only if you know what they are.",
                    &mut |ui| {
                        if widgets::toggle(ui, show, true).clicked() {
                            show = !show;
                        }
                    },
                );
                self.settings.show_system = show;
            });

            widgets::card(ui, |ui| {
                widgets::section(ui, "Data and about");
                ui.add_space(2.0);
                row(
                    ui,
                    "Settings, history and backups",
                    &self.env.app_dir.to_string_lossy(),
                    &mut |ui| {
                        if widgets::ghost_button(ui, &Icon::FOLDER_OPEN.with("Open folder")).clicked() {
                            open_data = true;
                        }
                    },
                );
                widgets::divider(ui);
                row(
                    ui,
                    &format!("UnForge {}", env!("CARGO_PKG_VERSION")),
                    "Developed by Zheer Khalid · zheer.dev",
                    &mut |ui| {
                        if widgets::ghost_button(ui, &Icon::INFO.with("About")).clicked() {
                            about = true;
                        }
                    },
                );
            });
            ui.add_space(8.0);
        });

        if about {
            self.about_open = true;
        }
        if open_data {
            if self.demo {
                self.toast("Demo mode: folders are not opened.", false);
            } else {
                let _ = std::fs::create_dir_all(&self.env.app_dir);
                if let Err(e) = sys::open_path(&self.env.app_dir.to_string_lossy()) {
                    self.toast(e, true);
                }
            }
        }
        if self.settings != before {
            theme::apply_choice(ui.ctx(), self.settings.theme);
            if !self.demo {
                if let Err(e) = self.settings.save(&self.env) {
                    self.toast(e, true);
                }
            }
        }
    }
}
