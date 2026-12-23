//! The uninstall wizard: Prepare → Uninstall → Scan → Review → Finish.
//! One panel that walks through the steps; the slow parts run on worker threads.

use super::app::{App, Confirm, ConfirmAction, Msg};
use super::theme::{pal, regular, semibold, Icon, Palette};
use super::widgets;
use crate::backup::{self, BackupSet};
use crate::flow::{self, UninstallReport};
use crate::matcher::{Confidence, Depth, Guard, Other};
use crate::model::Program;
use crate::parse::{plan_uninstall, quiet_kind, QuietKind};
use crate::remove::{self, Outcome, Summary};
use crate::scan::{self, Action, Group, Leftover, ScanTarget};
use crate::settings::Settings;
use crate::util::fmt_size;
use crate::{demo, programs, sys};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, CornerRadius, Frame, Layout, Margin, Rect, RichText, Sense,
    Stroke, Ui,
};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Prepare,
    Running,
    Check,
    Scanning,
    Review,
    Removing,
    Done,
}

pub enum WizMsg {
    Status(String),
    Note(String),
    RestorePoint(Result<String, String>),
    ProgramStart(usize),
    Report(UninstallReport),
    UninstallsDone(Option<BackupSet>),
    /// What was found, and the programs that stay (the delete check uses them).
    ScanDone(Vec<Leftover>, Vec<Other>),
    ScanCancelled,
    RemoveProgress(usize, usize, String),
    RemoveDone(Summary, Option<BackupSet>),
}

pub struct Wizard {
    pub items: Vec<Program>,
    pub forced: bool,
    /// Forced uninstall of a folder that has no entry in the program list.
    pub folder_target: Option<ScanTarget>,
    pub step: Step,
    pub quiet: bool,
    pub restore_point: bool,
    pub depth: Depth,
    pub recycle: bool,
    pub elevated: bool,
    pub status: String,
    pub notes: Vec<String>,
    pub current: usize,
    pub restore_note: Option<Result<String, String>>,
    pub reports: Vec<UninstallReport>,
    /// Per program: include it in the leftover scan.
    pub include: Vec<bool>,
    pub leftovers: Vec<Leftover>,
    pub checked: Vec<bool>,
    pub collapsed: HashSet<Group>,
    pub scan_cancelled: bool,
    pub progress: (usize, usize),
    pub summary: Option<Summary>,
    pub backup: Option<BackupSet>,
    pub others: Vec<Other>,
    /// What was already removed when the rest is tried again.
    pub earlier: Option<Summary>,
    pub cancel: Arc<AtomicBool>,
    pub stop_wait: Arc<AtomicBool>,
    pub simulated: bool,
    /// Programs that are running right now from an install folder:
    /// `(install folder, program)`.
    pub running: Vec<(String, sys::Running)>,
}

enum Act {
    None,
    Close,
    Begin,
    StopWaiting,
    ScanNow,
    FinishWithoutDeleting,
    CancelJob,
    Rescan,
    AskDelete,
    OpenBackup,
    RetryFailed,
    CloseRunning,
    CheckRunning,
    OpenLeftover(usize),
}

impl Wizard {
    pub fn new(items: Vec<Program>, forced: bool, settings: &Settings, elevated: bool) -> Self {
        let quiet_possible = items.iter().any(|p| quiet_kind(p) != QuietKind::None);
        Wizard {
            include: vec![true; items.len()],
            items,
            forced,
            folder_target: None,
            step: Step::Prepare,
            quiet: settings.prefer_quiet && quiet_possible,
            restore_point: settings.restore_point && elevated,
            depth: settings.depth,
            recycle: settings.recycle,
            elevated,
            status: String::new(),
            notes: Vec::new(),
            current: 0,
            restore_note: None,
            reports: Vec::new(),
            leftovers: Vec::new(),
            checked: Vec::new(),
            collapsed: HashSet::new(),
            scan_cancelled: false,
            progress: (0, 0),
            summary: None,
            backup: None,
            others: Vec::new(),
            earlier: None,
            cancel: Arc::new(AtomicBool::new(false)),
            stop_wait: Arc::new(AtomicBool::new(false)),
            simulated: false,
            running: Vec::new(),
        }
    }

    /// The install folders of what is being removed, as far as they may be
    /// treated as the program's own (never a shared or system folder, never a
    /// folder that also holds a program that stays).
    fn own_folders(&self, guard: &Guard) -> Vec<String> {
        let mut dirs: Vec<String> = Vec::new();
        let raw = self
            .items
            .iter()
            .map(|p| sys::expand_env(&p.install_location))
            .chain(
                self.folder_target
                    .iter()
                    .map(|t| t.install_location.clone()),
            );
        for dir in raw {
            if let Some(dir) = guard.usable_install_dir(&dir) {
                if !dirs.iter().any(|d| d.eq_ignore_ascii_case(&dir)) {
                    dirs.push(dir);
                }
            }
        }
        dirs
    }

    /// Looks for programs that are running from the install folders.
    pub fn check_running(&mut self, guard: &Guard) {
        self.running.clear();
        for dir in self.own_folders(guard) {
            for r in sys::running_in(&dir) {
                if !self.running.iter().any(|(_, x)| x.pid == r.pid) {
                    self.running.push((dir.clone(), r));
                }
            }
        }
    }

    /// Demo mode: pretend the program is open.
    pub fn demo_running(&mut self) {
        self.running = ["PhotoStudio.exe", "PhotoStudioHelper.exe"]
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let dir = "C:\\Program Files\\Photo Studio".to_string();
                let running = sys::Running {
                    pid: 4000 + i as u32,
                    name: name.to_string(),
                    path: format!("{dir}\\{name}"),
                };
                (dir, running)
            })
            .collect();
    }

    /// "A.exe and B.exe are", "A.exe is", "A.exe, B.exe and 3 more are".
    fn running_names(&self) -> String {
        let mut names: Vec<&str> = Vec::new();
        for (_, r) in &self.running {
            if !names.iter().any(|n| n.eq_ignore_ascii_case(&r.name)) {
                names.push(&r.name);
            }
        }
        match names.len() {
            0 => String::new(),
            1 => format!("{} is", names[0]),
            2 => format!("{} and {} are", names[0], names[1]),
            n if n <= 4 => format!("{} and {} are", names[..n - 1].join(", "), names[n - 1]),
            n => format!("{} and {} more are", names[..3].join(", "), n - 3),
        }
    }

    pub fn new_for_folder(target: ScanTarget, settings: &Settings, elevated: bool) -> Self {
        let mut w = Wizard::new(Vec::new(), true, settings, elevated);
        w.folder_target = Some(target);
        w
    }

    /// The wizard may be closed (no job is running).
    pub fn can_close(&self) -> bool {
        matches!(
            self.step,
            Step::Prepare | Step::Check | Step::Review | Step::Done
        )
    }

    /// Esc only closes the wizard where nothing is lost by it.
    pub fn esc_closes(&self) -> bool {
        matches!(self.step, Step::Prepare | Step::Done)
    }

    fn names(&self) -> Vec<String> {
        match &self.folder_target {
            Some(t) => vec![t.name.clone()],
            None => self.items.iter().map(|p| p.name.clone()).collect(),
        }
    }

    fn label(&self) -> String {
        let names = self.names();
        match names.len() {
            0 => "program".into(),
            1 => names[0].clone(),
            n => format!("{n} programs"),
        }
    }

    fn set_leftovers(&mut self, found: Vec<Leftover>) {
        self.checked = found
            .iter()
            .map(|l| l.confidence == Confidence::High)
            .collect();
        self.leftovers = found;
        self.collapsed.clear();
        self.step = Step::Review;
    }

    fn selected(&self) -> Vec<Leftover> {
        self.leftovers
            .iter()
            .zip(&self.checked)
            .filter(|(_, c)| **c)
            .map(|(l, _)| l.clone())
            .collect()
    }

    /// Ticks exactly what was chosen but not removed, for another try.
    fn keep_only_unfinished(&mut self) {
        let Some(mut done) = self.summary.take() else {
            return;
        };
        done.outcomes.retain(|o| o.error.is_none());
        for (l, checked) in self.leftovers.iter().zip(self.checked.iter_mut()) {
            *checked &= !done
                .outcomes
                .iter()
                .any(|o| o.group == l.group && o.display == l.display);
        }
        done.cancelled = false;
        self.earlier = Some(done);
    }

    /// Demo mode: invented leftovers, adapted to the program's name.
    pub fn demo_review(&mut self) {
        self.simulated = true;
        let name = self.label();
        let publisher = self
            .items
            .first()
            .map(|p| p.publisher.clone())
            .unwrap_or_default();
        self.reports = self
            .items
            .iter()
            .map(|p| UninstallReport {
                program: p.name.clone(),
                command: plan_uninstall(p, self.quiet).map(|l| l.display()),
                exit_code: Some(0),
                ..Default::default()
            })
            .collect();
        let swap = |s: &str| {
            let s = s
                .replace("Photo Studio", &name)
                .replace("PhotoStudio", &name.replace(' ', ""));
            if publisher.is_empty() {
                s
            } else {
                s.replace("Northwind Labs", &publisher)
            }
        };
        let found: Vec<Leftover> = demo::leftovers()
            .into_iter()
            .filter(|l| self.depth.includes(l.confidence))
            .map(|mut l| {
                l.display = swap(&l.display);
                l.reason = swap(&l.reason);
                l.program = name.clone();
                l
            })
            .collect();
        self.set_leftovers(found);
    }

    /// Demo mode: pretend the ticked leftovers were removed.
    pub fn demo_finish(&mut self) {
        let outcomes: Vec<Outcome> = self
            .selected()
            .into_iter()
            .map(|l| Outcome {
                group: l.group,
                display: l.display,
                size: l.size,
                error: None,
            })
            .collect();
        let bytes_freed = outcomes.iter().map(|o| o.size).sum();
        let summary = Summary {
            outcomes,
            bytes_freed,
            cancelled: false,
        };
        self.summary = Some(match self.earlier.take() {
            Some(earlier) => joined(earlier, summary),
            None => summary,
        });
        self.step = Step::Done;
    }

    /// Demo mode: one folder was still in use.
    pub fn demo_failed(&mut self) {
        self.demo_finish();
        if let Some(s) = self.summary.as_mut() {
            if let Some(o) = s.outcomes.first_mut() {
                s.bytes_freed -= o.size;
                o.error =
                    Some("It is in use by another program. In use by Photo Studio Helper.".into());
            }
        }
    }
}

