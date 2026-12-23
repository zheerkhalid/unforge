//! Invented data for `--demo` mode, so screenshots never show a real PC.
//! Every name, publisher and path here is made up.

use crate::backup::HistoryEntry;
use crate::matcher::Confidence;
use crate::model::{Hive, Program, RegKeyRef, RegRoot, Source, View};
use crate::programs::Broken;
use crate::scan::{Action, Group, Leftover};
use crate::startup::{Origin, StartupEntry};
use crate::util::Date;
use std::path::PathBuf;

const MB: u64 = 1024 * 1024;

fn root(source: Source) -> RegRoot {
    match source {
        Source::Machine32 => RegRoot {
            hive: Hive::Hklm,
            view: View::V32,
            prefix: "Software".into(),
        },
        Source::User => RegRoot {
            hive: Hive::Hkcu,
            view: View::Default,
            prefix: "Software".into(),
        },
        _ => RegRoot {
            hive: Hive::Hklm,
            view: View::V64,
            prefix: "Software".into(),
        },
    }
}

fn program(
    name: &str,
    publisher: &str,
    version: &str,
    size_mb: u64,
    date: (i32, u32, u32),
    source: Source,
    system: bool,
) -> Program {
    let key = name.replace(' ', "");
    let folder = if source == Source::User {
        format!("C:\\Users\\Alex\\AppData\\Local\\Programs\\{name}")
    } else if source == Source::Machine32 {
        format!("C:\\Program Files (x86)\\{name}")
    } else {
        format!("C:\\Program Files\\{name}")
    };
    Program {
        id: format!("demo:{key}"),
        name: name.into(),
        publisher: publisher.into(),
        version: version.into(),
        uninstall_string: format!("\"{folder}\\unins000.exe\""),
        modify_command: if size_mb >= 500 {
            format!("\"{folder}\\setup.exe\" /modify")
        } else {
            String::new()
        },
        display_icon: String::new(),
        url: String::new(),
        size_bytes: Some(size_mb * MB),
        install_date: Date::new(date.0, date.1, date.2),
        source: Some(source),
        reg_keys: vec![RegKeyRef::new(
            &root(source),
            format!("Microsoft\\Windows\\CurrentVersion\\Uninstall\\{key}_is1"),
        )],
        is_system: system,
        install_location: folder,
        ..Default::default()
    }
}

