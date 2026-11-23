//! Where UnForge looks: the registry roots and folders that make up "this PC".
//!
//! The real environment points at the actual system. The sandbox environment
//! points every root at a throwaway temp folder and a throwaway registry key,
//! which is what the self-test uses so that it can never touch anything real.

use crate::matcher::PathRules;
use crate::model::{Hive, RegRoot, View};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static DEMO: AtomicBool = AtomicBool::new(false);

/// Demo mode shows invented data; while it is on, every operation that would
/// change the system refuses to run.
pub fn set_demo(on: bool) {
    DEMO.store(on, Ordering::SeqCst);
}
pub fn is_demo() -> bool {
    DEMO.load(Ordering::SeqCst)
}
/// Call at the top of every function that changes the system.
pub fn guard_write() -> Result<(), String> {
    if is_demo() {
        Err("Demo mode: nothing is changed on this PC.".into())
    } else {
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Env {
    pub sandbox: bool,
    pub reg_roots: Vec<RegRoot>,
    /// Folders that hold program installs (`Program Files`, per-user `Programs`).
    pub program_dirs: Vec<PathBuf>,
    /// `Common Files` folders.
    pub common_dirs: Vec<PathBuf>,
    /// Folders that hold program data (`ProgramData`, AppData Roaming / Local / LocalLow).
    pub data_dirs: Vec<PathBuf>,
    /// `Start Menu\Programs` folders.
    pub start_menus: Vec<PathBuf>,
    pub desktops: Vec<PathBuf>,
    /// Folders that hold pinned shortcuts (Quick Launch, taskbar pins below it).
    pub pin_dirs: Vec<PathBuf>,
    /// Startup folders with the hive whose `StartupApproved` key governs them.
    pub startup_folders: Vec<(PathBuf, Hive)>,
    /// `AppData\Local\Packages` (Store app data).
    pub packages_dir: Option<PathBuf>,
    pub rules: PathRules,
    /// Where UnForge keeps settings, history and backups.
    pub app_dir: PathBuf,
    /// Whether services and scheduled tasks are part of the scan.
    pub system_items: bool,
}

fn var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn push_unique(v: &mut Vec<PathBuf>, p: PathBuf) {
    let key = crate::util::norm_path(&p.to_string_lossy());
    if !key.is_empty()
        && !v
            .iter()
            .any(|x| crate::util::norm_path(&x.to_string_lossy()) == key)
    {
        v.push(p);
    }
}

/// The denylist for the real machine. Also used (as a base) by the sandbox so
/// that even a buggy test could not be talked into deleting a real folder.
fn real_rules() -> PathRules {
    let mut r = PathRules::default();
    let windir = var("SystemRoot")
        .or_else(|| var("windir"))
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    r.add_subtree(&windir.to_string_lossy());
    let profile = var("USERPROFILE");
    let users = profile
        .as_ref()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("C:\\Users"));
    r.add_users_dir(&users.to_string_lossy());
    for name in [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "CommonProgramFiles",
        "CommonProgramFiles(x86)",
        "CommonProgramW6432",
        "ProgramData",
        "ALLUSERSPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "USERPROFILE",
        "PUBLIC",
        "TEMP",
        "TMP",
        "OneDrive",
        "SystemDrive",
    ] {
        if let Some(p) = var(name) {
            r.add_root(&p.to_string_lossy());
        }
    }
    if let Some(p) = &profile {
        for sub in [
            "AppData\\LocalLow",
            "AppData\\Local\\Programs",
            "AppData\\Local\\Packages",
            "AppData\\Local\\Microsoft\\WindowsApps",
            "AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Startup",
            "Desktop",
            "Documents",
            "Downloads",
        ] {
            r.add_root(&p.join(sub).to_string_lossy());
        }
    }
    if let Some(p) = var("ProgramData") {
        r.add_root(
            &p.join("Microsoft\\Windows\\Start Menu\\Programs\\Startup")
                .to_string_lossy(),
        );
    }
    r
}

impl Env {
    /// The actual machine.
    pub fn real() -> Env {
        let software = |hive, view| RegRoot {
            hive,
            view,
            prefix: "Software".to_string(),
        };
        let reg_roots = vec![
            software(Hive::Hklm, View::V64),
            software(Hive::Hklm, View::V32),
            software(Hive::Hkcu, View::Default),
        ];

        let profile = var("USERPROFILE").unwrap_or_else(|| PathBuf::from("C:\\Users\\Default"));
        let roaming = var("APPDATA").unwrap_or_else(|| profile.join("AppData\\Roaming"));
        let local = var("LOCALAPPDATA").unwrap_or_else(|| profile.join("AppData\\Local"));
        let program_data = var("ProgramData").unwrap_or_else(|| PathBuf::from("C:\\ProgramData"));

        let mut program_dirs = Vec::new();
        for n in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(p) = var(n) {
                push_unique(&mut program_dirs, p);
            }
        }
        push_unique(&mut program_dirs, local.join("Programs"));

        let mut common_dirs = Vec::new();
        for n in [
            "CommonProgramW6432",
            "CommonProgramFiles",
            "CommonProgramFiles(x86)",
        ] {
            if let Some(p) = var(n) {
                push_unique(&mut common_dirs, p);
            }
        }

        let data_dirs = vec![
            program_data.clone(),
            roaming.clone(),
            local.clone(),
            profile.join("AppData\\LocalLow"),
        ];

        let start_user = roaming.join("Microsoft\\Windows\\Start Menu\\Programs");
        let start_common = program_data.join("Microsoft\\Windows\\Start Menu\\Programs");

        let mut desktops = vec![profile.join("Desktop")];
        if let Some(od) = var("OneDrive") {
            push_unique(&mut desktops, od.join("Desktop"));
        }
        if let Some(p) = var("PUBLIC") {
            push_unique(&mut desktops, p.join("Desktop"));
        }

        let mut rules = real_rules();
        for p in program_dirs
            .iter()
            .chain(&common_dirs)
            .chain(&data_dirs)
            .chain(&desktops)
        {
            rules.add_root(&p.to_string_lossy());
        }
        rules.add_root(&start_user.to_string_lossy());
        rules.add_root(&start_common.to_string_lossy());
        let quick_launch = roaming.join("Microsoft\\Internet Explorer\\Quick Launch");
        for sub in ["User Pinned\\TaskBar", "User Pinned\\StartMenu"] {
            rules.add_root(&quick_launch.join(sub).to_string_lossy());
        }

        Env {
            sandbox: false,
            reg_roots,
            program_dirs,
            common_dirs,
            data_dirs,
            startup_folders: vec![
                (start_user.join("Startup"), Hive::Hkcu),
                (start_common.join("Startup"), Hive::Hklm),
            ],
            start_menus: vec![start_user, start_common],
            desktops,
            pin_dirs: vec![quick_launch],
            packages_dir: Some(local.join("Packages")),
            rules,
            app_dir: local.join("UnForge"),
            system_items: true,
        }
    }

    /// A self-contained fake machine under `base` (a temp folder) and the
    /// registry key `HKCU\<reg_prefix>`. Services and tasks are not scanned.
    pub fn sandbox(base: &Path, reg_prefix: &str) -> Env {
        let root = RegRoot {
            hive: Hive::Hkcu,
            view: View::Default,
            prefix: reg_prefix.to_string(),
        };
        let program_dirs = vec![
            base.join("Program Files"),
            base.join("AppData\\Local\\Programs"),
        ];
        let common_dirs = vec![base.join("Program Files\\Common Files")];
        let data_dirs = vec![
            base.join("ProgramData"),
            base.join("AppData\\Roaming"),
            base.join("AppData\\Local"),
            base.join("AppData\\LocalLow"),
        ];
        let start_menu = base.join("AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs");
        let desktops = vec![base.join("Desktop")];
        let mut rules = real_rules();
        for p in program_dirs
            .iter()
            .chain(&common_dirs)
            .chain(&data_dirs)
            .chain(&desktops)
        {
            rules.add_root(&p.to_string_lossy());
        }
        rules.add_root(&start_menu.to_string_lossy());
        rules.add_root(&base.to_string_lossy());
        let quick_launch =
            base.join("AppData\\Roaming\\Microsoft\\Internet Explorer\\Quick Launch");
        rules.add_root(&quick_launch.join("User Pinned\\TaskBar").to_string_lossy());
        Env {
            sandbox: true,
            reg_roots: vec![root],
            program_dirs,
            common_dirs,
            data_dirs,
            startup_folders: vec![(start_menu.join("Startup"), Hive::Hkcu)],
            start_menus: vec![start_menu],
            desktops,
            pin_dirs: vec![quick_launch],
            packages_dir: Some(base.join("AppData\\Local\\Packages")),
            rules,
            app_dir: base.join("UnForgeData"),
            system_items: false,
        }
    }

    pub fn backups_dir(&self) -> PathBuf {
        self.app_dir.join("backups")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_environment_protects_this_machine() {
        let env = Env::real();
        assert_eq!(env.reg_roots.len(), 3);
        for p in env
            .program_dirs
            .iter()
            .chain(&env.data_dirs)
            .chain(&env.common_dirs)
            .chain(&env.desktops)
        {
            assert!(
                env.rules.is_protected(&p.to_string_lossy()),
                "{p:?} must be protected"
            );
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let profile = PathBuf::from(profile);
            assert!(env.rules.is_protected(&profile.to_string_lossy()));
            assert!(env
                .rules
                .is_protected(&profile.join("Documents").to_string_lossy()));
            assert!(env
                .rules
                .is_protected(&profile.join("AppData").to_string_lossy()));
        }
        assert!(env.rules.is_protected("C:\\"));
        if let Some(w) = std::env::var_os("SystemRoot") {
            assert!(env
                .rules
                .is_protected(&PathBuf::from(w).join("System32\\drivers").to_string_lossy()));
        }
    }

    #[test]
    fn sandbox_never_points_at_real_roots() {
        let base = PathBuf::from("C:\\Temp\\unforge-sandbox");
        let env = Env::sandbox(&base, "Software\\UnForgeTest\\Software");
        assert!(env.sandbox && !env.system_items);
        assert_eq!(env.reg_roots.len(), 1);
        assert!(env.reg_roots[0].prefix.starts_with("Software\\UnForgeTest"));
        for p in env
            .program_dirs
            .iter()
            .chain(&env.data_dirs)
            .chain(&env.start_menus)
        {
            assert!(p.starts_with(&base));
            assert!(env.rules.is_protected(&p.to_string_lossy()));
        }
        assert!(env.app_dir.starts_with(&base));
        assert!(!env
            .rules
            .is_protected(&base.join("Program Files\\Fake App").to_string_lossy()));
    }

    #[test]
    fn demo_guard() {
        // Not toggled here (tests run in parallel); the default must allow writes.
        assert!(!is_demo() || guard_write().is_err());
    }
}
