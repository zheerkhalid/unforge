//! Deletes the leftovers the user ticked, with a registry backup first and a
//! full account of what happened afterwards.

use crate::backup::BackupSet;
use crate::env::guard_write;
use crate::matcher::Guard;
use crate::scan::{Action, Group, Leftover};
use crate::{reg, sys};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug)]
pub struct Outcome {
    pub group: Group,
    pub display: String,
    pub size: u64,
    /// `None` = removed; `Some(reason)` = left in place.
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub outcomes: Vec<Outcome>,
    pub bytes_freed: u64,
    pub cancelled: bool,
}

impl Summary {
    pub fn removed(&self) -> usize {
        self.outcomes.iter().filter(|o| o.error.is_none()).count()
    }
    pub fn failed(&self) -> usize {
        self.outcomes.iter().filter(|o| o.error.is_some()).count()
    }
    /// Plain lines for the history log.
    pub fn lines(&self) -> Vec<String> {
        self.outcomes
            .iter()
            .map(|o| match &o.error {
                None => format!("Removed: {}", o.display),
                Some(e) => format!("Not removed: {} ({e})", o.display),
            })
            .collect()
    }
}

fn clear_readonly(path: &Path) {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        let mut perm = meta.permissions();
        if perm.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = std::fs::set_permissions(path, perm);
        }
        if meta.is_dir() && !meta.file_type().is_symlink() {
            if let Ok(entries) = std::fs::read_dir(path) {
                for e in entries.flatten() {
                    clear_readonly(&e.path());
                }
            }
        }
    }
}

fn explain_io(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(5) => "Access denied. It may be in use or need administrator rights.".into(),
        Some(32) => "It is in use by another program.".into(),
        Some(145) => "The folder is not empty (something inside is in use).".into(),
        _ => e.to_string(),
    }
}

/// Permanently deletes a file or folder. Read-only files are handled.
fn delete_permanently(path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| explain_io(&e))?;
    let is_real_dir = meta.is_dir() && !meta.file_type().is_symlink();
    let attempt = |p: &Path| {
        if is_real_dir {
            std::fs::remove_dir_all(p)
        } else if meta.is_dir() {
            std::fs::remove_dir(p)
        } else {
            std::fs::remove_file(p)
        }
    };
    match attempt(path) {
        Ok(()) => Ok(()),
        Err(_) => {
            clear_readonly(path);
            attempt(path).map_err(|e| explain_io(&e))
        }
    }
}

/// Deletes one path after re-checking the denylist (the scan already did, but
/// this is the last line of defence).
pub fn delete_path(path: &Path, guard: &Guard, recycle: bool) -> Result<(), String> {
    guard_write()?;
    let shown = path.to_string_lossy();
    if !guard.allows(&shown) {
        return Err("Refused: this is a protected or shared location.".into());
    }
    if std::fs::symlink_metadata(path).is_err() {
        return Ok(()); // already gone
    }
    if recycle {
        match sys::recycle(path) {
            Ok(()) if std::fs::symlink_metadata(path).is_err() => Ok(()),
            Ok(()) => Err(
                "It is still there after the Recycle Bin took it (something may be in use).".into(),
            ),
            Err(e) => Err(e),
        }
    } else {
        delete_permanently(path)
    }
}

/// Asks a service to stop until Windows says it is not running (1062), is gone
/// or refuses. `0` and 1061 mean it is still on its way down.
fn wait_stopped(
    mut stop: impl FnMut() -> Result<i32, String>,
    pause: std::time::Duration,
    tries: usize,
) {
    for _ in 0..tries {
        match stop() {
            Ok(0 | 1061) => std::thread::sleep(pause),
            _ => return,
        }
    }
}

/// Services and tasks go first: a running service keeps its own files locked.
fn turn(group: Group) -> u8 {
    match group {
        Group::Services => 0,
        Group::Tasks => 1,
        Group::Files => 2,
        Group::Shortcuts => 3,
        Group::Registry => 4,
    }
}

/// Adds the programs that keep a file or folder open to an error message.
fn name_users(error: String, users: &[String]) -> String {
    match users {
        [] => error,
        [one] => format!("{error} In use by {one}."),
        [first, second] => format!("{error} In use by {first} and {second}."),
        [first, second, rest @ ..] => format!(
            "{error} In use by {first}, {second} and {} more.",
            rest.len()
        ),
    }
}

