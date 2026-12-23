//! The leftover matcher and the hard denylist.
//!
//! Everything here is pure (strings in, decisions out) so it can be tested
//! exhaustively. The rules are deliberately conservative:
//!
//! * the install folder is the strongest signal;
//! * names are compared token by token, never by loose substring;
//! * shared locations, system folders, drive and profile roots, and anything
//!   that still belongs to another installed program are never proposed.

use crate::util::norm_path;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// How sure UnForge is that an item belongs to the removed program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Confidence {
    High,
    Medium,
    Low,
}

impl Confidence {
    pub fn label(self) -> &'static str {
        match self {
            Confidence::High => "Safe",
            Confidence::Medium => "Likely",
            Confidence::Low => "Unsure",
        }
    }
}

/// How far the leftover scan goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Depth {
    Safe,
    Moderate,
    Deep,
}

impl Depth {
    pub const ALL: [Depth; 3] = [Depth::Safe, Depth::Moderate, Depth::Deep];

    pub fn includes(self, c: Confidence) -> bool {
        match self {
            Depth::Safe => c == Confidence::High,
            Depth::Moderate => c != Confidence::Low,
            Depth::Deep => true,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Depth::Safe => "Safe",
            Depth::Moderate => "Moderate",
            Depth::Deep => "Deep",
        }
    }
    pub fn describe(self) -> &'static str {
        match self {
            Depth::Safe => "Only items that clearly belong to the program.",
            Depth::Moderate => "Also items that very likely belong to it. You review them first.",
            Depth::Deep => {
                "Everything that might be related, including uncertain matches. Review carefully."
            }
        }
    }
}

// ---------------------------------------------------------------------------
// File system denylist
// ---------------------------------------------------------------------------

/// Folder names that are shared by many programs or belong to Windows. A path
/// whose last component is one of these is never proposed, wherever it is.
const SHARED_NAMES: &[&str] = &[
    "microsoft",
    "microsoft shared",
    "windows",
    "windows nt",
    "windowsapps",
    "windows defender",
    "windows kits",
    "internet explorer",
    "common files",
    "system",
    "system32",
    "syswow64",
    "program files",
    "program files (x86)",
    "programdata",
    "users",
    "appdata",
    "application data",
    "roaming",
    "local",
    "locallow",
    "packages",
    "package cache",
    "temp",
    "tmp",
    "desktop",
    "documents",
    "my documents",
    "downloads",
    "pictures",
    "music",
    "videos",
    "onedrive",
    "favorites",
    "start menu",
    "programs",
    "startup",
    "default",
    "public",
    "all users",
    "installer",
    "drivers",
    "fonts",
    "$recycle.bin",
    "system volume information",
    "recovery",
    "boot",
];

/// The hard denylist for files and folders.
#[derive(Clone, Debug, Default)]
pub struct PathRules {
    /// These exact folders and all of their ancestors are protected.
    roots: Vec<String>,
    /// These folders and everything inside them are protected.
    subtrees: Vec<String>,
    /// Folders that hold user profiles: their direct children are protected.
    users_dirs: Vec<String>,
}

impl PathRules {
    pub fn add_root(&mut self, p: &str) {
        let n = norm_path(p);
        if !n.is_empty() && !self.roots.contains(&n) {
            self.roots.push(n);
        }
    }
    pub fn add_subtree(&mut self, p: &str) {
        let n = norm_path(p);
        if !n.is_empty() && !self.subtrees.contains(&n) {
            self.subtrees.push(n);
        }
    }
    pub fn add_users_dir(&mut self, p: &str) {
        let n = norm_path(p);
        if !n.is_empty() && !self.users_dirs.contains(&n) {
            self.users_dirs.push(n.clone());
            self.add_root(&n);
        }
    }

    /// True when `path` sits where people keep their own folders: directly on a
    /// drive (`D:\\Games`), in a user profile, or on the desktop and the like.
    pub fn is_open_ground(&self, path: &str) -> bool {
        let n = norm_path(path);
        let Some((parent, _)) = n.rsplit_once('\\') else {
            return false;
        };
        if parent.len() == 2 && parent.ends_with(':') {
            return true;
        }
        self.users_dirs
            .iter()
            .filter_map(|u| parent.strip_prefix(&format!("{u}\\")))
            .any(|rest| {
                let mut parts = rest.split('\\').skip(1);
                match (parts.next(), parts.next()) {
                    (None, _) => true,
                    (Some(sub), None) => {
                        matches!(sub, "desktop" | "documents" | "downloads" | "onedrive")
                    }
                    _ => false,
                }
            })
    }

