//! Registry access. Reads are free; every write goes through the demo guard and
//! the registry denylist in [`crate::matcher`].

use crate::env::guard_write;
use crate::matcher::{reg_key_deletable, reg_value_list_key};
use crate::model::{Hive, RegKeyRef, View};
use crate::parse::{RawValue, RawValues};
use crate::util::Date;
use std::io;
use std::path::Path;
use winreg::enums::*;
use winreg::{RegKey, RegValue};

fn hive_key(h: Hive) -> RegKey {
    RegKey::predef(match h {
        Hive::Hkcu => HKEY_CURRENT_USER,
        Hive::Hklm => HKEY_LOCAL_MACHINE,
    })
}

fn view_flag(v: View) -> u32 {
    match v {
        View::Default => 0,
        View::V64 => KEY_WOW64_64KEY,
        View::V32 => KEY_WOW64_32KEY,
    }
}

pub fn open(k: &RegKeyRef) -> io::Result<RegKey> {
    hive_key(k.root.hive).open_subkey_with_flags(k.api_path(), KEY_READ | view_flag(k.root.view))
}

fn open_write(k: &RegKeyRef) -> io::Result<RegKey> {
    hive_key(k.root.hive)
        .open_subkey_with_flags(k.api_path(), KEY_READ | KEY_WRITE | view_flag(k.root.view))
}

pub fn exists(k: &RegKeyRef) -> bool {
    open(k).is_ok()
}

pub fn subkeys(k: &RegKeyRef) -> Vec<String> {
    match open(k) {
        Ok(key) => key.enum_keys().filter_map(Result::ok).collect(),
        Err(_) => Vec::new(),
    }
}

