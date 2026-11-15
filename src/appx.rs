//! Microsoft Store (AppX / MSIX) apps: listed and removed through PowerShell.

use crate::env::guard_write;
use crate::model::{Program, Source};
use crate::sys;
use serde::Deserialize;
use std::path::{Path, PathBuf};

const LIST_SCRIPT: &str = "$a=@(Get-AppxPackage | Where-Object { -not $_.IsFramework -and -not $_.IsResourcePackage -and -not $_.IsBundle } | ForEach-Object { [pscustomobject]@{ name=\"$($_.Name)\"; full=\"$($_.PackageFullName)\"; family=\"$($_.PackageFamilyName)\"; publisher=\"$($_.Publisher)\"; version=\"$($_.Version)\"; location=\"$($_.InstallLocation)\"; system=(\"$($_.SignatureKind)\" -eq 'System'); nonremovable=[bool]$_.NonRemovable } }); ConvertTo-Json -Compress -InputObject $a";

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct RawPackage {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub full: String,
    #[serde(default)]
    pub family: String,
    #[serde(default)]
    pub publisher: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub system: bool,
    #[serde(default)]
    pub nonremovable: bool,
}

/// Parses the JSON printed by the listing script. PowerShell prints a bare
/// object instead of an array when there is exactly one package.
pub fn parse_json(text: &str) -> Result<Vec<RawPackage>, String> {
    let t = text.trim().trim_start_matches('\u{feff}');
    if t.is_empty() || t == "null" {
        return Ok(Vec::new());
    }
    if t.starts_with('[') {
        serde_json::from_str::<Vec<RawPackage>>(t).map_err(|e| e.to_string())
    } else {
        serde_json::from_str::<RawPackage>(t)
            .map(|p| vec![p])
            .map_err(|e| e.to_string())
    }
}

/// `CN=Contoso Ltd, O=Contoso, C=US` -> `Contoso Ltd`
pub fn publisher_common_name(subject: &str) -> String {
    for part in subject.split(',') {
        let part = part.trim();
        if let Some(cn) = part
            .strip_prefix("CN=")
            .or_else(|| part.strip_prefix("cn="))
        {
            return cn.trim().trim_matches('"').to_string();
        }
    }
    subject.trim().to_string()
}

/// `Contoso.PhotoStudioPro` -> `Photo Studio Pro` (used when the real display
/// name cannot be resolved).
pub fn pretty_package_name(name: &str) -> String {
    let last = name
        .rsplit('.')
        .find(|s| !s.is_empty() && !s.chars().all(|c| c.is_ascii_digit()))
        .unwrap_or(name);
    let chars: Vec<char> = last.chars().collect();
    let mut out = String::new();
    for (i, c) in chars.iter().enumerate() {
        if i > 0 && c.is_uppercase() {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).map(|n| n.is_lowercase()).unwrap_or(false);
            if prev.is_lowercase() || prev.is_ascii_digit() || (prev.is_uppercase() && next_lower) {
                out.push(' ');
            }
        }
        out.push(*c);
    }
    out.replace(['_', '-'], " ").trim().to_string()
}

/// Text of the first `<tag>...</tag>` element.
pub fn xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    let text = xml[start..end].trim();
    if text.is_empty() {
        None
    } else {
        Some(xml_unescape(text))
    }
}

pub fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Turns a manifest value such as `ms-resource:AppName` into the indirect
/// string reference Windows can resolve. `None` if it is already plain text.
pub fn resource_reference(full_name: &str, package_name: &str, value: &str) -> Option<String> {
    let rest = value.trim().strip_prefix("ms-resource:")?;
    let uri = if rest.starts_with("//") {
        format!("ms-resource:{rest}")
    } else if let Some(r) = rest.strip_prefix('/') {
        format!("ms-resource://{package_name}/{r}")
    } else if rest.contains('/') {
        format!("ms-resource://{package_name}/{rest}")
    } else {
        format!("ms-resource://{package_name}/Resources/{rest}")
    };
    Some(format!("@{{{full_name}?{uri}}}"))
}