/// The result of two tries, as one.
fn joined(mut earlier: Summary, later: Summary) -> Summary {
    earlier.outcomes.extend(later.outcomes);
    earlier.bytes_freed += later.bytes_freed;
    earlier.cancelled = later.cancelled;
    earlier
}

fn clean(r: &UninstallReport) -> bool {
    r.error.is_none() && !r.still_installed && !r.stopped_waiting
}

fn group_icon(g: Group) -> Icon {
    match g {
        Group::Files => Icon::FOLDER,
        Group::Shortcuts => Icon::LINK,
        Group::Registry => Icon::REGISTRY,
        Group::Services => Icon::SERVICE,
        Group::Tasks => Icon::CLOCK,
    }
}

impl App {
    /// The denylist plus the folders of the programs that stay installed.
    fn wizard_guard(&self, w: &Wizard) -> Guard {
        Guard::new(
            self.env.rules.clone(),
            scan::others_from(&self.programs, &w.items)
                .into_iter()
                .map(|o| o.install_dir),
        )
    }

    /// Notes which programs are running from the install folders (shown on
    /// the Prepare step).
    pub(super) fn wizard_check_running(&self, w: &mut Wizard) {
        if self.demo {
            return;
        }
        let guard = self.wizard_guard(w);
        w.check_running(&guard);
    }

    /// Ends the programs found by [`Self::wizard_check_running`], then looks again.
    fn wizard_close_running(&mut self) {
        let Some(mut w) = self.wizard.take() else {
            return;
        };
        if self.demo {
            w.running.clear();
            self.toast("Demo mode: nothing was really closed.", false);
        } else {
            let wanted = w.running.len();
            let mut closed = 0;
            for (dir, r) in &w.running {
                closed += sys::close_running(dir, std::slice::from_ref(r));
            }
            self.wizard_check_running(&mut w);
            if w.running.is_empty() {
                self.toast(format!("Closed {closed} running programs."), false);
            } else {
                self.toast(
                    format!(
                        "{} of {wanted} could not be closed. Close them yourself, or run UnForge as administrator.",
                        w.running.len()
                    ),
                    true,
                );
            }
        }
        self.wizard = Some(w);
    }

    /// Closed after the uninstallers ran but before the review was finished:
    /// the run still belongs in the history.
    pub(super) fn record_unfinished(&mut self) {
        let Some(w) = self.wizard.as_mut() else {
            return;
        };
        if self.demo || w.reports.is_empty() || matches!(w.step, Step::Removing | Step::Done) {
            return;
        }
        let entry = flow::history_entry(
            &w.names(),
            w.forced,
            &w.reports,
            &Summary::default(),
            &w.backup,
        );
        w.reports.clear(); // never twice
        if let Err(e) = backup::append_history(&self.env, entry) {
            self.toast(e, true);
        }
    }

    pub(super) fn close_wizard(&mut self, ctx: &egui::Context) {
        self.record_unfinished();
        if let Some(w) = self.wizard.take() {
            w.cancel.store(true, Ordering::SeqCst);
            if self.demo && w.step == Step::Done {
                // Make the demo feel real: the "removed" programs leave the list.
                let gone: HashSet<&str> = w.items.iter().map(|p| p.id.as_str()).collect();
                self.programs.retain(|p| !gone.contains(p.id.as_str()));
                self.store.retain(|p| !gone.contains(p.id.as_str()));
            }
        }
        self.checked.clear();
        if !self.demo {
            self.refresh_all(ctx);
        }
    }

    pub(super) fn wizard_message(&mut self, ctx: &egui::Context, msg: WizMsg) {
        let Some(w) = self.wizard.as_mut() else {
            return;
        };
        match msg {
            WizMsg::Status(s) => w.status = s,
            WizMsg::Note(s) => w.notes.push(s),
            WizMsg::RestorePoint(r) => w.restore_note = Some(r),
            WizMsg::ProgramStart(i) => {
                w.current = i;
                w.status.clear();
            }
            WizMsg::Report(r) => w.reports.push(r),
            WizMsg::UninstallsDone(backup) => {
                w.backup = backup;
                w.include = w
                    .items
                    .iter()
                    .enumerate()
                    .map(|(i, _)| w.reports.get(i).map(clean).unwrap_or(false))
                    .collect();
                if w.forced {
                    w.include = vec![true; w.items.len()];
                }
                if w.forced || w.include.iter().all(|b| *b) {
                    self.wizard_scan(ctx);
                } else {
                    w.step = Step::Check;
                }
            }
            WizMsg::ScanDone(found, others) => {
                w.others = others;
                w.set_leftovers(found);
            }
            WizMsg::ScanCancelled => {
                w.scan_cancelled = true;
                w.set_leftovers(Vec::new());
            }
            WizMsg::RemoveProgress(i, n, s) => {
                w.progress = (i, n);
                w.status = s;
            }
            WizMsg::RemoveDone(summary, backup) => {
                w.summary = Some(match w.earlier.take() {
                    Some(earlier) => joined(earlier, summary),
                    None => summary,
                });
                w.backup = backup;
                w.step = Step::Done;
                self.refresh_all(ctx);
            }
        }
    }

    /// Prepare → run the uninstallers (or go straight to the scan when forced).
    fn wizard_begin(&mut self, ctx: &egui::Context) {
        let Some(w) = self.wizard.as_mut() else {
            return;
        };
        if self.demo {
            w.demo_review();
            return;
        }
        w.step = Step::Running;
        w.status = "Getting ready…".into();
        let (items, forced, quiet) = (w.items.clone(), w.forced, w.quiet);
        let restore = w.restore_point && self.elevated;
        let (stop, cancel, label) = (w.stop_wait.clone(), w.cancel.clone(), w.label());
        let (tx, env, c) = (self.tx.clone(), self.env.clone(), ctx.clone());
        std::thread::spawn(move || {
            let send = |m: WizMsg| {
                let _ = tx.send(Msg::Wizard(m));
                c.request_repaint();
            };
            let mut backup = match BackupSet::create(&env, &label) {
                Ok(b) => Some(b),
                Err(e) => {
                    send(WizMsg::Note(format!(
                        "No backup folder could be created: {e}"
                    )));
                    None
                }
            };
            if restore {
                send(WizMsg::Status(
                    "Creating a System Restore point (this can take a minute)…".into(),
                ));
                send(WizMsg::RestorePoint(backup::create_restore_point(
                    &format!("UnForge: before removing {label}"),
                )));
            }
            if !forced {
                for (i, p) in items.iter().enumerate() {
                    if cancel.load(Ordering::SeqCst) {
                        break;
                    }
                    stop.store(false, Ordering::SeqCst);
                    send(WizMsg::ProgramStart(i));
                    send(WizMsg::Report(flow::uninstall_program(
                        p,
                        quiet,
                        &mut backup,
                        &stop,
                    )));
                }
            }
            send(WizMsg::UninstallsDone(backup));
        });
    }

