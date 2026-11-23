//! Install monitoring the simple way: UnForge remembers what the installed-programs
//! list looked like each time it is opened, and the "Changes" view shows what was
//! installed, removed or updated between those snapshots.

use crate::env::guard_write;
use crate::model::Program;
use crate::util::Date;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// One program as remembered in a snapshot.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SnapItem {
    /// Identifies "the same program" across snapshots, even when its version changes.
    pub key: String,
    pub name: String,
    pub version: String,
    pub publisher: String,
    pub store: bool,
}

/// The installed-programs list at one moment.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    /// `2026-01-31 14:05:09` (given by the caller).
    pub time: String,
    /// False when the Store-app list could not be read for this snapshot.
    pub store_included: bool,
    /// Sorted by key.
    pub items: Vec<SnapItem>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChangeKind {
    Installed,
    Updated,
    Removed,
}

impl ChangeKind {
    pub fn label(self) -> &'static str {
        match self {
            ChangeKind::Installed => "Installed",
            ChangeKind::Updated => "Updated",
            ChangeKind::Removed => "Removed",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub kind: ChangeKind,
    pub name: String,
    pub publisher: String,
    /// Empty for `Installed`.
    pub old_version: String,
    /// Empty for `Removed`.
    pub new_version: String,
    pub store: bool,
}

/// The differences between two consecutive snapshots.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeSet {
    pub from: String,
    pub to: String,
    pub changes: Vec<Change>,
}

/// `4.2`, `v4.2`, `2025`: digits and dots, optionally prefixed with `v`.
fn looks_like_version(s: &str) -> bool {
    let s = s.strip_prefix(['v', 'V']).unwrap_or(s);
    s.starts_with(|c: char| c.is_ascii_digit()) && s.chars().all(|c| c.is_ascii_digit() || c == '.')
}

/// The lower-cased name without a trailing version number (`Tool 4.2` becomes `tool`).
fn base_name(name: &str, version: &str) -> String {
    let name = name.trim();
    let version = version.trim();
    if let Some((head, tail)) = name.rsplit_once(char::is_whitespace) {
        let head = head.trim_end();
        let is_version =
            (!version.is_empty() && tail.eq_ignore_ascii_case(version)) || looks_like_version(tail);
        if !head.is_empty() && is_version {
            return head.to_lowercase();
        }
    }
    name.to_lowercase()
}

/// The preferred key of a program and, when the name carried a version, a second
/// key built from the full name. The registry / package id is deliberately not
/// used: it embeds the MSI product code or the package version, which change on
/// every update and would turn an update into "removed" plus "installed".
fn keys(p: &Program, store: bool) -> (String, Option<String>) {
    if store {
        if let Some(family) = p.appx_family_name.as_deref().map(str::trim) {
            if !family.is_empty() {
                return (family.to_lowercase(), None);
            }
        }
    }
    let publisher = p.publisher.trim().to_lowercase();
    let full = p.name.trim().to_lowercase();
    let base = base_name(&p.name, &p.version);
    let spare = (base != full).then(|| format!("{full}|{publisher}"));
    (format!("{base}|{publisher}"), spare)
}

fn add(items: &mut Vec<SnapItem>, seen: &mut BTreeSet<String>, p: &Program, store: bool) {
    if p.is_system || p.name.trim().is_empty() {
        return;
    }
    let (key, spare) = keys(p, store);
    // Two versions installed side by side ("Tool 4.2" next to "Tool 4.3") share the
    // preferred key: the later one is kept under its full name. Real duplicates are dropped.
    let key = if seen.insert(key.clone()) {
        key
    } else {
        match spare {
            Some(k) if seen.insert(k.clone()) => k,
            _ => return,
        }
    };
    items.push(SnapItem {
        key,
        name: p.name.trim().to_string(),
        version: p.version.trim().to_string(),
        publisher: p.publisher.trim().to_string(),
        store,
    });
}

/// Builds a snapshot. `programs` = desktop programs, `store` = Store apps (None when they could not be listed).
/// System components (`Program::is_system`) are left out: updates and runtimes would drown the real changes.
pub fn take(programs: &[Program], store: Option<&[Program]>, time: &str) -> Snapshot {
    let mut items = Vec::new();
    let mut seen = BTreeSet::new();
    for p in programs {
        add(&mut items, &mut seen, p, p.is_store());
    }
    for p in store.unwrap_or_default() {
        add(&mut items, &mut seen, p, true);
    }
    items.sort_by(|a, b| a.key.cmp(&b.key));
    Snapshot {
        time: time.to_string(),
        store_included: store.is_some(),
        items,
    }
}

