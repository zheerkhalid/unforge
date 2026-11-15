//! Startup manager: programs that start with Windows.
//!
//! Enabling / disabling uses the same `StartupApproved` registry flags that
//! Task Manager writes, so both tools always agree.

use crate::env::{guard_write, Env};
use crate::model::{Hive, RegKeyRef, RegRoot, View};
use crate::parse::{is_bare_tool, split_command};
use crate::{lnk, reg, sys};
use std::path::{Path, PathBuf};

const RUN: &str = "Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_ONCE: &str = "Microsoft\\Windows\\CurrentVersion\\RunOnce";
const APPROVED: &str = "Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved";

/// The 12-byte `StartupApproved` value: a flag (2 = enabled, 3 = disabled),
/// three zero bytes, then the time it was disabled as a FILETIME (zero when enabled).
pub fn approved_bytes(enabled: bool, filetime: u64) -> [u8; 12] {
    let mut b = [0u8; 12];
    b[0] = if enabled { 2 } else { 3 };
    if !enabled {
        b[4..12].copy_from_slice(&filetime.to_le_bytes());
    }
    b
}

/// Reads a `StartupApproved` value. Windows treats an odd first byte as
/// "disabled" (3 by the user, 7 by policy); a missing value means enabled.
pub fn approved_is_enabled(bytes: Option<&[u8]>) -> bool {
    match bytes {
        Some(b) if !b.is_empty() => b[0] & 1 == 0,
        _ => true,
    }
}

/// Current time as a Windows FILETIME (100 ns ticks since 1601).
pub fn filetime_now() -> u64 {
    let unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() / 100)
        .unwrap_or(0) as u64;
    unix + 116_444_736_000_000_000
}

#[derive(Clone, Debug, PartialEq)]
pub enum Origin {
    /// A value in a Run / RunOnce key.
    Value { key: RegKeyRef, name: String },
    /// A file in a Startup folder.
    File { path: PathBuf },
}

#[derive(Clone, Debug)]
pub struct StartupEntry {
    pub id: String,
    pub name: String,
    pub command: String,
    /// The program file that gets started (may be empty if it cannot be worked out).
    pub file: String,
    pub publisher: String,
    /// Where the entry is registered, in plain words.
    pub location: String,
    pub all_users: bool,
    pub enabled: bool,
    /// Where the enabled / disabled flag lives (none for RunOnce entries).
    pub approved: Option<(RegKeyRef, String)>,
    pub file_missing: bool,
    pub origin: Origin,
}

fn approved_key(root: &RegRoot, list: &str) -> RegKeyRef {
    // The flags always live in the 64-bit view; 32-bit Run entries use "Run32".
    let view = if root.view == View::V32 {
        View::V64
    } else {
        root.view
    };
    RegKeyRef::new(
        &RegRoot {
            hive: root.hive,
            view,
            prefix: root.prefix.clone(),
        },
        format!("{APPROVED}\\{list}"),
    )
}

/// Works out which file a start-up command launches and whether it exists.
/// Returns `(file, missing)`.
pub fn resolve_command(command: &str) -> (String, bool) {
    let Some(cmd) = split_command(&sys::expand_env(command)) else {
        return (String::new(), false);
    };
    if is_bare_tool(&cmd.exe) {
        // rundll32, cmd, explorer...: found through the system path.
        return (cmd.exe, false);
    }
    let missing = !Path::new(&cmd.exe).exists();
    (cmd.exe, missing)
}

fn publisher_of(file: &str, missing: bool) -> String {
    if file.is_empty() || missing || is_bare_tool(file) {
        String::new()
    } else {
        sys::file_company(Path::new(file)).unwrap_or_default()
    }
}

/// Every start-up entry in the environment's Run keys and Startup folders.
pub fn list(env: &Env) -> Vec<StartupEntry> {
    let mut out = Vec::new();
    for root in &env.reg_roots {
        let scope = match (root.hive, root.view) {
            (Hive::Hkcu, _) => "This user",
            (Hive::Hklm, View::V32) => "All users (32-bit)",
            (Hive::Hklm, _) => "All users",
        };
        for (rel, once) in [(RUN, false), (RUN_ONCE, true)] {
            let key = RegKeyRef::new(root, rel);
            let approved = (!once).then(|| {
                approved_key(
                    root,
                    if root.view == View::V32 {
                        "Run32"
                    } else {
                        "Run"
                    },
                )
            });
            for (name, command) in reg::string_values(&key) {
                if name.is_empty() {
                    continue;
                }
                let (file, file_missing) = resolve_command(&command);
                let enabled = match &approved {
                    Some(a) => approved_is_enabled(reg::get_binary(a, &name).as_deref()),
                    None => true,
                };
                out.push(StartupEntry {
                    id: format!("{}|{name}", key.display()),
                    publisher: publisher_of(&file, file_missing),
                    name: name.clone(),
                    command,
                    file,
                    location: format!(
                        "Registry · {scope}{}",
                        if once { " · runs once" } else { "" }
                    ),
                    all_users: root.hive == Hive::Hklm,
                    enabled,
                    approved: approved.clone().map(|a| (a, name.clone())),
                    file_missing,
                    origin: Origin::Value {
                        key: key.clone(),
                        name,
                    },
                });
            }
        }
    }

    for (folder, hive) in &env.startup_folders {
        let Ok(entries) = std::fs::read_dir(folder) else {
            continue;
        };
        // The flags for Startup folders live under the first root of the matching hive.
        let root = env
            .reg_roots
            .iter()
            .find(|r| r.hive == *hive)
            .or(env.reg_roots.first());
        for e in entries.flatten() {
            let file_name = e.file_name().to_string_lossy().into_owned();
            if file_name.eq_ignore_ascii_case("desktop.ini")
                || !e.file_type().map(|t| t.is_file()).unwrap_or(false)
            {
                continue;
            }
            let path = e.path();
            let is_link = file_name.to_lowercase().ends_with(".lnk");
            let target = if is_link {
                std::fs::read(&path)
                    .ok()
                    .and_then(|b| lnk::target(&b))
                    .unwrap_or_default()
            } else {
                path.to_string_lossy().into_owned()
            };
            let file_missing = !target.is_empty() && !Path::new(&target).exists();
            let approved = root.map(|r| (approved_key(r, "StartupFolder"), file_name.clone()));
            let enabled = match &approved {
                Some((k, n)) => approved_is_enabled(reg::get_binary(k, n).as_deref()),
                None => true,
            };
            let display = if is_link {
                path.file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| file_name.clone())
            } else {
                file_name.clone()
            };
            out.push(StartupEntry {
                id: format!("file|{}", path.display()),
                name: display,
                command: if target.is_empty() {
                    path.to_string_lossy().into_owned()
                } else {
                    target.clone()
                },
                publisher: publisher_of(&target, file_missing),
                file: target,
                location: format!(
                    "Startup folder · {}",
                    if *hive == Hive::Hklm {
                        "All users"
                    } else {
                        "This user"
                    }
                ),
                all_users: *hive == Hive::Hklm,
                enabled,
                approved,
                file_missing,
                origin: Origin::File { path },
            });
        }
    }
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