fn resolve_text(pkg: &RawPackage, value: Option<String>) -> Option<String> {
    let value = value?;
    match resource_reference(&pkg.full, &pkg.name, &value) {
        Some(reference) => sys::indirect_string(&reference),
        None => Some(value),
    }
}

/// Finds the logo file a manifest names; Store apps ship it with a scale suffix.
pub fn find_logo(location: &Path, relative: &str) -> Option<PathBuf> {
    let exact = location.join(relative);
    if exact.is_file() {
        return Some(exact);
    }
    let dir = exact.parent()?;
    let stem = exact.file_stem()?.to_string_lossy().to_lowercase();
    let mut best: Option<(u32, PathBuf)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if !name.starts_with(&format!("{stem}."))
            || !name.ends_with(".png")
            || name.contains("contrast")
        {
            continue;
        }
        // Prefer scale-100 / targetsize-48: closest to the size shown in the list.
        let score = if name.contains("scale-100") {
            0
        } else if name.contains("targetsize-48") {
            1
        } else if name.contains("scale-") {
            2
        } else {
            3
        };
        if best.as_ref().map(|(s, _)| score < *s).unwrap_or(true) {
            best = Some((score, entry.path()));
        }
    }
    best.map(|(_, p)| p)
}

/// Converts raw packages to programs, resolving names and logos from each manifest.
pub fn to_programs(raw: Vec<RawPackage>) -> Vec<Program> {
    let mut out: Vec<Program> = raw
        .into_iter()
        .filter(|p| !p.full.is_empty())
        .map(|pkg| {
            let location = PathBuf::from(&pkg.location);
            let manifest = if pkg.location.is_empty() {
                None
            } else {
                std::fs::read_to_string(location.join("AppxManifest.xml")).ok()
            };
            let props = manifest.as_deref().and_then(|m| {
                let start = m.find("<Properties>")?;
                let end = m[start..].find("</Properties>")? + start;
                Some(&m[start..end])
            });
            let name = resolve_text(&pkg, props.and_then(|p| xml_tag(p, "DisplayName")))
                .unwrap_or_else(|| pretty_package_name(&pkg.name));
            let publisher =
                resolve_text(&pkg, props.and_then(|p| xml_tag(p, "PublisherDisplayName")))
                    .unwrap_or_else(|| publisher_common_name(&pkg.publisher));
            let logo = props
                .and_then(|p| xml_tag(p, "Logo"))
                .and_then(|rel| find_logo(&location, &rel))
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            Program {
                id: format!("store:{}", pkg.full),
                name,
                publisher,
                version: pkg.version.clone(),
                install_location: pkg.location.clone(),
                display_icon: logo,
                source: Some(Source::Store),
                is_system: pkg.system || pkg.nonremovable,
                appx_full_name: Some(pkg.full.clone()),
                appx_family_name: Some(pkg.family.clone()),
                ..Default::default()
            }
        })
        .collect();
    out.sort_by_key(|p| p.name.to_lowercase());
    out
}

/// Lists the current user's Store apps (frameworks and resource packs hidden).
pub fn list() -> Result<Vec<Program>, String> {
    let out = sys::powershell(LIST_SCRIPT)?;
    if out.code != 0 {
        return Err(format!(
            "Windows could not list Store apps: {}",
            out.message()
        ));
    }
    Ok(to_programs(parse_json(&out.stdout)?))
}

