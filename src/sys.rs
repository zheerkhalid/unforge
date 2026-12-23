//! Thin wrappers over the Win32 calls UnForge needs.

use crate::env::guard_write;
use crate::util::Date;
use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Globalization::{MultiByteToWideChar, CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::RestartManager::{
    RmEndSession, RmGetList, RmRegisterResources, RmStartSession, CCH_RM_SESSION_KEY,
    RM_PROCESS_INFO,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, TerminateProcess,
    WaitForSingleObject, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::Shell::{
    SHFileOperationW, SHLoadIndirectString, ShellExecuteW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
    FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// UTF-16, NUL-terminated.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Is this process running with administrator rights?
pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

/// A running program whose file lives inside a given folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub pid: u32,
    /// File name, e.g. `app.exe`.
    pub name: String,
    pub path: String,
}

/// Full path of a running process's program file.
fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        ok.then(|| String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]))
    }
}

/// The programs that are running right now from inside `dir` (never UnForge
/// itself). Processes that cannot be looked at (other users', protected ones)
/// are skipped.
pub fn running_in(dir: &str) -> Vec<Running> {
    let dir = dir.trim();
    if dir.is_empty() {
        return Vec::new();
    }
    let me = std::process::id();
    let mut pids: Vec<u32> = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return Vec::new();
        };
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                pids.push(e.th32ProcessID);
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    let mut out: Vec<Running> = Vec::new();
    for pid in pids {
        if pid == 0 || pid == me {
            continue;
        }
        let Some(path) = process_path(pid) else {
            continue;
        };
        if crate::util::path_within(&path, dir) {
            let name = Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone());
            out.push(Running { pid, name, path });
        }
    }
    out.sort_by_key(|a| (a.name.to_lowercase(), a.pid));
    out
}

/// Ends the listed programs. Each one is checked again first: it is only
/// ended if its file is still inside `dir` (a process id can be reused).
/// Returns how many were ended.
pub fn close_running(dir: &str, list: &[Running]) -> usize {
    if guard_write().is_err() || dir.trim().is_empty() {
        return 0;
    }
    let me = std::process::id();
    let mut closed = 0;
    for r in list {
        if r.pid == 0 || r.pid == me {
            continue;
        }
        match process_path(r.pid) {
            Some(path) if crate::util::path_within(&path, dir) => {}
            _ => continue,
        }
        unsafe {
            let Ok(handle) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, r.pid)
            else {
                continue;
            };
            if TerminateProcess(handle, 1).is_ok() {
                // Give Windows a moment to release the program's files.
                let _ = WaitForSingleObject(handle, 3000);
                closed += 1;
            }
            let _ = CloseHandle(handle);
        }
    }
    closed
}

/// The files Windows is asked about when looking for who uses a folder.
fn files_below(path: &Path, max: usize) -> Vec<std::path::PathBuf> {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Vec::new();
    };
    if meta.is_file() {
        return vec![path.to_path_buf()];
    }
    let mut out = Vec::new();
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            if out.len() >= max {
                return out;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(e.path());
            } else {
                out.push(e.path());
            }
        }
    }
    out
}

/// The programs that have a file open in `path` (a file or a folder), by the
/// name Windows shows for them. Only asks; nothing is closed or restarted.
pub fn used_by(path: &Path) -> Vec<String> {
    let files = files_below(path, 2000);
    if files.is_empty() {
        return Vec::new();
    }
    let wides: Vec<Vec<u16>> = files.iter().map(|f| wide(&f.to_string_lossy())).collect();
    let names: Vec<PCWSTR> = wides.iter().map(|w| PCWSTR(w.as_ptr())).collect();
    let mut out: Vec<String> = Vec::new();
    unsafe {
        let mut session = 0u32;
        let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
        if RmStartSession(&mut session, 0, PWSTR(key.as_mut_ptr())).is_err() {
            return out;
        }
        if RmRegisterResources(session, Some(&names), None, None).is_ok() {
            let mut list = vec![RM_PROCESS_INFO::default(); 16];
            // The list can grow between two calls: try a few times.
            for _ in 0..4 {
                let (mut needed, mut count, mut reasons) = (0u32, list.len() as u32, 0u32);
                let r = RmGetList(
                    session,
                    &mut needed,
                    &mut count,
                    Some(list.as_mut_ptr()),
                    &mut reasons,
                );
                if r.0 == 234 {
                    list.resize(needed as usize + 4, RM_PROCESS_INFO::default());
                    continue;
                }
                if r.is_ok() {
                    for info in &list[..count as usize] {
                        let name = from_wide(&info.strAppName);
                        if !name.is_empty() && !out.contains(&name) {
                            out.push(name);
                        }
                    }
                }
                break;
            }
        }
        let _ = RmEndSession(session);
    }
    out
}