    /// Starts the leftover scan for the included programs.
    fn wizard_scan(&mut self, ctx: &egui::Context) {
        let Some(w) = self.wizard.as_mut() else {
            return;
        };
        if self.demo {
            w.demo_review();
            return;
        }
        w.step = Step::Scanning;
        w.scan_cancelled = false;
        w.status = "Starting the scan…".into();
        w.cancel = Arc::new(AtomicBool::new(false));
        let mut targets: Vec<ScanTarget> = Vec::new();
        let mut removing: Vec<Program> = Vec::new();
        for (i, p) in w.items.iter().enumerate() {
            if w.include.get(i).copied().unwrap_or(true) {
                targets.push(ScanTarget::from_program(p));
                removing.push(p.clone());
            }
        }
        if let Some(t) = &w.folder_target {
            targets.push(t.clone());
        }
        let (depth, cancel, known) = (w.depth, w.cancel.clone(), self.programs.clone());
        let (tx, env, c) = (self.tx.clone(), self.env.clone(), ctx.clone());
        std::thread::spawn(move || {
            let mut last = std::time::Instant::now();
            let mut progress = |s: &str| {
                // Throttle: the scan reports far more often than a person can read.
                if last.elapsed().as_millis() > 60 {
                    last = std::time::Instant::now();
                    let _ = tx.send(Msg::Wizard(WizMsg::Status(s.to_string())));
                    c.request_repaint();
                }
            };
            // Read the list again: it may have changed since UnForge was opened,
            // and it decides which folders must be left alone.
            let mut list = programs::load(&env);
            if list.is_empty() {
                list = known;
            }
            let others = scan::others_from(&list, &removing);
            let found = flow::scan_all(&env, &targets, &others, depth, &cancel, &mut progress);
            let msg = if cancel.load(Ordering::SeqCst) {
                WizMsg::ScanCancelled
            } else {
                WizMsg::ScanDone(found, others)
            };
            let _ = tx.send(Msg::Wizard(msg));
            c.request_repaint();
        });
    }

    /// Review → delete what is ticked (called after the confirmation dialog).
    pub(super) fn wizard_delete_selected(&mut self, ctx: &egui::Context) {
        let Some(w) = self.wizard.as_mut() else {
            return;
        };
        if self.demo {
            w.demo_finish();
            return;
        }
        let selected = w.selected();
        w.step = Step::Removing;
        w.progress = (0, selected.len());
        w.status.clear();
        w.cancel = Arc::new(AtomicBool::new(false));
        let guard = Guard::new(
            self.env.rules.clone(),
            w.others.iter().map(|o| o.install_dir.clone()),
        );
        let (recycle, cancel, backup, label) =
            (w.recycle, w.cancel.clone(), w.backup.take(), w.label());
        // A second try gets its own history entry, without the uninstallers.
        let reports = match &w.earlier {
            Some(_) => Vec::new(),
            None => w.reports.clone(),
        };
        let (names, forced) = (w.names(), w.forced);
        let (tx, env, c) = (self.tx.clone(), self.env.clone(), ctx.clone());
        std::thread::spawn(move || {
            let mut backup = backup.or_else(|| BackupSet::create(&env, &label).ok());
            let mut progress = |i: usize, n: usize, s: &str| {
                let _ = tx.send(Msg::Wizard(WizMsg::RemoveProgress(i, n, s.to_string())));
                c.request_repaint();
            };
            let summary = remove::remove(
                &selected,
                &guard,
                recycle,
                &mut backup,
                &cancel,
                &mut progress,
            );
            let entry = flow::history_entry(&names, forced, &reports, &summary, &backup);
            if let Err(e) = backup::append_history(&env, entry) {
                let _ = tx.send(Msg::Toast(e, true));
            }
            let _ = tx.send(Msg::Wizard(WizMsg::RemoveDone(summary, backup)));
            c.request_repaint();
        });
    }

    fn wizard_finish_without_deleting(&mut self, ctx: &egui::Context) {
        let Some(w) = self.wizard.as_mut() else {
            return;
        };
        let summary = Summary::default();
        if !self.demo && !w.reports.is_empty() {
            let entry = flow::history_entry(&w.names(), w.forced, &w.reports, &summary, &w.backup);
            if let Err(e) = backup::append_history(&self.env, entry) {
                self.toasts.push(super::app::Toast {
                    text: e,
                    error: true,
                    born: std::time::Instant::now(),
                });
            }
        }
        w.summary = Some(summary);
        w.step = Step::Done;
        if !self.demo {
            self.refresh_all(ctx);
        }
    }

    pub(super) fn wizard_ask_delete(&mut self) {
        let Some(w) = self.wizard.as_ref() else {
            return;
        };
        let selected = w.selected();
        if selected.is_empty() {
            return;
        }
        let count = |g: &[Group]| selected.iter().filter(|l| g.contains(&l.group)).count();
        let files = count(&[Group::Files, Group::Shortcuts]);
        let file_bytes: u64 = selected.iter().map(|l| l.size).sum();
        let registry = count(&[Group::Registry]);
        let services = count(&[Group::Services]);
        let tasks = count(&[Group::Tasks]);
        let mut lines = Vec::new();
        if files > 0 {
            lines.push(if w.recycle {
                format!(
                    "Move {files} files and folders ({}) to the Recycle Bin",
                    fmt_size(file_bytes)
                )
            } else {
                format!(
                    "Permanently delete {files} files and folders ({}). This cannot be undone",
                    fmt_size(file_bytes)
                )
            });
        }
        if registry > 0 {
            lines.push(format!("Delete {registry} registry entries, after saving a backup you can restore from History"));
        }
        if services > 0 {
            lines.push(format!(
                "Stop and remove {services} Windows services (cannot be undone)"
            ));
        }
        if tasks > 0 {
            lines.push(format!("Delete {tasks} scheduled tasks (cannot be undone)"));
        }
        let risky = selected
            .iter()
            .filter(|l| l.confidence != Confidence::High)
            .count();
        if risky > 0 {
            lines.push(format!(
                "{risky} of the selected items are not marked Safe. Make sure they belong to {}",
                w.label()
            ));
        }
        lines.push("The items:".to_string());
        lines.extend(selected.iter().map(|l| l.display.clone()));
        self.confirm = Some(Confirm {
            title: format!("Delete {} leftovers?", selected.len()),
            intro: format!(
                "This removes what {} left behind. Exactly this will happen:",
                w.label()
            ),
            lines,
            button: if w.recycle {
                "Delete leftovers".into()
            } else {
                "Delete permanently".into()
            },
            action: ConfirmAction::DeleteLeftovers,
        });
    }