/// Desktop programs with dates spread relative to `today` so the "Recent" filter has content.
pub fn programs(today: Date) -> Vec<Program> {
    let recent = |days_back: i64| {
        // Walk back a few days without a calendar library: good enough for demo data.
        let mut d = today;
        for _ in 0..days_back {
            if d.d > 1 {
                d.d -= 1;
            } else if d.m > 1 {
                d.m -= 1;
                d.d = 28;
            } else {
                d.y -= 1;
                d.m = 12;
                d.d = 28;
            }
        }
        (d.y, d.m, d.d)
    };
    let y = today.y;
    use Source::*;
    vec![
        program(
            "Photo Studio",
            "Northwind Labs",
            "6.4.1",
            1840,
            (y - 1, 3, 14),
            Machine64,
            false,
        ),
        program(
            "Code Editor",
            "Brightpath Software",
            "1.92.0",
            412,
            recent(3),
            User,
            false,
        ),
        program(
            "Media Player",
            "Open Media Project",
            "3.0.21",
            168,
            (y - 2, 11, 2),
            Machine64,
            false,
        ),
        program(
            "Archive Manager",
            "Tinybox",
            "24.08",
            6,
            (y - 1, 8, 30),
            Machine64,
            false,
        ),
        program(
            "Space Racer",
            "Lumen Games",
            "2.1.0",
            48230,
            (y - 1, 12, 26),
            Machine64,
            false,
        ),
        program(
            "Music Library",
            "Harbor Audio",
            "9.3",
            356,
            (y, 1, 9),
            Machine64,
            false,
        ),
        program(
            "PDF Reader",
            "Paperline",
            "2025.2",
            512,
            recent(11),
            Machine64,
            false,
        ),
        program(
            "Team Chat",
            "Relay Works",
            "4.38.125",
            298,
            recent(1),
            User,
            false,
        ),
        program(
            "Screen Recorder",
            "Cobalt Tools",
            "30.1.2",
            623,
            (y - 1, 6, 5),
            Machine64,
            false,
        ),
        program(
            "Cloud Sync",
            "Skyfolder",
            "24.201.1006",
            334,
            recent(20),
            User,
            false,
        ),
        program(
            "Notes Desk",
            "Paperline",
            "1.7.4",
            211,
            (y - 1, 10, 17),
            User,
            false,
        ),
        program(
            "3D Modeler",
            "Vertex Forge",
            "4.2 LTS",
            1320,
            (y - 1, 2, 3),
            Machine64,
            false,
        ),
        program(
            "Video Converter",
            "Open Media Project",
            "1.8.2",
            92,
            (y - 3, 5, 21),
            Machine64,
            false,
        ),
        program(
            "Password Vault",
            "Keyline Security",
            "2.57.0",
            74,
            (y - 1, 9, 12),
            Machine64,
            false,
        ),
        program(
            "Disk Imager",
            "Tinybox",
            "1.4.9",
            34,
            (y - 2, 4, 28),
            Machine32,
            false,
        ),
        program(
            "Old Scanner Driver",
            "Printworks",
            "1.0.3",
            58,
            (y - 5, 1, 15),
            Machine32,
            false,
        ),
        program(
            "Tower Builder",
            "Lumen Games",
            "1.14",
            8930,
            (y - 1, 7, 7),
            Machine64,
            false,
        ),
        program(
            "Mail Client",
            "Relay Works",
            "115.6",
            245,
            (y - 1, 4, 19),
            Machine64,
            false,
        ),
        program(
            "FTP Transfer",
            "Tinybox",
            "3.66.4",
            41,
            (y - 2, 9, 9),
            Machine64,
            false,
        ),
        program(
            "Terminal Plus",
            "Brightpath Software",
            "0.82",
            19,
            recent(6),
            User,
            false,
        ),
        program(
            "Vector Draw",
            "Northwind Labs",
            "1.3.2",
            478,
            (y - 1, 11, 23),
            Machine64,
            false,
        ),
        program(
            "Font Manager",
            "Paperline",
            "5.0",
            27,
            (y - 4, 2, 2),
            Machine32,
            false,
        ),
        program(
            "Runtime Library 14 (x64)",
            "Brightpath Software",
            "14.40.33810",
            21,
            (y - 1, 5, 5),
            Machine64,
            true,
        ),
        program(
            "Runtime Library 14 (x86)",
            "Brightpath Software",
            "14.40.33810",
            18,
            (y - 1, 5, 5),
            Machine32,
            true,
        ),
        program(
            "Update Helper",
            "Skyfolder",
            "1.3.195",
            4,
            (y - 1, 1, 1),
            Machine64,
            true,
        ),
    ]
}

fn store(name: &str, publisher: &str, version: &str, size_mb: u64, system: bool) -> Program {
    let pkg = name.replace(' ', "");
    Program {
        id: format!("demo-store:{pkg}"),
        name: name.into(),
        publisher: publisher.into(),
        version: version.into(),
        install_location: format!(
            "C:\\Program Files\\WindowsApps\\{publisher}.{pkg}_{version}_x64__8k2n4d0example"
        )
        .replace(' ', ""),
        size_bytes: Some(size_mb * MB),
        size_measured: true,
        source: Some(Source::Store),
        is_system: system,
        appx_full_name: Some(format!("{pkg}_{version}_x64__8k2n4d0example")),
        appx_family_name: Some(format!("{pkg}_8k2n4d0example")),
        ..Default::default()
    }
}

pub fn store_apps() -> Vec<Program> {
    vec![
        store("Weather Now", "Skyfolder", "4.53.0.0", 86, false),
        store("Sticky Board", "Paperline", "6.1.2.0", 42, false),
        store("Sound Mixer", "Harbor Audio", "2.8.14.0", 131, false),
        store("Puzzle Garden", "Lumen Games", "1.9.0.0", 610, false),
        store("Recipe Box", "Northwind Labs", "3.2.7.0", 58, false),
        store("Sketch Pad", "Vertex Forge", "11.2404.1.0", 164, false),
        store("Voice Memo", "Harbor Audio", "1.6.3.0", 23, false),
        store("Shell Experience Host", "System", "10.0.26100.1", 12, true),
    ]
}

