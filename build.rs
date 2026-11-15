//! Build script: renders the UnForge icon (vector, via tiny-skia) into a
//! multi-size .ico and a PNG for the window, then embeds the icon, manifest and version info.

#![allow(clippy::field_reassign_with_default)]

use std::{env, fs, path::PathBuf};
use tiny_skia::*;

fn rounded_rect(x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> Path {
    let mut pb = PathBuilder::new();
    pb.move_to(x0 + r, y0);
    pb.line_to(x1 - r, y0);
    pb.quad_to(x1, y0, x1, y0 + r);
    pb.line_to(x1, y1 - r);
    pb.quad_to(x1, y1, x1 - r, y1);
    pb.line_to(x0 + r, y1);
    pb.quad_to(x0, y1, x0, y1 - r);
    pb.line_to(x0, y0 + r);
    pb.quad_to(x0, y0, x0 + r, y0);
    pb.close();
    pb.finish().expect("rounded rect")
}

fn render_icon(size: u32) -> Vec<u8> {
    let mut pm = Pixmap::new(size, size).expect("pixmap");
    let s = size as f32 / 256.0;
    let id = Transform::identity();

    // Background: rounded square, emerald -> deep cyan gradient.
    let (x0, y0, x1, y1) = (8.0 * s, 8.0 * s, 248.0 * s, 248.0 * s);
    let bg = rounded_rect(x0, y0, x1, y1, 56.0 * s);
    let mut paint = Paint::default();
    paint.anti_alias = true;
    paint.shader = LinearGradient::new(
        Point::from_xy(x0, y0),
        Point::from_xy(x1, y1),
        vec![
            GradientStop::new(0.0, Color::from_rgba8(0x10, 0xc9, 0x8f, 255)),
            GradientStop::new(1.0, Color::from_rgba8(0x08, 0x6f, 0xa8, 255)),
        ],
        SpreadMode::Pad,
        id,
    )
    .expect("gradient");
    pm.fill_path(&bg, &paint, FillRule::Winding, id, None);

    let poly = |pts: &[(f32, f32)]| {
        let mut p = PathBuilder::new();
        for (i, (x, y)) in pts.iter().enumerate() {
            if i == 0 {
                p.move_to(x * s, y * s)
            } else {
                p.line_to(x * s, y * s)
            }
        }
        p.close();
        p.finish().expect("poly")
    };
    let fill = |pm: &mut Pixmap, path: &Path, r: u8, g: u8, b: u8, a: u8| {
        let mut p = Paint::default();
        p.anti_alias = true;
        p.set_color_rgba8(r, g, b, a);
        pm.fill_path(path, &p, FillRule::Winding, id, None);
    };

    // Isometric package: top, left and right faces in three whites.
    let top = poly(&[(116.0, 52.0), (184.0, 86.0), (116.0, 120.0), (48.0, 86.0)]);
    let left = poly(&[(48.0, 86.0), (116.0, 120.0), (116.0, 200.0), (48.0, 166.0)]);
    let right = poly(&[
        (116.0, 120.0),
        (184.0, 86.0),
        (184.0, 166.0),
        (116.0, 200.0),
    ]);
    fill(&mut pm, &left, 0xe6, 0xf7, 0xf2, 255);
    fill(&mut pm, &right, 0xc4, 0xe9, 0xe4, 255);
    fill(&mut pm, &top, 0xff, 0xff, 0xff, 255);
    // Tape stripe across the lid.
    if size >= 32 {
        let tape = poly(&[(82.0, 69.0), (94.0, 63.0), (162.0, 97.0), (150.0, 103.0)]);
        fill(&mut pm, &tape, 0x9f, 0xdc, 0xd0, 255);
    }

    // Coral removal badge with a white minus, lower right.
    let mut pb = PathBuilder::new();
    pb.push_circle(186.0 * s, 186.0 * s, 46.0 * s);
    let ring = pb.finish().expect("ring");
    fill(&mut pm, &ring, 0xff, 0xff, 0xff, 255);
    let mut pb = PathBuilder::new();
    pb.push_circle(186.0 * s, 186.0 * s, 38.0 * s);
    let badge = pb.finish().expect("badge");
    fill(&mut pm, &badge, 0xff, 0x5a, 0x4e, 255);
    let minus = rounded_rect(164.0 * s, 179.0 * s, 208.0 * s, 193.0 * s, 7.0 * s);
    fill(&mut pm, &minus, 0xff, 0xff, 0xff, 255);

    pm.encode_png().expect("png")
}

fn write_ico(path: &PathBuf, sizes: &[u32]) {
    let pngs: Vec<Vec<u8>> = sizes.iter().map(|&s| render_icon(s)).collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (i, &s) in sizes.iter().enumerate() {
        let b = if s >= 256 { 0 } else { s as u8 };
        out.extend_from_slice(&[b, b, 0, 0, 1, 0, 32, 0]);
        out.extend_from_slice(&(pngs[i].len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += pngs[i].len() as u32;
    }
    for p in &pngs {
        out.extend_from_slice(p);
    }
    fs::write(path, out).expect("write ico");
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let ico = out.join("unforge.ico");
    write_ico(&ico, &[16, 20, 24, 32, 40, 48, 64, 256]);
    let png = render_icon(256);
    fs::write(out.join("icon-256.png"), &png).expect("write png");
    let docs_png = PathBuf::from("docs/assets/unforge-icon.png");
    if fs::read(&docs_png).ok().as_deref() != Some(&png[..]) {
        let _ = fs::create_dir_all("docs/assets");
        let _ = fs::write(&docs_png, &png);
    }

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let ver = env::var("CARGO_PKG_VERSION").expect("version");
    let parts: Vec<u16> = ver
        .split(['.', '-'])
        .take(3)
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    let (ma, mi, pa) = (
        parts[0],
        parts.get(1).copied().unwrap_or(0),
        parts.get(2).copied().unwrap_or(0),
    );
    let ver4 = format!("{ma}.{mi}.{pa}.0");
    println!("cargo:rerun-if-changed=res/unforge.manifest.in");
    let manifest = fs::read_to_string("res/unforge.manifest.in")
        .expect("manifest")
        .replace("@VERSION4@", &ver4);
    let manifest_path = out.join("unforge.manifest");
    fs::write(&manifest_path, manifest).expect("write manifest");
    let esc = |p: &PathBuf| p.display().to_string().replace('\\', "\\\\");
    let rc = format!(
        r#"#pragma code_page(65001)
1 ICON "{ico}"
1 24 "{manifest}"
1 VERSIONINFO
FILEVERSION {ma},{mi},{pa},0
PRODUCTVERSION {ma},{mi},{pa},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "Zheer Khalid (zheer.dev)"
      VALUE "FileDescription", "UnForge uninstaller"
      VALUE "FileVersion", "{ver}"
      VALUE "InternalName", "UnForge"
      VALUE "LegalCopyright", "Copyright (c) 2026 Zheer Khalid. MIT License."
      VALUE "OriginalFilename", "UnForge.exe"
      VALUE "ProductName", "UnForge"
      VALUE "ProductVersion", "{ver}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        ico = esc(&ico),
        manifest = esc(&manifest_path),
    );
    let rc_path = out.join("unforge.rc");
    fs::write(&rc_path, rc).expect("write rc");
    embed_resource::compile(&rc_path, embed_resource::NONE);
    println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
}