    pub(super) fn wizard_ui(&mut self, ui: &mut Ui) {
        let Some(mut w) = self.wizard.take() else {
            return;
        };
        let act = self.wizard_draw(ui, &mut w);
        self.wizard = Some(w);
        let ctx = ui.ctx().clone();
        match act {
            Act::None => {}
            Act::Close => self.close_wizard(&ctx),
            Act::Begin => self.wizard_begin(&ctx),
            Act::StopWaiting => {
                if let Some(w) = &self.wizard {
                    w.stop_wait.store(true, Ordering::SeqCst);
                }
            }
            Act::ScanNow | Act::Rescan => self.wizard_scan(&ctx),
            Act::FinishWithoutDeleting => self.wizard_finish_without_deleting(&ctx),
            Act::CancelJob => {
                if let Some(w) = &self.wizard {
                    w.cancel.store(true, Ordering::SeqCst);
                }
            }
            Act::AskDelete => self.wizard_ask_delete(),
            Act::RetryFailed => {
                if let Some(w) = self.wizard.as_mut() {
                    w.keep_only_unfinished();
                }
                self.wizard_delete_selected(&ctx);
            }
            Act::CloseRunning => self.wizard_close_running(),
            Act::CheckRunning => {
                if let Some(mut w) = self.wizard.take() {
                    self.wizard_check_running(&mut w);
                    if w.running.is_empty() && !self.demo {
                        self.toast("Nothing is running from the install folder.", false);
                    }
                    self.wizard = Some(w);
                }
            }
            Act::OpenLeftover(i) => {
                let item = self
                    .wizard
                    .as_ref()
                    .and_then(|w| w.leftovers.get(i).cloned());
                if let Some(l) = item {
                    if self.demo {
                        self.toast("Demo mode: nothing is opened.", false);
                    } else {
                        let result = match &l.action {
                            Action::Path(path) => {
                                let folder = if l.is_dir {
                                    path.clone()
                                } else {
                                    path.parent()
                                        .map(|d| d.to_path_buf())
                                        .unwrap_or_else(|| path.clone())
                                };
                                sys::open_path(&folder.to_string_lossy())
                            }
                            Action::Key(key) | Action::Value(key, _) => {
                                sys::open_regedit(&key.display())
                            }
                            Action::Service(_) | Action::Task(_) => Ok(()),
                        };
                        if let Err(e) = result {
                            self.toast(e, true);
                        }
                    }
                }
            }
            Act::OpenBackup => {
                let dir = self
                    .wizard
                    .as_ref()
                    .and_then(|w| w.backup.as_ref().map(|b| b.dir.clone()));
                if let Some(dir) = dir {
                    if let Err(e) = sys::open_path(&dir.to_string_lossy()) {
                        self.toast(e, true);
                    }
                }
            }
        }
    }

    fn wizard_draw(&self, ui: &mut Ui, w: &mut Wizard) -> Act {
        let p = pal(ui);
        let mut act = Act::None;

        // Title + stepper
        ui.horizontal(|ui| {
            if w.can_close()
                && widgets::icon_button(ui, Icon::BACK, "Back to the list (Esc)").clicked()
            {
                act = Act::Close;
            }
            let title = match (w.forced, w.step) {
                (_, Step::Done) => format!("Finished: {}", w.label()),
                (true, _) => format!("Forced uninstall: {}", w.label()),
                (false, _) => format!("Uninstall {}", w.label()),
            };
            super::bidi::label(ui, &title, 22.0, true, p.text);
        });
        ui.add_space(2.0);
        stepper(ui, &p, w);
        ui.add_space(8.0);

        let step_act = match w.step {
            Step::Prepare => self.draw_prepare(ui, w),
            Step::Running => draw_running(ui, w),
            Step::Check => draw_check(ui, w),
            Step::Scanning => {
                widgets::busy_state(ui, "Looking for leftovers", &w.status);
                let mut a = Act::None;
                ui.add_space(12.0);
                ui.vertical_centered(|ui| {
                    if widgets::ghost_button(ui, "Cancel scan").clicked() {
                        a = Act::CancelJob;
                    }
                });
                a
            }
            Step::Review => draw_review(ui, w, self.demo),
            Step::Removing => {
                let (i, n) = w.progress;
                ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.25).clamp(24.0, 160.0));
                    ui.label(RichText::new("Removing leftovers").font(semibold(18.0)));
                    ui.add_space(8.0);
                    let frac = if n == 0 { 0.0 } else { i as f32 / n as f32 };
                    ui.add(
                        egui::ProgressBar::new(frac)
                            .desired_width(460.0)
                            .desired_height(8.0)
                            .fill(p.accent),
                    );
                    ui.add_space(4.0);
                    ui.label(RichText::new(format!("{i} of {n}")).color(p.muted));
                    ui.scope(|ui| {
                        ui.set_max_width(620.0);
                        ui.add(
                            egui::Label::new(RichText::new(&w.status).color(p.faint)).truncate(),
                        );
                    });
                });
                let mut a = Act::None;
                ui.add_space(12.0);
                ui.vertical_centered(|ui| {
                    if widgets::ghost_button(ui, "Stop")
                        .on_hover_text(
                            "Stops before the next item. Items already removed stay removed.",
                        )
                        .clicked()
                    {
                        a = Act::CancelJob;
                    }
                });
                a
            }
            Step::Done => draw_done(ui, w, self.demo),
        };
        if matches!(act, Act::None) {
            act = step_act;
        }
        act
    }

    fn draw_prepare(&self, ui: &mut Ui, w: &mut Wizard) -> Act {
        let p = pal(ui);
        let mut act = Act::None;
        let footer = 54.0;
        let quiet_count = w
            .items
            .iter()
            .filter(|x| quiet_kind(x) != QuietKind::None)
            .count();
        egui::ScrollArea::vertical().max_height(ui.available_height() - footer).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            // Programs
            widgets::card(ui, |ui| {
                widgets::section(ui, if w.items.len() > 1 { "Programs to uninstall, in this order" } else { "Program" });
                ui.add_space(2.0);
                if let Some(t) = &w.folder_target {
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
                        widgets::program_icon(ui, rect, &t.name, None);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.label(RichText::new(&t.name).font(semibold(15.0)));
                            ui.add(egui::Label::new(RichText::new(&t.install_location).size(12.5).color(p.muted)).truncate());
                        });
                    });
                }
                for prog in &w.items {
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
                        widgets::program_icon(ui, rect, &prog.name, self.icons.get(&prog.id));
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.horizontal(|ui| {
                                super::bidi::label(ui, &prog.name, 15.0, true, p.text);
                                ui.label(RichText::new(&prog.version).color(p.muted));
                                if prog.is_system {
                                    widgets::badge(ui, "System component", p.warn);
                                }
                            });
                            let line = if w.forced {
                                "Its own uninstaller is skipped".to_string()
                            } else if prog.is_store() {
                                "Removed through Windows (Store app)".to_string()
                            } else {
                                match plan_uninstall(prog, w.quiet) {
                                    Some(l) => format!("Runs: {}", l.display()),
                                    None => "No uninstall command: only leftovers can be removed".to_string(),
                                }
                            };
                            ui.add(egui::Label::new(RichText::new(line).size(12.5).color(p.muted)).truncate());
                        });
                    });
                }
                if w.items.iter().any(|x| x.is_system) {
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(Icon::WARNING.with(
                            "This includes a system component. Other programs may stop working without it.",
                        ))
                        .color(p.warn),
                    );
                }
            });

            // Still running: the commonest reason an uninstall or a delete fails.
            if !w.running.is_empty() {
                widgets::card(ui, |ui| {
                    ui.label(
                        RichText::new(Icon::WARNING.with("Still running"))
                            .font(semibold(15.0))
                            .color(p.warn),
                    );
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(format!(
                            "{} running from the install folder. The uninstaller can fail while the program is open, and files that are in use cannot be deleted.",
                            w.running_names()
                        ))
                        .wrap(),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if widgets::ghost_button(ui, &Icon::CLOSE.with("Close them now"))
                            .on_hover_text("Ends these programs at once, without asking them. Save your work in them first.")
                            .clicked()
                        {
                            act = Act::CloseRunning;
                        }
                        if widgets::ghost_button(ui, &Icon::REFRESH.with("Check again"))
                            .on_hover_text("Closed the program yourself? Look again.")
                            .clicked()
                        {
                            act = Act::CheckRunning;
                        }
                    });
                });
            }

            // Options
            widgets::card(ui, |ui| {
                widgets::section(ui, "Options");
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    widgets::checkbox_enabled(ui, &mut w.restore_point, "Create a System Restore point first", w.elevated);
                    if !w.elevated {
                        ui.label(RichText::new("needs administrator rights").size(12.5).color(p.faint));
                    }
                });
                if !w.forced && !w.items.is_empty() {
                    ui.horizontal(|ui| {
                        widgets::checkbox_enabled(ui, &mut w.quiet, "Uninstall silently where possible", quiet_count > 0);
                        let note = if quiet_count == 0 {
                            "not supported by the selected programs".to_string()
                        } else if w.items.len() > 1 {
                            format!("supported by {quiet_count} of {}", w.items.len())
                        } else {
                            "no questions from the uninstaller".to_string()
                        };
                        ui.label(RichText::new(note).size(12.5).color(p.faint));
                    });
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Leftover scan");
                    let labels: Vec<&str> = Depth::ALL.iter().map(|d| d.label()).collect();
                    let current = Depth::ALL.iter().position(|d| *d == w.depth).unwrap_or(1);
                    if let Some(i) = widgets::segmented(ui, &labels, current) {
                        w.depth = Depth::ALL[i];
                    }
                    ui.label(RichText::new(w.depth.describe()).size(12.5).color(p.muted));
                });
                ui.horizontal(|ui| {
                    ui.label("Leftover files");
                    let current = if w.recycle { 0 } else { 1 };
                    if let Some(i) = widgets::segmented(ui, &["Move to Recycle Bin", "Delete permanently"], current) {
                        w.recycle = i == 0;
                    }
                });
                let machine_wide = w.items.iter().any(|x| {
                    matches!(x.source, Some(crate::model::Source::Machine64 | crate::model::Source::Machine32))
                });
                if !w.elevated && machine_wide {
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(Icon::WARNING.with(
                            "UnForge is not running as administrator. The uninstaller will ask for permission itself, but some leftovers of programs installed for all users may not be removable.",
                        ))
                        .color(p.warn),
                    );
                }
            });

            // What will happen
            widgets::card(ui, |ui| {
                widgets::section(ui, "What will happen");
                ui.add_space(2.0);
                let mut steps: Vec<String> = Vec::new();
                if w.restore_point {
                    steps.push("Windows creates a System Restore point.".into());
                }
                steps.push(format!(
                    "Registry entries are backed up to {} before anything is deleted.",
                    self.env.backups_dir().display()
                ));
                if w.forced {
                    steps.push("The program's own uninstaller is skipped.".into());
                } else if w.items.len() == 1 {
                    steps.push(format!(
                        "The uninstaller of {} runs{}. UnForge waits until it has finished.",
                        w.items[0].name,
                        if w.quiet && quiet_count > 0 { " silently" } else { "" }
                    ));
                } else {
                    steps.push(format!("The uninstallers of the {} programs run one after another.", w.items.len()));
                }
                steps.push(format!(
                    "UnForge looks for leftover files, registry entries, services and scheduled tasks ({} scan).",
                    w.depth.label()
                ));
                steps.push("You review the list. Nothing else is deleted until you confirm.".into());
                for (i, s) in steps.iter().enumerate() {
                    ui.horizontal_top(|ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                        ui.painter().circle_filled(rect.center(), 11.0, p.hover);
                        ui.painter().text(rect.center(), Align2::CENTER_CENTER, (i + 1).to_string(), semibold(12.0), p.muted);
                        ui.add(egui::Label::new(s.as_str()).wrap());
                    });
                }
            });
        });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if w.forced {
                    "Scan for leftovers"
                } else {
                    "Uninstall"
                };
                if widgets::danger_button(ui, &Icon::DELETE.with(label), true).clicked() {
                    act = Act::Begin;
                }
                if widgets::ghost_button(ui, "Cancel").clicked() {
                    act = Act::Close;
                }
                if self.demo {
                    ui.label(RichText::new("Demo mode: nothing is really removed").color(p.info));
                }
            });
        });
        act
    }
}

