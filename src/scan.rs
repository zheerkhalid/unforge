//! The leftover scan: finds files, folders, shortcuts, registry entries,
//! services and scheduled tasks a removed program left behind.
//!
//! All decisions about *what counts as a match* live in [`crate::matcher`];
//! this module only walks the environment and asks it.

use crate::env::Env;
use crate::matcher::{reg_key_deletable, Confidence, Depth, Guard, Matcher, Other, Target};
use crate::model::{Hive, Program, RegKeyRef};
use crate::programs::{folder_size, uninstaller_path};
use crate::util::norm_path;
use crate::{appx, icons, lnk, reg, sys};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Group {
    Files,
    Shortcuts,
    Registry,
    Services,
    Tasks,
}

impl Group {
    pub const ALL: [Group; 5] = [
        Group::Files,
        Group::Shortcuts,
        Group::Registry,
        Group::Services,
        Group::Tasks,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Group::Files => "Files and folders",
            Group::Shortcuts => "Shortcuts",
            Group::Registry => "Registry",
            Group::Services => "Services",
            Group::Tasks => "Scheduled tasks",
        }
    }
}

/// What deleting a leftover means.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Path(PathBuf),
    Key(RegKeyRef),
    Value(RegKeyRef, String),
    Service(String),
    Task(String),
}

#[derive(Clone, Debug)]
pub struct Leftover {
    pub group: Group,
    /// What the user sees: a path, a registry key, a service name.
    pub display: String,
    /// Plain-language reason this was matched.
    pub reason: String,
    pub size: u64,
    pub is_dir: bool,
    pub confidence: Confidence,
    /// Name of the program it belongs to (matters for batch runs).
    pub program: String,
    pub action: Action,
}

/// The program whose leftovers are being looked for.
#[derive(Clone, Debug, Default)]
pub struct ScanTarget {
    pub name: String,
    pub publisher: String,
    pub install_location: String,
    pub uninstall_keys: Vec<RegKeyRef>,
    /// Store apps: package family name (their data folder is named after it).
    pub store_family: Option<String>,
    /// Files known to belong to the program (uninstaller, icon); their folder
    /// can stand in for a missing install location if it is named after the program.
    pub hint_files: Vec<String>,
    /// The user chose this folder by hand, so its place is not second-guessed.
    pub picked: bool,
}

impl ScanTarget {
    pub fn from_program(p: &Program) -> Self {
        let mut hint_files = Vec::new();
        if let Some(u) = uninstaller_path(p) {
            hint_files.push(u);
        }
        if let Some((icon, _)) = icons::parse_icon_spec(&p.display_icon) {
            hint_files.push(sys::expand_env(&icon));
        }
        ScanTarget {
            name: p.name.clone(),
            publisher: p.publisher.clone(),
            install_location: if p.is_store() {
                String::new()
            } else {
                sys::expand_env(&p.install_location)
            },
            uninstall_keys: p.reg_keys.clone(),
            store_family: p.appx_family_name.clone(),
            hint_files,
            picked: false,
        }
    }

    /// A target for "forced uninstall" of a folder picked by the user.
    pub fn from_folder(folder: &Path, exe: Option<&Path>) -> Self {
        let folder_name = folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = exe
            .and_then(sys::file_product)
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(folder_name);
        let publisher = exe.and_then(sys::file_company).unwrap_or_default();
        ScanTarget {
            name,
            publisher,
            install_location: folder.to_string_lossy().into_owned(),
            picked: true,
            ..Default::default()
        }
    }
}

