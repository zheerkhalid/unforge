//! Reads the list of installed desktop programs from the uninstall registry keys.

use crate::env::Env;
use crate::model::{Hive, Program, RegKeyRef, Source, View};
use crate::parse::{dedupe, is_bare_tool, is_msiexec, parse_entry, split_command};
use crate::reg;
use crate::sys::expand_env;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

pub const UNINSTALL_REL: &str = "Microsoft\\Windows\\CurrentVersion\\Uninstall";

/// Every program listed in the uninstall keys of the environment's registry
/// roots, with duplicates merged. System components are included (flagged).
pub fn load(env: &Env) -> Vec<Program> {
    let mut all = Vec::new();
    for root in &env.reg_roots {
        let source = match (root.hive, root.view) {
            (Hive::Hklm, View::V32) => Source::Machine32,
            (Hive::Hklm, _) => Source::Machine64,
            (Hive::Hkcu, _) => Source::User,
        };
        let list = RegKeyRef::new(root, UNINSTALL_REL);
        for name in reg::subkeys(&list) {
            let key_ref = RegKeyRef::new(root, format!("{UNINSTALL_REL}\\{name}"));
            let Ok(key) = reg::open(&key_ref) else {
                continue;
            };
            let values = reg::raw_values(&key);
            if let Some(mut p) = parse_entry(key_ref, &name, source, &values) {
                if p.install_date.is_none() {
                    p.install_date = reg::last_write_date(&key);
                    p.date_approximate = p.install_date.is_some();
                }
                all.push(p);
            }
        }
    }
    let mut out = dedupe(all);
    out.sort_by_key(|p| p.name.to_lowercase());
    out
}

/// Total size of a folder in bytes. Does not follow links. `None` if cancelled
/// or if the folder cannot be read at all.
pub fn folder_size(path: &Path, cancel: &AtomicBool) -> Option<u64> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.is_file() {
        return Some(meta.len());
    }
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    let mut first = true;
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) if first => return None,
            Err(_) => continue,
        };
        first = false;
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(entry.path());
            } else if let Ok(m) = entry.metadata() {
                total += m.len();
            }
        }
    }
    Some(total)
}

/// An uninstall entry that points at things which no longer exist.
#[derive(Clone, Debug)]
pub struct Broken {
    pub program: Program,
    pub reasons: Vec<String>,
}

/// The path of the uninstaller executable, if the entry names a real file
/// (not `msiexec` or another system tool).
pub fn uninstaller_path(p: &Program) -> Option<String> {
    if p.msi_product_code.is_some() {
        return None;
    }
    let cmd = split_command(&p.uninstall_string)?;
    if is_msiexec(&cmd.exe) || is_bare_tool(&cmd.exe) {
        return None;
    }
    Some(expand_env(&cmd.exe))
}

/// Why an entry looks broken (empty when it looks fine).
pub fn broken_reasons(p: &Program) -> Vec<String> {
    let mut reasons = Vec::new();
    if p.is_store() {
        return reasons;
    }
    let location = expand_env(&p.install_location);
    let location_missing = !location.is_empty() && !Path::new(&location).exists();
    if location_missing {
        reasons.push(format!("The install folder no longer exists: {location}"));
    }
    if let Some(exe) = uninstaller_path(p) {
        if !Path::new(&exe).exists() {
            reasons.push(format!("The uninstaller is missing: {exe}"));
        }
    } else if !p.has_uninstaller() && (location.is_empty() || location_missing) {
        reasons.push("The entry has no uninstall command and no install folder.".to_string());
    }
    reasons
}

/// Entries whose install folder or uninstaller is gone. System components are skipped.
pub fn find_broken(programs: &[Program]) -> Vec<Broken> {
    programs
        .iter()
        .filter(|p| !p.is_system && !p.is_store())
        .filter_map(|p| {
            let reasons = broken_reasons(p);
            (!reasons.is_empty()).then(|| Broken {
                program: p.clone(),
                reasons,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_detection() {
        let temp = std::env::temp_dir();
        let ok = Program {
            name: "Fine".into(),
            install_location: temp.to_string_lossy().into_owned(),
            uninstall_string: "MsiExec.exe /X{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}".into(),
            msi_product_code: Some("{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}".into()),
            ..Default::default()
        };
        assert!(broken_reasons(&ok).is_empty());

        let gone = Program {
            name: "Gone".into(),
            install_location: "C:\\UnForge-missing-folder-for-tests".into(),
            uninstall_string: "\"C:\\UnForge-missing-folder-for-tests\\unins000.exe\" /S".into(),
            ..Default::default()
        };
        let r = broken_reasons(&gone);
        assert_eq!(r.len(), 2, "{r:?}");

        let bare = Program {
            name: "Tool".into(),
            uninstall_string: "rundll32 foo.dll,Uninstall".into(),
            ..Default::default()
        };
        assert!(broken_reasons(&bare).is_empty());

        let nothing = Program {
            name: "Ghost".into(),
            ..Default::default()
        };
        assert_eq!(broken_reasons(&nothing).len(), 1);

        let system = Program {
            is_system: true,
            ..gone.clone()
        };
        let found = find_broken(&[ok, gone, system, nothing]);
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn folder_sizes() {
        let dir = std::env::temp_dir().join(format!("unforge-size-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.bin"), vec![0u8; 1000]).unwrap();
        std::fs::write(dir.join("sub\\b.bin"), vec![0u8; 234]).unwrap();
        let cancel = AtomicBool::new(false);
        assert_eq!(folder_size(&dir, &cancel), Some(1234));
        assert_eq!(folder_size(&dir.join("a.bin"), &cancel), Some(1000));
        assert_eq!(folder_size(&dir.join("missing"), &cancel), None);
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(folder_size(&dir, &cancel), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
