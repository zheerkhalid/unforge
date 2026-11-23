//! Exports the program list to CSV, HTML and JSON.

use crate::model::Program;
use crate::util::fmt_size;

/// Quotes a CSV field when needed and neutralises spreadsheet formulas.
pub fn csv_field(value: &str) -> String {
    let mut v = value.replace("\r\n", " ").replace(['\r', '\n'], " ");
    // A cell starting with = + - @ would be run as a formula by spreadsheet programs.
    if v.starts_with(['=', '+', '-', '@', '\t']) {
        v.insert(0, '\'');
    }
    if v.contains([',', '"', ';']) || v.starts_with(' ') || v.ends_with(' ') {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v
    }
}

fn source_label(p: &Program) -> &'static str {
    p.source.map(|s| s.describe()).unwrap_or("")
}

/// CSV with a header row. Starts with a byte-order mark so that spreadsheet
/// programs read accented names correctly.
pub fn to_csv(programs: &[Program]) -> String {
    let mut out = String::from("\u{feff}Name,Publisher,Version,Size (bytes),Size,Installed,Type,Install location,Uninstall command\r\n");
    for p in programs {
        let fields = [
            csv_field(&p.name),
            csv_field(&p.publisher),
            csv_field(&p.version),
            p.size_bytes.map(|s| s.to_string()).unwrap_or_default(),
            p.size_bytes.map(fmt_size).unwrap_or_default(),
            p.install_date.map(|d| d.iso()).unwrap_or_default(),
            csv_field(source_label(p)),
            csv_field(&p.install_location),
            csv_field(&p.uninstall_string),
        ];
        out.push_str(&fields.join(","));
        out.push_str("\r\n");
    }
    out
}

/// JSON for scripts and inventories: one object per program.
pub fn to_json(programs: &[Program], generated: &str) -> String {
    let items: Vec<serde_json::Value> = programs
        .iter()
        .map(|p| {
            serde_json::json!({
                "name": p.name,
                "publisher": p.publisher,
                "version": p.version,
                "size_bytes": p.size_bytes,
                "installed": p.install_date.map(|d| d.iso()),
                "type": source_label(p),
                "system_component": p.is_system,
                "install_location": p.install_location,
                "uninstall_command": p.uninstall_string,
            })
        })
        .collect();
    let doc = serde_json::json!({
        "generated": generated,
        "count": items.len(),
        "programs": items,
    });
    serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".to_string())
}

/// The details of one program as plain text (for the clipboard).
pub fn details_text(p: &Program) -> String {
    let mut lines = vec![p.name.clone()];
    let mut add = |label: &str, value: String| {
        if !value.trim().is_empty() {
            lines.push(format!("{label}: {value}"));
        }
    };
    add("Publisher", p.publisher.clone());
    add("Version", p.version.clone());
    add("Size", p.size_bytes.map(fmt_size).unwrap_or_default());
    add(
        "Installed",
        p.install_date.map(|d| d.iso()).unwrap_or_default(),
    );
    add("Type", source_label(p).to_string());
    add("Install location", p.install_location.clone());
    add("Uninstall command", p.uninstall_string.clone());
    lines.join("\r\n")
}

pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// A self-contained HTML page listing the programs.
pub fn to_html(programs: &[Program], generated: &str) -> String {
    let total: u64 = programs.iter().filter_map(|p| p.size_bytes).sum();
    let mut rows = String::new();
    for p in programs {
        rows.push_str(&format!(
            "<tr><td class=\"n\">{}</td><td>{}</td><td>{}</td><td class=\"r\">{}</td><td>{}</td><td>{}</td><td class=\"p\">{}</td></tr>\n",
            html_escape(&p.name),
            html_escape(&p.publisher),
            html_escape(&p.version),
            p.size_bytes.map(fmt_size).unwrap_or_default(),
            p.install_date.map(|d| d.iso()).unwrap_or_default(),
            html_escape(source_label(p)),
            html_escape(&p.install_location),
        ));
    }
    format!(
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Installed programs</title>
<style>
:root {{ color-scheme: light dark; --bg:#f6f8f9; --card:#fff; --text:#14202b; --muted:#5d6b78; --line:#e2e8ec; --accent:#0b9e78; }}
@media (prefers-color-scheme: dark) {{ :root {{ --bg:#0f1519; --card:#161e24; --text:#e7eef2; --muted:#93a1ad; --line:#26323b; --accent:#10c98f; }} }}
body {{ margin:0; padding:32px 16px; background:var(--bg); color:var(--text); font:14px/1.5 "Segoe UI",system-ui,sans-serif; }}
main {{ max-width:1200px; margin:0 auto; }}
h1 {{ margin:0 0 4px; font-size:24px; }}
h1 span {{ color:var(--accent); }}
.meta {{ color:var(--muted); margin-bottom:20px; }}
.wrap {{ background:var(--card); border:1px solid var(--line); border-radius:12px; overflow-x:auto; }}
table {{ border-collapse:collapse; width:100%; }}
th,td {{ padding:9px 14px; text-align:left; border-bottom:1px solid var(--line); vertical-align:top; }}
th {{ font-size:12px; text-transform:uppercase; letter-spacing:.04em; color:var(--muted); }}
tr:last-child td {{ border-bottom:0; }}
td.n {{ font-weight:600; }}
td.r {{ text-align:right; white-space:nowrap; font-variant-numeric:tabular-nums; }}
td.p {{ color:var(--muted); word-break:break-all; }}
footer {{ color:var(--muted); margin-top:16px; font-size:12px; }}
a {{ color:var(--accent); }}
</style></head>
<body><main>
<h1>Installed <span>programs</span></h1>
<div class="meta">{count} programs · {size} in total · exported {generated}</div>
<div class="wrap"><table>
<thead><tr><th>Name</th><th>Publisher</th><th>Version</th><th>Size</th><th>Installed</th><th>Type</th><th>Install location</th></tr></thead>
<tbody>
{rows}</tbody></table></div>
<footer>Exported with UnForge · <a href="https://zheer.dev">zheer.dev</a></footer>
</main></body></html>
"#,
        count = programs.len(),
        size = fmt_size(total),
        generated = html_escape(generated),
        rows = rows,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Source;
    use crate::util::Date;

    #[test]
    fn csv_fields_are_escaped() {
        assert_eq!(csv_field("Plain"), "Plain");
        assert_eq!(csv_field("Tools, Inc."), "\"Tools, Inc.\"");
        assert_eq!(csv_field("The \"Best\" App"), "\"The \"\"Best\"\" App\"");
        assert_eq!(csv_field("a;b"), "\"a;b\"");
        assert_eq!(csv_field("line1\r\nline2\nline3"), "line1 line2 line3");
        assert_eq!(csv_field(" padded "), "\" padded \"");
        assert_eq!(csv_field(""), "");
    }

    #[test]
    fn csv_formulas_are_neutralised() {
        assert_eq!(csv_field("=cmd|' /C calc'!A0"), "'=cmd|' /C calc'!A0");
        assert_eq!(csv_field("+1"), "'+1");
        assert_eq!(csv_field("-x"), "'-x");
        assert_eq!(csv_field("@SUM(A1)"), "'@SUM(A1)");
        assert_eq!(csv_field("=1,2"), "\"'=1,2\"");
        assert_eq!(csv_field("a=b"), "a=b");
    }

    fn sample() -> Vec<Program> {
        vec![
            Program {
                name: "Photo \"Studio\", Pro".into(),
                publisher: "Tom & <Jerry>".into(),
                version: "1.0".into(),
                size_bytes: Some(1536),
                install_date: Date::new(2025, 2, 3),
                source: Some(Source::Machine64),
                install_location: "C:\\Program Files\\Photo".into(),
                uninstall_string: "\"C:\\Program Files\\Photo\\unins000.exe\"".into(),
                ..Default::default()
            },
            Program {
                name: "=Evil".into(),
                ..Default::default()
            },
        ]
    }

    #[test]
    fn csv_document() {
        let csv = to_csv(&sample());
        let lines: Vec<&str> = csv.trim_start_matches('\u{feff}').split("\r\n").collect();
        assert_eq!(lines.len(), 4, "header, two rows, trailing empty");
        assert!(lines[0].starts_with("Name,Publisher,Version"));
        assert_eq!(
            lines[1],
            "\"Photo \"\"Studio\"\", Pro\",Tom & <Jerry>,1.0,1536,1.5 KB,2025-02-03,Installed for all users (64-bit),C:\\Program Files\\Photo,\"\"\"C:\\Program Files\\Photo\\unins000.exe\"\"\""
        );
        assert_eq!(lines[2], "'=Evil,,,,,,,,");
        assert!(csv.starts_with('\u{feff}'));
    }

    #[test]
    fn json_document() {
        let list = sample();
        let text = to_json(&list, "2026-01-31 14:05:09");
        let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(doc["generated"], "2026-01-31 14:05:09");
        assert_eq!(doc["count"], list.len());
        let items = doc["programs"].as_array().unwrap();
        assert_eq!(items.len(), list.len());
        for (item, p) in items.iter().zip(&list) {
            assert_eq!(item["name"], p.name.as_str());
            assert_eq!(item["publisher"], p.publisher.as_str());
            assert_eq!(item["size_bytes"].as_u64(), p.size_bytes);
            assert_eq!(
                item["installed"].as_str().map(String::from),
                p.install_date.map(|d| d.iso())
            );
        }
        assert_eq!(to_json(&[], "x").matches("\"count\": 0").count(), 1);
    }

    #[test]
    fn details_for_the_clipboard() {
        let list = sample();
        let text = details_text(&list[0]);
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some(list[0].name.as_str()));
        assert!(text.contains(&format!("Version: {}", list[0].version)));
        // Fields without a value are left out instead of printed empty.
        let bare = Program {
            name: "Bare".into(),
            ..Default::default()
        };
        assert_eq!(details_text(&bare), "Bare");
    }

    #[test]
    fn html_is_escaped() {
        assert_eq!(
            html_escape("<a href=\"x\">Tom & 'Jerry'</a>"),
            "&lt;a href=&quot;x&quot;&gt;Tom &amp; &#39;Jerry&#39;&lt;/a&gt;"
        );
        let html = to_html(&sample(), "2026-01-01 <now>");
        assert!(html.contains("Photo &quot;Studio&quot;, Pro"));
        assert!(html.contains("Tom &amp; &lt;Jerry&gt;"));
        assert!(html.contains("2026-01-01 &lt;now&gt;"));
        assert!(!html.contains("<Jerry>"));
        assert!(html.contains("2 programs"));
        assert!(html.contains("=Evil"));
        assert!(html.starts_with("<!doctype html>"));
    }
}