/// Where an installed program lives. Many entries do not say; the folder of the
/// uninstaller or the icon then stands in, so that it is protected as well.
fn home_of(p: &Program) -> String {
    let location = sys::expand_env(&p.install_location);
    if !location.trim().is_empty() {
        return location;
    }
    let icon = icons::parse_icon_spec(&p.display_icon).map(|(file, _)| sys::expand_env(&file));
    uninstaller_path(p)
        .into_iter()
        .chain(icon)
        .filter(|f| Path::new(f).is_file())
        .find_map(|f| {
            Path::new(&f)
                .parent()
                .map(|d| d.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}

/// Converts the programs that stay installed into the matcher's view of them.
/// A program can be listed under more than one key, so an entry that shares a
/// key with something being removed is part of it.
pub fn others_from(programs: &[Program], removing: &[Program]) -> Vec<Other> {
    let goes = |p: &Program| {
        removing
            .iter()
            .any(|r| r.id == p.id || r.reg_keys.iter().any(|k| p.reg_keys.contains(k)))
    };
    programs
        .iter()
        .filter(|p| !p.is_store() && !goes(p))
        .map(|p| Other {
            name: p.name.clone(),
            publisher: p.publisher.clone(),
            install_dir: home_of(p),
        })
        .collect()
}

/// Services and scheduled tasks, loaded once per scan run.
#[derive(Clone, Debug, Default)]
pub struct SystemItems {
    /// `(service name, display name, image path)`
    pub services: Vec<(String, String, String)>,
    /// `(task path, command)`
    pub tasks: Vec<(String, String)>,
}

impl SystemItems {
    pub fn load() -> SystemItems {
        SystemItems {
            services: load_services(),
            tasks: load_tasks(),
        }
    }
}

fn load_services() -> Vec<(String, String, String)> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ};
    let hklm = winreg::RegKey::predef(HKEY_LOCAL_MACHINE);
    let Ok(services) = hklm.open_subkey_with_flags("SYSTEM\\CurrentControlSet\\Services", KEY_READ)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for name in services.enum_keys().flatten() {
        let Ok(key) = services.open_subkey_with_flags(&name, KEY_READ) else {
            continue;
        };
        let image: String = key.get_value("ImagePath").unwrap_or_default();
        if image.is_empty() {
            continue;
        }
        let display: String = key.get_value("DisplayName").unwrap_or_default();
        let display = if display.is_empty() || display.starts_with('@') {
            name.clone()
        } else {
            display
        };
        out.push((name, display, sys::expand_env(&image)));
    }
    out
}

fn load_tasks() -> Vec<(String, String)> {
    match sys::run_hidden(
        "schtasks.exe",
        &["/query".into(), "/xml".into(), "ONE".into()],
    ) {
        Ok(out) if out.code == 0 => parse_tasks_xml(&out.stdout),
        _ => Vec::new(),
    }
}

/// Parses the output of `schtasks /query /xml ONE`: each task is preceded by a
/// comment holding its path; we keep the first command each task runs.
pub fn parse_tasks_xml(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("<!-- \\") {
        let after = &rest[start + 5..];
        let Some(end) = after.find("-->") else { break };
        let name = after[..end].trim().to_string();
        let body_start = end + 3;
        let body_end = after[body_start..]
            .find("<!-- \\")
            .map(|i| i + body_start)
            .unwrap_or(after.len());
        let body = &after[body_start..body_end];
        if let Some(cmd) = appx::xml_tag(body, "Command") {
            if !name.is_empty() {
                out.push((name, sys::expand_env(&cmd)));
            }
        }
        rest = &after[body_end..];
    }
    out
}

struct Collector<'a> {
    guard: &'a Guard,
    depth: Depth,
    program: &'a str,
    /// Added to the reason of "Unsure" items (why they are not trusted).
    low_note: Option<String>,
    items: Vec<Leftover>,
    seen: HashSet<String>,
}

impl Collector<'_> {
    fn reason(&self, confidence: Confidence, reason: &str) -> String {
        match (&self.low_note, confidence) {
            (Some(note), Confidence::Low) => format!("{reason} ({note})"),
            _ => reason.to_string(),
        }
    }

    fn add_path(&mut self, path: &Path, group: Group, confidence: Confidence, reason: &str) {
        let display = path.to_string_lossy().into_owned();
        if !self.depth.includes(confidence) || !self.guard.allows(&display) {
            return;
        }
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return;
        };
        if !self.seen.insert(format!("p:{}", norm_path(&display))) {
            return;
        }
        self.items.push(Leftover {
            group,
            display,
            reason: self.reason(confidence, reason),
            size: 0,
            is_dir: meta.is_dir(),
            confidence,
            program: self.program.to_string(),
            action: Action::Path(path.to_path_buf()),
        });
    }

    fn add_key(&mut self, key: RegKeyRef, confidence: Confidence, reason: &str) {
        if !self.depth.includes(confidence) || !reg_key_deletable(&key.rel) || !reg::exists(&key) {
            return;
        }
        let display = key.display();
        if !self.seen.insert(format!("k:{}", display.to_lowercase())) {
            return;
        }
        self.items.push(Leftover {
            group: Group::Registry,
            display,
            reason: self.reason(confidence, reason),
            size: 0,
            is_dir: true,
            confidence,
            program: self.program.to_string(),
            action: Action::Key(key),
        });
    }

    fn add_value(&mut self, key: RegKeyRef, name: &str, confidence: Confidence, reason: &str) {
        if !self.depth.includes(confidence) {
            return;
        }
        let display = format!(
            "{}  →  {}",
            key.display(),
            if name.is_empty() { "(Default)" } else { name }
        );
        if !self.seen.insert(format!("v:{}", display.to_lowercase())) {
            return;
        }
        self.items.push(Leftover {
            group: Group::Registry,
            display,
            reason: reason.to_string(),
            size: 0,
            is_dir: false,
            confidence,
            program: self.program.to_string(),
            action: Action::Value(key, name.to_string()),
        });
    }
}

