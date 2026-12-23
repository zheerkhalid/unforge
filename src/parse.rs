//! Pure parsing: uninstall registry entries, de-duplication and uninstall commands.
//! Nothing in here touches the system, so all of it is unit-tested.

use crate::model::{Program, RegKeyRef, Source};
use crate::util::Date;
use std::collections::HashMap;

/// A registry value reduced to what the uninstall keys actually use.
#[derive(Clone, Debug, PartialEq)]
pub enum RawValue {
    Str(String),
    Num(u64),
}

/// Value name (lower-cased) to value.
pub type RawValues = HashMap<String, RawValue>;

fn get_str(v: &RawValues, name: &str) -> String {
    match v.get(name) {
        Some(RawValue::Str(s)) => s.trim().trim_matches('\0').trim().to_string(),
        Some(RawValue::Num(n)) => n.to_string(),
        None => String::new(),
    }
}

fn get_num(v: &RawValues, name: &str) -> Option<u64> {
    match v.get(name) {
        Some(RawValue::Num(n)) => Some(*n),
        Some(RawValue::Str(s)) => s.trim().parse().ok(),
        None => None,
    }
}

/// True for strings shaped like `{8-4-4-4-12}` hex GUIDs.
pub fn is_guid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 38 || b[0] != b'{' || b[37] != b'}' {
        return false;
    }
    b[1..37].iter().enumerate().all(|(i, c)| match i {
        8 | 13 | 18 | 23 => *c == b'-',
        _ => c.is_ascii_hexdigit(),
    })
}

/// Finds the first `{GUID}` in a command line (the MSI product code).
pub fn msi_product_code(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while let Some(off) = s[i..].find('{') {
        let start = i + off;
        if start + 38 <= bytes.len()
            && s.is_char_boundary(start + 38)
            && is_guid(&s[start..start + 38])
        {
            return Some(s[start..start + 38].to_uppercase());
        }
        i = start + 1;
    }
    None
}