/// Turns an entry on or off (the entry itself is kept).
pub fn set_enabled(entry: &StartupEntry, enabled: bool) -> Result<(), String> {
    guard_write()?;
    let Some((key, name)) = &entry.approved else {
        return Err("\"Run once\" entries cannot be switched off, only deleted.".into());
    };
    reg::set_binary(key, name, &approved_bytes(enabled, filetime_now()))
}

/// Deletes an entry: the registry value, or the file in the Startup folder
/// (to the Recycle Bin). A registry backup of the Run key should be made first.
pub fn delete(env: &Env, entry: &StartupEntry) -> Result<(), String> {
    guard_write()?;
    match &entry.origin {
        Origin::Value { key, name } => reg::delete_value(key, name)?,
        Origin::File { path } => {
            let inside = env
                .startup_folders
                .iter()
                .any(|(f, _)| path.parent() == Some(f.as_path()));
            if !inside {
                return Err("Refused: the file is not in a Startup folder.".into());
            }
            sys::recycle(path)?;
        }
    }
    if let Some((key, name)) = &entry.approved {
        if reg::get_binary(key, name).is_some() {
            let _ = reg::delete_value(key, name);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approved_byte_format() {
        // Enabled: 02 00 00 00 followed by eight zero bytes.
        assert_eq!(
            approved_bytes(true, 0x1122_3344_5566_7788),
            [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        // Disabled: 03 00 00 00 + little-endian FILETIME.
        assert_eq!(
            approved_bytes(false, 0x01DB_1234_5678_9ABC),
            [3, 0, 0, 0, 0xBC, 0x9A, 0x78, 0x56, 0x34, 0x12, 0xDB, 0x01]
        );
        assert_eq!(approved_bytes(false, 0).len(), 12);
    }

    #[test]
    fn approved_flag_reading() {
        assert!(approved_is_enabled(None));
        assert!(approved_is_enabled(Some(&[])));
        assert!(approved_is_enabled(Some(&[
            2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
        ])));
        assert!(approved_is_enabled(Some(&[6, 0, 0, 0])));
        assert!(!approved_is_enabled(Some(&[
            3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8
        ])));
        assert!(!approved_is_enabled(Some(&[7])));
        assert!(approved_is_enabled(Some(&approved_bytes(true, 5))));
        assert!(!approved_is_enabled(Some(&approved_bytes(false, 5))));
    }

    #[test]
    fn filetime_is_after_2024() {
        // 2024-01-01 as FILETIME.
        assert!(filetime_now() > 133_485_408_000_000_000);
    }

    #[test]
    fn approved_key_locations() {
        let hklm32 = RegRoot {
            hive: Hive::Hklm,
            view: View::V32,
            prefix: "Software".into(),
        };
        let k = approved_key(&hklm32, "Run32");
        assert_eq!(k.root.view, View::V64);
        assert_eq!(
            k.display(),
            "HKEY_LOCAL_MACHINE\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run32"
        );
        assert!(crate::matcher::reg_value_list_key(&k.rel));
        let hkcu = RegRoot {
            hive: Hive::Hkcu,
            view: View::Default,
            prefix: "Software".into(),
        };
        assert!(crate::matcher::reg_value_list_key(
            &approved_key(&hkcu, "StartupFolder").rel
        ));
    }

    #[test]
    fn command_resolution() {
        assert_eq!(
            resolve_command("rundll32.exe shell32.dll,Foo"),
            ("rundll32.exe".to_string(), false)
        );
        let (file, missing) = resolve_command("\"C:\\UnForge-missing\\tray.exe\" --minimized");
        assert_eq!(file, "C:\\UnForge-missing\\tray.exe");
        assert!(missing);
        let (file, missing) = resolve_command("%SystemRoot%\\System32\\cmd.exe /c rem");
        assert!(file.to_lowercase().ends_with("\\system32\\cmd.exe") && !missing);
        assert_eq!(resolve_command("   "), (String::new(), false));
    }
}