fn sort_changes(changes: &mut [Change]) {
    changes.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// Items by key (the first one wins when a damaged file repeats a key).
fn index(snap: &Snapshot, with_store: bool) -> BTreeMap<&str, &SnapItem> {
    let mut map = BTreeMap::new();
    for item in snap.items.iter().filter(|i| with_store || !i.store) {
        map.entry(item.key.as_str()).or_insert(item);
    }
    map
}

/// What changed from `old` to `new`, sorted by kind (Installed, Updated, Removed) then name (case-insensitive).
/// Store apps are only compared when both snapshots have `store_included`.
pub fn diff(old: &Snapshot, new: &Snapshot) -> Vec<Change> {
    let with_store = old.store_included && new.store_included;
    let before = index(old, with_store);
    let after = index(new, with_store);
    let mut changes = Vec::new();
    for (key, item) in &after {
        match before.get(key) {
            None => changes.push(Change {
                kind: ChangeKind::Installed,
                name: item.name.clone(),
                publisher: item.publisher.clone(),
                old_version: String::new(),
                new_version: item.version.clone(),
                store: item.store,
            }),
            Some(was) if was.version != item.version => changes.push(Change {
                kind: ChangeKind::Updated,
                name: item.name.clone(),
                publisher: item.publisher.clone(),
                old_version: was.version.clone(),
                new_version: item.version.clone(),
                store: item.store,
            }),
            Some(_) => {}
        }
    }
    for (key, item) in &before {
        if !after.contains_key(key) {
            changes.push(Change {
                kind: ChangeKind::Removed,
                name: item.name.clone(),
                publisher: item.publisher.clone(),
                old_version: item.version.clone(),
                new_version: String::new(),
                store: item.store,
            });
        }
    }
    sort_changes(&mut changes);
    changes
}

/// Change sets between consecutive snapshots, newest first; pairs with no changes are left out.
pub fn timeline(snapshots: &[Snapshot]) -> Vec<ChangeSet> {
    snapshots
        .windows(2)
        .rev()
        .filter_map(|pair| {
            let changes = diff(&pair[0], &pair[1]);
            (!changes.is_empty()).then(|| ChangeSet {
                from: pair[0].time.clone(),
                to: pair[1].time.clone(),
                changes,
            })
        })
        .collect()
}

/// How many snapshots are kept.
pub const KEEP: usize = 40;

const FILE: &str = "snapshots.json";
const TEMP_FILE: &str = "snapshots.json.tmp";

fn file_path(app_dir: &Path) -> PathBuf {
    app_dir.join(FILE)
}

/// Loads `<app_dir>\snapshots.json` (oldest first). Missing or damaged file = empty list.
pub fn load(app_dir: &Path) -> Vec<Snapshot> {
    std::fs::read_to_string(file_path(app_dir))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// True when `snap` would add nothing after `latest`.
fn adds_nothing(latest: &Snapshot, snap: &Snapshot) -> bool {
    if latest.store_included == snap.store_included {
        return latest.items == snap.items;
    }
    // The Store list could not be read this time: the stored snapshot knows more.
    !snap.store_included
        && latest
            .items
            .iter()
            .filter(|i| !i.store)
            .eq(snap.items.iter().filter(|i| !i.store))
}

/// Appends `snap` unless it is identical (ignoring `time`) to the latest stored one;
/// when it only differs from the latest by `store_included` going false it is also
/// not stored. Keeps the newest [`KEEP`] snapshots. Returns `Ok(true)` when
/// something was written.
pub fn record(app_dir: &Path, snap: Snapshot) -> Result<bool, String> {
    guard_write()?;
    let mut all = load(app_dir);
    if all.last().is_some_and(|latest| adds_nothing(latest, &snap)) {
        return Ok(false);
    }
    all.push(snap);
    if all.len() > KEEP {
        all.drain(..all.len() - KEEP);
    }
    std::fs::create_dir_all(app_dir).map_err(|e| e.to_string())?;
    let json = serde_json::to_string(&all).map_err(|e| e.to_string())?;
    // Written next to the real file and renamed over it, so a crash cannot leave half a file.
    let temp = app_dir.join(TEMP_FILE);
    let written =
        std::fs::write(&temp, json).and_then(|()| std::fs::rename(&temp, file_path(app_dir)));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("Could not save the list of changes: {e}"));
    }
    Ok(true)
}