fn shell_execute(verb: &str, file: &str, params: &str) -> Result<(), String> {
    let (v, f, p) = (wide(verb), wide(file), wide(params));
    let r = unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR(v.as_ptr()),
            PCWSTR(f.as_ptr()),
            if params.is_empty() {
                PCWSTR::null()
            } else {
                PCWSTR(p.as_ptr())
            },
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if r.0 as usize > 32 {
        Ok(())
    } else {
        Err(format!(
            "Windows could not open \"{file}\" (code {}).",
            r.0 as usize
        ))
    }
}

/// Opens a folder, file or web address with its default program.
pub fn open_path(target: &str) -> Result<(), String> {
    shell_execute("open", target, "")
}

/// Starts a new elevated copy of UnForge. The caller should then close this one.
pub fn restart_as_admin() -> Result<(), String> {
    guard_write()?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    shell_execute("runas", &exe.to_string_lossy(), "")
}

/// Opens Registry Editor at a key, the same way people do it by hand: Registry
/// Editor reopens the last key it showed, which is stored in the user's settings.
pub fn open_regedit(key_display: &str) -> Result<(), String> {
    guard_write()?;
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let (k, _) = hkcu
        .create_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Applets\\Regedit")
        .map_err(|e| e.to_string())?;
    k.set_value("LastKey", &format!("Computer\\{key_display}"))
        .map_err(|e| e.to_string())?;
    shell_execute("open", "regedit.exe", "/m")
}

/// Local date and time: `(date, hour, minute, second)`.
pub fn local_now() -> (Date, u32, u32, u32) {
    let t = unsafe { GetLocalTime() };
    (
        Date {
            y: t.wYear as i32,
            m: t.wMonth as u32,
            d: t.wDay as u32,
        },
        t.wHour as u32,
        t.wMinute as u32,
        t.wSecond as u32,
    )
}

pub fn today() -> Date {
    local_now().0
}

/// `2026-01-31 14:05:09`
pub fn timestamp() -> String {
    let (d, h, m, s) = local_now();
    format!("{} {h:02}:{m:02}:{s:02}", d.iso())
}

/// Expands `%ProgramFiles%` style variables.
pub fn expand_env(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let src = wide(s);
    let mut buf = vec![0u16; 1024];
    loop {
        let n = unsafe { ExpandEnvironmentStringsW(PCWSTR(src.as_ptr()), Some(&mut buf)) } as usize;
        if n == 0 {
            return s.to_string();
        }
        if n <= buf.len() {
            return from_wide(&buf);
        }
        buf.resize(n + 1, 0);
    }
}

/// The `CompanyName` from a file's version resource.
pub fn file_company(path: &Path) -> Option<String> {
    version_string(path, "CompanyName")
}

/// The `ProductName` from a file's version resource.
pub fn file_product(path: &Path) -> Option<String> {
    version_string(path, "ProductName")
}