    /// True when `path` must never be deleted, whatever matched it.
    pub fn is_protected(&self, path: &str) -> bool {
        let n = norm_path(path);
        // Must be an absolute local path: `x:\something`.
        let b = n.as_bytes();
        if b.len() < 4 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
            return true; // empty, relative, drive root (`c:`) or UNC path
        }
        let comps: Vec<&str> = n[3..].split('\\').collect();
        if comps
            .iter()
            .any(|c| c.is_empty() || *c == "." || *c == ".." || c.trim() != *c)
        {
            return true;
        }
        if comps
            .iter()
            .any(|c| c.contains(['*', '?', '<', '>', '|', '"']))
        {
            return true;
        }
        let last = comps[comps.len() - 1];
        if SHARED_NAMES.contains(&last) {
            return true;
        }
        for s in &self.subtrees {
            if n == *s || n.starts_with(&format!("{s}\\")) {
                return true;
            }
        }
        for r in &self.roots {
            if n == *r || r.starts_with(&format!("{n}\\")) {
                return true;
            }
        }
        for u in &self.users_dirs {
            // c:\users\<anyone> is a profile root.
            if let Some(rest) = n.strip_prefix(&format!("{u}\\")) {
                if !rest.contains('\\') {
                    return true;
                }
            }
        }
        false
    }
}

/// The denylist plus the folders of every *other* installed program.
#[derive(Clone, Debug, Default)]
pub struct Guard {
    pub rules: PathRules,
    /// Normalised install folders of the programs that stay installed.
    pub other_dirs: Vec<String>,
}

impl Guard {
    pub fn new(rules: PathRules, other_dirs: impl IntoIterator<Item = String>) -> Self {
        let other_dirs = other_dirs
            .into_iter()
            .map(|d| norm_path(&d))
            .filter(|d| !d.is_empty())
            .collect();
        Guard { rules, other_dirs }
    }

    /// A path may be deleted only if it is not protected and does not contain
    /// (or equal) the install folder of a program that stays installed.
    pub fn allows(&self, path: &str) -> bool {
        if self.rules.is_protected(path) {
            return false;
        }
        let n = norm_path(path);
        !self
            .other_dirs
            .iter()
            .any(|o| *o == n || o.starts_with(&format!("{n}\\")))
    }

    /// Returns the install folder if it is usable as a deletion target.
    pub fn usable_install_dir(&self, raw: &str) -> Option<String> {
        let t = raw
            .trim()
            .trim_matches('"')
            .trim()
            .trim_end_matches(['\\', '/'])
            .replace('/', "\\");
        if t.is_empty() || !self.allows(&t) {
            None
        } else {
            Some(t)
        }
    }
}

// ---------------------------------------------------------------------------
// Registry denylist
// ---------------------------------------------------------------------------

const CLASS_ROOTS: &[&str] = &[
    "*",
    "clsid",
    "interface",
    "typelib",
    "appid",
    "directory",
    "folder",
    "drive",
    "applications",
    "allfilesystemobjects",
    "systemfileassociations",
    "local settings",
    "mime",
    "protocols",
    "wow6432node",
    "activatableclasses",
    "extensions",
    "packagedcom",
    "component categories",
    "installer",
    "record",
    "unknown",
    "lnkfile",
    "exefile",
    "dllfile",
    "batfile",
    "cmdfile",
    "comfile",
    "regfile",
    "txtfile",
    "inifile",
    "http",
    "https",
    "ftp",
    "file",
    "mailto",
];

fn reg_comps(rel: &str) -> Vec<String> {
    let mut comps: Vec<String> = rel
        .split('\\')
        .map(|c| c.trim().to_lowercase())
        .filter(|c| !c.is_empty())
        .collect();
    if comps.first().map(|c| c == "wow6432node").unwrap_or(false) {
        comps.remove(0);
    }
    comps
}

/// Whether a key (path relative to a `Software` root) has a shape UnForge is
/// ever allowed to delete. Vendor keys are fine; anything under `Microsoft`,
/// `Classes` or `Policies` is refused except a few precise, per-program slots.
pub fn reg_key_deletable(rel: &str) -> bool {
    let c = reg_comps(rel);
    if c.is_empty() {
        return false;
    }
    match c[0].as_str() {
        "microsoft" => {
            c.len() == 5
                && c[1] == "windows"
                && c[2] == "currentversion"
                && (c[3] == "uninstall" || c[3] == "app paths")
        }
        "classes" => {
            (c.len() == 2 && !c[1].starts_with('.') && !CLASS_ROOTS.contains(&c[1].as_str()))
                || (c.len() == 3 && c[1] == "applications")
        }
        "policies" | "wow6432node" | "clients" | "registeredapplications" | "odbc" | "windows" => {
            false
        }
        _ => true,
    }
}

/// Keys that are lists of independent values (start-up commands, caches) where
/// deleting a single value is the right operation.
pub fn reg_value_list_key(rel: &str) -> bool {
    let c = reg_comps(rel).join("\\");
    matches!(
        c.as_str(),
        "microsoft\\windows\\currentversion\\run"
            | "microsoft\\windows\\currentversion\\runonce"
            | "microsoft\\windows\\currentversion\\explorer\\startupapproved\\run"
            | "microsoft\\windows\\currentversion\\explorer\\startupapproved\\run32"
            | "microsoft\\windows\\currentversion\\explorer\\startupapproved\\startupfolder"
            | "classes\\local settings\\software\\microsoft\\windows\\shell\\muicache"
            | "microsoft\\windows nt\\currentversion\\appcompatflags\\compatibility assistant\\store"
    )
}