fn looks_like_update(name: &str) -> bool {
    // "... (KB5031234)" style entries are Windows / Office updates.
    let upper = name.to_uppercase();
    let mut rest = upper.as_str();
    while let Some(pos) = rest.find("KB") {
        let digits = rest[pos + 2..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .count();
        if digits >= 6 {
            return true;
        }
        rest = &rest[pos + 2..];
    }
    false
}

/// Builds a [`Program`] from one uninstall key. Returns `None` for entries that
/// have no display name (Windows itself ignores those).
pub fn parse_entry(
    key: RegKeyRef,
    key_name: &str,
    source: Source,
    v: &RawValues,
) -> Option<Program> {
    let name = get_str(v, "displayname");
    if name.is_empty() {
        return None;
    }
    let uninstall_string = get_str(v, "uninstallstring");
    let windows_installer = get_num(v, "windowsinstaller") == Some(1);
    let uses_msiexec = split_command(&uninstall_string)
        .map(|c| is_msiexec(&c.exe))
        .unwrap_or(false);
    let msi_product_code = if is_guid(key_name) && (windows_installer || uses_msiexec) {
        Some(key_name.to_uppercase())
    } else if uses_msiexec {
        msi_product_code(&uninstall_string)
    } else {
        None
    };

    let release_type = get_str(v, "releasetype").to_lowercase();
    let is_system = get_num(v, "systemcomponent") == Some(1)
        || !get_str(v, "parentkeyname").is_empty()
        || matches!(
            release_type.as_str(),
            "security update" | "update rollup" | "hotfix" | "update" | "service pack"
        )
        || looks_like_update(&name);

    let id_prefix = match source {
        Source::Machine64 => "m64",
        Source::Machine32 => "m32",
        Source::User => "user",
        Source::Store => "store",
    };

    // The same rule Windows uses for its own "Modify" button.
    let modify_command = if get_num(v, "nomodify") == Some(1) {
        String::new()
    } else {
        match (&msi_product_code, get_str(v, "modifypath")) {
            (Some(code), _) => format!("msiexec.exe /I{code}"),
            (None, command) => command,
        }
    };

    Some(Program {
        id: format!("{id_prefix}:{key_name}"),
        name,
        publisher: get_str(v, "publisher"),
        version: get_str(v, "displayversion"),
        install_location: get_str(v, "installlocation")
            .trim_matches('"')
            .trim_end_matches(['\\', '/'])
            .to_string(),
        uninstall_string,
        quiet_uninstall_string: get_str(v, "quietuninstallstring"),
        modify_command,
        display_icon: get_str(v, "displayicon"),
        url: {
            let u = get_str(v, "urlinfoabout");
            if u.is_empty() {
                get_str(v, "helplink")
            } else {
                u
            }
        },
        // EstimatedSize is stored in kilobytes.
        size_bytes: get_num(v, "estimatedsize")
            .filter(|kb| *kb > 0)
            .map(|kb| kb.saturating_mul(1024)),
        size_measured: false,
        install_date: Date::parse_yyyymmdd(&get_str(v, "installdate")),
        date_approximate: false,
        source: Some(source),
        reg_keys: vec![key],
        is_system,
        windows_installer,
        msi_product_code,
        appx_full_name: None,
        appx_family_name: None,
    })
}

fn dedupe_key(p: &Program) -> String {
    let name: String = p
        .name
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    format!("{name}\u{1}{}", p.version.trim().to_lowercase())
}

fn richness(p: &Program) -> u32 {
    [
        !p.uninstall_string.is_empty(),
        !p.install_location.is_empty(),
        !p.display_icon.is_empty(),
        !p.publisher.is_empty(),
        p.size_bytes.is_some(),
        p.install_date.is_some(),
        !p.is_system,
    ]
    .iter()
    .filter(|b| **b)
    .count() as u32
}

/// Merges entries that describe the same program (same name and version listed
/// in several hives / views). The richest entry wins; its gaps are filled from
/// the others and every registry key is remembered so all of them get removed.
pub fn dedupe(programs: Vec<Program>) -> Vec<Program> {
    let mut out: Vec<Program> = Vec::with_capacity(programs.len());
    let mut index: HashMap<String, usize> = HashMap::new();
    for p in programs {
        let key = dedupe_key(&p);
        match index.get(&key) {
            None => {
                index.insert(key, out.len());
                out.push(p);
            }
            Some(&i) => {
                let (mut best, other) = if richness(&p) > richness(&out[i]) {
                    (p, out[i].clone())
                } else {
                    (out[i].clone(), p)
                };
                macro_rules! fill {
                    ($f:ident) => {
                        if best.$f.is_empty() {
                            best.$f = other.$f.clone();
                        }
                    };
                }
                fill!(publisher);
                fill!(install_location);
                fill!(uninstall_string);
                fill!(quiet_uninstall_string);
                fill!(modify_command);
                fill!(display_icon);
                fill!(url);
                if best.size_bytes.is_none() {
                    best.size_bytes = other.size_bytes;
                }
                if best.install_date.is_none() {
                    best.install_date = other.install_date;
                    best.date_approximate = other.date_approximate;
                }
                if best.msi_product_code.is_none() {
                    best.msi_product_code = other.msi_product_code.clone();
                }
                best.windows_installer |= other.windows_installer;
                best.is_system &= other.is_system;
                for k in other.reg_keys {
                    if !best.reg_keys.contains(&k) {
                        best.reg_keys.push(k);
                    }
                }
                out[i] = best;
            }
        }
    }
    out
}

/// An executable plus its argument string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cmd {
    pub exe: String,
    pub args: String,
}

/// Splits a registry command line into program and arguments. Handles quoted
/// paths and the very common unquoted `C:\Program Files\App\unins.exe /S` form.
pub fn split_command(s: &str) -> Option<Cmd> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix('"') {
        let end = rest.find('"')?;
        let exe = rest[..end].trim().to_string();
        if exe.is_empty() {
            return None;
        }
        return Some(Cmd {
            exe,
            args: rest[end + 1..].trim().to_string(),
        });
    }
    // Unquoted: cut after the first executable extension that ends a word.
    // ASCII-only lower-casing keeps byte offsets identical to `s`.
    let lower = s.to_ascii_lowercase();
    let mut best: Option<usize> = None;
    for ext in [".exe", ".msi", ".bat", ".cmd", ".com"] {
        let mut from = 0;
        while let Some(pos) = lower[from..].find(ext) {
            let end = from + pos + ext.len();
            let boundary = lower[end..]
                .chars()
                .next()
                .map(|c| c.is_whitespace() || c == '"' || c == ',');
            if boundary.unwrap_or(true) {
                if best.map(|b| end < b).unwrap_or(true) {
                    best = Some(end);
                }
                break;
            }
            from = end;
        }
    }
    if let Some(end) = best {
        return Some(Cmd {
            exe: s[..end].trim().to_string(),
            args: s[end..].trim().to_string(),
        });
    }
    // No extension at all (`msiexec /x{...}`, `rundll32 ...`): first word is the program.
    let mut parts = s.splitn(2, char::is_whitespace);
    let exe = parts.next()?.to_string();
    Some(Cmd {
        exe,
        args: parts.next().unwrap_or("").trim().to_string(),
    })
}