fn child_dirs(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                out.push((e.file_name().to_string_lossy().into_owned(), e.path()));
            }
        }
    }
    out
}

fn entry_count(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|e| e.flatten().count())
        .unwrap_or(usize::MAX)
}

/// Picks the install folder: the recorded one if usable, otherwise the folder
/// of the uninstaller / icon when that folder is named after the program.
fn resolve_install_dir(target: &ScanTarget, guard: &Guard, others: &[Other]) -> Option<String> {
    if let Some(dir) = guard.usable_install_dir(&target.install_location) {
        return Some(dir);
    }
    if target.store_family.is_some() {
        return None;
    }
    let probe = Matcher::new(
        &Target {
            name: target.name.clone(),
            publisher: target.publisher.clone(),
            install_dir: None,
        },
        others,
    );
    for hint in &target.hint_files {
        let Some(parent) = Path::new(hint).parent() else {
            continue;
        };
        let Some(folder_name) = parent.file_name() else {
            continue;
        };
        let parent_str = parent.to_string_lossy();
        if probe.match_name(&folder_name.to_string_lossy(), false) == Some(Confidence::High) {
            if let Some(dir) = guard.usable_install_dir(&parent_str) {
                return Some(dir);
            }
        }
    }
    None
}

/// Some installers record a folder that is not theirs alone, such as `D:\Games`
/// or a folder on the desktop. In such places the folder has to be named after
/// the program or its publisher to count as its own.
fn own_folder(
    dir: &str,
    target: &ScanTarget,
    rules: &crate::matcher::PathRules,
    others: &[Other],
) -> bool {
    if !rules.is_open_ground(dir) {
        return true;
    }
    let name = Path::new(dir)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let m = Matcher::new(
        &Target {
            name: target.name.clone(),
            publisher: target.publisher.clone(),
            install_dir: None,
        },
        others,
    );
    (m.distinctive() && m.match_name(&name, false).is_some())
        || (m.is_publisher(&name) && !m.publisher_shared())
}