// ---------------------------------------------------------------------------
// Name matching
// ---------------------------------------------------------------------------

/// Words that carry no identity in a program name.
const NAME_STOP: &[&str] = &[
    "x64", "x86", "amd64", "arm64", "64bit", "32bit", "bit", "version", "ver", "edition", "the",
    "for", "and", "of",
];

/// Words that carry no identity in a publisher name.
const PUBLISHER_STOP: &[&str] = &[
    "inc",
    "llc",
    "ltd",
    "corp",
    "corporation",
    "co",
    "gmbh",
    "company",
    "limited",
    "software",
    "technologies",
    "technology",
    "systems",
    "the",
    "team",
    "project",
    "developers",
    "foundation",
    "labs",
    "studios",
    "and",
    "sa",
    "srl",
    "bv",
    "ag",
    "pty",
];

/// Names too generic to match on their own outside the install or publisher folder.
const GENERIC: &[&str] = &[
    "setup",
    "update",
    "updater",
    "install",
    "installer",
    "uninstall",
    "app",
    "apps",
    "application",
    "program",
    "tools",
    "tool",
    "driver",
    "drivers",
    "player",
    "client",
    "launcher",
    "helper",
    "service",
    "manager",
    "runtime",
    "common",
    "shared",
    "data",
    "cache",
    "config",
    "temp",
    "bin",
    "lib",
    "desktop",
    "windows",
    "microsoft",
    "system",
    "user",
    "users",
    "default",
    "local",
    "games",
    "game",
    "media",
    "office",
    "web",
    "browser",
    "mail",
    "music",
    "video",
    "photos",
    "notes",
    "plugins",
    "plugin",
    "extensions",
    "backup",
    "logs",
    "log",
];

#[derive(Clone, Debug, Default, PartialEq)]
struct NameKey {
    /// All letters and digits, lower-case, concatenated.
    full: String,
    /// Identity-carrying words in order.
    core: Vec<String>,
    /// Numeric words (versions, years).
    nums: Vec<String>,
    /// Symbols that are part of a name's identity ("C++", "C#", "Notepad++").
    marks: String,
}

fn is_numeric_word(w: &str) -> bool {
    let digits = w.strip_prefix('v').unwrap_or(w);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn name_key(s: &str, stop: &[&str]) -> NameKey {
    let lower = s.to_lowercase();
    let mut key = NameKey {
        marks: lower.chars().filter(|c| matches!(c, '+' | '#')).collect(),
        ..Default::default()
    };
    for w in lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        key.full.push_str(w);
        if is_numeric_word(w) {
            key.nums.push(w.trim_start_matches('v').to_string());
        } else if !stop.contains(&w) {
            key.core.push(w.to_string());
        }
    }
    key
}

/// What is being removed.
#[derive(Clone, Debug, Default)]
pub struct Target {
    pub name: String,
    pub publisher: String,
    /// Already validated with [`Guard::usable_install_dir`].
    pub install_dir: Option<String>,
}

/// A program that stays installed.
#[derive(Clone, Debug, Default)]
pub struct Other {
    pub name: String,
    pub publisher: String,
    pub install_dir: String,
}

#[derive(Clone, Debug)]
pub struct Matcher {
    name: NameKey,
    publisher: NameKey,
    /// Name words with the publisher's words removed ("Contoso Notes" by Contoso -> "notes").
    name_without_publisher: Vec<String>,
    install_dir: Option<String>,
    other_names: HashSet<String>,
    other_dirs: Vec<String>,
    publisher_shared: bool,
    /// Programs that stay installed and differ from this one only by version
    /// numbers or 32/64-bit ("Tool 3" next to "Tool 4"): `(name, its numbers)`.
    siblings: Vec<(String, Vec<String>)>,
}

impl Matcher {
    pub fn new(target: &Target, others: &[Other]) -> Self {
        let name = name_key(&target.name, NAME_STOP);
        let publisher = name_key(&target.publisher, PUBLISHER_STOP);
        let name_without_publisher: Vec<String> = name
            .core
            .iter()
            .filter(|w| !publisher.core.contains(w))
            .cloned()
            .collect();
        let mut other_names = HashSet::new();
        let mut publisher_shared = false;
        let mut siblings = Vec::new();
        for o in others {
            let k = name_key(&o.name, NAME_STOP);
            if !name.core.is_empty() && k.core == name.core && k.marks == name.marks {
                siblings.push((o.name.clone(), k.nums.clone()));
            }
            if !k.full.is_empty() && k.full != name.full {
                other_names.insert(k.full);
            }
            let pk = name_key(&o.publisher, PUBLISHER_STOP);
            if !publisher.core.is_empty() && pk.core == publisher.core {
                publisher_shared = true;
            }
        }
        Matcher {
            name,
            publisher,
            name_without_publisher,
            install_dir: target
                .install_dir
                .as_deref()
                .map(norm_path)
                .filter(|d| !d.is_empty()),
            other_names,
            other_dirs: others
                .iter()
                .map(|o| norm_path(&o.install_dir))
                .filter(|d| !d.is_empty())
                .collect(),
            publisher_shared,
            siblings,
        }
    }

