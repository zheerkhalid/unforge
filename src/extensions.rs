//! Browser extensions: a read-only list of what is installed in each browser.
//!
//! Chromium-family browsers keep every extension in a folder of its own inside
//! the profile; Firefox keeps a list in `extensions.json`. Nothing in this
//! module deletes or changes anything: it only reads.

use crate::programs::folder_size;
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as Atomic};

/// JSON files larger than this are not read at all.
const MAX_JSON: u64 = 2 * 1024 * 1024;

/// Extensions that Chromium browsers install by themselves and never show in
/// their own extension list. Only ids that are known for certain belong here.
const BUILT_IN: [&str; 5] = [
    // Web Store
    "ahfgeienlihckogmohjhadlkjgocpleb",
    // Chrome PDF Viewer
    "mhjfbmdgcfjbbpaeojofohoefgiehjai",
    // Chrome Web Store Payments
    "nmmhkkegccagdldgiimedpiccmgmieda",
    // Chrome Media Router
    "pkedcjkdefgpdelpbcmbmeomcjbeemfm",
    // Edge relevant text changes
    "jmjflgjpcpepeafmmgdpfkogkghcpiha",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Browser {
    Chrome,
    Edge,
    Brave,
    Vivaldi,
    Opera,
    Firefox,
}

impl Browser {
    /// The browser's name as shown to the user.
    pub fn label(self) -> &'static str {
        match self {
            Browser::Chrome => "Chrome",
            Browser::Edge => "Edge",
            Browser::Brave => "Brave",
            Browser::Vivaldi => "Vivaldi",
            Browser::Opera => "Opera",
            Browser::Firefox => "Firefox",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Extension {
    /// Chromium 32-letter id, or the Firefox add-on id.
    pub id: String,
    /// Human name; the id when the real name cannot be worked out.
    pub name: String,
    pub version: String,
    /// May be empty.
    pub description: String,
    pub browser: Browser,
    /// "Default", "Profile 1", or the Firefox profile name without its random prefix.
    pub profile: String,
    /// The extension's folder (Chromium) or its .xpi file / folder (Firefox).
    pub path: PathBuf,
    /// Bytes on disk, 0 if unknown.
    pub size: u64,
    /// Firefox only; Chromium browsers are not asked.
    pub enabled: Option<bool>,
    /// The extension's page in the browser's add-on store.
    pub store_url: Option<String>,
}

/// Where to look. `local` = %LOCALAPPDATA%, `roaming` = %APPDATA%.
#[derive(Clone, Debug)]
pub struct Roots {
    pub local: PathBuf,
    pub roaming: PathBuf,
}

impl Roots {
    /// The current user's real folders, from the environment.
    pub fn real() -> Option<Roots> {
        let var = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        Some(Roots {
            local: var("LOCALAPPDATA")?,
            roaming: var("APPDATA")?,
        })
    }
}

/// What a Chromium `manifest.json` says about its extension.
#[derive(Clone, Debug, PartialEq)]
pub struct ManifestInfo {
    pub name: String,
    pub version: String,
    pub description: String,
}

/// Removes a UTF-8 byte order mark from the start of a text, if there is one.
pub fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// The key inside a `__MSG_key__` placeholder, or `None` for ordinary text.
pub fn message_key(value: &str) -> Option<&str> {
    value
        .trim()
        .strip_prefix("__MSG_")?
        .strip_suffix("__")
        .filter(|k| !k.is_empty())
}

/// Looks a key up in the text of a `messages.json` file. Keys match without
/// regard to upper / lower case; the answer is the entry's `message`.
pub fn resolve_message(messages_json: &str, key: &str) -> Option<String> {
    let v: Value = serde_json::from_str(strip_bom(messages_json)).ok()?;
    let obj = v.as_object()?;
    let entry = obj
        .get(key)
        .or_else(|| {
            obj.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v)
        })?
        .get("message")?
        .as_str()?;
    Some(entry.to_string())
}

/// Splits a version folder name like `1.10.0_0` into its numbers and its suffix.
fn version_parts(s: &str) -> (Vec<u64>, u64) {
    let (main, suffix) = s.split_once('_').unwrap_or((s, ""));
    let parts = main
        .split('.')
        .map(|p| p.trim().parse::<u64>().unwrap_or(0))
        .collect();
    (parts, suffix.trim().parse::<u64>().unwrap_or(0))
}

/// Compares two version folder names number by number, so `1.10.0_0` is newer
/// than `1.9.0_0`. The `_0` style suffix only decides between equal versions.
pub fn version_cmp(a: &str, b: &str) -> Ordering {
    let (pa, sa) = version_parts(a);
    let (pb, sb) = version_parts(b);
    for i in 0..pa.len().max(pb.len()) {
        let x = pa.get(i).copied().unwrap_or(0);
        let y = pb.get(i).copied().unwrap_or(0);
        if x != y {
            return x.cmp(&y);
        }
    }
    sa.cmp(&sb).then_with(|| a.cmp(b))
}

/// Reads a Chromium manifest. `locale_lookup(default_locale, key)` supplies the
/// text for `__MSG_key__` placeholders. `None` for anything that should not be
/// listed: broken JSON, themes, and manifests without a name.
pub fn parse_manifest(
    text: &str,
    id: &str,
    locale_lookup: &dyn Fn(Option<&str>, &str) -> Option<String>,
) -> Option<ManifestInfo> {
    let v: Value = serde_json::from_str(strip_bom(text)).ok()?;
    let obj = v.as_object()?;
    if obj.contains_key("theme") {
        return None;
    }
    let raw_name = obj.get("name")?.as_str()?;
    let default_locale = obj.get("default_locale").and_then(Value::as_str);
    let resolve = |raw: &str| -> Option<String> {
        let found = match message_key(raw) {
            Some(key) => locale_lookup(default_locale, key)?,
            None => raw.to_string(),
        };
        let found = found.trim();
        if found.is_empty() || message_key(found).is_some() {
            None
        } else {
            Some(found.to_string())
        }
    };
    let field = |key: &str| obj.get(key).and_then(Value::as_str).unwrap_or("");
    Some(ManifestInfo {
        name: resolve(raw_name).unwrap_or_else(|| id.to_string()),
        version: field("version").trim().to_string(),
        description: resolve(field("description")).unwrap_or_default(),
    })
}

/// True for a Chromium extension id: 32 letters from `a` to `p`.
fn is_chromium_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// Percent-encodes everything except letters, digits and `-._~`.
fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The extension's page in its browser's store (none for Opera).
fn store_url(browser: Browser, id: &str) -> Option<String> {
    match browser {
        Browser::Chrome | Browser::Brave | Browser::Vivaldi => {
            Some(format!("https://chromewebstore.google.com/detail/{id}"))
        }
        Browser::Edge => Some(format!(
            "https://microsoftedge.microsoft.com/addons/detail/{id}"
        )),
        Browser::Opera => None,
        Browser::Firefox => Some(format!(
            "https://addons.mozilla.org/firefox/addon/{}/",
            url_encode(id)
        )),
    }
}

/// A Firefox profile folder is usually `xxxxxxxx.name`: this gives `name`.
pub fn firefox_profile_name(folder: &str) -> String {
    match folder.split_once('.') {
        Some((prefix, name))
            if prefix.len() == 8
                && prefix.bytes().all(|b| b.is_ascii_alphanumeric())
                && !name.is_empty() =>
        {
            name.to_string()
        }
        _ => folder.to_string(),
    }
}

/// Reads the add-ons the user installed from the text of a Firefox
/// `extensions.json`. Built-in and system add-ons are left out. Sizes are not
/// filled in here.
pub fn parse_firefox(text: &str, profile_dir: &Path) -> Vec<Extension> {
    let mut out = Vec::new();
    let Ok(v) = serde_json::from_str::<Value>(strip_bom(text)) else {
        return out;
    };
    let Some(addons) = v.get("addons").and_then(Value::as_array) else {
        return out;
    };
    let folder = profile_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let profile = firefox_profile_name(&folder);
    for addon in addons {
        let text_of = |key: &str| addon.get(key).and_then(Value::as_str).unwrap_or("");
        if text_of("type") != "extension" || text_of("location") != "app-profile" {
            continue;
        }
        let id = text_of("id").trim();
        if id.is_empty() {
            continue;
        }
        let locale_text = |key: &str| {
            addon
                .get("defaultLocale")
                .and_then(|l| l.get(key))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
        };
        let name = match locale_text("name") {
            "" => id.to_string(),
            n => n.to_string(),
        };
        let recorded = Path::new(text_of("path"));
        let path = if recorded.is_absolute() {
            recorded.to_path_buf()
        } else {
            profile_dir.join("extensions").join(format!("{id}.xpi"))
        };
        let user_disabled = addon.get("userDisabled").and_then(Value::as_bool);
        let active = addon.get("active").and_then(Value::as_bool);
        let enabled = match (user_disabled, active) {
            (Some(true), _) => Some(false),
            (_, Some(a)) => Some(a),
            (Some(false), None) => Some(true),
            (None, None) => None,
        };
        out.push(Extension {
            id: id.to_string(),
            name,
            version: text_of("version").trim().to_string(),
            description: locale_text("description").to_string(),
            browser: Browser::Firefox,
            profile: profile.clone(),
            path,
            size: 0,
            enabled,
            store_url: store_url(Browser::Firefox, id),
        });
    }
    out
}

/// Reads a small JSON file as text, without a byte order mark. `None` if it is
/// missing, unreadable or larger than 2 MB.
fn read_json_text(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_JSON {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(strip_bom(&text).to_string())
}

/// The real subfolders of a folder (links are not followed), sorted by name.
fn subdirs(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            out.push((
                entry.file_name().to_string_lossy().into_owned(),
                entry.path(),
            ));
        }
    }
    out.sort();
    out
}

/// Finds a message in the extension's `_locales` folder: the manifest's own
/// default language first, then English.
fn lookup_on_disk(version_dir: &Path, default_locale: Option<&str>, key: &str) -> Option<String> {
    let mut locales: Vec<String> = Vec::new();
    if let Some(l) = default_locale.map(str::trim) {
        // The name comes from the manifest, so only plain language codes are used.
        let plain = !l.is_empty()
            && l.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if plain {
            locales.push(l.to_string());
            if l.contains('-') {
                locales.push(l.replace('-', "_"));
            }
        }
    }
    locales.push("en".to_string());
    locales.push("en_US".to_string());
    locales.iter().find_map(|locale| {
        let file = version_dir
            .join("_locales")
            .join(locale)
            .join("messages.json");
        resolve_message(&read_json_text(&file)?, key)
    })
}

/// The newest version folder of an extension that has a manifest in it.
fn highest_version_dir(ext_dir: &Path) -> Option<(String, PathBuf)> {
    subdirs(ext_dir)
        .into_iter()
        .filter(|(_, path)| path.join("manifest.json").is_file())
        .max_by(|a, b| version_cmp(&a.0, &b.0))
}

/// Reads one Chromium extension folder (`...\Extensions\<id>`). The size is
/// not filled in here.
fn chromium_extension(
    ext_dir: &Path,
    id: &str,
    browser: Browser,
    profile: &str,
) -> Option<Extension> {
    let (folder, version_dir) = highest_version_dir(ext_dir)?;
    let text = read_json_text(&version_dir.join("manifest.json"))?;
    let lookup = |locale: Option<&str>, key: &str| lookup_on_disk(&version_dir, locale, key);
    let info = parse_manifest(&text, id, &lookup)?;
    let version = if info.version.is_empty() {
        folder.split('_').next().unwrap_or("").to_string()
    } else {
        info.version
    };
    Some(Extension {
        id: id.to_string(),
        name: info.name,
        version,
        description: info.description,
        browser,
        profile: profile.to_string(),
        path: ext_dir.to_path_buf(),
        size: 0,
        enabled: None,
        store_url: store_url(browser, id),
    })
}

/// Adds the extensions of one Chromium profile. False when cancelled.
fn collect_profile(
    extensions_dir: &Path,
    browser: Browser,
    profile: &str,
    cancel: &AtomicBool,
    out: &mut Vec<Extension>,
) -> bool {
    for (id, ext_dir) in subdirs(extensions_dir) {
        if cancel.load(Atomic::Relaxed) {
            return false;
        }
        if !is_chromium_id(&id) || BUILT_IN.contains(&id.as_str()) {
            continue;
        }
        if let Some(mut ext) = chromium_extension(&ext_dir, &id, browser, profile) {
            ext.size = folder_size(&ext_dir, cancel).unwrap_or(0);
            out.push(ext);
        }
    }
    true
}

/// Adds the extensions of every profile of one Chromium browser. False when cancelled.
fn collect_chromium(
    user_data: &Path,
    browser: Browser,
    cancel: &AtomicBool,
    out: &mut Vec<Extension>,
) -> bool {
    // Opera's data folder is itself the profile.
    if browser == Browser::Opera {
        let own = user_data.join("Extensions");
        if own.is_dir() && !collect_profile(&own, browser, "Default", cancel, out) {
            return false;
        }
    }
    for (profile, dir) in subdirs(user_data) {
        if cancel.load(Atomic::Relaxed) {
            return false;
        }
        let extensions = dir.join("Extensions");
        if extensions.is_dir() && !collect_profile(&extensions, browser, &profile, cancel, out) {
            return false;
        }
    }
    true
}

/// Adds the add-ons of every Firefox profile. False when cancelled.
fn collect_firefox(profiles: &Path, cancel: &AtomicBool, out: &mut Vec<Extension>) -> bool {
    for (_, dir) in subdirs(profiles) {
        if cancel.load(Atomic::Relaxed) {
            return false;
        }
        let Some(text) = read_json_text(&dir.join("extensions.json")) else {
            continue;
        };
        for mut ext in parse_firefox(&text, &dir) {
            if cancel.load(Atomic::Relaxed) {
                return false;
            }
            ext.size = folder_size(&ext.path, cancel).unwrap_or(0);
            out.push(ext);
        }
    }
    true
}

/// Sorts "Profile 2" before "Profile 10": the text, then the number at its end.
fn profile_key(profile: &str) -> (String, u64) {
    let lower = profile.to_lowercase();
    let text = lower.trim_end_matches(|c: char| c.is_ascii_digit());
    let number = lower
        .get(text.len()..)
        .and_then(|n| n.parse::<u64>().ok())
        .unwrap_or(0);
    (text.to_string(), number)
}

/// Every extension of every supported browser and profile, sorted by browser,
/// profile, then name (case-insensitive). Stops early, keeping what it has
/// found so far, when `cancel` is set.
pub fn list(roots: &Roots, cancel: &AtomicBool) -> Vec<Extension> {
    let local = &roots.local;
    let chromium = [
        (Browser::Chrome, local.join("Google\\Chrome\\User Data")),
        (Browser::Edge, local.join("Microsoft\\Edge\\User Data")),
        (
            Browser::Brave,
            local.join("BraveSoftware\\Brave-Browser\\User Data"),
        ),
        (Browser::Vivaldi, local.join("Vivaldi\\User Data")),
        (
            Browser::Opera,
            roots.roaming.join("Opera Software\\Opera Stable"),
        ),
    ];
    let mut out = Vec::new();
    let mut finished = true;
    for (browser, user_data) in &chromium {
        if !collect_chromium(user_data, *browser, cancel, &mut out) {
            finished = false;
            break;
        }
    }
    if finished {
        let profiles = roots.roaming.join("Mozilla\\Firefox\\Profiles");
        collect_firefox(&profiles, cancel, &mut out);
    }

    let mut seen = HashSet::new();
    out.retain(|e| seen.insert((e.browser, e.profile.clone(), e.id.clone())));
    out.sort_by_cached_key(|e| {
        (
            e.browser,
            profile_key(&e.profile),
            e.name.to_lowercase(),
            e.id.clone(),
        )
    });
    out
}

/// An invented 32-letter extension id for the demo data.
fn demo_id(seed: u64) -> String {
    let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    (0..32)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            char::from(b'a' + ((state >> 33) % 16) as u8)
        })
        .collect()
}

