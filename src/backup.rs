//! Safety nets: registry backups, System Restore points and the uninstall history.

use crate::env::{guard_write, Env};
use crate::model::{RegKeyRef, View};
use crate::util::safe_file_name;
use crate::{reg, sys};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct BackupFile {
    pub file: String,
    /// The key as shown in Registry Editor.
    pub key: String,
    pub view: View,
}

/// A timestamped folder of .reg files plus a manifest describing them.
#[derive(Clone, Debug)]
pub struct BackupSet {
    pub dir: PathBuf,
    pub files: Vec<BackupFile>,
}

const MANIFEST: &str = "manifest.json";

impl BackupSet {
    /// Creates `backups\<date>_<time>_<label>`.
    pub fn create(env: &Env, label: &str) -> Result<BackupSet, String> {
        guard_write()?;
        let stamp = sys::timestamp().replace(' ', "_").replace(':', "-");
        let base = env.backups_dir();
        let mut dir = base.join(format!("{stamp}_{}", safe_file_name(label)));
        let mut n = 2;
        while dir.exists() {
            dir = base.join(format!("{stamp}_{}_{n}", safe_file_name(label)));
            n += 1;
        }
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Could not create the backup folder: {e}"))?;
        Ok(BackupSet {
            dir,
            files: Vec::new(),
        })
    }

    /// Exports one key (with everything below it). Exporting the same key twice is a no-op.
    pub fn export_key(&mut self, key: &RegKeyRef) -> Result<(), String> {
        let display = key.display();
        if self
            .files
            .iter()
            .any(|f| f.key.eq_ignore_ascii_case(&display))
        {
            return Ok(());
        }
        if !reg::exists(key) {
            return Err(format!("{display} does not exist."));
        }
        let leaf = key.rel.rsplit('\\').next().unwrap_or("key");
        let file = format!("{:03}_{}.reg", self.files.len() + 1, safe_file_name(leaf));
        reg::export(key, &self.dir.join(&file))?;
        self.files.push(BackupFile {
            file,
            key: display,
            view: key.root.view,
        });
        self.write_manifest()
    }

    fn write_manifest(&self) -> Result<(), String> {
        let json = serde_json::to_string_pretty(&self.files).map_err(|e| e.to_string())?;
        std::fs::write(self.dir.join(MANIFEST), json)
            .map_err(|e| format!("Could not write the backup list: {e}"))
    }
}

/// Reads the list of .reg files in a backup folder.
pub fn read_manifest(dir: &Path) -> Result<Vec<BackupFile>, String> {
    let text = std::fs::read_to_string(dir.join(MANIFEST))
        .map_err(|_| "This backup folder has no registry backup in it.".to_string())?;
    serde_json::from_str(&text).map_err(|e| format!("The backup list is damaged: {e}"))
}

/// Imports every .reg file of a backup. Returns how many were restored.
pub fn restore(dir: &Path) -> Result<usize, String> {
    guard_write()?;
    let files = read_manifest(dir)?;
    if files.is_empty() {
        return Err("This backup contains no registry keys.".into());
    }
    let mut restored = 0;
    let mut errors = Vec::new();
    for f in &files {
        // Only plain file names from our own manifest: never follow a path out of the folder.
        if f.file.contains(['\\', '/']) || !f.file.to_lowercase().ends_with(".reg") {
            errors.push(format!("{}: unexpected file name", f.file));
            continue;
        }
        match reg::import(&dir.join(&f.file), f.view) {
            Ok(()) => restored += 1,
            Err(e) => errors.push(format!("{}: {e}", f.key)),
        }
    }
    if errors.is_empty() {
        Ok(restored)
    } else {
        Err(format!(
            "Restored {restored} of {} keys. Problems: {}",
            files.len(),
            errors.join("; ")
        ))
    }
}

/// Asks Windows for a System Restore point. Needs administrator rights.
/// Returns a short note describing what happened.
pub fn create_restore_point(description: &str) -> Result<String, String> {
    guard_write()?;
    if !sys::is_elevated() {
        return Err("A restore point needs administrator rights.".into());
    }
    let desc: String = description.chars().take(200).collect();
    let script = format!(
        "Checkpoint-Computer -Description {} -RestorePointType 'APPLICATION_UNINSTALL' -WarningVariable w -WarningAction SilentlyContinue; if ($w) {{ Write-Output ('WARN:' + ($w -join ' ')) }}",
        sys::ps_quote(&desc)
    );
    let out = sys::powershell(&script)?;
    if out.code != 0 {
        return Err(out.message());
    }
    match out
        .stdout
        .lines()
        .find_map(|l| l.trim().strip_prefix("WARN:"))
    {
        // Windows allows one restore point per 24 hours by default and says so in a warning.
        Some(w) => Ok(format!(
            "Windows did not create a new restore point: {}",
            w.trim()
        )),
        None => Ok("Restore point created.".into()),
    }
}