    /// Another version (or the 32/64-bit twin) of this program that stays
    /// installed. Folders and keys named after the program are then shared.
    pub fn sibling(&self) -> Option<&str> {
        self.siblings.first().map(|(name, _)| name.as_str())
    }

    /// With a sibling installed, a name match is only trusted when the
    /// candidate carries a number that is ours and not the sibling's
    /// ("Tool 3" while "Tool 4" stays); a plain "Tool" is shared.
    fn cap_for_siblings(&self, c: &NameKey, conf: Confidence) -> Confidence {
        if self.siblings.is_empty() {
            return conf;
        }
        let ours_alone = c.nums.iter().any(|n| {
            self.name.nums.contains(n) && !self.siblings.iter().any(|(_, nums)| nums.contains(n))
        });
        if ours_alone {
            conf
        } else {
            Confidence::Low
        }
    }

    /// False for names such as "Setup" or "App" that would match far too much.
    pub fn distinctive(&self) -> bool {
        let joined: usize = self.name.core.iter().map(|w| w.chars().count()).sum();
        joined >= 4 && !(self.name.core.len() == 1 && GENERIC.contains(&self.name.core[0].as_str()))
    }

    /// Another installed program has the same publisher, so the publisher's
    /// folders and keys are shared and must stay.
    pub fn publisher_shared(&self) -> bool {
        self.publisher_shared
    }

    /// Is `candidate` (a folder or key name) the publisher's own folder?
    pub fn is_publisher(&self, candidate: &str) -> bool {
        let c = name_key(candidate, PUBLISHER_STOP);
        if c.full.is_empty() || self.publisher.full.is_empty() {
            return false;
        }
        if c.full == self.publisher.full {
            return true;
        }
        let len: usize = self.publisher.core.iter().map(|w| w.len()).sum();
        len >= 3 && !self.publisher.core.is_empty() && c.core == self.publisher.core
    }

    /// Compares a folder / key name with the program name.
    ///
    /// `in_publisher` is true when the candidate sits directly inside the
    /// publisher's folder, which makes short product names trustworthy.
    pub fn match_name(&self, candidate: &str, in_publisher: bool) -> Option<Confidence> {
        let c = name_key(candidate, NAME_STOP);
        let conf = self
            .match_key(&c, in_publisher)
            .map(|conf| self.cap_for_siblings(&c, conf))?;
        // A program named like its publisher: with other programs of that
        // publisher installed, the folder of that name is theirs too.
        if self.named_like_shared_publisher(candidate, in_publisher) {
            return Some(Confidence::Low);
        }
        Some(conf)
    }

    fn named_like_shared_publisher(&self, candidate: &str, in_publisher: bool) -> bool {
        // "Runner 3.11" names one version, "Runner" everything of that publisher.
        let numbered = name_key(candidate, PUBLISHER_STOP)
            .nums
            .iter()
            .any(|n| !self.publisher.nums.contains(n));
        !in_publisher && self.publisher_shared && !numbered && self.is_publisher(candidate)
    }

    /// Why "Unsure" matches of this program are not trusted, if there is a
    /// reason that holds for all of them.
    pub fn low_note(&self) -> Option<String> {
        if let Some(other) = self.sibling() {
            return Some(format!("{other} is still installed and may share it"));
        }
        (self.publisher_shared && self.publisher.core == self.name.core).then(|| {
            "other programs of this publisher are still installed and may share it".to_string()
        })
    }

    fn match_key(&self, c: &NameKey, in_publisher: bool) -> Option<Confidence> {
        if c.full.is_empty() || self.name.full.is_empty() {
            return None;
        }
        // Never claim something that is named exactly like another installed program.
        if self.other_names.contains(&c.full) {
            return None;
        }
        // A version number in the candidate must be one of ours ("Tool 3" vs "Tool 4").
        let nums_ok = c.nums.iter().all(|n| self.name.nums.contains(n));
        let trusted = in_publisher || self.distinctive();

        let exact = c.full == self.name.full
            || (nums_ok && !self.name.core.is_empty() && c.core == self.name.core)
            || (in_publisher
                && nums_ok
                && !self.name_without_publisher.is_empty()
                && c.core == self.name_without_publisher);
        if exact {
            return Some(if !trusted {
                Confidence::Low
            } else if c.marks != self.name.marks {
                // "Notepad" is not quite "Notepad++": show it, but do not tick it.
                Confidence::Medium
            } else {
                Confidence::High
            });
        }
        if !trusted || !nums_ok || c.core.is_empty() || self.name.core.is_empty() {
            return None;
        }

        // Close: every word of the program name is there, extras are only the
        // publisher's words ("Contoso Photo Studio" for "Photo Studio").
        let needed: &[String] = if in_publisher && !self.name_without_publisher.is_empty() {
            &self.name_without_publisher
        } else {
            &self.name.core
        };
        let has_all = needed.iter().all(|w| c.core.contains(w));
        let extras_ok = c
            .core
            .iter()
            .all(|w| self.name.core.contains(w) || self.publisher.core.contains(w));
        if has_all && extras_ok {
            return Some(Confidence::Medium);
        }

        // Partial: the candidate is made only of our words and covers most of
        // the name ("Photo Studio" for "Photo Studio Pro").
        let only_ours = c
            .core
            .iter()
            .all(|w| self.name.core.contains(w) || self.publisher.core.contains(w));
        let covered: usize = self
            .name
            .core
            .iter()
            .filter(|w| c.core.contains(w))
            .map(|w| w.len())
            .sum();
        let total: usize = self.name.core.iter().map(|w| w.len()).sum();
        if only_ours && covered >= 4 && covered * 10 >= total * 6 {
            return Some(Confidence::Low);
        }
        None
    }