fn stepper(ui: &mut Ui, p: &Palette, w: &Wizard) {
    let labels = ["Prepare", "Uninstall", "Scan", "Review", "Finish"];
    let current = match w.step {
        Step::Prepare => 0,
        Step::Running | Step::Check => 1,
        Step::Scanning => 2,
        Step::Review | Step::Removing => 3,
        Step::Done => 5,
    };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
    let seg = (rect.width() / labels.len() as f32).min(210.0);
    for (i, label) in labels.iter().enumerate() {
        let x = rect.left() + seg * i as f32;
        let center = pos2(x + 14.0, rect.center().y);
        let skipped = i == 1 && w.forced;
        let done = i < current && !skipped;
        let active = i == current;
        if i + 1 < labels.len() {
            let galley_w = ui
                .painter()
                .layout_no_wrap(label.to_string(), semibold(13.5), p.text)
                .size()
                .x;
            let from = center.x + 22.0 + galley_w + 10.0;
            let to = x + seg - 6.0;
            if to > from {
                ui.painter().hline(
                    from..=to,
                    center.y,
                    Stroke::new(
                        1.5_f32,
                        if done {
                            p.accent.gamma_multiply(0.6)
                        } else {
                            p.border
                        },
                    ),
                );
            }
        }
        if done {
            ui.painter().circle_filled(center, 12.0, p.accent);
            ui.painter().text(
                center,
                Align2::CENTER_CENTER,
                Icon::CHECK.glyph(),
                regular(12.0),
                p.on_accent,
            );
        } else if active {
            ui.painter()
                .circle_filled(center, 12.0, p.accent.gamma_multiply(0.18));
            ui.painter()
                .circle_stroke(center, 12.0, Stroke::new(1.5_f32, p.accent));
            ui.painter().text(
                center,
                Align2::CENTER_CENTER,
                (i + 1).to_string(),
                semibold(12.5),
                p.accent,
            );
        } else {
            ui.painter()
                .circle_stroke(center, 12.0, Stroke::new(1.5_f32, p.border));
            ui.painter().text(
                center,
                Align2::CENTER_CENTER,
                (i + 1).to_string(),
                regular(12.5),
                p.faint,
            );
        }
        let color = if active {
            p.text
        } else if done {
            p.muted
        } else {
            p.faint
        };
        let text = if skipped {
            format!("{label} (skipped)")
        } else {
            label.to_string()
        };
        ui.painter().text(
            center + vec2(22.0, -1.0),
            Align2::LEFT_CENTER,
            text,
            if active {
                semibold(13.5)
            } else {
                regular(13.5)
            },
            color,
        );
    }
}

fn report_line(r: &UninstallReport) -> (Icon, bool, String) {
    if let Some(e) = &r.error {
        (
            Icon::ERROR,
            false,
            format!("The uninstaller did not run: {e}"),
        )
    } else if r.stopped_waiting {
        (
            Icon::WARNING,
            false,
            "You stopped waiting; the uninstaller may still be running.".into(),
        )
    } else if r.still_installed {
        (
            Icon::WARNING,
            false,
            "The uninstaller finished, but the program is still listed as installed. It may have been cancelled.".into(),
        )
    } else {
        (Icon::DONE, true, "Uninstalled.".into())
    }
}

fn draw_running(ui: &mut Ui, w: &mut Wizard) -> Act {
    let p = pal(ui);
    let mut act = Act::None;
    let name = w
        .items
        .get(w.current)
        .map(|x| x.name.clone())
        .unwrap_or_else(|| w.label());
    let preparing = w.reports.is_empty() && !w.status.is_empty();
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.16).clamp(16.0, 110.0));
        ui.add(egui::Spinner::new().size(34.0).color(p.accent));
        ui.add_space(12.0);
        if preparing {
            ui.label(RichText::new("Preparing").font(semibold(18.0)));
            ui.label(RichText::new(&w.status).color(p.muted));
        } else {
            ui.label(RichText::new(format!("Running the uninstaller of {name}")).font(semibold(18.0)));
            if w.items.len() > 1 {
                ui.label(RichText::new(format!("Program {} of {}", w.current + 1, w.items.len())).color(p.muted));
            }
            ui.add_space(4.0);
            ui.scope(|ui| {
                ui.set_max_width(560.0);
                ui.label(
                    RichText::new("If the uninstaller opens its own window, follow it there. UnForge continues by itself when the uninstaller and everything it started have closed.")
                        .color(p.muted),
                );
            });
            ui.add_space(12.0);
            if widgets::ghost_button(ui, "Stop waiting")
                .on_hover_text("Continue without waiting for this uninstaller. It is not closed or interrupted.")
                .clicked()
            {
                act = Act::StopWaiting;
            }
        }
        ui.add_space(16.0);
        if let Some(note) = &w.restore_note {
            let (text, color) = match note {
                Ok(t) => (t.clone(), p.muted),
                Err(e) => (format!("No restore point was created: {e}"), p.warn),
            };
            ui.label(RichText::new(text).color(color));
        }
        for r in &w.reports {
            let (icon, ok, text) = report_line(r);
            ui.label(RichText::new(format!("{}  {}: {text}", icon.glyph(), r.program)).color(if ok { p.accent } else { p.warn }));
        }
    });
    act
}