/// Deletes the stored snapshots (the "Clear" button). Missing file is Ok.
pub fn clear(app_dir: &Path) -> Result<(), String> {
    guard_write()?;
    let _ = std::fs::remove_file(app_dir.join(TEMP_FILE));
    match std::fs::remove_file(file_path(app_dir)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Could not clear the list of changes: {e}")),
    }
}

/// The inverse of [`Date::days`]: the calendar date `days` days after 1970-01-01.
fn civil_from_days(days: i64) -> Date {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    Date {
        y: y as i32,
        m: m as u32,
        d: d as u32,
    }
}

/// Invented change sets for demo mode / screenshots, newest first. Every name is made up.
pub fn demo(today: Date) -> Vec<ChangeSet> {
    let stamp = |days_back: i64, time: &str| {
        format!("{} {time}", civil_from_days(today.days() - days_back).iso())
    };
    let change = |kind, name: &str, publisher: &str, old: &str, new: &str, store| Change {
        kind,
        name: name.into(),
        publisher: publisher.into(),
        old_version: old.into(),
        new_version: new.into(),
        store,
    };
    let set = |from: String, to: String, mut changes: Vec<Change>| {
        sort_changes(&mut changes);
        ChangeSet { from, to, changes }
    };
    use ChangeKind::*;
    vec![
        set(
            stamp(3, "18:27:05"),
            stamp(0, "09:12:44"),
            vec![
                change(Installed, "Team Chat", "Relay Works", "", "4.38.125", false),
                change(
                    Updated,
                    "Password Vault",
                    "Keyline Security",
                    "2.56.3",
                    "2.57.0",
                    false,
                ),
                change(
                    Updated,
                    "Weather Now",
                    "Skyfolder",
                    "4.52.1.0",
                    "4.53.0.0",
                    true,
                ),
                change(Removed, "Weather Widget", "Skyfolder", "2.3.1", "", false),
            ],
        ),
        set(
            stamp(9, "20:41:30"),
            stamp(3, "18:27:05"),
            vec![
                change(
                    Installed,
                    "Terminal Plus",
                    "Brightpath Software",
                    "",
                    "0.82",
                    false,
                ),
                change(
                    Updated,
                    "Code Editor",
                    "Brightpath Software",
                    "1.91.2",
                    "1.92.0",
                    false,
                ),
                change(
                    Removed,
                    "Benchmark Tool",
                    "Cobalt Tools",
                    "3.4.0",
                    "",
                    false,
                ),
                change(Removed, "Game Launcher", "Lumen Games", "12.8.1", "", false),
            ],
        ),
        set(
            stamp(20, "08:03:19"),
            stamp(9, "20:41:30"),
            vec![
                change(Installed, "PDF Reader", "Paperline", "", "2025.2", false),
                change(Installed, "Voice Memo", "Harbor Audio", "", "1.6.3.0", true),
                change(
                    Updated,
                    "Media Player",
                    "Open Media Project",
                    "3.0.20",
                    "3.0.21",
                    false,
                ),
                change(
                    Updated,
                    "Sketch Pad",
                    "Vertex Forge",
                    "11.2402.3.0",
                    "11.2404.1.0",
                    true,
                ),
                change(
                    Removed,
                    "Legacy Toolbar",
                    "Dealbar Media",
                    "1.2.0",
                    "",
                    false,
                ),
            ],
        ),
        set(
            stamp(34, "13:55:02"),
            stamp(20, "08:03:19"),
            vec![
                change(
                    Installed,
                    "Cloud Sync",
                    "Skyfolder",
                    "",
                    "24.201.1006",
                    false,
                ),
                change(
                    Updated,
                    "Screen Recorder",
                    "Cobalt Tools",
                    "30.0.2",
                    "30.1.2",
                    false,
                ),
                change(Removed, "Coupon Finder", "Dealbar Media", "5.1", "", false),
            ],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Source;

    fn prog(name: &str, publisher: &str, version: &str) -> Program {
        Program {
            id: format!("m64:{name}"),
            name: name.into(),
            publisher: publisher.into(),
            version: version.into(),
            source: Some(Source::Machine64),
            ..Default::default()
        }
    }

    fn app(name: &str, version: &str) -> Program {
        let pkg = name.replace(' ', "");
        Program {
            id: format!("store:{pkg}_{version}_x64__abc"),
            name: name.into(),
            publisher: "Pub".into(),
            version: version.into(),
            source: Some(Source::Store),
            appx_full_name: Some(format!("{pkg}_{version}_x64__abc")),
            appx_family_name: Some(format!("{pkg}_abc")),
            ..Default::default()
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "unforge-snapshot-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn take_skips_system_components_and_sorts() {
        let mut runtime = prog("Runtime Library", "Pub", "14.0");
        runtime.is_system = true;
        let programs = [
            prog("Zeta", "Pub", "1.0"),
            runtime,
            prog("  Alpha ", " Pub ", " 2.0 "),
            prog("", "Pub", "1.0"),
        ];
        let mut shell = app("Shell Host", "1.0.0.0");
        shell.is_system = true;
        let store = [app("Memo", "1.0.0.0"), shell];
        let snap = take(&programs, Some(&store), "2026-01-31 14:05:09");
        assert_eq!(snap.time, "2026-01-31 14:05:09");
        assert!(snap.store_included);
        let keys: Vec<_> = snap.items.iter().map(|i| i.key.as_str()).collect();
        assert_eq!(keys, ["alpha|pub", "memo_abc", "zeta|pub"]);
        assert_eq!(snap.items[0].name, "Alpha");
        assert_eq!(snap.items[0].version, "2.0");
        assert_eq!(snap.items[0].publisher, "Pub");
        assert!(!snap.items[0].store && snap.items[1].store);
    }

    #[test]
    fn store_none_is_not_included() {
        let snap = take(&[prog("A", "P", "1")], None, "t");
        assert!(!snap.store_included);
        assert_eq!(snap.items.len(), 1);
        assert!(take(&[], Some(&[]), "t").store_included);
    }

    #[test]
    fn keys_ignore_versions_and_ids() {
        let key = |name: &str, version: &str| keys(&prog(name, "Pub Co", version), false).0;
        assert_eq!(key("Tool 4.2", "4.2"), "tool|pub co");
        assert_eq!(key("Tool v4.3", ""), "tool|pub co");
        assert_eq!(key("Tool 2025", "25.1"), "tool|pub co");
        assert_eq!(key("Tool 4.2 LTS", "4.2 LTS"), "tool 4.2 lts|pub co");
        assert_eq!(key("Tool Beta", "beta"), "tool|pub co");
        assert_eq!(key("Tool Pro", "1.0"), "tool pro|pub co");
        assert_eq!(key("7.1", "7.1"), "7.1|pub co");
        assert_eq!(key("Tool .", "1"), "tool .|pub co");
        // A Store app is known by its family name, which has no version in it.
        assert_eq!(keys(&app("Memo", "1.0.0.0"), true).0, "memo_abc");
        let mut no_family = app("Memo 2", "2");
        no_family.appx_family_name = None;
        assert_eq!(keys(&no_family, true).0, "memo|pub");
    }

    #[test]
    fn duplicates_are_dropped_and_side_by_side_versions_kept() {
        let programs = [
            prog("Tool", "Pub", "1.0"),
            prog("Tool", "Pub", "1.0"),
            prog("TOOL", "pub", "9.9"),
            prog("Kit 4.2", "Pub", "4.2"),
            prog("Kit 4.3", "Pub", "4.3"),
            prog("Kit 4.3", "Pub", "4.3"),
        ];
        let snap = take(&programs, None, "t");
        let got: Vec<_> = snap
            .items
            .iter()
            .map(|i| (i.key.as_str(), i.version.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("kit 4.3|pub", "4.3"),
                ("kit|pub", "4.2"),
                ("tool|pub", "1.0")
            ]
        );
    }

    #[test]
    fn diff_finds_installed_removed_and_updated() {
        let old = take(
            &[
                prog("Keep", "P", "1.0"),
                prog("Gone", "P", "3.0"),
                prog("beta", "P", "1.0"),
                prog("Alpha", "P", "1.0"),
            ],
            None,
            "t1",
        );
        let new = take(
            &[
                prog("Keep", "P", "1.0"),
                prog("beta", "P", "1.1"),
                prog("Alpha", "P", "2.0"),
                prog("zebra", "Q", "0.1"),
                prog("Apple", "Q", "5"),
            ],
            None,
            "t2",
        );
        let changes = diff(&old, &new);
        let got: Vec<_> = changes
            .iter()
            .map(|c| {
                (
                    c.kind,
                    c.name.as_str(),
                    c.old_version.as_str(),
                    c.new_version.as_str(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                (ChangeKind::Installed, "Apple", "", "5"),
                (ChangeKind::Installed, "zebra", "", "0.1"),
                (ChangeKind::Updated, "Alpha", "1.0", "2.0"),
                (ChangeKind::Updated, "beta", "1.0", "1.1"),
                (ChangeKind::Removed, "Gone", "3.0", ""),
            ]
        );
        assert_eq!(changes[0].publisher, "Q");
        assert!(diff(&old, &old).is_empty());
        assert_eq!(ChangeKind::Installed.label(), "Installed");
        assert_eq!(ChangeKind::Updated.label(), "Updated");
        assert_eq!(ChangeKind::Removed.label(), "Removed");
    }

    #[test]
    fn update_with_the_version_in_the_name_is_one_change() {
        let mut before = prog("Tool 4.2", "Pub", "4.2");
        before.id = "m64:{11111111-1111-1111-1111-111111111111}".into();
        let mut after = prog("Tool 4.3", "Pub", "4.3");
        after.id = "m64:{22222222-2222-2222-2222-222222222222}".into();
        let changes = diff(&take(&[before], None, "t1"), &take(&[after], None, "t2"));
        assert_eq!(
            changes,
            [Change {
                kind: ChangeKind::Updated,
                name: "Tool 4.3".into(),
                publisher: "Pub".into(),
                old_version: "4.2".into(),
                new_version: "4.3".into(),
                store: false,
            }]
        );
    }

    #[test]
    fn store_apps_need_both_snapshots() {
        let desktop = [prog("Keep", "P", "1.0")];
        let with = take(&desktop, Some(&[app("Memo", "1.0.0.0")]), "t1");
        let without = take(&desktop, None, "t2");
        // The Store list was unreadable once: that is not "Memo was removed".
        assert!(diff(&with, &without).is_empty());
        assert!(diff(&without, &with).is_empty());
        let updated = take(&desktop, Some(&[app("Memo", "1.1.0.0")]), "t3");
        let changes = diff(&with, &updated);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, ChangeKind::Updated);
        assert!(changes[0].store);
        assert_eq!(changes[0].old_version, "1.0.0.0");
        let empty = take(&desktop, Some(&[]), "t4");
        assert_eq!(diff(&updated, &empty)[0].kind, ChangeKind::Removed);
        // Desktop changes are still seen when the Store list is missing.
        let more = take(
            &[prog("Keep", "P", "1.0"), prog("New", "P", "1")],
            None,
            "t5",
        );
        assert_eq!(diff(&with, &more).len(), 1);
    }

    #[test]
    fn timeline_is_newest_first_without_empty_pairs() {
        let a = take(&[prog("A", "P", "1")], None, "t1");
        let b = take(&[prog("A", "P", "1")], None, "t2");
        let c = take(&[prog("A", "P", "2")], None, "t3");
        let d = take(&[prog("A", "P", "2"), prog("B", "P", "1")], None, "t4");
        let sets = timeline(&[a.clone(), b, c, d]);
        assert_eq!(sets.len(), 2);
        assert_eq!((sets[0].from.as_str(), sets[0].to.as_str()), ("t3", "t4"));
        assert_eq!(sets[0].changes[0].kind, ChangeKind::Installed);
        assert_eq!((sets[1].from.as_str(), sets[1].to.as_str()), ("t2", "t3"));
        assert_eq!(sets[1].changes[0].kind, ChangeKind::Updated);
        assert!(timeline(&[]).is_empty());
        assert!(timeline(&[a]).is_empty());
    }

    #[test]
    fn record_and_load_round_trip() {
        let dir = temp_dir("roundtrip").join("nested");
        assert!(load(&dir).is_empty());
        let first = take(&[prog("A", "P", "1")], Some(&[app("Memo", "1")]), "t1");
        assert_eq!(record(&dir, first.clone()), Ok(true));
        assert_eq!(load(&dir), vec![first.clone()]);
        // Identical apart from the time: not stored again.
        let mut same = first.clone();
        same.time = "t2".into();
        assert_eq!(record(&dir, same), Ok(false));
        // Only the Store list went missing: not stored either.
        let no_store = take(&[prog("A", "P", "1")], None, "t3");
        assert_eq!(record(&dir, no_store), Ok(false));
        assert_eq!(load(&dir), vec![first.clone()]);
        // A real change is stored even without the Store list, and the list coming back is too.
        let changed = take(&[prog("A", "P", "2")], None, "t4");
        assert_eq!(record(&dir, changed.clone()), Ok(true));
        let back = take(&[prog("A", "P", "2")], Some(&[app("Memo", "1")]), "t5");
        assert_eq!(record(&dir, back.clone()), Ok(true));
        assert_eq!(load(&dir), vec![first, changed, back]);
        assert!(!dir.join(TEMP_FILE).exists());
        // Unknown or missing fields do not break loading; a damaged file is an empty list.
        std::fs::write(file_path(&dir), r#"[{"time":"t","extra":1}]"#).unwrap();
        assert_eq!(load(&dir)[0].time, "t");
        std::fs::write(file_path(&dir), "[{\"time\":").unwrap();
        assert!(load(&dir).is_empty());
        // ...and recording over a damaged file starts afresh.
        assert_eq!(record(&dir, take(&[], None, "t6")), Ok(true));
        assert_eq!(load(&dir).len(), 1);
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn record_keeps_the_newest_snapshots() {
        let dir = temp_dir("keep");
        for n in 0..KEEP + 3 {
            let snap = take(&[prog("A", "P", &n.to_string())], None, &format!("t{n}"));
            assert_eq!(record(&dir, snap), Ok(true));
        }
        let all = load(&dir);
        assert_eq!(all.len(), KEEP);
        assert_eq!(all[0].time, "t3");
        assert_eq!(all[KEEP - 1].time, format!("t{}", KEEP + 2));
        assert_eq!(timeline(&all).len(), KEEP - 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clear_removes_the_file() {
        let dir = temp_dir("clear");
        // Nothing there yet: still fine.
        assert_eq!(clear(&dir), Ok(()));
        assert_eq!(
            record(&dir, take(&[prog("A", "P", "1")], None, "t")),
            Ok(true)
        );
        assert_eq!(load(&dir).len(), 1);
        assert_eq!(clear(&dir), Ok(()));
        assert!(load(&dir).is_empty());
        assert!(!file_path(&dir).exists());
        assert_eq!(clear(&dir), Ok(()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn civil_from_days_round_trips() {
        assert_eq!(
            civil_from_days(0),
            Date {
                y: 1970,
                m: 1,
                d: 1
            }
        );
        assert_eq!(
            civil_from_days(-1),
            Date {
                y: 1969,
                m: 12,
                d: 31
            }
        );
        assert_eq!(
            civil_from_days(19_782),
            Date {
                y: 2024,
                m: 2,
                d: 29
            }
        );
        let start = Date {
            y: 1999,
            m: 12,
            d: 25,
        }
        .days();
        let mut previous = civil_from_days(start - 1);
        for days in start..start + 12_000 {
            let date = civil_from_days(days);
            assert_eq!(date.days(), days);
            assert!((1..=12).contains(&date.m) && (1..=31).contains(&date.d));
            assert!((date.y, date.m, date.d) > (previous.y, previous.m, previous.d));
            previous = date;
        }
    }

    #[test]
    fn demo_sets_are_plausible() {
        let sets = demo(Date {
            y: 2026,
            m: 3,
            d: 2,
        });
        assert_eq!(sets.len(), 4);
        assert!(sets[0].to.starts_with("2026-03-02 "));
        assert!(sets[1].to.starts_with("2026-02-27 "));
        assert!(sets[2].to.starts_with("2026-02-21 "));
        assert!(sets[3].to.starts_with("2026-02-10 "));
        let mut kinds = BTreeSet::new();
        for (n, set) in sets.iter().enumerate() {
            assert!((2..=5).contains(&set.changes.len()));
            assert_eq!(set.to.len(), 19);
            assert!(set.from < set.to, "each set runs forward in time");
            if let Some(older) = sets.get(n + 1) {
                assert_eq!(set.from, older.to, "newest first, back to back");
            }
            let mut sorted = set.changes.clone();
            sort_changes(&mut sorted);
            assert_eq!(sorted, set.changes);
            for c in &set.changes {
                kinds.insert(c.kind);
                assert!(!c.name.is_empty() && !c.publisher.is_empty());
                assert_eq!(c.old_version.is_empty(), c.kind == ChangeKind::Installed);
                assert_eq!(c.new_version.is_empty(), c.kind == ChangeKind::Removed);
            }
        }
        assert_eq!(kinds.len(), 3);
        assert!(sets.iter().flat_map(|s| &s.changes).any(|c| c.store));
        // The start of a month must not confuse the dates.
        assert!(demo(Date {
            y: 2026,
            m: 1,
            d: 1
        })[3]
            .to
            .starts_with("2025-12-12 "));
    }
}
