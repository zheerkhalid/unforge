//! Extracts program icons as RGBA pixels (done on a background thread).

use crate::sys::{expand_env, wide};
use std::ffi::c_void;
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS,
    HBITMAP, HDC,
};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, PrivateExtractIconsW, HICON, ICONINFO,
};

pub const ICON_SIZE: u32 = 48;

#[derive(Clone)]
pub struct IconImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Splits a `DisplayIcon` value (`"C:\path\app.exe",3`) into path and index.
pub fn parse_icon_spec(spec: &str) -> Option<(String, i32)> {
    let s = spec.trim();
    if s.is_empty() {
        return None;
    }
    let (path, index) = match s.rfind(',') {
        Some(i) if s[i + 1..].trim().parse::<i32>().is_ok() => {
            (&s[..i], s[i + 1..].trim().parse::<i32>().unwrap_or(0))
        }
        _ => (s, 0),
    };
    let path = path.trim().trim_matches('"').trim();
    if path.is_empty() {
        None
    } else {
        Some((path.to_string(), index))
    }
}

/// Loads the icon named by a `DisplayIcon` value, or the first icon of `fallback_exe`.
pub fn extract(display_icon: &str, fallback_exe: &str) -> Option<IconImage> {
    let mut tries: Vec<(String, i32)> = Vec::new();
    if let Some(spec) = parse_icon_spec(display_icon) {
        tries.push(spec);
    }
    if let Some(spec) = parse_icon_spec(fallback_exe) {
        tries.push((spec.0, 0));
    }
    for (path, index) in tries {
        let path = expand_env(&path);
        if !Path::new(&path).is_file() {
            continue;
        }
        if path.to_lowercase().ends_with(".png") {
            if let Some(img) = load_png(Path::new(&path)) {
                return Some(img);
            }
            continue;
        }
        if let Some(img) = extract_sized(&path, index).or_else(|| extract_shell(&path)) {
            return Some(img);
        }
    }
    None
}

/// Loads a PNG (Store app logos) scaled to the icon size.
pub fn load_png(path: &Path) -> Option<IconImage> {
    let bytes = std::fs::read(path).ok()?;
    let img = image::load_from_memory(&bytes).ok()?;
    let img = img
        .resize(ICON_SIZE, ICON_SIZE, image::imageops::FilterType::Triangle)
        .into_rgba8();
    let (width, height) = img.dimensions();
    Some(IconImage {
        width,
        height,
        rgba: img.into_raw(),
    })
}

fn extract_sized(path: &str, index: i32) -> Option<IconImage> {
    let w = wide(path);
    if w.len() > 260 {
        return None;
    }
    let mut name = [0u16; 260];
    name[..w.len()].copy_from_slice(&w);
    let mut icons = [HICON::default(); 1];
    let got = unsafe {
        PrivateExtractIconsW(
            &name,
            index,
            ICON_SIZE as i32,
            ICON_SIZE as i32,
            Some(&mut icons),
            None,
            0,
        )
    };
    if got == 0 || got == u32::MAX || icons[0].is_invalid() {
        return None;
    }
    let img = unsafe { icon_to_rgba(icons[0]) };
    unsafe {
        let _ = DestroyIcon(icons[0]);
    }
    img
}

fn extract_shell(path: &str) -> Option<IconImage> {
    let w = wide(path);
    let mut info = SHFILEINFOW::default();
    let r = unsafe {
        SHGetFileInfoW(
            PCWSTR(w.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if r == 0 || info.hIcon.is_invalid() {
        return None;
    }
    let img = unsafe { icon_to_rgba(info.hIcon) };
    unsafe {
        let _ = DestroyIcon(info.hIcon);
    }
    img
}

unsafe fn bitmap_bits(dc: HDC, bmp: HBITMAP, w: i32, h: i32) -> Option<Vec<u8>> {
    let mut bi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut buf = vec![0u8; (w * h * 4) as usize];
    let lines = GetDIBits(
        dc,
        bmp,
        0,
        h as u32,
        Some(buf.as_mut_ptr() as *mut c_void),
        &mut bi,
        DIB_RGB_COLORS,
    );
    (lines != 0).then_some(buf)
}

unsafe fn icon_to_rgba(icon: HICON) -> Option<IconImage> {
    let mut info = ICONINFO::default();
    GetIconInfo(icon, &mut info).ok()?;
    let dc = GetDC(HWND::default());
    let mut result = None;
    if !info.hbmColor.is_invalid() {
        // Find the bitmap size by asking for its header.
        let mut probe = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        if GetDIBits(dc, info.hbmColor, 0, 0, None, &mut probe, DIB_RGB_COLORS) != 0 {
            let (w, h) = (probe.bmiHeader.biWidth, probe.bmiHeader.biHeight.abs());
            if w > 0 && h > 0 && w <= 512 && h <= 512 {
                if let Some(mut px) = bitmap_bits(dc, info.hbmColor, w, h) {
                    // BGRA -> RGBA
                    for p in px.as_chunks_mut::<4>().0 {
                        p.swap(0, 2);
                    }
                    // Old icons have no alpha channel: take transparency from the mask.
                    if px.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
                        let mask = if info.hbmMask.is_invalid() {
                            None
                        } else {
                            bitmap_bits(dc, info.hbmMask, w, h)
                        };
                        for (i, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                            let transparent = mask.as_ref().map(|m| m[i * 4] != 0).unwrap_or(false);
                            p[3] = if transparent { 0 } else { 255 };
                        }
                    }
                    result = Some(IconImage {
                        width: w as u32,
                        height: h as u32,
                        rgba: px,
                    });
                }
            }
        }
    }
    ReleaseDC(HWND::default(), dc);
    if !info.hbmColor.is_invalid() {
        let _ = DeleteObject(info.hbmColor);
    }
    if !info.hbmMask.is_invalid() {
        let _ = DeleteObject(info.hbmMask);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_specs() {
        assert_eq!(
            parse_icon_spec("\"C:\\A B\\app.exe\",3"),
            Some(("C:\\A B\\app.exe".into(), 3))
        );
        assert_eq!(
            parse_icon_spec("C:\\A\\app.exe,-101"),
            Some(("C:\\A\\app.exe".into(), -101))
        );
        assert_eq!(
            parse_icon_spec("C:\\A, B\\app.ico"),
            Some(("C:\\A, B\\app.ico".into(), 0))
        );
        assert_eq!(parse_icon_spec("  "), None);
        assert_eq!(parse_icon_spec("\"\",0"), None);
    }

    #[test]
    fn extracts_a_system_icon() {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let img = extract(&format!("{root}\\System32\\notepad.exe,0"), "")
            .or_else(|| extract(&format!("{root}\\explorer.exe"), ""));
        let img = img.expect("an icon from a system executable");
        assert_eq!(img.rgba.len() as u32, img.width * img.height * 4);
        assert!(
            img.rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 0),
            "icon must not be fully transparent"
        );
        assert!(extract("C:\\missing\\nothing.exe,0", "").is_none());
    }
}