fn draw_check(ui: &mut Ui, w: &mut Wizard) -> Act {
    let p = pal(ui);
    let mut act = Act::None;
    ui.label(RichText::new("Some programs may still be installed").font(semibold(17.0)));
    ui.label(
        RichText::new("Leftovers are only safe to remove once a program is really gone. Tick a program only if you are sure it was uninstalled.")
            .color(p.muted),
    );
    ui.add_space(6.0);
    let footer = 54.0;
    egui::ScrollArea::vertical()
        .max_height(ui.available_height() - footer)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if let Some(Err(e)) = &w.restore_note {
                ui.label(RichText::new(format!("No restore point was created: {e}")).color(p.warn));
            }
            for note in &w.notes {
                ui.label(RichText::new(note).color(p.warn));
            }
            for i in 0..w.items.len() {
                let name = w.items[i].name.clone();
                let report = w.reports.get(i).cloned();
                widgets::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (icon, ok, text) = match &report {
                            Some(r) => report_line(r),
                            None => (
                                Icon::WARNING,
                                false,
                                "Its uninstaller was not started.".to_string(),
                            ),
                        };
                        ui.label(RichText::new(icon.glyph()).size(18.0).color(if ok {
                            p.accent
                        } else {
                            p.warn
                        }));
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(RichText::new(&name).font(semibold(15.0)));
                            ui.add(egui::Label::new(RichText::new(text).color(p.muted)).wrap());
                            if let Some(code) = report
                                .as_ref()
                                .and_then(|r| r.exit_code)
                                .filter(|c| *c != 0)
                            {
                                ui.label(
                                    RichText::new(format!("Exit code {code}"))
                                        .size(12.0)
                                        .color(p.faint),
                                );
                            }
                            ui.add_space(4.0);
                            let label = if ok {
                                "Scan for its leftovers"
                            } else {
                                "It is gone: scan for its leftovers anyway"
                            };
                            widgets::checkbox(ui, &mut w.include[i], label);
                        });
                    });
                });
            }
        });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let any = w.include.iter().any(|b| *b);
            if widgets::primary_button(ui, "Scan for leftovers", any).clicked() {
                act = Act::ScanNow;
            }
            if widgets::ghost_button(ui, "Finish without scanning").clicked() {
                act = Act::FinishWithoutDeleting;
            }
        });
    });
    act
}

enum Row {
    Group(Group),
    Item(usize),
}

fn draw_review(ui: &mut Ui, w: &mut Wizard, demo: bool) -> Act {
    let p = pal(ui);
    let mut act = Act::None;

    if w.leftovers.is_empty() {
        if w.scan_cancelled {
            widgets::empty_state(
                ui,
                Icon::WARNING,
                p.warn,
                "The scan was cancelled",
                "Nothing was checked, so nothing is listed. You can scan again or finish here.",
            );
        } else {
            let text = format!(
                "The {} scan found nothing that {} left behind. You can finish, or try a deeper scan.",
                w.depth.label(),
                w.label()
            );
            widgets::empty_state(ui, Icon::DONE, p.accent, "No leftovers found", &text);
        }
        ui.vertical_centered(|ui| {
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 420.0).max(0.0) / 2.0);
                let labels: Vec<&str> = Depth::ALL.iter().map(|d| d.label()).collect();
                let current = Depth::ALL.iter().position(|d| *d == w.depth).unwrap_or(1);
                if let Some(i) = widgets::segmented(ui, &labels, current) {
                    w.depth = Depth::ALL[i];
                }
                if widgets::ghost_button(ui, &Icon::REFRESH.with("Scan again")).clicked() {
                    act = Act::Rescan;
                }
                if widgets::primary_button(ui, "Finish", true).clicked() {
                    act = Act::FinishWithoutDeleting;
                }
            });
        });
        return act;
    }

    let total_size: u64 = w.leftovers.iter().map(|l| l.size).sum();
    let safe = w
        .leftovers
        .iter()
        .filter(|l| l.confidence == Confidence::High)
        .count();
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(format!("{} leftovers found · {}", w.leftovers.len(), fmt_size(total_size))).font(semibold(17.0)));
            ui.label(
                RichText::new(format!(
                    "{safe} are marked Safe and already ticked. Others are unticked: check them before you include them."
                ))
                .color(p.muted),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::ghost_button(ui, &Icon::REFRESH.with("Scan again")).clicked() {
                act = Act::Rescan;
            }
            let labels: Vec<&str> = Depth::ALL.iter().map(|d| d.label()).collect();
            let current = Depth::ALL.iter().position(|d| *d == w.depth).unwrap_or(1);
            if let Some(i) = widgets::segmented(ui, &labels, current) {
                w.depth = Depth::ALL[i];
            }
            ui.label(RichText::new("Depth").color(p.muted));
        });
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if widgets::chip(ui, "Select safe only", None, false).clicked() {
            for (c, l) in w.checked.iter_mut().zip(&w.leftovers) {
                *c = l.confidence == Confidence::High;
            }
        }
        if widgets::chip(ui, "Select all", None, false).clicked() {
            w.checked.iter_mut().for_each(|c| *c = true);
        }
        if widgets::chip(ui, "Select none", None, false).clicked() {
            w.checked.iter_mut().for_each(|c| *c = false);
        }
        ui.add_space(10.0);
        for (c, text) in [
            (Confidence::High, "clearly belongs to the program"),
            (Confidence::Medium, "very probably belongs to it"),
            (Confidence::Low, "might be related"),
        ] {
            if w.leftovers.iter().any(|l| l.confidence == c) {
                widgets::badge(ui, c.label(), widgets::confidence_color(&p, c));
                ui.label(RichText::new(text).size(12.5).color(p.faint));
                ui.add_space(6.0);
            }
        }
    });
    ui.add_space(2.0);

    // The tree
    let mut rows: Vec<Row> = Vec::new();
    for g in Group::ALL {
        if w.leftovers.iter().any(|l| l.group == g) {
            rows.push(Row::Group(g));
            if !w.collapsed.contains(&g) {
                rows.extend(
                    w.leftovers
                        .iter()
                        .enumerate()
                        .filter(|(_, l)| l.group == g)
                        .map(|(i, _)| Row::Item(i)),
                );
            }
        }
    }
    let footer = 62.0;
    let batch = w.names().len() > 1;
    const ROW: f32 = 46.0;
    Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(6, 6))
        .show(ui, |ui| {
            ui.set_height((ui.available_height() - footer - 14.0).max(120.0));
            ui.set_width(ui.available_width());
            let width = ui.available_width();
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show_rows(ui, ROW, rows.len(), |ui, range| {
                    for row in &rows[range] {
                        let (rect, resp) = ui.allocate_exact_size(vec2(width, ROW), Sense::click());
                        match row {
                            Row::Group(g) => {
                                let idx: Vec<usize> = w
                                    .leftovers
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, l)| l.group == *g)
                                    .map(|(i, _)| i)
                                    .collect();
                                let on = idx.iter().filter(|i| w.checked[**i]).count();
                                let size: u64 = idx.iter().map(|i| w.leftovers[*i].size).sum();
                                ui.painter().rect_filled(
                                    rect.shrink2(vec2(0.0, 3.0)),
                                    CornerRadius::same(8),
                                    p.hover,
                                );
                                let cb = Rect::from_min_size(rect.min, vec2(40.0, ROW));
                                let cb_resp = ui.interact(
                                    cb,
                                    ui.id().with(("grp", g.title())),
                                    Sense::click(),
                                );
                                let state = if on == idx.len() {
                                    Some(true)
                                } else if on == 0 {
                                    Some(false)
                                } else {
                                    None
                                };
                                widgets::paint_checkbox(ui, cb, state, cb_resp.hovered());
                                if cb_resp.clicked() {
                                    let value = on != idx.len();
                                    for i in &idx {
                                        w.checked[*i] = value;
                                    }
                                }
                                let collapsed = w.collapsed.contains(g);
                                let chevron = if collapsed {
                                    Icon::CHEVRON_RIGHT
                                } else {
                                    Icon::CHEVRON_DOWN
                                };
                                ui.painter().text(
                                    pos2(rect.left() + 50.0, rect.center().y),
                                    Align2::CENTER_CENTER,
                                    chevron.glyph(),
                                    regular(11.0),
                                    p.muted,
                                );
                                ui.painter().text(
                                    pos2(rect.left() + 74.0, rect.center().y),
                                    Align2::CENTER_CENTER,
                                    group_icon(*g).glyph(),
                                    regular(15.0),
                                    p.accent,
                                );
                                ui.painter().text(
                                    pos2(rect.left() + 94.0, rect.center().y - 1.0),
                                    Align2::LEFT_CENTER,
                                    g.title(),
                                    semibold(14.5),
                                    p.text,
                                );
                                let title_w = ui
                                    .painter()
                                    .layout_no_wrap(g.title().to_string(), semibold(14.5), p.text)
                                    .size()
                                    .x;
                                ui.painter().text(
                                    pos2(rect.left() + 104.0 + title_w, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    format!("{on} of {} selected", idx.len()),
                                    regular(12.5),
                                    p.muted,
                                );
                                if size > 0 {
                                    ui.painter().text(
                                        pos2(rect.right() - 14.0, rect.center().y),
                                        Align2::RIGHT_CENTER,
                                        fmt_size(size),
                                        semibold(13.0),
                                        p.muted,
                                    );
                                }
                                if resp.clicked() && !w.collapsed.remove(g) {
                                    w.collapsed.insert(*g);
                                }
                            }
                            Row::Item(i) => {
                                let l = &w.leftovers[*i];
                                if resp.hovered() {
                                    ui.painter().rect_filled(
                                        rect.shrink2(vec2(0.0, 1.0)),
                                        CornerRadius::same(8),
                                        p.hover,
                                    );
                                }
                                let cb = Rect::from_min_size(
                                    rect.min + vec2(26.0, 0.0),
                                    vec2(40.0, ROW),
                                );
                                widgets::paint_checkbox(
                                    ui,
                                    cb,
                                    Some(w.checked[*i]),
                                    resp.hovered(),
                                );
                                let icon = match (&l.action, l.is_dir) {
                                    (Action::Path(_), true) => Icon::FOLDER,
                                    (Action::Path(_), false) => Icon::DOCUMENT,
                                    _ => group_icon(l.group),
                                };
                                ui.painter().text(
                                    pos2(rect.left() + 82.0, rect.center().y),
                                    Align2::CENTER_CENTER,
                                    icon.glyph(),
                                    regular(15.0),
                                    p.muted,
                                );
                                let right = rect.right() - 14.0;
                                let size_w = 86.0;
                                let badge_w = 70.0;
                                let text_right = right - size_w - badge_w - 12.0;
                                let top = Rect::from_min_max(
                                    pos2(rect.left() + 100.0, rect.top() + 5.0),
                                    pos2(text_right, rect.center().y + 1.0),
                                );
                                let bottom = Rect::from_min_max(
                                    pos2(rect.left() + 100.0, rect.center().y),
                                    pos2(text_right, rect.bottom() - 5.0),
                                );
                                let cut =
                                    widgets::text_in(ui, top, &l.display, regular(13.5), p.text);
                                let reason = if batch {
                                    format!("{} · {}", l.program, l.reason)
                                } else {
                                    l.reason.clone()
                                };
                                widgets::text_in(ui, bottom, &reason, regular(12.0), p.faint);
                                let badge = Rect::from_min_max(
                                    pos2(text_right + 12.0, rect.top()),
                                    pos2(text_right + 12.0 + badge_w, rect.bottom()),
                                );
                                widgets::paint_badge(
                                    ui,
                                    badge,
                                    l.confidence.label(),
                                    widgets::confidence_color(&p, l.confidence),
                                );
                                if l.size > 0 {
                                    let r = Rect::from_min_max(
                                        pos2(right - size_w, rect.top()),
                                        pos2(right, rect.bottom()),
                                    );
                                    widgets::text_in_right(
                                        ui,
                                        r,
                                        &fmt_size(l.size),
                                        regular(13.0),
                                        p.muted,
                                    );
                                }
                                let tip = if cut {
                                    format!("{}\n{}", l.display, l.reason)
                                } else {
                                    l.reason.clone()
                                };
                                let (open_label, copy_label) = match (&l.action, l.is_dir) {
                                    (Action::Path(_), true) => {
                                        (Some("Open the folder"), "Copy path")
                                    }
                                    (Action::Path(_), false) => {
                                        (Some("Show in its folder"), "Copy path")
                                    }
                                    (Action::Key(_) | Action::Value(..), _) => {
                                        (Some("Open in Registry Editor"), "Copy registry path")
                                    }
                                    (Action::Service(_) | Action::Task(_), _) => {
                                        (None, "Copy name")
                                    }
                                };
                                let copy_text = match &l.action {
                                    Action::Path(path) => path.to_string_lossy().into_owned(),
                                    Action::Key(key) | Action::Value(key, _) => key.display(),
                                    Action::Service(name) | Action::Task(name) => name.clone(),
                                };
                                let mut open = false;
                                resp.context_menu(|ui| {
                                    ui.set_min_width(210.0);
                                    if let Some(label) = open_label {
                                        if ui.button(label).clicked() {
                                            open = true;
                                            ui.close_menu();
                                        }
                                    }
                                    if ui.button(Icon::COPY.with(copy_label)).clicked() {
                                        ui.ctx().copy_text(copy_text.clone());
                                        ui.close_menu();
                                    }
                                });
                                if open {
                                    act = Act::OpenLeftover(*i);
                                }
                                if resp.clone().on_hover_text(tip).clicked() {
                                    w.checked[*i] = !w.checked[*i];
                                }
                            }
                        }
                    }
                });
        });

    // Footer
    ui.add_space(8.0);
    let selected = w.checked.iter().filter(|c| **c).count();
    let selected_size: u64 = w
        .leftovers
        .iter()
        .zip(&w.checked)
        .filter(|(_, c)| **c)
        .map(|(l, _)| l.size)
        .sum();
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(
                RichText::new(format!("{selected} of {} selected", w.leftovers.len()))
                    .font(semibold(14.5)),
            );
            ui.label(
                RichText::new(if w.recycle {
                    format!("{} to the Recycle Bin", fmt_size(selected_size))
                } else {
                    format!("{} will be freed", fmt_size(selected_size))
                })
                .color(p.muted),
            );
        });
        ui.add_space(12.0);
        if let Some(i) = widgets::segmented(
            ui,
            &["Move to Recycle Bin", "Delete permanently"],
            if w.recycle { 0 } else { 1 },
        ) {
            w.recycle = i == 0;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::danger_button(ui, &Icon::DELETE.with("Delete selected"), selected > 0)
                .clicked()
            {
                act = Act::AskDelete;
            }
            if widgets::ghost_button(ui, "Keep everything")
                .on_hover_text("Finish without deleting any leftovers")
                .clicked()
            {
                act = Act::FinishWithoutDeleting;
            }
            if demo {
                ui.label(RichText::new("Demo").color(p.info));
            }
        });
    });
    act
}

