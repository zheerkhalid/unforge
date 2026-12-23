//! Small pure helpers: sizes, dates, path normalisation.

use serde::{Deserialize, Serialize};

/// A calendar date (no time zone handling needed: only used for "installed on").
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Date {
    pub y: i32,
    pub m: u32,
    pub d: u32,
}

impl Date {
    pub fn new(y: i32, m: u32, d: u32) -> Option<Date> {
        if !(1980..=2200).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
            return None;
        }
        Some(Date { y, m, d })
    }

    /// Parses the registry `InstallDate` form `YYYYMMDD`.
    pub fn parse_yyyymmdd(s: &str) -> Option<Date> {
        let s = s.trim();
        if s.len() != 8 || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Date::new(
            s[0..4].parse().ok()?,
            s[4..6].parse().ok()?,
            s[6..8].parse().ok()?,
        )
    }

    /// Days since 1970-01-01 (proleptic Gregorian).
    pub fn days(&self) -> i64 {
        let y = if self.m <= 2 {
            self.y as i64 - 1
        } else {
            self.y as i64
        };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let mp = (self.m as i64 + 9) % 12;
        let doy = (153 * mp + 2) / 5 + self.d as i64 - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146097 + doe - 719468
    }

    pub fn iso(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.y, self.m, self.d)
    }
}

/// Human readable size, e.g. `1.4 GB`.
pub fn fmt_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else if v >= 100.0 {
        format!("{v:.0} {}", UNITS[u])
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// Lower-cased path with backslashes, no quotes and no trailing separator.
/// `C:/Program Files/App\` becomes `c:\program files\app`.
pub fn norm_path(p: &str) -> String {
    let mut s: String = p
        .trim()
        .trim_matches('"')
        .trim()
        .replace('/', "\\")
        .to_lowercase();
    if let Some(rest) = s.strip_prefix("\\\\?\\") {
        s = rest.to_string();
    }
    while s.contains("\\\\") && !s.starts_with("\\\\") {
        s = s.replace("\\\\", "\\");
    }
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    if s.len() == 3 && s.ends_with(":\\") {
        s.pop();
    }
    s
}

/// True when `path` equals `dir` or lies inside it (both in any spelling).
pub fn path_within(path: &str, dir: &str) -> bool {
    let p = norm_path(path);
    let d = norm_path(dir);
    !d.is_empty() && (p == d || p.starts_with(&format!("{d}\\")))
}

/// Writes a file in one go: a crash or a full disk leaves the old file as it was.
pub fn write_atomic(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".new");
    let tmp = std::path::PathBuf::from(tmp);
    let written = std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Turns arbitrary text into something safe to use as a file name.
pub fn safe_file_name(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed: String = cleaned.trim_matches('_').chars().take(60).collect();
    if trimmed.is_empty() {
        "item".into()
    } else {
        trimmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(
            Date::parse_yyyymmdd("20240131"),
            Some(Date {
                y: 2024,
                m: 1,
                d: 31
            })
        );
        assert_eq!(Date::parse_yyyymmdd("2024013"), None);
        assert_eq!(Date::parse_yyyymmdd("00000000"), None);
        assert_eq!(Date::new(1970, 1, 1), None);
        let a = Date::new(2024, 3, 1).unwrap().days();
        let b = Date::new(2024, 2, 28).unwrap().days();
        assert_eq!(a - b, 2); // leap year
        assert_eq!(Date::new(2000, 1, 1).unwrap().days(), 10957);
    }

    #[test]
    fn sizes() {
        assert_eq!(fmt_size(0), "0 B");
        assert_eq!(fmt_size(1023), "1023 B");
        assert_eq!(fmt_size(1536), "1.5 KB");
        assert_eq!(fmt_size(250 * 1024 * 1024), "250 MB");
        assert_eq!(fmt_size(3 * 1024 * 1024 * 1024 / 2), "1.5 GB");
    }

    #[test]
    fn paths() {
        assert_eq!(
            norm_path("\"C:/Program Files/App\\\""),
            "c:\\program files\\app"
        );
        assert_eq!(norm_path("C:\\"), "c:");
        assert_eq!(norm_path("C:\\a\\\\b\\"), "c:\\a\\b");
        assert!(path_within("C:\\Apps\\Foo\\bin\\x.exe", "c:\\apps\\foo\\"));
        assert!(!path_within("C:\\Apps\\FooBar", "c:\\apps\\foo"));
        assert!(!path_within("C:\\Apps", ""));
    }

    #[test]
    fn file_names() {
        assert_eq!(safe_file_name("HKCU\\Software\\A:B"), "HKCU_Software_A_B");
        assert_eq!(safe_file_name("///"), "item");
    }
}