    pub fn install_dir(&self) -> Option<&str> {
        self.install_dir.as_deref()
    }

    /// True when `path` is the install folder or inside it.
    pub fn path_in_install(&self, path: &str) -> bool {
        match &self.install_dir {
            Some(d) => {
                let p = norm_path(path);
                p == *d || p.starts_with(&format!("{d}\\"))
            }
            None => false,
        }
    }

    /// True when a command line / registry text refers to a file inside the install folder.
    pub fn text_in_install(&self, text: &str) -> bool {
        match &self.install_dir {
            Some(d) => {
                let t = text.replace('/', "\\").to_lowercase();
                let needle = format!("{d}\\");
                // The match must start a path (not be the tail of a longer folder name).
                t.match_indices(&needle).any(|(i, _)| {
                    i == 0
                        || !t[..i]
                            .chars()
                            .next_back()
                            .map(|c| c.is_alphanumeric() || c == '\\')
                            .unwrap_or(false)
                })
            }
            None => false,
        }
    }

    /// True when `path` contains or equals the folder of a program that stays.
    pub fn holds_other_program(&self, path: &str) -> bool {
        let n = norm_path(path);
        self.other_dirs
            .iter()
            .any(|o| *o == n || o.starts_with(&format!("{n}\\")))
    }
}