fn stat(ui: &mut Ui, value: &str, label: &str, color: egui::Color32) {
    let p = pal(ui);
    Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(18, 14))
        .show(ui, |ui| {
            ui.set_width(170.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new(value).font(semibold(26.0)).color(color));
                ui.label(RichText::new(label).color(p.muted));
            });
        });
}

fn draw_done(ui: &mut Ui, w: &mut Wizard, demo: bool) -> Act {
    let p = pal(ui);
    let mut act = Act::None;
    let summary = w.summary.clone().unwrap_or_default();
    let (removed, failed) = (summary.removed(), summary.failed());
    let footer = 54.0;

    egui::ScrollArea::vertical()
        .max_height(ui.available_height() - footer)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
                let color = if failed > 0 { p.warn } else { p.accent };
                ui.painter()
                    .circle_filled(rect.center(), 22.0, color.gamma_multiply(0.16));
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    if failed > 0 {
                        Icon::WARNING.glyph()
                    } else {
                        Icon::DONE.glyph()
                    },
                    regular(20.0),
                    color,
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let headline = if summary.cancelled {
                        "Stopped before everything was removed".to_string()
                    } else if failed > 0 {
                        format!(
                            "Done, but {failed} item{} could not be removed",
                            if failed == 1 { "" } else { "s" }
                        )
                    } else if removed > 0 {
                        format!("{} and its leftovers are gone", w.label())
                    } else if w.reports.iter().any(clean) {
                        format!("{} was uninstalled", w.label())
                    } else {
                        "Finished without removing leftovers".to_string()
                    };
                    ui.label(RichText::new(headline).font(semibold(18.0)));
                    let sub = if demo {
                        "Demo mode: this is a simulation, nothing on this PC was changed."
                    } else if removed > 0 && w.recycle {
                        "Files went to the Recycle Bin, so you can still get them back from there."
                    } else {
                        "This run is saved under History."
                    };
                    ui.label(RichText::new(sub).color(p.muted));
                });
            });
            ui.horizontal(|ui| {
                stat(ui, &removed.to_string(), "items removed", p.accent);
                let freed = if w.recycle {
                    "in the Recycle Bin"
                } else {
                    "space freed"
                };
                stat(ui, &fmt_size(summary.bytes_freed), freed, p.text);
                stat(
                    ui,
                    &failed.to_string(),
                    "could not be removed",
                    if failed > 0 { p.danger } else { p.muted },
                );
                let keys = w.backup.as_ref().map(|b| b.files.len()).unwrap_or(0);
                stat(ui, &keys.to_string(), "registry keys backed up", p.muted);
            });

            if let Some(note) = &w.restore_note {
                let (text, color) = match note {
                    Ok(t) => (t.clone(), p.muted),
                    Err(e) => (format!("No restore point was created: {e}"), p.warn),
                };
                ui.label(RichText::new(text).color(color));
            }
            for note in &w.notes {
                ui.label(RichText::new(note).color(p.warn));
            }
            if !w.reports.is_empty() {
                widgets::card(ui, |ui| {
                    widgets::section(ui, "Uninstallers");
                    for r in &w.reports {
                        let (icon, ok, text) = report_line(r);
                        ui.horizontal_top(|ui| {
                            ui.label(RichText::new(icon.glyph()).color(if ok {
                                p.accent
                            } else {
                                p.warn
                            }));
                            ui.add(egui::Label::new(format!("{}: {text}", r.program)).wrap());
                        });
                    }
                });
            }
            if failed > 0 {
                widgets::card(ui, |ui| {
                    widgets::section(ui, "Could not be removed");
                    for o in summary.outcomes.iter().filter(|o| o.error.is_some()) {
                        ui.horizontal_top(|ui| {
                            ui.label(RichText::new(Icon::ERROR.glyph()).color(p.danger));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.add(egui::Label::new(o.display.as_str()).wrap());
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(o.error.as_deref().unwrap_or(""))
                                            .size(12.5)
                                            .color(p.muted),
                                    )
                                    .wrap(),
                                );
                            });
                        });
                    }
                });
            }
            if removed > 0 {
                widgets::card(ui, |ui| {
                    widgets::section(ui, "Removed");
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.spacing_mut().interact_size.y = 18.0;
                    for g in Group::ALL {
                        let items: Vec<&Outcome> = summary
                            .outcomes
                            .iter()
                            .filter(|o| o.error.is_none() && o.group == g)
                            .collect();
                        if items.is_empty() {
                            continue;
                        }
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!(
                                "{}  {} ({})",
                                group_icon(g).glyph(),
                                g.title(),
                                items.len()
                            ))
                            .color(p.muted),
                        );
                        for o in items {
                            ui.horizontal(|ui| {
                                ui.add_space(22.0);
                                ui.add(
                                    egui::Label::new(RichText::new(&o.display).size(13.0))
                                        .truncate(),
                                );
                            });
                        }
                    }
                });
            }
        });

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::primary_button(ui, "Done", true).clicked() {
                act = Act::Close;
            }
            let has_backup = w
                .backup
                .as_ref()
                .map(|b| !b.files.is_empty())
                .unwrap_or(false);
            if has_backup
                && !demo
                && widgets::ghost_button(ui, &Icon::FOLDER_OPEN.with("Open backup folder"))
                    .clicked()
            {
                act = Act::OpenBackup;
            }
            if (failed > 0 || summary.cancelled)
                && widgets::ghost_button(ui, &Icon::REFRESH.with("Try again"))
                    .on_hover_text(
                        "Tries only what is still there. Close the programs that use it first.",
                    )
                    .clicked()
            {
                act = Act::RetryFailed;
            }
        });
    });
    act
}