/// One finished uninstall run, as shown on the History tab.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct HistoryEntry {
    pub time: String,
    pub programs: Vec<String>,
    pub forced: bool,
    pub removed: usize,
    pub failed: usize,
    pub bytes_freed: u64,
    /// Folder holding the registry backup, if one was made.
    pub backup_dir: Option<String>,
    pub registry_keys_backed_up: usize,
    /// What was removed and what failed, in plain lines.
    pub details: Vec<String>,
}

fn history_path(env: &Env) -> PathBuf {
    env.app_dir.join("history.json")
}

pub fn load_history(env: &Env) -> Vec<HistoryEntry> {
    std::fs::read_to_string(history_path(env))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_history(env: &Env, entries: &[HistoryEntry]) -> Result<(), String> {
    guard_write()?;
    std::fs::create_dir_all(&env.app_dir).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(entries).map_err(|e| e.to_string())?;
    crate::util::write_atomic(&history_path(env), &json)
        .map_err(|e| format!("Could not save the history: {e}"))
}

/// Adds an entry at the top of the history (newest first).
///
/// The history is the way back to the registry backups, so a file that cannot
/// be read is never replaced: a damaged one is kept as `history.damaged-*.json`.
pub fn append_history(env: &Env, entry: HistoryEntry) -> Result<(), String> {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = ONE_AT_A_TIME.lock();
    guard_write()?;
    let path = history_path(env);
    let mut all: Vec<HistoryEntry> = match std::fs::read(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            return Err(format!(
                "Could not read the history, so nothing was added: {e}"
            ))
        }
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(list) => list,
            Err(_) => {
                let stamp = sys::timestamp().replace(' ', "_").replace(':', "-");
                let kept = env.app_dir.join(format!("history.damaged-{stamp}.json"));
                std::fs::rename(&path, &kept)
                    .map_err(|e| format!("The history file is damaged and was left alone: {e}"))?;
                Vec::new()
            }
        },
    };
    all.insert(0, entry);
    all.truncate(500);
    save_history(env, &all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_round_trip() {
        let base =
            std::env::temp_dir().join(format!("unforge-history-test-{}", std::process::id()));
        let env = Env::sandbox(&base, "Software\\UnForgeTest\\HistoryTest");
        assert!(load_history(&env).is_empty());
        let first = HistoryEntry {
            time: "2026-01-01 10:00:00".into(),
            programs: vec!["A".into()],
            removed: 3,
            ..Default::default()
        };
        let second = HistoryEntry {
            time: "2026-01-02 10:00:00".into(),
            programs: vec!["B".into()],
            forced: true,
            ..Default::default()
        };
        append_history(&env, first.clone()).unwrap();
        append_history(&env, second.clone()).unwrap();
        assert_eq!(load_history(&env), vec![second, first]);
        // Unknown or missing fields do not break loading.
        std::fs::write(history_path(&env), r#"[{"time":"t","extra":1}]"#).unwrap();
        assert_eq!(load_history(&env)[0].time, "t");
        std::fs::write(history_path(&env), "not json").unwrap();
        assert!(load_history(&env).is_empty());
        // A damaged history is kept next to the new one, not overwritten.
        append_history(&env, HistoryEntry::default()).unwrap();
        assert_eq!(load_history(&env).len(), 1);
        let kept: Vec<_> = std::fs::read_dir(&env.app_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("damaged"))
            .collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read_to_string(kept[0].path()).unwrap(), "not json");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn restore_rejects_folders_without_a_manifest() {
        let dir = std::env::temp_dir().join(format!("unforge-restore-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(restore(&dir).is_err());
        std::fs::write(dir.join(MANIFEST), "[]").unwrap();
        assert!(restore(&dir).is_err());
        std::fs::write(
            dir.join(MANIFEST),
            r#"[{"file":"..\\..\\evil.reg","key":"HKEY_CURRENT_USER\\X","view":"Default"}]"#,
        )
        .unwrap();
        let err = restore(&dir).unwrap_err();
        assert!(err.contains("unexpected file name"), "{err}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
