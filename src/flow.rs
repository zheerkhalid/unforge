//! The uninstall flow as plain functions, shared by the wizard and the self-test:
//! back up → run the program's uninstaller → scan for leftovers → remove → log.

use crate::backup::{BackupSet, HistoryEntry};
use crate::env::Env;
use crate::matcher::{Depth, Other};
use crate::model::Program;
use crate::parse::plan_uninstall;
use crate::remove::Summary;
use crate::scan::{Action, Leftover, ScanTarget, SystemItems};
use crate::{appx, reg, runner, scan, sys};
use std::sync::atomic::{AtomicBool, Ordering};

/// What happened when a program's own uninstaller was run.
#[derive(Clone, Debug, Default)]
pub struct UninstallReport {
    pub program: String,
    /// The command that was started, if any.
    pub command: Option<String>,
    pub exit_code: Option<u32>,
    pub stopped_waiting: bool,
    /// Why the uninstaller could not be run (it never started).
    pub error: Option<String>,
    /// The program's entry is still in the installed programs list afterwards.
    pub still_installed: bool,
    pub backup_errors: Vec<String>,
}

/// Backs up the program's uninstall entry, then runs its uninstaller and waits.
pub fn uninstall_program(
    p: &Program,
    quiet: bool,
    backup: &mut Option<BackupSet>,
    stop: &AtomicBool,
) -> UninstallReport {
    let mut report = UninstallReport {
        program: p.name.clone(),
        ..Default::default()
    };
    if let Some(set) = backup.as_mut() {
        for key in &p.reg_keys {
            if let Err(e) = set.export_key(key) {
                report.backup_errors.push(e);
            }
        }
    }

    if p.is_store() {
        let full = p.appx_full_name.clone().unwrap_or_default();
        report.command = Some(format!("Remove-AppxPackage -Package {full}"));
        match appx::remove(&full) {
            Ok(()) => report.exit_code = Some(0),
            Err(e) => {
                report.error = Some(e);
                report.still_installed = true;
            }
        }
        return report;
    }

    match plan_uninstall(p, quiet) {
        None => {
            report.error = Some("This entry has no uninstall command.".into());
            report.still_installed = entry_exists(p);
        }
        Some(launch) => {
            report.command = Some(launch.display());
            match runner::run_and_wait(&launch.exe, &launch.args, stop) {
                Ok(outcome) => {
                    report.exit_code = outcome.exit_code;
                    report.stopped_waiting = outcome.stopped_waiting;
                }
                Err(e) => report.error = Some(e),
            }
            report.still_installed = entry_exists(p);
        }
    }
    report
}

/// Is any of the program's uninstall entries still in the registry?
pub fn entry_exists(p: &Program) -> bool {
    p.reg_keys.iter().any(reg::exists)
}

/// Scans for the leftovers of several programs and merges the results.
pub fn scan_all(
    env: &Env,
    targets: &[ScanTarget],
    others: &[Other],
    depth: Depth,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Vec<Leftover> {
    let needs_system = env.system_items && targets.iter().any(|t| t.store_family.is_none());
    let system = if needs_system {
        progress("Reading services and scheduled tasks");
        SystemItems::load()
    } else {
        SystemItems::default()
    };
    let mut all: Vec<Leftover> = Vec::new();
    for target in targets {
        if cancel.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let label = target.name.clone();
        let mut sub = |msg: &str| progress(&format!("{label}: {msg}"));
        for item in scan::scan(env, target, others, depth, &system, cancel, &mut sub) {
            if !all.iter().any(|x| same_action(&x.action, &item.action)) {
                all.push(item);
            }
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }
    all.sort_by(|a, b| {
        (a.group, a.confidence, a.display.to_lowercase()).cmp(&(
            b.group,
            b.confidence,
            b.display.to_lowercase(),
        ))
    });
    all
}

fn same_action(a: &Action, b: &Action) -> bool {
    match (a, b) {
        (Action::Path(x), Action::Path(y)) => {
            crate::util::norm_path(&x.to_string_lossy())
                == crate::util::norm_path(&y.to_string_lossy())
        }
        _ => a == b,
    }
}

/// Builds the history record for a finished run.
pub fn history_entry(
    programs: &[String],
    forced: bool,
    reports: &[UninstallReport],
    summary: &Summary,
    backup: &Option<BackupSet>,
) -> HistoryEntry {
    let mut details = Vec::new();
    for r in reports {
        let line = match (&r.error, r.exit_code) {
            (Some(e), _) => format!("Uninstaller of {} did not run: {e}", r.program),
            (None, Some(code)) => {
                format!("Uninstaller of {} finished (exit code {code})", r.program)
            }
            (None, None) => format!("Uninstaller of {} was started", r.program),
        };
        details.push(line);
    }
    details.extend(summary.lines());
    let has_backup = backup
        .as_ref()
        .map(|b| !b.files.is_empty())
        .unwrap_or(false);
    HistoryEntry {
        time: sys::timestamp(),
        programs: programs.to_vec(),
        forced,
        removed: summary.removed(),
        failed: summary.failed(),
        bytes_freed: summary.bytes_freed,
        backup_dir: backup
            .as_ref()
            .filter(|_| has_backup)
            .map(|b| b.dir.to_string_lossy().into_owned()),
        registry_keys_backed_up: backup.as_ref().map(|b| b.files.len()).unwrap_or(0),
        details,
    }
}

/// A read-only preview: what the leftover scan would propose for the installed
/// program whose name contains `name`. Nothing is run and nothing is deleted.
pub fn dry_run(env: &Env, name: &str, depth: Depth) -> Result<Vec<String>, String> {
    let list = crate::programs::load(env);
    let needle = name.trim().to_lowercase();
    let matches: Vec<&Program> = list
        .iter()
        .filter(|p| p.name.to_lowercase().contains(&needle))
        .collect();
    let program = match matches.as_slice() {
        [] => return Err(format!("No installed program has \"{name}\" in its name.")),
        [one] => *one,
        many => match many.iter().find(|p| p.name.to_lowercase() == needle) {
            Some(exact) => *exact,
            None => {
                let names: Vec<&str> = many.iter().take(8).map(|p| p.name.as_str()).collect();
                return Err(format!(
                    "\"{name}\" matches {} programs ({}). Be more specific.",
                    many.len(),
                    names.join(", ")
                ));
            }
        },
    };
    let removing: std::collections::HashSet<String> = [program.id.clone()].into_iter().collect();
    let others = scan::others_from(&list, &removing);
    let cancel = AtomicBool::new(false);
    let found = scan_all(
        env,
        &[ScanTarget::from_program(program)],
        &others,
        depth,
        &cancel,
        &mut |_| {},
    );
    let mut lines = vec![format!(
        "Dry run for {} {} ({} scan): {} items would be proposed. Nothing was changed.",
        program.name,
        program.version,
        depth.label(),
        found.len()
    )];
    for item in &found {
        lines.push(format!(
            "[{:6}] {:17} {}{}  -- {}",
            item.confidence.label(),
            item.group.title(),
            item.display,
            if item.size > 0 {
                format!("  ({})", crate::util::fmt_size(item.size))
            } else {
                String::new()
            },
            item.reason
        ));
    }
    Ok(lines)
}