/// File name (lower-case) of an executable path.
pub fn exe_file_name(exe: &str) -> String {
    exe.replace('/', "\\")
        .rsplit('\\')
        .next()
        .unwrap_or("")
        .trim()
        .to_lowercase()
}

pub fn is_msiexec(exe: &str) -> bool {
    matches!(exe_file_name(exe).as_str(), "msiexec.exe" | "msiexec")
}

/// True when the command's program is a bare system tool name (`msiexec`,
/// `rundll32.exe`, `cmd`) rather than a path we could check on disk.
pub fn is_bare_tool(exe: &str) -> bool {
    !exe.contains('\\') && !exe.contains('/') && !exe.contains(':')
}

fn is_inno_uninstaller(exe: &str) -> bool {
    // Inno Setup names its uninstaller unins000.exe, unins001.exe, ...
    let f = exe_file_name(exe);
    f.len() == 12
        && f.starts_with("unins")
        && f.ends_with(".exe")
        && f[5..8].bytes().all(|b| b.is_ascii_digit())
}

/// How a silent uninstall can be done, if at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuietKind {
    /// No known silent form: the program's own uninstaller window will show.
    None,
    /// The entry provides `QuietUninstallString`.
    QuietString,
    /// Windows Installer package: `/qn /norestart`.
    Msi,
    /// Inno Setup uninstaller: `/VERYSILENT`.
    Inno,
}

pub fn quiet_kind(p: &Program) -> QuietKind {
    if p.msi_product_code.is_some() {
        QuietKind::Msi
    } else if split_command(&p.quiet_uninstall_string).is_some() {
        QuietKind::QuietString
    } else if split_command(&p.uninstall_string)
        .map(|c| is_inno_uninstaller(&c.exe))
        .unwrap_or(false)
    {
        QuietKind::Inno
    } else {
        QuietKind::None
    }
}

/// The exact command UnForge will start for a program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub exe: String,
    pub args: String,
    pub quiet: bool,
}

impl Launch {
    pub fn display(&self) -> String {
        let exe = if self.exe.contains(' ') {
            format!("\"{}\"", self.exe)
        } else {
            self.exe.clone()
        };
        if self.args.is_empty() {
            exe
        } else {
            format!("{exe} {}", self.args)
        }
    }
}

/// Decides what to run to uninstall `p`. MSI entries are normalised to
/// `msiexec.exe /X{code}` (so an `/I` "modify" command becomes a real uninstall).
pub fn plan_uninstall(p: &Program, want_quiet: bool) -> Option<Launch> {
    if let Some(code) = &p.msi_product_code {
        let args = if want_quiet {
            format!("/X{code} /qn /norestart")
        } else {
            format!("/X{code}")
        };
        return Some(Launch {
            exe: "msiexec.exe".into(),
            args,
            quiet: want_quiet,
        });
    }
    if want_quiet {
        match quiet_kind(p) {
            QuietKind::QuietString => {
                let c = split_command(&p.quiet_uninstall_string)?;
                return Some(Launch {
                    exe: c.exe,
                    args: c.args,
                    quiet: true,
                });
            }
            QuietKind::Inno => {
                let c = split_command(&p.uninstall_string)?;
                let extra = "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART";
                let args = if c.args.is_empty() {
                    extra.to_string()
                } else {
                    format!("{} {extra}", c.args)
                };
                return Some(Launch {
                    exe: c.exe,
                    args,
                    quiet: true,
                });
            }
            _ => {}
        }
    }
    let c = split_command(&p.uninstall_string)?;
    Some(Launch {
        exe: c.exe,
        args: c.args,
        quiet: false,
    })
}