/// Runs the leftover scan for one program.
#[allow(clippy::too_many_arguments)]
pub fn scan(
    env: &Env,
    target: &ScanTarget,
    others: &[Other],
    depth: Depth,
    system: &SystemItems,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Vec<Leftover> {
    let guard = Guard::new(
        env.rules.clone(),
        others.iter().map(|o| o.install_dir.clone()),
    );
    let mut install = resolve_install_dir(target, &guard, others);
    let doubtful =
        install.take_if(|dir| !target.picked && !own_folder(dir, target, &guard.rules, others));
    let matcher = Matcher::new(
        &Target {
            name: target.name.clone(),
            publisher: target.publisher.clone(),
            install_dir: install.clone(),
        },
        others,
    );
    let is_store = target.store_family.is_some();
    let mut c = Collector {
        guard: &guard,
        depth,
        program: &target.name,
        low_note: matcher.low_note(),
        items: Vec::new(),
        seen: HashSet::new(),
    };
    let cancelled = || cancel.load(Ordering::Relaxed);

    // 1. The install folder itself.
    progress("Checking the install folder");
    if let Some(dir) = &install {
        c.add_path(
            Path::new(dir),
            Group::Files,
            Confidence::High,
            "The program's install folder",
        );
    }
    if let Some(dir) = &doubtful {
        c.add_path(
            Path::new(dir),
            Group::Files,
            Confidence::Medium,
            "Recorded as the install folder, but it is not named after the program: check that nothing of yours is in it",
        );
    }

    // 2. Store apps keep their data in one well-known folder; nothing else is guessed.
    if let (Some(family), Some(packages)) = (&target.store_family, &env.packages_dir) {
        if !family.trim().is_empty() && !family.contains(['\\', '/']) {
            c.add_path(
                &packages.join(family),
                Group::Files,
                Confidence::High,
                "The Store app's data folder",
            );
        }
    }

    if !is_store {
        // 3. Folders named after the program (or inside the publisher's folder).
        let roots: Vec<&PathBuf> = env
            .program_dirs
            .iter()
            .chain(&env.common_dirs)
            .chain(&env.data_dirs)
            .collect();
        for root in roots {
            if cancelled() {
                return Vec::new();
            }
            progress(&format!("Looking in {}", root.display()));
            for (name, path) in child_dirs(root) {
                if let Some(conf) = matcher.match_name(&name, false) {
                    c.add_path(&path, Group::Files, conf, "Folder named after the program");
                } else if matcher.is_publisher(&name) {
                    scan_publisher_folder(&mut c, &matcher, &path);
                }
            }
        }

        // 4. Shortcuts.
        progress("Checking Start Menu and desktop shortcuts");
        for menu in &env.start_menus {
            scan_shortcuts(&mut c, &matcher, menu, 0, 3, false);
        }
        for desktop in &env.desktops {
            scan_shortcuts(&mut c, &matcher, desktop, 0, 0, false);
        }
        // Taskbar and Quick Launch pins survive most uninstallers as dead icons.
        for pins in &env.pin_dirs {
            scan_pins(&mut c, &matcher, pins, 0);
        }
    }

    // 5. Registry.
    for key in &target.uninstall_keys {
        c.add_key(
            key.clone(),
            Confidence::High,
            "The program's entry in the installed programs list",
        );
    }
    if !is_store {
        for root in &env.reg_roots {
            if cancelled() {
                return Vec::new();
            }
            progress(&format!(
                "Checking the registry ({})",
                RegKeyRef::new(root, "").display()
            ));
            scan_registry_root(&mut c, &matcher, root, depth, cancel);
        }
    }

    // 6. Services and scheduled tasks whose program file lives in the install folder.
    if !is_store && matcher.install_dir().is_some() {
        for (name, display, image) in &system.services {
            if matcher.text_in_install(image) {
                let label = if display == name {
                    name.clone()
                } else {
                    format!("{display} ({name})")
                };
                c.items.push(Leftover {
                    group: Group::Services,
                    display: label,
                    reason: format!("Service that runs {image}"),
                    size: 0,
                    is_dir: false,
                    confidence: Confidence::High,
                    program: target.name.clone(),
                    action: Action::Service(name.clone()),
                });
            }
        }
        for (name, command) in &system.tasks {
            if matcher.text_in_install(command) || matcher.path_in_install(command) {
                c.items.push(Leftover {
                    group: Group::Tasks,
                    display: name.clone(),
                    reason: format!("Scheduled task that runs {command}"),
                    size: 0,
                    is_dir: false,
                    confidence: Confidence::High,
                    program: target.name.clone(),
                    action: Action::Task(name.clone()),
                });
            }
        }
    }

    let mut items = c.items;
    drop_nested(&mut items);

    // Sizes last: only for what will actually be shown.
    for item in &mut items {
        if cancelled() {
            return Vec::new();
        }
        if let Action::Path(p) = &item.action {
            progress(&format!("Measuring {}", p.display()));
            item.size = folder_size(p, cancel).unwrap_or(0);
        }
    }
    items.sort_by(|a, b| {
        (a.group, a.confidence, a.display.to_lowercase()).cmp(&(
            b.group,
            b.confidence,
            b.display.to_lowercase(),
        ))
    });
    items
}

/// Removes items that live inside another listed folder / key of equal or
/// better confidence (deleting the parent already covers them).
fn drop_nested(items: &mut Vec<Leftover>) {
    let parents: Vec<(String, Confidence, bool)> = items
        .iter()
        .filter_map(|i| match &i.action {
            Action::Path(p) if i.is_dir => {
                Some((norm_path(&p.to_string_lossy()), i.confidence, true))
            }
            Action::Key(_) => Some((i.display.to_lowercase(), i.confidence, false)),
            _ => None,
        })
        .collect();
    items.retain(|i| {
        let (me, is_path) = match &i.action {
            Action::Path(p) => (norm_path(&p.to_string_lossy()), true),
            Action::Key(_) => (i.display.to_lowercase(), false),
            _ => return true,
        };
        !parents.iter().any(|(p, conf, p_is_path)| {
            *p_is_path == is_path && *conf <= i.confidence && me.starts_with(&format!("{p}\\"))
        })
    });
}

fn scan_publisher_folder(c: &mut Collector, m: &Matcher, folder: &Path) {
    let children = child_dirs(folder);
    let mut matched_high = 0usize;
    for (name, path) in &children {
        if let Some(conf) = m.match_name(name, true) {
            if conf == Confidence::High {
                matched_high += 1;
            }
            c.add_path(
                path,
                Group::Files,
                conf,
                "Folder named after the program, inside the publisher's folder",
            );
        }
    }
    // The publisher's folder itself is only offered when nothing else lives in
    // it and no other installed program shares the publisher.
    let total = entry_count(folder);
    let folder_str = folder.to_string_lossy();
    if !m.publisher_shared() && !m.holds_other_program(&folder_str) && total == matched_high {
        let reason = if total == 0 {
            "Empty folder of the program's publisher"
        } else {
            "Publisher's folder that only holds this program's data"
        };
        c.add_path(folder, Group::Files, Confidence::Medium, reason);
    }
}

fn scan_shortcuts(
    c: &mut Collector,
    m: &Matcher,
    dir: &Path,
    level: usize,
    max_level: usize,
    in_publisher: bool,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if level >= max_level && max_level == 0 {
                continue; // desktop: files only
            }
            if let Some(conf) = m.match_name(&name, in_publisher) {
                c.add_path(
                    &path,
                    Group::Shortcuts,
                    conf,
                    "Start Menu folder named after the program",
                );
            } else if level < max_level {
                let is_pub = m.is_publisher(&name);
                scan_shortcuts(c, m, &path, level + 1, max_level, in_publisher || is_pub);
            }
            continue;
        }
        let lower = name.to_lowercase();
        if !(lower.ends_with(".lnk") || lower.ends_with(".url")) {
            continue;
        }
        let bytes = match std::fs::metadata(&path) {
            Ok(meta) if meta.len() <= 1024 * 1024 => std::fs::read(&path).unwrap_or_default(),
            _ => Vec::new(),
        };
        if let Some(dir) = m.install_dir() {
            if lnk::references(&bytes, dir) {
                c.add_path(
                    &path,
                    Group::Shortcuts,
                    Confidence::High,
                    "Shortcut that opens a file in the install folder",
                );
                continue;
            }
        }
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if m.match_name(&stem, in_publisher) == Some(Confidence::High) {
            // Named after the program. If it points at a file that still exists
            // somewhere else, it may belong to something that is still installed.
            let target_alive = lnk::target(&bytes)
                .map(|t| Path::new(&t).exists())
                .unwrap_or(false);
            let (conf, reason) = if target_alive {
                (
                    Confidence::Low,
                    "Shortcut named after the program (its target still exists)",
                )
            } else {
                (Confidence::Medium, "Shortcut named after the program")
            };
            c.add_path(&path, Group::Shortcuts, conf, reason);
        }
    }
}