fn delete_service(name: &str) -> Result<(), String> {
    guard_write()?;
    // Its files are deleted next, so wait until it has really stopped.
    wait_stopped(
        || sys::run_hidden("sc.exe", &["stop".into(), name.to_string()]).map(|o| o.code),
        std::time::Duration::from_millis(400),
        25,
    );
    let out = sys::run_hidden("sc.exe", &["delete".into(), name.to_string()])?;
    match out.code {
        0 => Ok(()),
        5 => Err("Access denied. Run UnForge as administrator to remove services.".into()),
        1060 => Ok(()), // the service is already gone
        _ => Err(out.message()),
    }
}

fn delete_task(name: &str) -> Result<(), String> {
    guard_write()?;
    let out = sys::run_hidden(
        "schtasks.exe",
        &[
            "/delete".into(),
            "/tn".into(),
            name.to_string(),
            "/f".into(),
        ],
    )?;
    if out.code == 0 {
        Ok(())
    } else {
        Err(out.message())
    }
}

fn path_depth(item: &Leftover) -> usize {
    match &item.action {
        Action::Path(p) => p.components().count(),
        _ => 0,
    }
}

/// Removes `items` in a safe order (deepest paths first, so a folder is only
/// removed after the things inside it that were listed separately).
///
/// Registry keys are exported into `backup` before they are deleted; if the
/// export fails the key is left alone.
pub fn remove(
    items: &[Leftover],
    guard: &Guard,
    recycle: bool,
    backup: &mut Option<BackupSet>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(usize, usize, &str),
) -> Summary {
    let mut summary = Summary::default();
    if guard_write().is_err() {
        return summary;
    }
    let mut order: Vec<&Leftover> = items.iter().collect();
    order.sort_by(|a, b| {
        turn(a.group)
            .cmp(&turn(b.group))
            .then(path_depth(b).cmp(&path_depth(a)))
    });
    let total = order.len();

    for (i, item) in order.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            summary.cancelled = true;
            break;
        }
        progress(i, total, &item.display);
        let result = match &item.action {
            Action::Path(path) => delete_path(path, guard, recycle).map_err(|e| {
                if guard.allows(&path.to_string_lossy()) {
                    name_users(e, &sys::used_by(path))
                } else {
                    e
                }
            }),
            Action::Key(key) if !reg::exists(key) => Ok(()), // already gone
            Action::Key(key) => match backup.as_mut() {
                Some(set) => set
                    .export_key(key)
                    .map_err(|e| format!("Left alone because it could not be backed up first: {e}"))
                    .and_then(|()| reg::delete_key(key)),
                None => Err("Left alone because no backup folder is available.".into()),
            },
            Action::Value(key, name) => match backup.as_mut() {
                Some(set) => set
                    .export_key(key)
                    .map_err(|e| format!("Left alone because it could not be backed up first: {e}"))
                    .and_then(|()| reg::delete_value(key, name)),
                None => Err("Left alone because no backup folder is available.".into()),
            },
            Action::Service(name) => delete_service(name),
            Action::Task(name) => delete_task(name),
        };
        if result.is_ok() {
            summary.bytes_freed += item.size;
        }
        summary.outcomes.push(Outcome {
            group: item.group,
            display: item.display.clone(),
            size: item.size,
            error: result.err(),
        });
    }
    progress(total, total, "");
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matcher::{Confidence, PathRules};
    use std::path::PathBuf;

    fn temp(name: &str) -> PathBuf {
        let p =
            std::env::temp_dir().join(format!("unforge-remove-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn item(path: &Path, size: u64) -> Leftover {
        Leftover {
            group: Group::Files,
            display: path.to_string_lossy().into_owned(),
            reason: String::new(),
            size,
            is_dir: path.is_dir(),
            confidence: Confidence::High,
            program: "Test".into(),
            action: Action::Path(path.to_path_buf()),
        }
    }

    #[test]
    fn deletes_folders_with_read_only_files() {
        let base = temp("ro");
        let dir = base.join("App");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let file = dir.join("sub\\locked.txt");
        std::fs::write(&file, b"x").unwrap();
        let mut perm = std::fs::metadata(&file).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&file, perm).unwrap();

        let guard = Guard::new(PathRules::default(), Vec::new());
        let mut backup = None;
        let cancel = AtomicBool::new(false);
        let s = remove(
            &[item(&dir, 1)],
            &guard,
            false,
            &mut backup,
            &cancel,
            &mut |_, _, _| {},
        );
        assert_eq!((s.removed(), s.failed(), s.bytes_freed), (1, 0, 1));
        assert!(!dir.exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn services_are_stopped_before_files_go() {
        let mut codes = vec![0, 1061, 1062, 0].into_iter();
        let mut asked = 0;
        wait_stopped(
            || {
                asked += 1;
                Ok(codes.next().unwrap())
            },
            std::time::Duration::ZERO,
            25,
        );
        assert_eq!(asked, 3);
        let mut asked = 0;
        wait_stopped(
            || {
                asked += 1;
                Ok(0)
            },
            std::time::Duration::ZERO,
            5,
        );
        assert_eq!(asked, 5);
        assert!(turn(Group::Services) < turn(Group::Files));
        assert!(turn(Group::Tasks) < turn(Group::Files));
        assert!(turn(Group::Files) < turn(Group::Registry));
    }

    #[test]
    fn a_locked_file_names_who_uses_it() {
        use std::os::windows::fs::OpenOptionsExt;
        let base = temp("inuse");
        let dir = base.join("App");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("open.log");
        std::fs::write(&file, b"x").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&file)
            .unwrap();
        let guard = Guard::new(PathRules::default(), Vec::new());
        let cancel = AtomicBool::new(false);
        let run = || {
            remove(
                &[item(&dir, 1)],
                &guard,
                false,
                &mut None,
                &cancel,
                &mut |_, _, _| {},
            )
        };
        let s = run();
        assert_eq!((s.removed(), s.failed(), s.bytes_freed), (0, 1, 0));
        let error = s.outcomes[0].error.clone().unwrap();
        assert!(error.contains("In use by "), "{error}");
        drop(held);
        assert_eq!(run().removed(), 1);
        assert_eq!(name_users("E.".into(), &[]), "E.");
        assert_eq!(
            name_users("E.".into(), &["A".into(), "B".into(), "C".into()]),
            "E. In use by A, B and 1 more."
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn protected_paths_are_refused_even_if_listed() {
        let base = temp("guard");
        let keep = base.join("Keep");
        std::fs::create_dir_all(&keep).unwrap();
        let mut rules = PathRules::default();
        rules.add_root(&keep.to_string_lossy());
        let guard = Guard::new(
            rules,
            vec![base.join("Other\\Installed").to_string_lossy().into_owned()],
        );
        let other_parent = base.join("Other");
        std::fs::create_dir_all(other_parent.join("Installed")).unwrap();

        let mut backup = None;
        let cancel = AtomicBool::new(false);
        let s = remove(
            &[
                item(&keep, 0),
                item(&other_parent, 0),
                item(Path::new("C:\\"), 0),
            ],
            &guard,
            false,
            &mut backup,
            &cancel,
            &mut |_, _, _| {},
        );
        assert_eq!(s.removed(), 0);
        assert_eq!(s.failed(), 3);
        assert!(keep.exists() && other_parent.join("Installed").exists());
        assert!(s.lines().iter().all(|l| l.starts_with("Not removed")));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn children_go_before_parents_and_missing_items_count_as_removed() {
        let base = temp("order");
        let parent = base.join("Vendor");
        let child = parent.join("App");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::write(child.join("a.txt"), b"abc").unwrap();
        let gone = base.join("AlreadyGone");
        let guard = Guard::new(PathRules::default(), Vec::new());
        let mut backup = None;
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();
        let s = remove(
            &[item(&parent, 0), item(&child, 3), item(&gone, 0)],
            &guard,
            false,
            &mut backup,
            &cancel,
            &mut |_, _, d| seen.push(d.to_string()),
        );
        assert_eq!(s.failed(), 0);
        assert_eq!(s.removed(), 3);
        assert!(!parent.exists());
        let pos = |p: &Path| seen.iter().position(|d| *d == p.to_string_lossy()).unwrap();
        assert!(pos(&child) < pos(&parent));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn cancel_stops_before_deleting() {
        let base = temp("cancel");
        let dir = base.join("App");
        std::fs::create_dir_all(&dir).unwrap();
        let guard = Guard::new(PathRules::default(), Vec::new());
        let mut backup = None;
        let cancel = AtomicBool::new(true);
        let s = remove(
            &[item(&dir, 0)],
            &guard,
            false,
            &mut backup,
            &cancel,
            &mut |_, _, _| {},
        );
        assert!(s.cancelled && s.outcomes.is_empty() && dir.exists());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