#[cfg(test)]
pub(crate) fn test_rules() -> PathRules {
    let mut r = PathRules::default();
    r.add_subtree("C:\\Windows");
    r.add_users_dir("C:\\Users");
    for p in [
        "C:\\Program Files",
        "C:\\Program Files (x86)",
        "C:\\Program Files\\Common Files",
        "C:\\Program Files (x86)\\Common Files",
        "C:\\ProgramData",
        "C:\\Users\\sam",
        "C:\\Users\\sam\\AppData\\Roaming",
        "C:\\Users\\sam\\AppData\\Local",
        "C:\\Users\\sam\\AppData\\LocalLow",
        "C:\\Users\\sam\\AppData\\Local\\Programs",
        "C:\\Users\\sam\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs",
        "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs",
        "C:\\Users\\sam\\Desktop",
        "C:\\Users\\Public\\Desktop",
    ] {
        r.add_root(p);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_named_like_its_publisher_does_not_claim_the_shared_folder() {
        let target = Target {
            name: "Contoso".into(),
            publisher: "Contoso Ltd".into(),
            install_dir: None,
        };
        let other = Other {
            name: "Contoso Notes".into(),
            publisher: "Contoso Ltd".into(),
            install_dir: String::new(),
        };
        let shared = Matcher::new(&target, &[other]);
        assert_eq!(shared.match_name("Contoso", false), Some(Confidence::Low));
        assert!(shared.low_note().is_some());
        // Inside the publisher's folder it is the program's own folder.
        assert_eq!(shared.match_name("Contoso", true), Some(Confidence::High));
        let alone = Matcher::new(&target, &[]);
        assert_eq!(alone.match_name("Contoso", false), Some(Confidence::High));
        assert!(alone.low_note().is_none());
    }

    #[test]
    fn denylist_blocks_roots_and_system_folders() {
        let r = test_rules();
        for p in [
            "",
            "C:",
            "C:\\",
            "D:\\",
            "relative\\path",
            "\\\\server\\share\\App",
            "C:\\Windows",
            "C:\\Windows\\System32",
            "C:\\Windows\\System32\\drivers\\etc",
            "c:\\windows\\Installer\\{abc}",
            "C:\\Program Files",
            "C:\\Program Files (x86)",
            "C:\\PROGRAM FILES\\",
            "C:\\Program Files\\Common Files",
            "C:\\Program Files (x86)\\Common Files",
            "C:\\ProgramData",
            "C:\\Users",
            "C:\\Users\\sam",
            "C:\\Users\\someone-else",
            "C:\\Users\\Public",
            "C:\\Users\\sam\\AppData",
            "C:\\Users\\sam\\AppData\\Roaming",
            "C:\\Users\\sam\\AppData\\Local",
            "C:\\Users\\sam\\AppData\\LocalLow",
            "C:\\Users\\sam\\AppData\\Local\\Temp",
            "C:\\Users\\sam\\AppData\\Local\\Packages",
            "C:\\Users\\sam\\AppData\\Local\\Programs",
            "C:\\Users\\sam\\Desktop",
            "C:\\Users\\sam\\Documents",
            "C:\\Users\\sam\\Downloads",
            "C:\\Users\\sam\\AppData\\Roaming\\Microsoft",
            "C:\\Users\\sam\\AppData\\Roaming\\Microsoft\\Windows",
            "C:\\Users\\sam\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu",
            "C:\\Users\\sam\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs",
            "C:\\Users\\sam\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Startup",
            "C:\\ProgramData\\Microsoft",
            "C:\\Program Files\\Microsoft",
            "C:\\Program Files\\WindowsApps",
            "C:\\Program Files\\Common Files\\Microsoft Shared",
            "C:\\Program Files\\Common Files\\System",
            "D:\\Games\\..\\Windows",
            "C:\\Apps\\.\\Foo",
            "C:\\Apps\\*",
            "D:\\$Recycle.Bin",
            "D:\\System Volume Information",
            "E:\\Windows",
            "E:\\Program Files",
        ] {
            assert!(r.is_protected(p), "must be protected: {p:?}");
        }
    }

    #[test]
    fn denylist_allows_real_program_folders() {
        let r = test_rules();
        for p in [
            "C:\\Program Files\\Photo Studio",
            "C:\\Program Files (x86)\\Northwind\\Photo Studio",
            "C:\\Program Files\\Common Files\\Northwind",
            "C:\\ProgramData\\Photo Studio",
            "C:\\Users\\sam\\AppData\\Roaming\\Photo Studio",
            "C:\\Users\\sam\\AppData\\Local\\Programs\\Code Editor",
            "C:\\Users\\sam\\AppData\\Local\\Microsoft\\Photo Studio",
            "C:\\Users\\sam\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Photo Studio",
            "C:\\Users\\sam\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Photo Studio.lnk",
            "C:\\Users\\sam\\Desktop\\Photo Studio.lnk",
            "D:\\Games\\Space Game",
            "C:\\Tools",
        ] {
            assert!(!r.is_protected(p), "must be allowed: {p:?}");
        }
    }

    #[test]
    fn guard_protects_folders_holding_other_programs() {
        let g = Guard::new(
            test_rules(),
            [
                "C:\\Program Files\\Northwind\\Code Editor".to_string(),
                "D:\\Apps\\Other\\".to_string(),
            ],
        );
        // The publisher folder still contains another installed program.
        assert!(!g.allows("C:\\Program Files\\Northwind"));
        assert!(!g.allows("C:\\Program Files\\Northwind\\Code Editor"));
        assert!(!g.allows("D:\\Apps"));
        assert!(!g.allows("d:\\apps\\other"));
        assert!(g.allows("C:\\Program Files\\Northwind\\Photo Studio"));
        assert!(g.allows("C:\\Program Files\\Northwind\\Code Editor Extras"));
        // Still subject to the hard denylist.
        assert!(!g.allows("C:\\Windows\\Temp\\x"));
    }

    #[test]
    fn install_dir_validation() {
        let g = Guard::new(
            test_rules(),
            ["C:\\Program Files\\Suite\\Other".to_string()],
        );
        assert_eq!(
            g.usable_install_dir("\"C:\\Program Files\\Photo Studio\\\"")
                .as_deref(),
            Some("C:\\Program Files\\Photo Studio")
        );
        assert_eq!(
            g.usable_install_dir("C:/Tools/App/").as_deref(),
            Some("C:\\Tools\\App")
        );
        assert_eq!(g.usable_install_dir(""), None);
        assert_eq!(g.usable_install_dir("C:\\"), None);
        assert_eq!(g.usable_install_dir("C:\\Program Files"), None);
        assert_eq!(g.usable_install_dir("C:\\Program Files\\"), None);
        assert_eq!(g.usable_install_dir("C:\\Windows\\System32"), None);
        assert_eq!(g.usable_install_dir("C:\\Users\\sam"), None);
        assert_eq!(g.usable_install_dir("C:\\Users\\sam\\AppData\\Local"), None);
        assert_eq!(
            g.usable_install_dir("C:\\Program Files\\Suite"),
            None,
            "holds another program"
        );
    }

    #[test]
    fn registry_denylist() {
        for k in [
            "",
            "Microsoft",
            "Microsoft\\Windows",
            "Microsoft\\Windows\\CurrentVersion",
            "Microsoft\\Windows\\CurrentVersion\\Run",
            "Microsoft\\Windows\\CurrentVersion\\Uninstall",
            "Microsoft\\Windows\\CurrentVersion\\App Paths",
            "Microsoft\\Windows\\CurrentVersion\\Uninstall\\App\\Sub",
            "Microsoft\\Windows NT\\CurrentVersion\\Winlogon",
            "Microsoft\\Office",
            "Microsoft\\Photo Studio",
            "Classes",
            "Classes\\.txt",
            "Classes\\CLSID",
            "Classes\\CLSID\\{00000000-0000-0000-0000-000000000000}",
            "Classes\\*",
            "Classes\\Directory",
            "Classes\\Applications",
            "Classes\\exefile",
            "Classes\\PhotoStudio.Document\\shell",
            "Policies",
            "Policies\\Northwind",
            "WOW6432Node",
            "WOW6432Node\\Microsoft",
            "WOW6432Node\\Classes\\CLSID",
            "Clients\\StartMenuInternet",
            "RegisteredApplications",
        ] {
            assert!(!reg_key_deletable(k), "must be refused: {k:?}");
        }
        for k in [
            "Northwind",
            "Northwind\\Photo Studio",
            "WOW6432Node\\Northwind\\Photo Studio",
            "Microsoft\\Windows\\CurrentVersion\\Uninstall\\PhotoStudio_is1",
            "microsoft\\windows\\currentversion\\app paths\\photostudio.exe",
            "WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}",
            "Classes\\PhotoStudio.Document",
            "Classes\\Applications\\photostudio.exe",
        ] {
            assert!(reg_key_deletable(k), "must be allowed: {k:?}");
        }
    }

    #[test]
    fn value_list_keys() {
        assert!(reg_value_list_key(
            "Microsoft\\Windows\\CurrentVersion\\Run"
        ));
        assert!(reg_value_list_key(
            "WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\RunOnce"
        ));
        assert!(reg_value_list_key(
            "Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run32"
        ));
        assert!(!reg_value_list_key("Microsoft\\Windows\\CurrentVersion"));
        assert!(!reg_value_list_key(
            "Microsoft\\Windows NT\\CurrentVersion\\Winlogon"
        ));
        assert!(!reg_value_list_key("Northwind\\Photo Studio"));
    }

    fn matcher(
        name: &str,
        publisher: &str,
        dir: Option<&str>,
        others: &[(&str, &str, &str)],
    ) -> Matcher {
        let others: Vec<Other> = others
            .iter()
            .map(|(n, p, d)| Other {
                name: n.to_string(),
                publisher: p.to_string(),
                install_dir: d.to_string(),
            })
            .collect();
        Matcher::new(
            &Target {
                name: name.into(),
                publisher: publisher.into(),
                install_dir: dir.map(String::from),
            },
            &others,
        )
    }

    #[test]
    fn exact_names_match_with_high_confidence() {
        let m = matcher("Photo Studio 4.2 (x64)", "Northwind Labs Inc.", None, &[]);
        assert_eq!(m.match_name("Photo Studio", false), Some(Confidence::High));
        assert_eq!(m.match_name("photo-studio", false), Some(Confidence::High));
        assert_eq!(
            m.match_name("PhotoStudio", false),
            None,
            "different tokens: not guessed"
        );
        assert_eq!(
            m.match_name("Photo Studio 4", false),
            Some(Confidence::High)
        );
        assert_eq!(
            m.match_name("Photo Studio 5", false),
            None,
            "a different version is someone else's"
        );
        assert_eq!(
            m.match_name("Northwind Photo Studio", false),
            Some(Confidence::Medium)
        );
        assert_eq!(m.match_name("Photo", false), None);
        assert_eq!(m.match_name("Studio", false), None);
        assert_eq!(m.match_name("Photo Studio Extras", false), None);
        assert_eq!(m.match_name("Video Studio", false), None);
        assert_eq!(m.match_name("", false), None);
        assert_eq!(m.match_name("---", false), None);
    }

    #[test]
    fn publisher_folder_detection() {
        let m = matcher("Photo Studio", "Northwind Labs Inc.", None, &[]);
        assert!(m.is_publisher("Northwind"));
        assert!(m.is_publisher("Northwind Labs"));
        assert!(m.is_publisher("northwind labs inc"));
        assert!(!m.is_publisher("Northwinds"));
        assert!(!m.is_publisher("Labs"));
        assert!(!m.is_publisher(""));
        let no_pub = matcher("Photo Studio", "", None, &[]);
        assert!(!no_pub.is_publisher(""));
        assert!(!no_pub.is_publisher("Inc"));
    }

    #[test]
    fn product_names_inside_the_publisher_folder() {
        let m = matcher("Northwind Notes", "Northwind", None, &[]);
        assert_eq!(m.match_name("Notes", true), Some(Confidence::High));
        assert_eq!(
            m.match_name("Notes", false),
            None,
            "too generic outside the publisher folder"
        );
        assert_eq!(
            m.match_name("Northwind Notes", false),
            Some(Confidence::High)
        );
        assert_eq!(m.match_name("Sheets", true), None);
    }

    #[test]
    fn generic_names_never_match_at_top_level() {
        let m = matcher("Setup", "", None, &[]);
        assert!(!m.distinctive());
        assert_eq!(m.match_name("Setup", false), Some(Confidence::Low));
        assert_eq!(m.match_name("Setup", true), Some(Confidence::High));
        let m = matcher("Go", "", None, &[]);
        assert!(!m.distinctive());
        assert_eq!(m.match_name("Go", false), Some(Confidence::Low));
        assert_eq!(m.match_name("Go Tools", false), None);
    }

    #[test]
    fn other_installed_programs_are_never_claimed() {
        let m = matcher(
            "Photo Studio",
            "Northwind",
            Some("C:\\Program Files\\Northwind\\Photo Studio"),
            &[
                (
                    "Photo Studio Pro",
                    "Northwind",
                    "C:\\Program Files\\Northwind\\Photo Studio Pro",
                ),
                ("Studio", "Someone", "D:\\Studio"),
            ],
        );
        assert!(m.publisher_shared());
        assert_eq!(m.match_name("Photo Studio Pro", false), None);
        assert_eq!(m.match_name("Studio", false), None);
        assert_eq!(m.match_name("Photo Studio", false), Some(Confidence::High));
        assert!(m.holds_other_program("C:\\Program Files\\Northwind"));
        assert!(m.holds_other_program("d:\\studio"));
        assert!(!m.holds_other_program("C:\\Program Files\\Northwind\\Photo Studio"));

        let alone = matcher(
            "Photo Studio",
            "Northwind",
            None,
            &[("Code Editor", "Contoso", "C:\\CE")],
        );
        assert!(!alone.publisher_shared());
    }

    #[test]
    fn install_folder_signals() {
        let m = matcher(
            "Photo Studio",
            "Northwind",
            Some("C:\\Program Files\\Photo Studio\\"),
            &[],
        );
        assert!(m.path_in_install("c:/program files/photo studio/bin/app.exe"));
        assert!(m.path_in_install("C:\\Program Files\\Photo Studio"));
        assert!(!m.path_in_install("C:\\Program Files\\Photo Studio Pro\\app.exe"));
        assert!(m.text_in_install("\"C:\\Program Files\\Photo Studio\\app.exe\" --tray"));
        assert!(m.text_in_install("rundll32.exe C:\\Program Files\\Photo Studio\\x.dll,Entry"));
        assert!(!m.text_in_install("\"C:\\Program Files\\Photo Studio Pro\\app.exe\""));
        assert!(!m.text_in_install("D:\\Backup\\C:\\Program Files\\Photo Studio\\app.exe"));
        assert!(!m.text_in_install("C:\\Program Files\\Photo Studio"));
        let none = matcher("Photo Studio", "Northwind", None, &[]);
        assert!(!none.path_in_install("C:\\Program Files\\Photo Studio"));
        assert!(!none.text_in_install("C:\\Program Files\\Photo Studio\\app.exe"));
    }

    #[test]
    fn depth_filters_confidence() {
        assert!(Depth::Safe.includes(Confidence::High));
        assert!(!Depth::Safe.includes(Confidence::Medium));
        assert!(Depth::Moderate.includes(Confidence::Medium));
        assert!(!Depth::Moderate.includes(Confidence::Low));
        assert!(Depth::Deep.includes(Confidence::Low));
    }

    #[test]
    fn another_installed_version_makes_shared_names_unsure() {
        // Removing one version while another stays: "Runner" folders are shared.
        let m = matcher(
            "Runner 3.11.4 (64-bit)",
            "Runner Foundation",
            None,
            &[("Runner 3.12.5 (64-bit)", "Runner Foundation", "C:\\R312")],
        );
        assert_eq!(m.sibling(), Some("Runner 3.12.5 (64-bit)"));
        assert_eq!(m.match_name("Runner", false), Some(Confidence::Low));
        assert_eq!(m.match_name("Runner", true), Some(Confidence::Low));
        // A number both versions share proves nothing; one that is only ours does.
        assert_eq!(m.match_name("Runner 3", false), Some(Confidence::Low));
        assert_eq!(m.match_name("Runner 3.11", false), Some(Confidence::High));
        // The other version's own folder is never ours.
        assert_eq!(m.match_name("Runner 3.12", false), None);

        // The 32-bit twin of the same program counts as well.
        let twin = matcher(
            "Photo Studio (x64)",
            "Northwind",
            None,
            &[("Photo Studio (x86)", "Northwind", "C:\\PS32")],
        );
        assert!(twin.sibling().is_some());
        assert_eq!(
            twin.match_name("Photo Studio", false),
            Some(Confidence::Low)
        );

        // No sibling: nothing changes.
        let alone = matcher("Runner 3.11.4 (64-bit)", "Runner Foundation", None, &[]);
        assert_eq!(alone.sibling(), None);
        assert_eq!(alone.match_name("Runner", false), Some(Confidence::High));
    }

    #[test]
    fn symbols_in_a_name_are_part_of_its_identity() {
        let m = matcher("Textpad++", "", None, &[]);
        assert_eq!(m.match_name("Textpad++", false), Some(Confidence::High));
        // Same letters, different product: shown as Likely, never pre-ticked.
        assert_eq!(m.match_name("Textpad", false), Some(Confidence::Medium));
        let sharp = matcher("Compose#", "", None, &[]);
        assert_eq!(sharp.match_name("Compose", false), Some(Confidence::Medium));
        assert_eq!(sharp.match_name("compose#", false), Some(Confidence::High));
        // And the other way round.
        let plain = matcher("Textpad", "", None, &[]);
        assert_eq!(
            plain.match_name("Textpad++", false),
            Some(Confidence::Medium)
        );
    }
}