/// The leftover review shown in the demo wizard (for "Photo Studio").
pub fn leftovers() -> Vec<Leftover> {
    let hkcu = RegRoot {
        hive: Hive::Hkcu,
        view: View::Default,
        prefix: "Software".into(),
    };
    let hklm = RegRoot {
        hive: Hive::Hklm,
        view: View::V64,
        prefix: "Software".into(),
    };
    let path = |p: &str, group, size_kb: u64, dir, conf, reason: &str| Leftover {
        group,
        display: p.into(),
        reason: reason.into(),
        size: size_kb * 1024,
        is_dir: dir,
        confidence: conf,
        program: "Photo Studio".into(),
        action: Action::Path(PathBuf::from(p)),
    };
    let key = |root: &RegRoot, rel: &str, conf, reason: &str| {
        let k = RegKeyRef::new(root, rel);
        Leftover {
            group: Group::Registry,
            display: k.display(),
            reason: reason.into(),
            size: 0,
            is_dir: true,
            confidence: conf,
            program: "Photo Studio".into(),
            action: Action::Key(k),
        }
    };
    use Confidence::*;
    let run = RegKeyRef::new(&hkcu, "Microsoft\\Windows\\CurrentVersion\\Run");
    vec![
        path(
            "C:\\Program Files\\Photo Studio",
            Group::Files,
            9_420,
            true,
            High,
            "The program's install folder",
        ),
        path(
            "C:\\Users\\Alex\\AppData\\Roaming\\Northwind Labs\\Photo Studio",
            Group::Files,
            148_300,
            true,
            High,
            "Folder named after the program, inside the publisher's folder",
        ),
        path(
            "C:\\Users\\Alex\\AppData\\Local\\Photo Studio",
            Group::Files,
            612_480,
            true,
            High,
            "Folder named after the program",
        ),
        path(
            "C:\\ProgramData\\Photo Studio",
            Group::Files,
            2_210,
            true,
            High,
            "Folder named after the program",
        ),
        path(
            "C:\\ProgramData\\Northwind Photo Studio",
            Group::Files,
            18_700,
            true,
            Medium,
            "Folder named after the program",
        ),
        path(
            "C:\\Users\\Alex\\AppData\\LocalLow\\Northwind Labs",
            Group::Files,
            96,
            true,
            Medium,
            "Publisher's folder that only holds this program's data",
        ),
        path(
            "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\Photo Studio",
            Group::Shortcuts,
            6,
            true,
            High,
            "Start Menu folder named after the program",
        ),
        path(
            "C:\\Users\\Public\\Desktop\\Photo Studio.lnk",
            Group::Shortcuts,
            2,
            false,
            High,
            "Shortcut that opens a file in the install folder",
        ),
        key(
            &hklm,
            "Microsoft\\Windows\\CurrentVersion\\Uninstall\\PhotoStudio_is1",
            High,
            "The program's entry in the installed programs list",
        ),
        key(
            &hkcu,
            "Northwind Labs\\Photo Studio",
            High,
            "Settings key named after the program, under its publisher",
        ),
        key(
            &hklm,
            "Microsoft\\Windows\\CurrentVersion\\App Paths\\photostudio.exe",
            High,
            "\"App Paths\" registration for a file in the install folder",
        ),
        Leftover {
            group: Group::Registry,
            display: format!("{}  →  Photo Studio Helper", run.display()),
            reason: "Start-up entry that runs a file in the install folder".into(),
            size: 0,
            is_dir: false,
            confidence: High,
            program: "Photo Studio".into(),
            action: Action::Value(run, "Photo Studio Helper".into()),
        },
        key(
            &hklm,
            "Classes\\Applications\\photostudio.exe",
            Medium,
            "\"Open with\" registration that points into the install folder",
        ),
        key(
            &hklm,
            "Classes\\PhotoStudio.Project",
            Medium,
            "File-type handler that points into the install folder",
        ),
        Leftover {
            group: Group::Services,
            display: "Photo Studio Update Service (PhotoStudioUpdate)".into(),
            reason: "Service that runs C:\\Program Files\\Photo Studio\\updater.exe".into(),
            size: 0,
            is_dir: false,
            confidence: High,
            program: "Photo Studio".into(),
            action: Action::Service("PhotoStudioUpdate".into()),
        },
        Leftover {
            group: Group::Tasks,
            display: "\\Northwind\\Photo Studio Update Check".into(),
            reason: "Scheduled task that runs C:\\Program Files\\Photo Studio\\updater.exe".into(),
            size: 0,
            is_dir: false,
            confidence: High,
            program: "Photo Studio".into(),
            action: Action::Task("\\Northwind\\Photo Studio Update Check".into()),
        },
    ]
}