fn version_string(path: &Path, field: &str) -> Option<String> {
    let file = wide(&path.to_string_lossy());
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(file.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(
            PCWSTR(file.as_ptr()),
            0,
            size,
            data.as_mut_ptr() as *mut c_void,
        )
        .ok()?;

        let mut ptr: *mut c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let translation = wide("\\VarFileInfo\\Translation");
        let mut candidates: Vec<(u16, u16)> = Vec::new();
        if VerQueryValueW(
            data.as_ptr() as *const c_void,
            PCWSTR(translation.as_ptr()),
            &mut ptr,
            &mut len,
        )
        .as_bool()
            && !ptr.is_null()
            && len >= 4
        {
            let pair = std::slice::from_raw_parts(ptr as *const u16, 2);
            candidates.push((pair[0], pair[1]));
        }
        candidates.extend([(0x0409, 0x04B0), (0x0409, 0x04E4), (0x0000, 0x04B0)]);
        for (lang, cp) in candidates {
            let sub = wide(&format!("\\StringFileInfo\\{lang:04x}{cp:04x}\\{field}"));
            let mut ptr: *mut c_void = std::ptr::null_mut();
            let mut len = 0u32;
            if VerQueryValueW(
                data.as_ptr() as *const c_void,
                PCWSTR(sub.as_ptr()),
                &mut ptr,
                &mut len,
            )
            .as_bool()
                && !ptr.is_null()
                && len > 0
            {
                let text = from_wide(std::slice::from_raw_parts(ptr as *const u16, len as usize));
                let text = text.trim().to_string();
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
        None
    }
}

/// Sends a file or folder to the Recycle Bin.
pub fn recycle(path: &Path) -> Result<(), String> {
    guard_write()?;
    // SHFileOperation wants a double-NUL-terminated list.
    let mut from = wide(&path.to_string_lossy());
    from.push(0);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        // Some things do not fit in the Recycle Bin. Windows then asks before it
        // deletes them for good, instead of doing it without a word.
        fFlags: (FOF_ALLOWUNDO.0
            | FOF_NOCONFIRMATION.0
            | FOF_SILENT.0
            | FOF_NOERRORUI.0
            | FOF_WANTNUKEWARNING.0) as u16,
        ..Default::default()
    };
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 {
        return Err(format!("The Recycle Bin refused it (code {code:#x})."));
    }
    if op.fAnyOperationsAborted.as_bool() {
        return Err("Kept: it was not moved to the Recycle Bin (it may not fit in there).".into());
    }
    Ok(())
}

/// Resolves `@{Package?ms-resource://...}` style indirect strings.
pub fn indirect_string(source: &str) -> Option<String> {
    let src = wide(source);
    let mut buf = vec![0u16; 512];
    unsafe { SHLoadIndirectString(PCWSTR(src.as_ptr()), &mut buf, None).ok()? };
    let s = from_wide(&buf).trim().to_string();
    if s.is_empty() || s.starts_with('@') || s.starts_with("ms-resource:") {
        None
    } else {
        Some(s)
    }
}

/// Result of a hidden console command.
pub struct Output {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    /// The most useful one-line description of what went wrong.
    pub fn message(&self) -> String {
        let text = if self.stderr.trim().is_empty() {
            self.stdout.trim()
        } else {
            self.stderr.trim()
        };
        let line = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("");
        if line.is_empty() {
            format!("exit code {}", self.code)
        } else {
            line.to_string()
        }
    }
}

/// Full path of a tool that is only given by name (`msiexec.exe`, `sc.exe`).
///
/// Windows would look in UnForge's own folder first, and UnForge runs as
/// administrator: a file of that name in the Downloads folder must not win.
pub fn system_tool(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() || name.contains(['\\', '/', ':']) {
        return None;
    }
    let file = if Path::new(name).extension().is_some() {
        name.to_string()
    } else {
        format!("{name}.exe")
    };
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let root = Path::new(&root);
    let mut dirs = vec![
        root.join("System32"),
        root.join("System32\\WindowsPowerShell\\v1.0"),
        root.join("SysWOW64"),
        root.to_path_buf(),
    ];
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path).filter(|p| p.is_absolute()));
    }
    dirs.iter()
        .map(|d| d.join(&file))
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

/// Console tools answer in UTF-8 or in the console's old code page.
fn console_text(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    unsafe {
        let flags = MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0);
        let n = MultiByteToWideChar(CP_OEMCP, flags, bytes, None);
        let mut buf = vec![0u16; n.max(0) as usize];
        let n = MultiByteToWideChar(CP_OEMCP, flags, bytes, Some(&mut buf));
        if n <= 0 {
            return String::from_utf8_lossy(bytes).into_owned();
        }
        String::from_utf16_lossy(&buf[..n as usize])
    }
}

/// Runs a console tool without showing a window and collects its output.
pub fn run_hidden(program: &str, args: &[String]) -> Result<Output, String> {
    let exe = system_tool(program).ok_or_else(|| format!("Windows has no {program}."))?;
    let out = Command::new(exe)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Could not start {program}: {e}"))?;
    Ok(Output {
        code: out.status.code().unwrap_or(-1),
        stdout: console_text(&out.stdout),
        stderr: console_text(&out.stderr),
    })
}