/// Pinned shortcuts (taskbar, Quick Launch). Only the strongest proof counts
/// here: the shortcut opens a file inside the install folder.
fn scan_pins(c: &mut Collector, m: &Matcher, dir: &Path, level: usize) {
    let Some(install) = m.install_dir() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if level < 3 {
                scan_pins(c, m, &path, level + 1);
            }
            continue;
        }
        let name = e.file_name().to_string_lossy().to_lowercase();
        if !name.ends_with(".lnk") {
            continue;
        }
        let bytes = match std::fs::metadata(&path) {
            Ok(meta) if meta.len() <= 1024 * 1024 => std::fs::read(&path).unwrap_or_default(),
            _ => continue,
        };
        if lnk::references(&bytes, install) {
            c.add_path(
                &path,
                Group::Shortcuts,
                Confidence::High,
                "Pinned shortcut that opens a file in the install folder",
            );
        }
    }
}

fn scan_registry_root(
    c: &mut Collector,
    m: &Matcher,
    root: &crate::model::RegRoot,
    depth: Depth,
    cancel: &AtomicBool,
) {
    let at = |rel: &str| RegKeyRef::new(root, rel);

    // Vendor keys: Software\<Publisher>\<Program> and Software\<Program>.
    for name in reg::subkeys(&at("")) {
        if !reg_key_deletable(&name) {
            continue; // Microsoft, Classes, Policies, ...
        }
        if let Some(conf) = m.match_name(&name, false) {
            c.add_key(at(&name), conf, "Settings key named after the program");
        } else if m.is_publisher(&name) {
            let children = reg::subkeys(&at(&name));
            let mut matched_high = 0;
            for child in &children {
                if let Some(conf) = m.match_name(child, true) {
                    if conf == Confidence::High {
                        matched_high += 1;
                    }
                    c.add_key(
                        at(&format!("{name}\\{child}")),
                        conf,
                        "Settings key named after the program, under its publisher",
                    );
                }
            }
            let has_values = reg::open(&at(&name))
                .map(|k| k.enum_values().next().is_some())
                .unwrap_or(true);
            if !m.publisher_shared() && !has_values && children.len() == matched_high {
                c.add_key(
                    at(&name),
                    Confidence::Medium,
                    "Publisher's key that only holds this program's settings",
                );
            }
        }
    }

    if m.install_dir().is_none() {
        return; // everything below needs the install folder as proof
    }
    // "App Paths" and "Classes" are shared between the 64-bit and 32-bit
    // registry views; looking at them once (not through the 32-bit view) is enough.
    let shared_view = root.view == crate::model::View::V32;

    // App Paths registrations.
    let app_paths = "Microsoft\\Windows\\CurrentVersion\\App Paths";
    let app_path_keys = if shared_view {
        Vec::new()
    } else {
        reg::subkeys(&at(app_paths))
    };
    for exe in app_path_keys {
        let key = at(&format!("{app_paths}\\{exe}"));
        let default = reg::get_string(&key, "").unwrap_or_default();
        let path = reg::get_string(&key, "Path").unwrap_or_default();
        if m.path_in_install(&sys::expand_env(&default))
            || m.path_in_install(&sys::expand_env(&path))
        {
            c.add_key(
                key,
                Confidence::High,
                "\"App Paths\" registration for a file in the install folder",
            );
        }
    }

    // Start-up commands.
    for run in [
        "Microsoft\\Windows\\CurrentVersion\\Run",
        "Microsoft\\Windows\\CurrentVersion\\RunOnce",
    ] {
        let key = at(run);
        for (name, command) in reg::string_values(&key) {
            if m.text_in_install(&sys::expand_env(&command)) {
                c.add_value(
                    key.clone(),
                    &name,
                    Confidence::High,
                    "Start-up entry that runs a file in the install folder",
                );
            }
        }
    }

    if depth == Depth::Safe || shared_view || cancel.load(Ordering::Relaxed) {
        return;
    }

    // "Open with" registrations.
    let command_of = |rel: &str| {
        let open =
            reg::get_string(&at(&format!("{rel}\\shell\\open\\command")), "").unwrap_or_default();
        let icon = reg::get_string(&at(&format!("{rel}\\DefaultIcon")), "").unwrap_or_default();
        (sys::expand_env(&open), sys::expand_env(&icon))
    };
    for exe in reg::subkeys(&at("Classes\\Applications")) {
        let rel = format!("Classes\\Applications\\{exe}");
        let (open, _) = command_of(&rel);
        if m.text_in_install(&open) {
            c.add_key(
                at(&rel),
                Confidence::Medium,
                "\"Open with\" registration that points into the install folder",
            );
        }
    }

    if depth != Depth::Deep {
        return;
    }

    // File-type handlers (ProgIDs) whose command or icon lives in the install folder.
    for (i, name) in reg::subkeys(&at("Classes")).into_iter().enumerate() {
        if i % 256 == 0 && cancel.load(Ordering::Relaxed) {
            return;
        }
        let rel = format!("Classes\\{name}");
        if !reg_key_deletable(&rel) {
            continue; // extensions (.txt), CLSID, system classes
        }
        let (open, icon) = command_of(&rel);
        if m.text_in_install(&open) || m.text_in_install(&icon) {
            c.add_key(
                at(&rel),
                Confidence::Medium,
                "File-type handler that points into the install folder",
            );
        }
    }

    // Per-user caches that remember programs by path.
    if root.hive == Hive::Hkcu {
        let mui = at("Classes\\Local Settings\\Software\\Microsoft\\Windows\\Shell\\MuiCache");
        for (name, _) in reg::string_values(&mui) {
            if m.text_in_install(&name) {
                c.add_value(
                    mui.clone(),
                    &name,
                    Confidence::Medium,
                    "Cached display name of a file in the install folder",
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_xml_parsing() {
        let xml = "<?xml version=\"1.0\"?>\r\n<Tasks>\r\n<!-- \\Vendor\\Updater -->\r\n<Task><Actions><Exec><Command>\"C:\\Program Files\\Photo Studio\\update.exe\"</Command><Arguments>/q</Arguments></Exec></Actions></Task>\r\n<!-- \\NoCommand -->\r\n<Task><Actions><ComHandler/></Actions></Task>\r\n<!-- \\Other Task -->\r\n<Task><Actions><Exec><Command>C:\\Tools\\a &amp; b\\run.exe</Command></Exec></Actions></Task></Tasks>";
        let tasks = parse_tasks_xml(xml);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].0, "\\Vendor\\Updater");
        assert_eq!(
            tasks[0].1,
            "\"C:\\Program Files\\Photo Studio\\update.exe\""
        );
        assert_eq!(
            tasks[1],
            (
                "\\Other Task".to_string(),
                "C:\\Tools\\a & b\\run.exe".to_string()
            )
        );
        assert!(parse_tasks_xml("").is_empty());
        assert!(parse_tasks_xml("<!-- \\broken").is_empty());
    }

    #[test]
    fn programs_without_a_recorded_folder_are_protected_too() {
        let base = std::env::temp_dir().join(format!("unforge-home-{}", std::process::id()));
        let vendor = base.join("Vendor");
        std::fs::create_dir_all(vendor.join("Other")).unwrap();
        let uninstaller = vendor.join("Other\\unins000.exe");
        std::fs::write(&uninstaller, b"MZ").unwrap();
        let other = Program {
            id: "o".into(),
            name: "Other".into(),
            uninstall_string: format!("\"{}\"", uninstaller.display()),
            ..Default::default()
        };
        let others = others_from(std::slice::from_ref(&other), &[]);
        let guard = Guard::new(
            Default::default(),
            others.iter().map(|o| o.install_dir.clone()),
        );
        assert!(!guard.allows(&vendor.to_string_lossy()));
        assert!(guard.allows(&base.join("Mine").to_string_lossy()));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_second_entry_of_the_removed_program_is_not_another_program() {
        let root = crate::model::RegRoot {
            hive: Hive::Hkcu,
            view: crate::model::View::Default,
            prefix: "Software".into(),
        };
        let key = |k: &str| RegKeyRef::new(&root, k);
        let program = |id: &str, keys: &[&str]| Program {
            id: id.into(),
            name: "App".into(),
            install_location: "C:\\Program Files\\App".into(),
            reg_keys: keys.iter().map(|k| key(k)).collect(),
            ..Default::default()
        };
        let removing = [program("a", &["U\\A", "U\\B"])];
        let list = [program("b", &["U\\B"]), program("c", &["U\\C"])];
        assert_eq!(others_from(&list, &removing).len(), 1);
    }

    #[test]
    fn a_collection_folder_is_not_the_programs_own() {
        let rules = crate::matcher::test_rules();
        let own = |dir: &str, name: &str, publisher: &str| {
            let t = ScanTarget {
                name: name.into(),
                publisher: publisher.into(),
                ..Default::default()
            };
            own_folder(dir, &t, &rules, &[])
        };
        assert!(!own("D:\\Games", "Star Racer", "Northwind"));
        assert!(!own(
            "C:\\Users\\sam\\Desktop\\Work",
            "Star Racer",
            "Northwind"
        ));
        assert!(!own("C:\\Users\\sam\\Stuff", "Star Racer", "Northwind"));
        assert!(own("D:\\Star Racer", "Star Racer", "Northwind"));
        assert!(own("D:\\Northwind", "Star Racer", "Northwind"));
        assert!(own("D:\\Games\\SR2", "Star Racer", "Northwind"));
        assert!(own("C:\\Program Files\\SR", "Star Racer", "Northwind"));
        assert!(own(
            "C:\\Users\\sam\\AppData\\Local\\sr",
            "Star Racer",
            "Northwind"
        ));
    }

    fn left(path: &str, conf: Confidence, dir: bool) -> Leftover {
        Leftover {
            group: Group::Files,
            display: path.into(),
            reason: String::new(),
            size: 0,
            is_dir: dir,
            confidence: conf,
            program: "P".into(),
            action: Action::Path(PathBuf::from(path)),
        }
    }

    #[test]
    fn nested_items_are_folded_into_their_parent() {
        let mut items = vec![
            left("C:\\Data\\Vendor", Confidence::Medium, true),
            left("C:\\Data\\Vendor\\App", Confidence::High, true),
            left("C:\\Data\\App", Confidence::High, true),
            left("C:\\Data\\App\\cache", Confidence::High, true),
            left("C:\\Data\\App\\x.lnk", Confidence::Medium, false),
            left("C:\\Data\\Application", Confidence::High, true),
        ];
        drop_nested(&mut items);
        let names: Vec<&str> = items.iter().map(|i| i.display.as_str()).collect();
        // The High child of a Medium parent stays (so it can be removed on its own).
        assert_eq!(
            names,
            [
                "C:\\Data\\Vendor",
                "C:\\Data\\Vendor\\App",
                "C:\\Data\\App",
                "C:\\Data\\Application"
            ]
        );
    }

    #[test]
    fn install_dir_is_only_derived_from_matching_folders() {
        let guard = Guard::new(crate::matcher::test_rules(), Vec::new());
        let mut t = ScanTarget {
            name: "Photo Studio".into(),
            hint_files: vec!["C:\\Program Files\\Photo Studio\\unins000.exe".into()],
            ..Default::default()
        };
        assert_eq!(
            resolve_install_dir(&t, &guard, &[]).as_deref(),
            Some("C:\\Program Files\\Photo Studio")
        );
        // An uninstaller that sits in a shared or unrelated folder proves nothing.
        t.hint_files = vec!["C:\\Program Files\\Common Files\\unins000.exe".into()];
        assert_eq!(resolve_install_dir(&t, &guard, &[]), None);
        t.hint_files = vec![
            "C:\\Windows\\unins000.exe".into(),
            "C:\\Tools\\Other\\unins000.exe".into(),
        ];
        assert_eq!(resolve_install_dir(&t, &guard, &[]), None);
        // A recorded but protected location is ignored.
        t.install_location = "C:\\Program Files".into();
        assert_eq!(resolve_install_dir(&t, &guard, &[]), None);
    }

    /// A throwaway machine: folders under the temp folder, and a registry
    /// prefix that does not exist (so nothing is read from the real registry).
    fn sandbox(tag: &str) -> (PathBuf, Env) {
        let base = std::env::temp_dir().join(format!("unforge-scan-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let env = Env::sandbox(&base, "Software\\UnForgeTest\\ScanUnit-Missing");
        for d in env
            .program_dirs
            .iter()
            .chain(&env.data_dirs)
            .chain(&env.start_menus)
            .chain(&env.desktops)
            .chain(&env.pin_dirs)
        {
            std::fs::create_dir_all(d).unwrap();
        }
        (base, env)
    }

    fn run(env: &Env, target: &ScanTarget, others: &[Other], depth: Depth) -> Vec<Leftover> {
        scan(
            env,
            target,
            others,
            depth,
            &SystemItems::default(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
    }

    #[test]
    fn pinned_shortcuts_into_the_install_folder_are_found() {
        let (base, env) = sandbox("pins");
        let install = env.program_dirs[0].join("Photo Studio");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::write(install.join("app.exe"), b"x").unwrap();
        let taskbar = env.pin_dirs[0].join("User Pinned\\TaskBar");
        std::fs::create_dir_all(&taskbar).unwrap();
        let ours = taskbar.join("Photo Studio.lnk");
        std::fs::write(
            &ours,
            lnk::build(&install.join("app.exe").to_string_lossy()),
        )
        .unwrap();
        // A pin for something else, and one that is merely named like the program.
        let other = taskbar.join("Other.lnk");
        std::fs::write(&other, lnk::build("C:\\Somewhere Else\\other.exe")).unwrap();
        let named = env.pin_dirs[0].join("Photo Studio.lnk");
        std::fs::write(&named, lnk::build("C:\\Somewhere Else\\ps.exe")).unwrap();

        let target = ScanTarget {
            name: "Photo Studio".into(),
            publisher: "Northwind Labs".into(),
            install_location: install.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let found = run(&env, &target, &[], Depth::Deep);
        let pins: Vec<&Leftover> = found
            .iter()
            .filter(|l| l.reason.starts_with("Pinned shortcut"))
            .collect();
        assert_eq!(pins.len(), 1, "{found:?}");
        assert_eq!(pins[0].action, Action::Path(ours));
        assert_eq!(pins[0].confidence, Confidence::High);
        assert_eq!(pins[0].group, Group::Shortcuts);
        assert!(!found
            .iter()
            .any(|l| l.action == Action::Path(other.clone())));
        assert!(!found
            .iter()
            .any(|l| l.action == Action::Path(named.clone())));
        // The pin folders themselves can never be proposed.
        assert!(env.rules.is_protected(&taskbar.to_string_lossy()));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn data_shared_with_another_installed_version_is_not_ticked() {
        let (base, env) = sandbox("sibling");
        let install = env.program_dirs[0].join("Runner 3.11");
        let shared = env.data_dirs[1].join("Runner");
        let own = env.data_dirs[1].join("Runner 3.11");
        for d in [&install, &shared, &own] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("file.bin"), b"data").unwrap();
        }
        let target = ScanTarget {
            name: "Runner 3.11.4 (64-bit)".into(),
            install_location: install.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let sibling = Other {
            name: "Runner 3.12.5 (64-bit)".into(),
            publisher: String::new(),
            install_dir: env.program_dirs[0]
                .join("Runner 3.12")
                .to_string_lossy()
                .into_owned(),
        };
        let conf_of = |found: &[Leftover], p: &Path| {
            found
                .iter()
                .find(|l| l.action == Action::Path(p.to_path_buf()))
                .map(|l| (l.confidence, l.reason.clone()))
        };

        // Alone, the shared-looking folder is simply the program's.
        let alone = run(&env, &target, &[], Depth::Deep);
        assert_eq!(conf_of(&alone, &shared).unwrap().0, Confidence::High);

        // With 3.12 still installed it is only offered in a deep scan, unticked,
        // and the reason says why.
        let others = [sibling];
        let deep = run(&env, &target, &others, Depth::Deep);
        let (conf, reason) = conf_of(&deep, &shared).unwrap();
        assert_eq!(conf, Confidence::Low);
        assert!(
            reason.contains("Runner 3.12.5 (64-bit) is still installed"),
            "{reason}"
        );
        assert_eq!(conf_of(&deep, &own).unwrap().0, Confidence::High);
        assert_eq!(conf_of(&deep, &install).unwrap().0, Confidence::High);
        let moderate = run(&env, &target, &others, Depth::Moderate);
        assert!(conf_of(&moderate, &shared).is_none());
        assert!(conf_of(&moderate, &install).is_some());
        let _ = std::fs::remove_dir_all(&base);
    }
}