pub fn startup_entries() -> Vec<StartupEntry> {
    let hkcu = RegRoot {
        hive: Hive::Hkcu,
        view: View::Default,
        prefix: "Software".into(),
    };
    let hklm = RegRoot {
        hive: Hive::Hklm,
        view: View::V64,
        prefix: "Software".into(),
    };
    let run = "Microsoft\\Windows\\CurrentVersion\\Run";
    let entry = |name: &str,
                 publisher: &str,
                 file: &str,
                 args: &str,
                 all_users: bool,
                 enabled: bool,
                 missing: bool| {
        let key = RegKeyRef::new(if all_users { &hklm } else { &hkcu }, run);
        StartupEntry {
            id: format!("demo|{name}"),
            name: name.into(),
            command: if args.is_empty() {
                format!("\"{file}\"")
            } else {
                format!("\"{file}\" {args}")
            },
            file: file.into(),
            publisher: publisher.into(),
            location: format!(
                "Registry · {}",
                if all_users { "All users" } else { "This user" }
            ),
            all_users,
            enabled,
            approved: Some((
                RegKeyRef::new(
                    if all_users { &hklm } else { &hkcu },
                    "Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run",
                ),
                name.into(),
            )),
            file_missing: missing,
            origin: Origin::Value {
                key,
                name: name.into(),
            },
        }
    };
    let mut v = vec![
        entry(
            "Cloud Sync",
            "Skyfolder",
            "C:\\Users\\Alex\\AppData\\Local\\Programs\\Cloud Sync\\cloudsync.exe",
            "/background",
            false,
            true,
            false,
        ),
        entry(
            "Team Chat",
            "Relay Works",
            "C:\\Users\\Alex\\AppData\\Local\\Programs\\Team Chat\\teamchat.exe",
            "--autostart",
            false,
            true,
            false,
        ),
        entry(
            "Password Vault",
            "Keyline Security",
            "C:\\Program Files\\Password Vault\\vault.exe",
            "--minimized",
            true,
            true,
            false,
        ),
        entry(
            "Music Library Helper",
            "Harbor Audio",
            "C:\\Program Files\\Music Library\\helper.exe",
            "",
            true,
            false,
            false,
        ),
        entry(
            "Photo Studio Helper",
            "Northwind Labs",
            "C:\\Program Files\\Photo Studio\\helper.exe",
            "/tray",
            false,
            true,
            false,
        ),
        entry(
            "Old Scanner Monitor",
            "",
            "C:\\Program Files (x86)\\Old Scanner Driver\\monitor.exe",
            "",
            true,
            true,
            true,
        ),
        entry(
            "Screen Recorder Tray",
            "Cobalt Tools",
            "C:\\Program Files\\Screen Recorder\\tray.exe",
            "--hidden",
            false,
            false,
            false,
        ),
    ];
    v.push(StartupEntry {
        id: "demo|file".into(),
        name: "Notes Desk".into(),
        command: "C:\\Users\\Alex\\AppData\\Local\\Programs\\Notes Desk\\notes.exe".into(),
        file: "C:\\Users\\Alex\\AppData\\Local\\Programs\\Notes Desk\\notes.exe".into(),
        publisher: "Paperline".into(),
        location: "Startup folder · This user".into(),
        all_users: false,
        enabled: true,
        approved: Some((
            RegKeyRef::new(
                &hkcu,
                "Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\StartupFolder",
            ),
            "Notes Desk.lnk".into(),
        )),
        file_missing: false,
        origin: Origin::File { path: PathBuf::from("C:\\Users\\Alex\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Startup\\Notes Desk.lnk") },
    });
    v.sort_by_key(|e| e.name.to_lowercase());
    v
}