/// Runs a PowerShell script hidden, with UTF-8 output.
pub fn powershell(script: &str) -> Result<Output, String> {
    let full = format!(
        "$ErrorActionPreference='Stop';$ProgressPreference='SilentlyContinue';[Console]::OutputEncoding=[System.Text.Encoding]::UTF8;{script}"
    );
    run_hidden(
        "powershell.exe",
        &[
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-ExecutionPolicy".into(),
            "Bypass".into(),
            "-Command".into(),
            full,
        ],
    )
}

/// Quotes text for use inside a single-quoted PowerShell string.
pub fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_expansion() {
        assert_eq!(expand_env("C:\\plain\\path"), "C:\\plain\\path");
        let w = expand_env("%SystemRoot%\\System32");
        assert!(!w.contains('%'), "{w}");
        assert!(w.to_lowercase().ends_with("\\system32"));
        assert_eq!(expand_env("%UNFORGE_NOT_A_VAR%"), "%UNFORGE_NOT_A_VAR%");
    }

    #[test]
    fn tools_come_from_the_windows_folder() {
        for tool in [
            "msiexec.exe",
            "sc.exe",
            "schtasks.exe",
            "reg.exe",
            "cmd",
            "powershell.exe",
        ] {
            let full = system_tool(tool).expect(tool).to_lowercase();
            assert!(full.contains("\\system32\\"), "{full}");
        }
        assert_eq!(system_tool("unforge-no-such-tool.exe"), None);
        assert_eq!(system_tool("C:\\x\\sc.exe"), None);
    }

    #[test]
    fn console_output_that_is_not_utf8_keeps_its_letters() {
        assert_eq!(console_text("Größe".as_bytes()), "Größe");
        let text = console_text(b"a\x81b");
        assert!(text.starts_with('a') && text.ends_with('b'), "{text}");
        assert!(!text.contains('\u{fffd}'), "{text}");
    }

    #[test]
    fn programs_that_hold_a_file_open_are_named() {
        let dir = std::env::temp_dir().join(format!("unforge-usedby-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let file = dir.join("sub\\open.txt");
        std::fs::write(&file, b"x").unwrap();
        assert!(used_by(&dir).is_empty());
        let held = std::fs::File::open(&file).unwrap();
        assert_eq!(used_by(&dir).len(), 1);
        assert_eq!(used_by(&file).len(), 1);
        drop(held);
        assert!(used_by(&dir).is_empty());
        assert!(used_by(&dir.join("missing")).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn powershell_quoting() {
        assert_eq!(ps_quote("it's"), "'it''s'");
    }

    #[test]
    fn running_programs_are_found_by_folder_and_closed() {
        // A copy of cmd.exe in a throwaway folder, kept alive by an open pipe.
        let dir = std::env::temp_dir().join(format!("unforge-running-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let exe = dir.join("unforge-test-child.exe");
        std::fs::copy(Path::new(&system).join("System32\\cmd.exe"), &exe).unwrap();
        let mut child = Command::new(&exe)
            .arg("/k")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let dir_str = dir.to_string_lossy().into_owned();

        let found = running_in(&dir_str);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].pid, child.id());
        assert_eq!(found[0].name.to_lowercase(), "unforge-test-child.exe");
        // Nothing runs from an empty folder, and an empty path matches nothing.
        let empty = dir.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(running_in(&empty.to_string_lossy()).is_empty());
        assert!(running_in("").is_empty());
        assert!(running_in("  ").is_empty());

        // A process outside the folder is never ended, whatever the list says.
        assert_eq!(close_running(&empty.to_string_lossy(), &found), 0);
        assert_eq!(running_in(&dir_str).len(), 1);
        assert_eq!(close_running("", &found), 0);

        assert_eq!(close_running(&dir_str, &found), 1);
        let _ = child.wait();
        assert!(running_in(&dir_str).is_empty());
        // Already gone: nothing to do.
        assert_eq!(close_running(&dir_str, &found), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clock_is_sane() {
        let (d, h, m, s) = local_now();
        assert!(d.y >= 2024 && h < 24 && m < 60 && s < 61);
        assert_eq!(timestamp().len(), 19);
    }

    #[test]
    fn version_info_of_a_system_file() {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let company = file_company(Path::new(&format!("{root}\\System32\\cmd.exe")));
        assert!(company.is_some());
        assert_eq!(file_company(Path::new("C:\\definitely\\missing.exe")), None);
    }
}