fn decode_string(v: &RegValue) -> String {
    let units: Vec<u16> = v
        .bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

fn decode(v: &RegValue) -> Option<RawValue> {
    match v.vtype {
        REG_SZ | REG_EXPAND_SZ => Some(RawValue::Str(decode_string(v))),
        REG_DWORD if v.bytes.len() >= 4 => {
            Some(RawValue::Num(
                u32::from_le_bytes([v.bytes[0], v.bytes[1], v.bytes[2], v.bytes[3]]) as u64,
            ))
        }
        REG_QWORD if v.bytes.len() >= 8 => {
            let mut b = [0u8; 8];
            b.copy_from_slice(&v.bytes[..8]);
            Some(RawValue::Num(u64::from_le_bytes(b)))
        }
        _ => None,
    }
}

/// All string and number values of a key, names lower-cased.
pub fn raw_values(key: &RegKey) -> RawValues {
    key.enum_values()
        .filter_map(Result::ok)
        .filter_map(|(name, v)| decode(&v).map(|d| (name.to_lowercase(), d)))
        .collect()
}

/// `(value name, text)` for every string value of a key, in registry order.
pub fn string_values(k: &RegKeyRef) -> Vec<(String, String)> {
    match open(k) {
        Ok(key) => key
            .enum_values()
            .filter_map(Result::ok)
            .filter(|(_, v)| matches!(v.vtype, REG_SZ | REG_EXPAND_SZ))
            .map(|(name, v)| (name, decode_string(&v)))
            .collect(),
        Err(_) => Vec::new(),
    }
}

pub fn get_string(k: &RegKeyRef, name: &str) -> Option<String> {
    let key = open(k).ok()?;
    let v = key.get_raw_value(name).ok()?;
    matches!(v.vtype, REG_SZ | REG_EXPAND_SZ).then(|| decode_string(&v))
}

pub fn get_binary(k: &RegKeyRef, name: &str) -> Option<Vec<u8>> {
    let key = open(k).ok()?;
    key.get_raw_value(name).ok().map(|v| v.bytes)
}

/// Date the key was last written (used when an entry has no `InstallDate`).
pub fn last_write_date(key: &RegKey) -> Option<Date> {
    let t = key.query_info().ok()?.get_last_write_time_system();
    Date::new(t.wYear as i32, t.wMonth as u32, t.wDay as u32)
}

fn io_msg(e: io::Error) -> String {
    match e.raw_os_error() {
        Some(5) => "Access denied (try running UnForge as administrator).".into(),
        Some(2) => "The key no longer exists.".into(),
        _ => e.to_string(),
    }
}

/// Deletes a key and everything below it. Refuses keys outside the allowed shapes.
pub fn delete_key(k: &RegKeyRef) -> Result<(), String> {
    guard_write()?;
    if k.root.prefix.trim().is_empty() || !reg_key_deletable(&k.rel) {
        return Err(format!(
            "Refused: {} is a protected registry location.",
            k.display()
        ));
    }
    let (parent_rel, name) = match k.rel.rfind('\\') {
        Some(i) => (&k.rel[..i], &k.rel[i + 1..]),
        None => ("", k.rel.as_str()),
    };
    if name.trim().is_empty() {
        return Err("Refused: empty key name.".into());
    }
    let parent = open_write(&RegKeyRef::new(&k.root, parent_rel)).map_err(io_msg)?;
    parent.delete_subkey_all(name).map_err(io_msg)
}

/// Deletes one value. Only allowed in keys that are lists of independent values.
pub fn delete_value(k: &RegKeyRef, name: &str) -> Result<(), String> {
    guard_write()?;
    if !reg_value_list_key(&k.rel) {
        return Err(format!(
            "Refused: values in {} are not managed by UnForge.",
            k.display()
        ));
    }
    open_write(k)
        .map_err(io_msg)?
        .delete_value(name)
        .map_err(io_msg)
}

/// Writes a binary value, creating the key if needed. Only used for the
/// `StartupApproved` flags, so the same value-list restriction applies.
pub fn set_binary(k: &RegKeyRef, name: &str, bytes: &[u8]) -> Result<(), String> {
    guard_write()?;
    if !reg_value_list_key(&k.rel) {
        return Err(format!(
            "Refused: values in {} are not managed by UnForge.",
            k.display()
        ));
    }
    let (key, _) = hive_key(k.root.hive)
        .create_subkey_with_flags(k.api_path(), KEY_READ | KEY_WRITE | view_flag(k.root.view))
        .map_err(io_msg)?;
    key.set_raw_value(
        name,
        &RegValue {
            bytes: bytes.to_vec(),
            vtype: REG_BINARY,
        },
    )
    .map_err(io_msg)
}

/// Saves a key (with everything below it) to a .reg file using reg.exe.
pub fn export(k: &RegKeyRef, file: &Path) -> Result<(), String> {
    guard_write()?;
    let mut args: Vec<String> = vec![
        "export".into(),
        k.reg_exe_path(),
        file.to_string_lossy().into_owned(),
        "/y".into(),
    ];
    if let Some(flag) = k.reg_view_flag() {
        args.push(flag.into());
    }
    let out = crate::sys::run_hidden("reg.exe", &args)?;
    if out.code == 0 && file.exists() {
        Ok(())
    } else {
        Err(format!(
            "Could not back up {}: {}",
            k.display(),
            out.message()
        ))
    }
}

/// Imports a .reg file written by [`export`].
pub fn import(file: &Path, view: View) -> Result<(), String> {
    guard_write()?;
    let mut args: Vec<String> = vec!["import".into(), file.to_string_lossy().into_owned()];
    match view {
        View::Default => {}
        View::V64 => args.push("/reg:64".into()),
        View::V32 => args.push("/reg:32".into()),
    }
    let out = crate::sys::run_hidden("reg.exe", &args)?;
    if out.code == 0 {
        Ok(())
    } else {
        Err(out.message())
    }
}

/// Test-only style helpers used by the self-test to plant fake entries. They
/// refuse to write anywhere but the throwaway `Software\UnForgeTest` tree.
pub mod sandbox {
    use super::*;

    pub const TEST_ROOT: &str = "Software\\UnForgeTest";

    fn check(k: &RegKeyRef) -> Result<(), String> {
        let p = k.api_path().to_lowercase();
        if k.root.hive == Hive::Hkcu
            && (p == "software\\unforgetest" || p.starts_with("software\\unforgetest\\"))
        {
            Ok(())
        } else {
            Err(format!("Refused: {} is outside the test key.", k.display()))
        }
    }

    pub fn set_string(k: &RegKeyRef, name: &str, value: &str) -> Result<(), String> {
        check(k)?;
        let (key, _) = hive_key(k.root.hive)
            .create_subkey(k.api_path())
            .map_err(io_msg)?;
        key.set_value(name, &value).map_err(io_msg)
    }

    pub fn set_dword(k: &RegKeyRef, name: &str, value: u32) -> Result<(), String> {
        check(k)?;
        let (key, _) = hive_key(k.root.hive)
            .create_subkey(k.api_path())
            .map_err(io_msg)?;
        key.set_value(name, &value).map_err(io_msg)
    }

    /// Removes the whole throwaway tree.
    pub fn wipe() -> Result<(), String> {
        match hive_key(Hive::Hkcu).delete_subkey_all(TEST_ROOT) {
            Ok(()) => Ok(()),
            Err(e) if e.raw_os_error() == Some(2) => Ok(()),
            Err(e) => Err(io_msg(e)),
        }
    }
}