/// Invented extensions for demo mode and screenshots. Nothing here exists.
pub fn demo() -> Vec<Extension> {
    const KB: u64 = 1024;
    let local = "C:\\Users\\Alex\\AppData\\Local";
    let firefox_profile =
        "C:\\Users\\Alex\\AppData\\Roaming\\Mozilla\\Firefox\\Profiles\\k4w9x2ab.default-release";
    let chromium = |seed: u64,
                    browser: Browser,
                    profile: &str,
                    name: &str,
                    version: &str,
                    description: &str,
                    size: u64| {
        let id = demo_id(seed);
        let user_data = match browser {
            Browser::Edge => "Microsoft\\Edge\\User Data",
            _ => "Google\\Chrome\\User Data",
        };
        Extension {
            name: name.to_string(),
            version: version.to_string(),
            description: description.to_string(),
            browser,
            profile: profile.to_string(),
            path: PathBuf::from(format!("{local}\\{user_data}\\{profile}\\Extensions\\{id}")),
            size,
            enabled: None,
            store_url: store_url(browser, &id),
            id,
        }
    };
    let firefox =
        |id: &str, name: &str, version: &str, description: &str, size: u64, enabled: bool| {
            Extension {
                id: id.to_string(),
                name: name.to_string(),
                version: version.to_string(),
                description: description.to_string(),
                browser: Browser::Firefox,
                profile: "default-release".to_string(),
                path: PathBuf::from(format!("{firefox_profile}\\extensions\\{id}.xpi")),
                size,
                enabled: Some(enabled),
                store_url: store_url(Browser::Firefox, id),
            }
        };
    vec![
        chromium(
            1,
            Browser::Chrome,
            "Default",
            "Night Shade",
            "4.9.2",
            "A dark look for every website, easy on the eyes at night.",
            6_840 * KB,
        ),
        chromium(
            2,
            Browser::Chrome,
            "Default",
            "Price Compass",
            "2.14.0",
            "Compares prices while you shop and shows the price history.",
            12_300 * KB,
        ),
        chromium(
            3,
            Browser::Chrome,
            "Default",
            "Tab Tidy",
            "1.8.3",
            "Groups, sorts and puts unused tabs to sleep.",
            940 * KB,
        ),
        chromium(
            4,
            Browser::Chrome,
            "Profile 1",
            "Form Pilot",
            "3.0.1",
            "Fills in long forms with the details you saved.",
            2_150 * KB,
        ),
        chromium(
            5,
            Browser::Chrome,
            "Profile 1",
            "Quiet Pages",
            "7.2.0",
            "Hides banners, pop-ups and other clutter.",
            28_400 * KB,
        ),
        chromium(
            6,
            Browser::Edge,
            "Default",
            "Clip Shelf",
            "1.3.7",
            "Keeps the last things you copied within reach.",
            480 * KB,
        ),
        chromium(
            7,
            Browser::Edge,
            "Default",
            "Page Ruler Plus",
            "0.9.5",
            "",
            260 * KB,
        ),
        firefox(
            "link-lantern@addons.example",
            "Link Lantern",
            "5.1.0",
            "Shows where a link really goes before you click it.",
            1_720 * KB,
            true,
        ),
        firefox(
            "{3f6c1a52-8d0e-4b7a-9c35-1e2d4f6a7b80}",
            "Snap Notes",
            "2.6.4",
            "Quick notes beside any page.",
            3_910 * KB,
            false,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_lookup(_: Option<&str>, _: &str) -> Option<String> {
        None
    }

    const ID_A: &str = "abcdefghijklmnopabcdefghijklmnop";
    const ID_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const ID_C: &str = "cccccccccccccccccccccccccccccccc";
    const ID_D: &str = "dddddddddddddddddddddddddddddddd";
    const ID_E: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

    /// A temp folder of its own for one test, removed again when the test ends.
    struct TempTree(PathBuf);

    impl TempTree {
        fn new(tag: &str) -> TempTree {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir()
                .join(format!("unforge_ext_{tag}_{}_{nanos}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            TempTree(dir)
        }

        fn write(&self, rel: &str, text: &str) -> PathBuf {
            let path = self.0.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            path
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn plain_manifest() {
        let text = r#"{"manifest_version":3,"name":" Tab Tidy ","version":"1.8.3","description":"Sorts tabs."}"#;
        let info = parse_manifest(text, ID_A, &no_lookup).unwrap();
        assert_eq!(
            info,
            ManifestInfo {
                name: "Tab Tidy".into(),
                version: "1.8.3".into(),
                description: "Sorts tabs.".into(),
            }
        );
        // A missing description is simply empty.
        let info = parse_manifest(r#"{"name":"X","version":"2"}"#, ID_A, &no_lookup).unwrap();
        assert_eq!(info.description, "");
    }

    #[test]
    fn message_name_resolved_with_any_case_key() {
        let messages = r#"{"APPNAME":{"message":"Night Shade"},"appDesc":{"message":"Dark pages.","description":"note"}}"#;
        let lookup = |locale: Option<&str>, key: &str| {
            assert_eq!(locale, Some("de"));
            resolve_message(messages, key)
        };
        let text = r#"{"name":"__MSG_appName__","description":"__MSG_APPDESC__","version":"4.0","default_locale":"de"}"#;
        let info = parse_manifest(text, ID_A, &lookup).unwrap();
        assert_eq!(info.name, "Night Shade");
        assert_eq!(info.description, "Dark pages.");

        assert_eq!(message_key("__MSG_appName__"), Some("appName"));
        assert_eq!(message_key("Plain name"), None);
        assert_eq!(message_key("__MSG___"), None);
        assert_eq!(resolve_message(messages, "missing"), None);
        assert_eq!(resolve_message("not json", "appName"), None);
        assert_eq!(resolve_message(r#"{"appName":"text"}"#, "appName"), None);
    }

    #[test]
    fn missing_message_falls_back_to_the_id() {
        let text = r#"{"name":"__MSG_extName__","description":"__MSG_extDesc__","version":"1.0"}"#;
        let info = parse_manifest(text, ID_A, &no_lookup).unwrap();
        assert_eq!(info.name, ID_A);
        assert_eq!(info.description, "");
        // A message that is itself a placeholder, or blank, is no better.
        let echo = |_: Option<&str>, _: &str| Some("__MSG_other__".to_string());
        assert_eq!(parse_manifest(text, ID_A, &echo).unwrap().name, ID_A);
        let blank = |_: Option<&str>, _: &str| Some("  ".to_string());
        assert_eq!(parse_manifest(text, ID_A, &blank).unwrap().name, ID_A);
    }

    #[test]
    fn themes_nameless_and_broken_manifests_are_skipped() {
        let theme = r#"{"name":"Ocean","version":"1","theme":{"colors":{}}}"#;
        assert_eq!(parse_manifest(theme, ID_A, &no_lookup), None);
        assert_eq!(parse_manifest(r#"{"version":"1"}"#, ID_A, &no_lookup), None);
        assert_eq!(
            parse_manifest(r#"{"name":5,"version":"1"}"#, ID_A, &no_lookup),
            None
        );
        assert_eq!(parse_manifest("{ nope", ID_A, &no_lookup), None);
        assert_eq!(parse_manifest("[]", ID_A, &no_lookup), None);
        assert_eq!(parse_manifest("", ID_A, &no_lookup), None);
    }

    #[test]
    fn bom_is_tolerated() {
        let text = "\u{feff}{\"name\":\"Clip Shelf\",\"version\":\"1.3\"}";
        let info = parse_manifest(text, ID_A, &no_lookup).unwrap();
        assert_eq!(info.name, "Clip Shelf");
        assert_eq!(strip_bom("\u{feff}x"), "x");
        assert_eq!(strip_bom("x"), "x");
        assert_eq!(
            resolve_message("\u{feff}{\"a\":{\"message\":\"m\"}}", "A").as_deref(),
            Some("m")
        );
    }

    #[test]
    fn versions_compare_by_number() {
        assert_eq!(version_cmp("1.9.0_0", "1.10.0_0"), Ordering::Less);
        assert_eq!(version_cmp("1.10.0_0", "1.9.0_0"), Ordering::Greater);
        assert_eq!(version_cmp("2.0", "2.0.0"), Ordering::Less);
        assert_eq!(version_cmp("2.0_0", "2.0_0"), Ordering::Equal);
        assert_eq!(version_cmp("2.0_0", "2.0_1"), Ordering::Less);
        assert_eq!(version_cmp("10", "9.99.99"), Ordering::Greater);
        assert_eq!(version_cmp("1.x.3", "1.0.2"), Ordering::Greater);
        let mut names = vec!["1.9.0_0", "1.10.0_0", "1.2.0_0"];
        names.sort_by(|a, b| version_cmp(a, b));
        assert_eq!(names, ["1.2.0_0", "1.9.0_0", "1.10.0_0"]);
    }

    #[test]
    fn highest_version_folder_is_used() {
        let t = TempTree::new("versions");
        t.write(
            "ext/1.9.0_0/manifest.json",
            r#"{"name":"Old","version":"1.9.0"}"#,
        );
        t.write(
            "ext/1.10.0_0/manifest.json",
            r#"{"name":"New","version":"1.10.0"}"#,
        );
        // A newer folder without a manifest (a half-finished update) is ignored.
        t.write("ext/2.0.0_0/readme.txt", "nothing here");
        let ext = chromium_extension(&t.0.join("ext"), ID_A, Browser::Brave, "Default").unwrap();
        assert_eq!(ext.name, "New");
        assert_eq!(ext.version, "1.10.0");
        assert!(ext.path == t.0.join("ext"));
        assert_eq!(
            ext.store_url.as_deref(),
            Some("https://chromewebstore.google.com/detail/abcdefghijklmnopabcdefghijklmnop")
        );
        assert!(
            chromium_extension(&t.0.join("missing"), ID_A, Browser::Brave, "Default").is_none()
        );
    }

    #[test]
    fn firefox_keeps_user_addons_only() {
        let profile = Path::new("C:\\Demo\\Profiles\\ab12cd34.default-release");
        let text = serde_json::json!({
            "schemaVersion": 37,
            "addons": [
                {"id": "notes@addons.example", "type": "extension", "location": "app-profile",
                 "version": "2.6.4", "active": true, "userDisabled": false,
                 "path": "C:\\Demo\\Profiles\\ab12cd34.default-release\\extensions\\notes@addons.example.xpi",
                 "defaultLocale": {"name": "Snap Notes", "description": "Quick notes."}},
                {"id": "{11111111-2222-3333-4444-555555555555}", "type": "extension",
                 "location": "app-profile", "version": "1.0", "active": true, "userDisabled": true,
                 "defaultLocale": {"name": "Link Lantern"}},
                {"id": "noname@addons.example", "type": "extension", "location": "app-profile"},
                {"id": "builtin@mozilla.example", "type": "extension", "location": "app-builtin",
                 "active": true, "defaultLocale": {"name": "Built in"}},
                {"id": "system@mozilla.example", "type": "extension", "location": "app-system-defaults",
                 "defaultLocale": {"name": "System"}},
                {"id": "theme@addons.example", "type": "theme", "location": "app-profile",
                 "defaultLocale": {"name": "A theme"}},
                {"type": "extension", "location": "app-profile"},
                "junk"
            ]
        })
        .to_string();
        let v = parse_firefox(&text, profile);
        assert_eq!(v.len(), 3);

        assert_eq!(v[0].name, "Snap Notes");
        assert_eq!(v[0].version, "2.6.4");
        assert_eq!(v[0].description, "Quick notes.");
        assert_eq!(v[0].profile, "default-release");
        assert_eq!(v[0].browser, Browser::Firefox);
        assert_eq!(v[0].enabled, Some(true));
        assert_eq!(
            v[0].store_url.as_deref(),
            Some("https://addons.mozilla.org/firefox/addon/notes%40addons.example/")
        );

        assert_eq!(v[1].enabled, Some(false));
        assert_eq!(
            v[1].path,
            profile
                .join("extensions")
                .join("{11111111-2222-3333-4444-555555555555}.xpi")
        );
        assert_eq!(
            v[1].store_url.as_deref(),
            Some("https://addons.mozilla.org/firefox/addon/%7B11111111-2222-3333-4444-555555555555%7D/")
        );

        assert_eq!(v[2].name, "noname@addons.example");
        assert_eq!(v[2].enabled, None);

        assert!(parse_firefox("{ broken", profile).is_empty());
        assert!(parse_firefox(r#"{"addons":5}"#, profile).is_empty());
        assert!(parse_firefox("\u{feff}{\"addons\":[]}", profile).is_empty());
    }

    #[test]
    fn profile_names() {
        assert_eq!(
            firefox_profile_name("ab12cd34.default-release"),
            "default-release"
        );
        assert_eq!(firefox_profile_name("ab12cd34.work.old"), "work.old");
        assert_eq!(firefox_profile_name("short.name"), "short.name");
        assert_eq!(firefox_profile_name("plain"), "plain");
        assert_eq!(firefox_profile_name("ab12cd34."), "ab12cd34.");
        assert!(profile_key("Profile 2") < profile_key("Profile 10"));
        assert!(profile_key("Default") < profile_key("Profile 1"));
        assert!(is_chromium_id(ID_A));
        assert!(!is_chromium_id("Temp"));
        assert!(!is_chromium_id("abcdefghijklmnopabcdefghijklmnoq"));
    }

    #[test]
    fn lists_a_whole_tree() {
        let t = TempTree::new("tree");
        let chrome = "local/Google/Chrome/User Data";

        // Chrome, Default: two extensions (one with two versions), a theme,
        // a built-in one, a leftover "Temp" folder and an empty id folder.
        t.write(
            &format!("{chrome}/Default/Extensions/{ID_A}/1.9.0_0/manifest.json"),
            r#"{"name":"Zebra Old","version":"1.9.0"}"#,
        );
        t.write(
            &format!("{chrome}/Default/Extensions/{ID_A}/1.10.0_0/manifest.json"),
            "\u{feff}{\"name\":\"zebra Notes\",\"version\":\"1.10.0\",\"description\":\"Notes.\"}",
        );
        t.write(
            &format!("{chrome}/Default/Extensions/{ID_B}/3.0_0/manifest.json"),
            r#"{"name":"__MSG_extName__","version":"3.0","default_locale":"fr","description":"__MSG_extDesc__"}"#,
        );
        t.write(
            &format!("{chrome}/Default/Extensions/{ID_B}/3.0_0/_locales/fr/messages.json"),
            r#"{"EXTNAME":{"message":"Apple Picker"}}"#,
        );
        t.write(
            &format!("{chrome}/Default/Extensions/{ID_B}/3.0_0/_locales/en/messages.json"),
            r#"{"extName":{"message":"Wrong language"},"extdesc":{"message":"Picks apples."}}"#,
        );
        t.write(
            &format!("{chrome}/Default/Extensions/{ID_C}/1.0_0/manifest.json"),
            r#"{"name":"A Theme","version":"1.0","theme":{}}"#,
        );
        t.write(
            &format!(
                "{chrome}/Default/Extensions/nmmhkkegccagdldgiimedpiccmgmieda/1.0_0/manifest.json"
            ),
            r#"{"name":"Payments","version":"1.0"}"#,
        );
        t.write(
            &format!("{chrome}/Default/Extensions/Temp/1.0_0/manifest.json"),
            r#"{"name":"Not an extension","version":"1.0"}"#,
        );
        std::fs::create_dir_all(t.0.join(format!("{chrome}/Default/Extensions/{ID_D}"))).unwrap();

        // Chrome, a second profile, and a folder that is not a profile.
        t.write(
            &format!("{chrome}/Profile 1/Extensions/{ID_C}/2.5_0/manifest.json"),
            r#"{"name":"Form Pilot","version":"2.5"}"#,
        );
        t.write(&format!("{chrome}/Crashpad/settings.dat"), "x");

        // Edge and Opera.
        t.write(
            &format!(
                "local/Microsoft/Edge/User Data/Default/Extensions/{ID_D}/1.0_0/manifest.json"
            ),
            r#"{"name":"Clip Shelf","version":"1.0"}"#,
        );
        t.write(
            &format!("roaming/Opera Software/Opera Stable/Extensions/{ID_E}/0.4_0/manifest.json"),
            r#"{"name":"Quiet Pages","version":"0.4"}"#,
        );

        // Firefox: one add-on of the user's, one built in.
        let ff = "roaming/Mozilla/Firefox/Profiles/ab12cd34.default-release";
        let xpi = t.write(
            &format!("{ff}/extensions/notes@addons.example.xpi"),
            "PK data",
        );
        let json = serde_json::json!({"addons": [
            {"id": "notes@addons.example", "type": "extension", "location": "app-profile",
             "version": "2.6.4", "active": true, "userDisabled": false,
             "path": xpi.to_string_lossy(),
             "defaultLocale": {"name": "Snap Notes", "description": "Quick notes."}},
            {"id": "builtin@mozilla.example", "type": "extension", "location": "app-builtin",
             "active": true, "defaultLocale": {"name": "Built in"}}
        ]})
        .to_string();
        t.write(&format!("{ff}/extensions.json"), &json);
        // A profile with a broken list is skipped quietly.
        t.write(
            "roaming/Mozilla/Firefox/Profiles/zz99zz99.broken/extensions.json",
            "{ nope",
        );

        let roots = Roots {
            local: t.0.join("local"),
            roaming: t.0.join("roaming"),
        };
        let cancel = AtomicBool::new(false);
        let v = list(&roots, &cancel);

        let got: Vec<(Browser, &str, &str)> = v
            .iter()
            .map(|e| (e.browser, e.profile.as_str(), e.name.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (Browser::Chrome, "Default", "Apple Picker"),
                (Browser::Chrome, "Default", "zebra Notes"),
                (Browser::Chrome, "Profile 1", "Form Pilot"),
                (Browser::Edge, "Default", "Clip Shelf"),
                (Browser::Opera, "Default", "Quiet Pages"),
                (Browser::Firefox, "default-release", "Snap Notes"),
            ]
        );
        assert!(v.iter().all(|e| e.size > 0));
        assert_eq!(v[0].id, ID_B);
        assert_eq!(v[0].description, "Picks apples.");
        assert_eq!(v[1].version, "1.10.0");
        assert_eq!(v[1].enabled, None);
        assert!(
            v[1].path
                == roots
                    .local
                    .join(format!("Google/Chrome/User Data/Default/Extensions/{ID_A}"))
        );
        assert_eq!(
            v[1].store_url.as_deref(),
            Some("https://chromewebstore.google.com/detail/abcdefghijklmnopabcdefghijklmnop")
        );
        assert_eq!(
            v[3].store_url.as_deref(),
            Some("https://microsoftedge.microsoft.com/addons/detail/dddddddddddddddddddddddddddddddd")
        );
        assert_eq!(v[4].store_url, None);
        assert_eq!(
            v[5].store_url.as_deref(),
            Some("https://addons.mozilla.org/firefox/addon/notes%40addons.example/")
        );
        assert_eq!(v[5].enabled, Some(true));
        assert_eq!(v[5].size, 7);
        assert!(v[5].path == xpi);

        // Cancelled before it starts: nothing is read. Missing roots: nothing found.
        assert!(list(&roots, &AtomicBool::new(true)).is_empty());
        let nowhere = Roots {
            local: t.0.join("no-local"),
            roaming: t.0.join("no-roaming"),
        };
        assert!(list(&nowhere, &cancel).is_empty());
    }

    #[test]
    fn oversized_json_is_not_read() {
        let t = TempTree::new("big");
        let small = t.write("small.json", "\u{feff}{}");
        assert_eq!(read_json_text(&small).as_deref(), Some("{}"));
        let big = t.write("big.json", &" ".repeat(MAX_JSON as usize + 1));
        assert_eq!(read_json_text(&big), None);
        assert_eq!(read_json_text(&t.0.join("missing.json")), None);
        assert_eq!(read_json_text(&t.0), None);
    }

    #[test]
    fn demo_data_is_sane() {
        let v = demo();
        assert!((8..=10).contains(&v.len()));
        let browsers: HashSet<Browser> = v.iter().map(|e| e.browser).collect();
        assert!(browsers.contains(&Browser::Chrome));
        assert!(browsers.contains(&Browser::Edge));
        assert!(browsers.contains(&Browser::Firefox));
        let chrome_profiles: HashSet<&str> = v
            .iter()
            .filter(|e| e.browser == Browser::Chrome)
            .map(|e| e.profile.as_str())
            .collect();
        assert_eq!(chrome_profiles.len(), 2);

        let real_profile = std::env::var("USERPROFILE")
            .unwrap_or_default()
            .to_lowercase();
        let mut names = HashSet::new();
        let mut ids = HashSet::new();
        for e in &v {
            let path = e.path.to_string_lossy().to_lowercase();
            assert!(path.starts_with("c:\\users\\alex\\appdata\\"));
            if !real_profile.is_empty() && real_profile != "c:\\users\\alex" {
                assert!(!path.contains(&real_profile));
            }
            assert!(path.contains(&e.id.to_lowercase()));
            assert!(!e.name.is_empty() && message_key(&e.name).is_none());
            assert!(!e.version.is_empty());
            assert!((200 * 1024..=30 * 1024 * 1024).contains(&e.size));
            assert!(names.insert((e.browser, e.profile.clone(), e.name.clone())));
            assert!(ids.insert((e.browser, e.profile.clone(), e.id.clone())));
            assert!(e.store_url.is_some());
            match e.browser {
                Browser::Firefox => assert!(e.enabled.is_some()),
                _ => {
                    assert!(is_chromium_id(&e.id));
                    assert!(!BUILT_IN.contains(&e.id.as_str()));
                    assert_eq!(e.enabled, None);
                }
            }
        }
        // Already in the order `list` would give.
        let mut sorted = v.clone();
        sorted.sort_by_cached_key(|e| (e.browser, profile_key(&e.profile), e.name.to_lowercase()));
        assert!(sorted == v);
    }

    #[test]
    fn labels_and_urls() {
        let all = [
            (Browser::Chrome, "Chrome"),
            (Browser::Edge, "Edge"),
            (Browser::Brave, "Brave"),
            (Browser::Vivaldi, "Vivaldi"),
            (Browser::Opera, "Opera"),
            (Browser::Firefox, "Firefox"),
        ];
        for (browser, label) in all {
            assert_eq!(browser.label(), label);
        }
        assert!(Browser::Chrome < Browser::Edge && Browser::Opera < Browser::Firefox);
        assert_eq!(
            url_encode("a b/c@d.e-f_g~{h}"),
            "a%20b%2Fc%40d.e-f_g~%7Bh%7D"
        );
        assert_eq!(
            store_url(Browser::Vivaldi, ID_A),
            store_url(Browser::Chrome, ID_A)
        );
    }
}