/// Removes a Store app for the current user.
pub fn remove(full_name: &str) -> Result<(), String> {
    guard_write()?;
    if full_name.trim().is_empty() {
        return Err("Missing package name.".into());
    }
    let out = sys::powershell(&format!(
        "Remove-AppxPackage -Package {}",
        sys::ps_quote(full_name)
    ))?;
    if out.code == 0 {
        Ok(())
    } else {
        Err(out.message())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_arrays_single_objects_and_nothing() {
        let many = r#"[{"name":"Contoso.Notes","full":"Contoso.Notes_1.0.0.0_x64__abc","family":"Contoso.Notes_abc","publisher":"CN=Contoso","version":"1.0.0.0","location":"C:\\Program Files\\WindowsApps\\Contoso.Notes","system":false,"nonremovable":false},{"name":"B","full":"B_1","family":"B_x","publisher":"","version":"2","location":"","system":true,"nonremovable":true}]"#;
        let v = parse_json(many).unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].family, "Contoso.Notes_abc");
        assert!(v[1].system);
        let one = r#"{"name":"A","full":"A_1","family":"A_x"}"#;
        assert_eq!(parse_json(one).unwrap().len(), 1);
        assert!(parse_json("").unwrap().is_empty());
        assert!(parse_json("\u{feff}null\r\n").unwrap().is_empty());
        assert!(parse_json("[{]").is_err());
    }

    #[test]
    fn names_and_publishers() {
        assert_eq!(
            publisher_common_name("CN=Contoso Ltd, O=Contoso, C=US"),
            "Contoso Ltd"
        );
        assert_eq!(publisher_common_name("Contoso"), "Contoso");
        assert_eq!(
            pretty_package_name("Contoso.PhotoStudioPro"),
            "Photo Studio Pro"
        );
        assert_eq!(
            pretty_package_name("Contoso.HEVCVideoExtension"),
            "HEVC Video Extension"
        );
        assert_eq!(pretty_package_name("12345Publisher.My-App_2"), "My App 2");
        assert_eq!(pretty_package_name("Simple"), "Simple");
    }

    #[test]
    fn manifest_helpers() {
        let xml = "<Package><Properties>\n <DisplayName>ms-resource:AppName</DisplayName>\n <PublisherDisplayName>Tom &amp; Co</PublisherDisplayName><Logo>Assets\\Store.png</Logo></Properties></Package>";
        assert_eq!(
            xml_tag(xml, "DisplayName").as_deref(),
            Some("ms-resource:AppName")
        );
        assert_eq!(
            xml_tag(xml, "PublisherDisplayName").as_deref(),
            Some("Tom & Co")
        );
        assert_eq!(xml_tag(xml, "Missing"), None);
        assert_eq!(
            resource_reference("Pkg_1_x64__id", "Pkg", "ms-resource:AppName").as_deref(),
            Some("@{Pkg_1_x64__id?ms-resource://Pkg/Resources/AppName}")
        );
        assert_eq!(
            resource_reference("F", "Pkg", "ms-resource:/Strings/Name").as_deref(),
            Some("@{F?ms-resource://Pkg/Strings/Name}")
        );
        assert_eq!(
            resource_reference("F", "Pkg", "ms-resource://Other/Res/Name").as_deref(),
            Some("@{F?ms-resource://Other/Res/Name}")
        );
        assert_eq!(resource_reference("F", "Pkg", "Plain Name"), None);
    }

    #[test]
    fn packages_become_store_programs() {
        let raw = vec![RawPackage {
            name: "Contoso.PhotoNotes".into(),
            full: "Contoso.PhotoNotes_1.2.0.0_x64__abc".into(),
            family: "Contoso.PhotoNotes_abc".into(),
            publisher: "CN=Contoso Ltd".into(),
            version: "1.2.0.0".into(),
            location: String::new(),
            system: false,
            nonremovable: false,
        }];
        let p = &to_programs(raw)[0];
        assert_eq!(p.name, "Photo Notes");
        assert_eq!(p.publisher, "Contoso Ltd");
        assert!(p.is_store() && p.has_uninstaller());
        assert_eq!(
            p.appx_family_name.as_deref(),
            Some("Contoso.PhotoNotes_abc")
        );
    }
}