/// What to run for "Change or repair": the program's own setup window.
pub fn plan_modify(p: &Program) -> Option<Launch> {
    let c = split_command(&p.modify_command)?;
    Some(Launch {
        exe: c.exe,
        args: c.args,
        quiet: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Hive, RegRoot, View};

    #[test]
    fn change_or_repair_follows_what_the_program_allows() {
        let guid = "{11111111-2222-3333-4444-555555555555}";
        let entry = |name: &str, extra: &[(&str, RawValue)]| {
            let mut v = vals(&[("DisplayName", s("App"))]);
            v.extend(vals(extra));
            let p = parse_entry(key(name), name, Source::Machine64, &v).unwrap();
            plan_modify(&p).map(|l| l.display())
        };
        let own = s("\"C:\\A B\\setup.exe\" /modify");
        assert_eq!(entry("App", &[]), None);
        let shown = entry("App", &[("ModifyPath", own.clone())]).unwrap();
        assert!(
            shown.contains("setup.exe") && shown.ends_with("/modify"),
            "{shown}"
        );
        assert_eq!(
            entry(
                "App",
                &[("ModifyPath", own), ("NoModify", RawValue::Num(1))]
            ),
            None
        );
        let msi = ("WindowsInstaller", RawValue::Num(1));
        assert_eq!(
            entry(guid, std::slice::from_ref(&msi)),
            Some(format!("msiexec.exe /I{guid}"))
        );
        assert_eq!(entry(guid, &[msi, ("NoModify", RawValue::Num(1))]), None);
    }

    fn root() -> RegRoot {
        RegRoot {
            hive: Hive::Hklm,
            view: View::V64,
            prefix: "Software".into(),
        }
    }
    fn key(name: &str) -> RegKeyRef {
        RegKeyRef::new(
            &root(),
            format!("Microsoft\\Windows\\CurrentVersion\\Uninstall\\{name}"),
        )
    }
    fn vals(pairs: &[(&str, RawValue)]) -> RawValues {
        pairs
            .iter()
            .map(|(k, v)| (k.to_lowercase(), v.clone()))
            .collect()
    }
    fn s(x: &str) -> RawValue {
        RawValue::Str(x.into())
    }

    #[test]
    fn parses_a_normal_entry() {
        let v = vals(&[
            ("DisplayName", s("  Photo Studio  ")),
            ("Publisher", s("Northwind Labs")),
            ("DisplayVersion", s("4.2.1")),
            (
                "InstallLocation",
                s("\"C:\\Program Files\\Photo Studio\\\""),
            ),
            (
                "UninstallString",
                s("\"C:\\Program Files\\Photo Studio\\unins000.exe\""),
            ),
            ("EstimatedSize", RawValue::Num(2048)),
            ("InstallDate", s("20250314")),
            (
                "DisplayIcon",
                s("C:\\Program Files\\Photo Studio\\app.exe,0"),
            ),
        ]);
        let p = parse_entry(
            key("PhotoStudio_is1"),
            "PhotoStudio_is1",
            Source::Machine64,
            &v,
        )
        .unwrap();
        assert_eq!(p.name, "Photo Studio");
        assert_eq!(p.install_location, "C:\\Program Files\\Photo Studio");
        assert_eq!(p.size_bytes, Some(2048 * 1024));
        assert_eq!(p.install_date, Date::new(2025, 3, 14));
        assert_eq!(p.id, "m64:PhotoStudio_is1");
        assert!(!p.is_system);
        assert!(p.msi_product_code.is_none());
        assert_eq!(quiet_kind(&p), QuietKind::Inno);
    }

    #[test]
    fn entries_without_a_name_are_skipped() {
        let v = vals(&[("UninstallString", s("x.exe"))]);
        assert!(parse_entry(key("X"), "X", Source::User, &v).is_none());
        let v = vals(&[("DisplayName", s("   "))]);
        assert!(parse_entry(key("X"), "X", Source::User, &v).is_none());
    }

    #[test]
    fn system_components_and_updates_are_flagged() {
        let v = vals(&[
            ("DisplayName", s("Runtime Helper")),
            ("SystemComponent", RawValue::Num(1)),
        ]);
        assert!(
            parse_entry(key("A"), "A", Source::Machine64, &v)
                .unwrap()
                .is_system
        );
        let v = vals(&[("DisplayName", s("Security Update (KB5031234)"))]);
        assert!(
            parse_entry(key("B"), "B", Source::Machine64, &v)
                .unwrap()
                .is_system
        );
        let v = vals(&[("DisplayName", s("Patch")), ("ParentKeyName", s("Suite"))]);
        assert!(
            parse_entry(key("C"), "C", Source::Machine64, &v)
                .unwrap()
                .is_system
        );
        let v = vals(&[("DisplayName", s("Patch")), ("ReleaseType", s("Hotfix"))]);
        assert!(
            parse_entry(key("D"), "D", Source::Machine64, &v)
                .unwrap()
                .is_system
        );
        let v = vals(&[("DisplayName", s("KB Shortcut Tool"))]);
        assert!(
            !parse_entry(key("E"), "E", Source::Machine64, &v)
                .unwrap()
                .is_system
        );
    }

    #[test]
    fn msi_entries_get_a_product_code() {
        let guid = "{1b2c3d4e-0000-1111-2222-333344445555}";
        let v = vals(&[
            ("DisplayName", s("Code Editor")),
            ("WindowsInstaller", RawValue::Num(1)),
            (
                "UninstallString",
                s("MsiExec.exe /I{1B2C3D4E-0000-1111-2222-333344445555}"),
            ),
        ]);
        let p = parse_entry(key(guid), guid, Source::Machine64, &v).unwrap();
        assert_eq!(
            p.msi_product_code.as_deref(),
            Some("{1B2C3D4E-0000-1111-2222-333344445555}")
        );
        assert_eq!(quiet_kind(&p), QuietKind::Msi);
        // /I (modify) must become /X (uninstall).
        let l = plan_uninstall(&p, false).unwrap();
        assert_eq!(l.exe, "msiexec.exe");
        assert_eq!(l.args, "/X{1B2C3D4E-0000-1111-2222-333344445555}");
        let q = plan_uninstall(&p, true).unwrap();
        assert_eq!(
            q.args,
            "/X{1B2C3D4E-0000-1111-2222-333344445555} /qn /norestart"
        );
        assert!(q.quiet);

        // Non-GUID key name, product code only in the command.
        let v = vals(&[
            ("DisplayName", s("Tool")),
            (
                "UninstallString",
                s("msiexec /x {AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE} /L*v log.txt"),
            ),
        ]);
        let p = parse_entry(key("Tool"), "Tool", Source::Machine32, &v).unwrap();
        assert_eq!(
            p.msi_product_code.as_deref(),
            Some("{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}")
        );
    }

    #[test]
    fn guid_detection() {
        assert!(is_guid("{1B2C3D4E-0000-1111-2222-333344445555}"));
        assert!(!is_guid("{1B2C3D4E-0000-1111-2222-33334444555}"));
        assert!(!is_guid("{1B2C3D4E_0000-1111-2222-333344445555}"));
        assert!(!is_guid("1B2C3D4E-0000-1111-2222-333344445555"));
        assert_eq!(msi_product_code("no guid {here}"), None);
        assert_eq!(
            msi_product_code("é{ {AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}")
                .unwrap()
                .len(),
            38
        );
    }

    #[test]
    fn splits_quoted_commands() {
        let c =
            split_command("\"C:\\Program Files\\App\\uninstall.exe\" /S _?=C:\\Program Files\\App")
                .unwrap();
        assert_eq!(c.exe, "C:\\Program Files\\App\\uninstall.exe");
        assert_eq!(c.args, "/S _?=C:\\Program Files\\App");
        let c = split_command("  \"C:\\A B\\u.exe\"  ").unwrap();
        assert_eq!((c.exe.as_str(), c.args.as_str()), ("C:\\A B\\u.exe", ""));
        assert!(split_command("\"unterminated").is_none());
        assert!(split_command("\"\" /x").is_none());
        assert!(split_command("   ").is_none());
    }

    #[test]
    fn splits_unquoted_commands_with_spaces() {
        let c = split_command("C:\\Program Files (x86)\\My App\\unins000.exe /SILENT").unwrap();
        assert_eq!(c.exe, "C:\\Program Files (x86)\\My App\\unins000.exe");
        assert_eq!(c.args, "/SILENT");
        let c = split_command("C:\\Program Files\\My App\\remove.EXE").unwrap();
        assert_eq!(c.exe, "C:\\Program Files\\My App\\remove.EXE");
        assert_eq!(c.args, "");
        // ".exe" inside a longer word is not a boundary.
        let c = split_command("C:\\Tools\\my.exelent\\un.exe -u").unwrap();
        assert_eq!(c.exe, "C:\\Tools\\my.exelent\\un.exe");
        let c = split_command("C:\\Apps\\Setup Cache\\setup.msi /quiet").unwrap();
        assert_eq!(c.exe, "C:\\Apps\\Setup Cache\\setup.msi");
    }

    #[test]
    fn splits_commands_with_non_ascii_paths() {
        // Characters whose lower-case form has a different byte length must not
        // shift the split position (or panic).
        let c = split_command("C:\\Programme\\İstanbul Ünïcode Äpp\\Unins000.EXE /S").unwrap();
        assert_eq!(c.exe, "C:\\Programme\\İstanbul Ünïcode Äpp\\Unins000.EXE");
        assert_eq!(c.args, "/S");
        let c = split_command("\"D:\\Приложение\\удалить.exe\" --тихо").unwrap();
        assert_eq!(c.exe, "D:\\Приложение\\удалить.exe");
        assert_eq!(c.args, "--тихо");
    }

    #[test]
    fn splits_msiexec_and_bare_tools() {
        let c = split_command("MsiExec.exe /X{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}").unwrap();
        assert_eq!(c.exe, "MsiExec.exe");
        assert!(is_msiexec(&c.exe));
        assert!(is_bare_tool(&c.exe));
        let c = split_command("msiexec /i {AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}").unwrap();
        assert_eq!(c.exe, "msiexec");
        assert!(is_msiexec(&c.exe));
        let c = split_command(
            "C:\\Windows\\System32\\msiexec.exe /x{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}",
        )
        .unwrap();
        assert!(is_msiexec(&c.exe));
        assert!(!is_bare_tool(&c.exe));
        let c = split_command("rundll32 shell32.dll,Control_RunDLL").unwrap();
        assert_eq!(
            (c.exe.as_str(), c.args.as_str()),
            ("rundll32", "shell32.dll,Control_RunDLL")
        );
    }

    #[test]
    fn quiet_plans() {
        let mut p = Program {
            name: "Media Player".into(),
            uninstall_string: "\"C:\\Program Files\\Media Player\\uninstall.exe\"".into(),
            ..Default::default()
        };
        assert_eq!(quiet_kind(&p), QuietKind::None);
        let l = plan_uninstall(&p, true).unwrap();
        assert!(
            !l.quiet,
            "no known quiet form: must fall back to the normal uninstaller"
        );
        assert_eq!(
            l.display(),
            "\"C:\\Program Files\\Media Player\\uninstall.exe\""
        );

        p.quiet_uninstall_string = "\"C:\\Program Files\\Media Player\\uninstall.exe\" /S".into();
        assert_eq!(quiet_kind(&p), QuietKind::QuietString);
        let l = plan_uninstall(&p, true).unwrap();
        assert!(l.quiet);
        assert_eq!(l.args, "/S");
        assert!(!plan_uninstall(&p, false).unwrap().quiet);

        let inno = Program {
            uninstall_string: "\"C:\\Apps\\Notes\\unins001.exe\" /LOG".into(),
            ..Default::default()
        };
        let l = plan_uninstall(&inno, true).unwrap();
        assert_eq!(l.args, "/LOG /VERYSILENT /SUPPRESSMSGBOXES /NORESTART");

        assert!(plan_uninstall(&Program::default(), false).is_none());
    }

    #[test]
    fn duplicates_are_merged() {
        let a = Program {
            id: "m32:App".into(),
            name: "Backup  Tool".into(),
            version: "2.0".into(),
            reg_keys: vec![key("App32")],
            is_system: false,
            ..Default::default()
        };
        let b = Program {
            id: "m64:App".into(),
            name: "backup tool".into(),
            version: "2.0".into(),
            publisher: "Contoso".into(),
            uninstall_string: "u.exe".into(),
            size_bytes: Some(10),
            reg_keys: vec![key("App64")],
            ..Default::default()
        };
        let c = Program {
            id: "m64:Other".into(),
            name: "Backup Tool".into(),
            version: "3.0".into(),
            ..Default::default()
        };
        let out = dedupe(vec![a, b, c]);
        assert_eq!(
            out.len(),
            2,
            "same name + version merge; a different version stays separate"
        );
        assert_eq!(out[0].id, "m64:App");
        assert_eq!(out[0].publisher, "Contoso");
        assert_eq!(out[0].reg_keys.len(), 2);
        assert_eq!(out[1].version, "3.0");
    }

    #[test]
    fn merge_fills_gaps_from_the_poorer_entry() {
        let rich = Program {
            id: "a".into(),
            name: "X".into(),
            uninstall_string: "u.exe".into(),
            publisher: "P".into(),
            display_icon: "i.ico".into(),
            ..Default::default()
        };
        let poor = Program {
            id: "b".into(),
            name: "X".into(),
            install_location: "C:\\X".into(),
            install_date: Date::new(2024, 1, 2),
            ..Default::default()
        };
        let out = dedupe(vec![poor, rich]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "a");
        assert_eq!(out[0].install_location, "C:\\X");
        assert_eq!(out[0].install_date, Date::new(2024, 1, 2));
    }
}