/// Drives the wizard without clicks. Only used by `--selftest-ui`, against the
/// sandbox, to prove that the window's own plumbing (threads, messages, steps)
/// performs a complete uninstall.
pub struct Autopilot {
    program: String,
    log: Arc<std::sync::Mutex<Vec<String>>>,
    stage: u8,
    started: std::time::Instant,
}

impl Autopilot {
    pub fn new(program: String, log: Arc<std::sync::Mutex<Vec<String>>>) -> Self {
        Autopilot {
            program,
            log,
            stage: 0,
            started: std::time::Instant::now(),
        }
    }

    fn note(&self, text: String) {
        if let Ok(mut log) = self.log.lock() {
            log.push(text);
        }
    }
}

impl App {
    pub(super) fn autopilot(&mut self, ctx: &egui::Context) {
        let Some(mut auto) = self.auto.take() else {
            return;
        };
        // The autopilot must never run against the real machine.
        if !self.env.sandbox {
            auto.note("error: autopilot refused to run outside the sandbox".into());
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        ctx.request_repaint();
        if auto.started.elapsed().as_secs() > 90 {
            auto.note(format!("error: timed out in stage {}", auto.stage));
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let step = self.wizard.as_ref().map(|w| w.step);
        let mut next = auto.stage;
        match (auto.stage, step) {
            (0, None) if !self.programs_loading => {
                match self
                    .programs
                    .iter()
                    .find(|p| p.name == auto.program)
                    .map(|p| p.id.clone())
                {
                    Some(id) => {
                        auto.note(format!("listed {} programs", self.programs.len()));
                        self.start_wizard(&[id], false);
                        if let Some(w) = self.wizard.as_mut() {
                            w.restore_point = false;
                            w.recycle = false;
                            w.depth = Depth::Moderate;
                        }
                        next = 1;
                    }
                    None => {
                        auto.note("error: the fake program is not in the list".into());
                        next = 9;
                    }
                }
            }
            (1, Some(Step::Prepare)) => {
                self.wizard_begin(ctx);
                next = 2;
            }
            (2, Some(Step::Check)) => {
                // The fake uninstaller leaves its entry behind, like a sloppy real one.
                if let Some(w) = self.wizard.as_mut() {
                    auto.note(format!("uninstaller reports: {}", w.reports.len()));
                    w.include.iter_mut().for_each(|b| *b = true);
                }
                self.wizard_scan(ctx);
                next = 3;
            }
            (2, Some(Step::Scanning | Step::Review)) => next = 3,
            (3, Some(Step::Review)) => {
                if let Some(w) = self.wizard.as_ref() {
                    auto.note(format!(
                        "review: {} leftovers, {} pre-selected",
                        w.leftovers.len(),
                        w.checked.iter().filter(|c| **c).count()
                    ));
                }
                self.wizard_delete_selected(ctx);
                next = 4;
            }
            (4, Some(Step::Done)) => {
                if let Some(s) = self.wizard.as_ref().and_then(|w| w.summary.as_ref()) {
                    auto.note(format!("removed {}, failed {}", s.removed(), s.failed()));
                    for o in s.outcomes.iter().filter(|o| o.error.is_some()) {
                        auto.note(format!(
                            "error: {} ({})",
                            o.display,
                            o.error.clone().unwrap_or_default()
                        ));
                    }
                }
                self.close_wizard(ctx);
                next = 5;
            }
            (5, None) if !self.programs_loading => {
                let still = self.programs.iter().any(|p| p.name == auto.program);
                auto.note(if still {
                    "error: the program is still listed after the uninstall".into()
                } else {
                    "done: the program is no longer listed".into()
                });
                next = 9;
            }
            _ => {}
        }
        if next == 9 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            auto.stage = next;
            self.auto = Some(auto);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_try_takes_only_what_is_left() {
        let mut w = Wizard::new(Vec::new(), true, &Settings::default(), false);
        w.set_leftovers(demo::leftovers());
        w.checked.iter_mut().for_each(|c| *c = true);
        w.checked[3] = false; // the user kept this one
        let outcome = |i: usize, error: Option<&str>| Outcome {
            group: w.leftovers[i].group,
            display: w.leftovers[i].display.clone(),
            size: 10,
            error: error.map(String::from),
        };
        w.summary = Some(Summary {
            outcomes: vec![outcome(0, None), outcome(1, Some("in use"))],
            bytes_freed: 10,
            cancelled: true,
        });
        w.keep_only_unfinished();
        assert!(!w.checked[0] && w.checked[1] && w.checked[2] && !w.checked[3]);
        let later = Summary {
            outcomes: vec![Outcome {
                group: w.leftovers[1].group,
                display: w.leftovers[1].display.clone(),
                size: 10,
                error: None,
            }],
            bytes_freed: 10,
            cancelled: false,
        };
        let all = joined(w.earlier.take().unwrap(), later);
        assert_eq!((all.removed(), all.failed(), all.bytes_freed), (2, 0, 20));
        assert!(!all.cancelled);
    }
}