pub fn broken(programs: &[Program]) -> Vec<Broken> {
    let pick = |name: &str| programs.iter().find(|p| p.name == name).cloned();
    let mut out = Vec::new();
    if let Some(p) = pick("Old Scanner Driver") {
        out.push(Broken {
            reasons: vec![
                format!(
                    "The install folder no longer exists: {}",
                    p.install_location
                ),
                format!(
                    "The uninstaller is missing: {}\\unins000.exe",
                    p.install_location
                ),
            ],
            program: p,
        });
    }
    if let Some(p) = pick("Font Manager") {
        out.push(Broken {
            reasons: vec![format!(
                "The uninstaller is missing: {}\\unins000.exe",
                p.install_location
            )],
            program: p,
        });
    }
    out
}

pub fn history(today: Date) -> Vec<HistoryEntry> {
    let day = |back: u32| {
        let d = Date {
            y: today.y,
            m: today.m,
            d: today.d.saturating_sub(back).max(1),
        };
        d.iso()
    };
    vec![
        HistoryEntry {
            time: format!("{} 16:42:10", day(1)),
            programs: vec!["Weather Widget".into()],
            forced: false,
            removed: 14,
            failed: 0,
            bytes_freed: 212 * MB,
            backup_dir: Some("C:\\Users\\Alex\\AppData\\Local\\UnForge\\backups\\demo_Weather-Widget".into()),
            registry_keys_backed_up: 5,
            details: vec![
                "Uninstaller of Weather Widget finished (exit code 0)".into(),
                "Removed: C:\\Program Files\\Weather Widget".into(),
                "Removed: C:\\Users\\Alex\\AppData\\Roaming\\Weather Widget".into(),
                "Removed: HKEY_CURRENT_USER\\Software\\Weather Widget".into(),
            ],
        },
        HistoryEntry {
            time: format!("{} 09:15:33", day(4)),
            programs: vec!["Game Launcher".into(), "Benchmark Tool".into()],
            forced: false,
            removed: 31,
            failed: 1,
            bytes_freed: 3_870 * MB,
            backup_dir: Some("C:\\Users\\Alex\\AppData\\Local\\UnForge\\backups\\demo_Game-Launcher".into()),
            registry_keys_backed_up: 9,
            details: vec![
                "Uninstaller of Game Launcher finished (exit code 0)".into(),
                "Uninstaller of Benchmark Tool finished (exit code 0)".into(),
                "Not removed: C:\\ProgramData\\Game Launcher\\service.log (It is in use by another program.)".into(),
            ],
        },
        HistoryEntry {
            time: format!("{} 20:03:57", day(9)),
            programs: vec!["Legacy Toolbar".into()],
            forced: true,
            removed: 8,
            failed: 0,
            bytes_freed: 46 * MB,
            backup_dir: Some("C:\\Users\\Alex\\AppData\\Local\\UnForge\\backups\\demo_Legacy-Toolbar".into()),
            registry_keys_backed_up: 3,
            details: vec!["Removed: C:\\Program Files (x86)\\Legacy Toolbar".into()],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_data_is_consistent() {
        let today = Date {
            y: 2026,
            m: 3,
            d: 2,
        };
        let p = programs(today);
        let ids: std::collections::HashSet<_> = p.iter().map(|x| x.id.clone()).collect();
        assert_eq!(ids.len(), p.len(), "unique ids");
        assert!(p
            .iter()
            .all(|x| x.install_date.is_some() && x.size_bytes.is_some()));
        assert!(p.iter().any(|x| x.is_system));
        assert!(store_apps().iter().all(|x| x.is_store()));
        assert_eq!(broken(&p).len(), 2);
        assert!(!leftovers().is_empty() && !startup_entries().is_empty());
        assert_eq!(history(today).len(), 3);
    }

    #[test]
    fn demo_data_mentions_no_real_profile() {
        let me = std::env::var("USERNAME").unwrap_or_default().to_lowercase();
        if me.is_empty() || me == "alex" {
            return;
        }
        let needle = format!("\\users\\{me}\\");
        for l in leftovers() {
            assert!(!l.display.to_lowercase().contains(&needle));
        }
        for p in programs(Date {
            y: 2026,
            m: 1,
            d: 1,
        }) {
            assert!(!p.install_location.to_lowercase().contains(&needle));
        }
    }
}
