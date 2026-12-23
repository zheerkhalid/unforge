//! Starts a program's own uninstaller and waits until it *and every process it
//! started* has finished (many uninstallers copy themselves to a temp folder,
//! relaunch from there and exit immediately).

use crate::env::guard_write;
use crate::parse::{exe_file_name, is_bare_tool};
use crate::sys::{expand_env, system_tool, wide};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
    QueryInformationJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
};
use windows::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, GetProcessId, ResumeThread, WaitForSingleObject,
    CREATE_NO_WINDOW, CREATE_SUSPENDED, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::Shell::{
    ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS,
    SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunOutcome {
    /// Exit code of the process that was started (not of its children).
    pub exit_code: Option<u32>,
    /// The user stopped waiting; the uninstaller may still be running.
    pub stopped_waiting: bool,
}

/// Builds the command line passed to CreateProcess. Scripts go through cmd.exe.
pub fn command_line(exe: &str, args: &str) -> String {
    let name = exe_file_name(exe);
    let quoted = if exe.contains(' ') || exe.contains('&') || exe.contains('^') {
        format!("\"{exe}\"")
    } else {
        exe.to_string()
    };
    let line = if args.trim().is_empty() {
        quoted
    } else {
        format!("{quoted} {}", args.trim())
    };
    if name.ends_with(".bat") || name.ends_with(".cmd") {
        format!("cmd.exe /d /c \"{line}\"")
    } else {
        line
    }
}

fn is_console_tool(exe: &str) -> bool {
    let n = exe_file_name(exe);
    n == "cmd.exe" || n == "cmd" || n.ends_with(".bat") || n.ends_with(".cmd")
}

/// Runs `exe args` and blocks until the whole process tree is gone, or until
/// `stop` is set (the processes are left alone in that case, never killed).
pub fn run_and_wait(exe: &str, args: &str, stop: &AtomicBool) -> Result<RunOutcome, String> {
    guard_write()?;
    let mut exe = expand_env(exe.trim());
    if exe.is_empty() {
        return Err("There is no uninstall command.".into());
    }
    if is_bare_tool(&exe) {
        exe = system_tool(&exe).ok_or_else(|| format!("The uninstaller was not found: {exe}"))?;
    }
    if !std::path::Path::new(&exe).exists() {
        return Err(format!("The uninstaller was not found: {exe}"));
    }
    let args = expand_env(args);
    match run_in_job(&exe, &args, stop) {
        Ok(outcome) => Ok(outcome),
        // 740 = needs elevation, 193 = not directly executable: let the shell start it.
        Err(code) if code == 740 || code == 193 || code == 5 => run_via_shell(&exe, &args, stop),
        Err(code) => Err(format!(
            "Windows could not start the uninstaller (error {code})."
        )),
    }
}

fn run_in_job(exe: &str, args: &str, stop: &AtomicBool) -> Result<RunOutcome, u32> {
    let mut line = command_line(exe, args);
    if let (Some(rest), Some(cmd)) = (line.strip_prefix("cmd.exe "), system_tool("cmd.exe")) {
        line = format!("{cmd} {rest}");
    }
    let mut cmd = wide(&line);
    let si = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut pi = PROCESS_INFORMATION::default();
    let mut flags = CREATE_SUSPENDED;
    if is_console_tool(exe) {
        flags |= CREATE_NO_WINDOW;
    }
    unsafe {
        if CreateProcessW(
            PCWSTR::null(),
            PWSTR(cmd.as_mut_ptr()),
            None,
            None,
            false,
            flags,
            None,
            PCWSTR::null(),
            &si,
            &mut pi,
        )
        .is_err()
        {
            return Err(GetLastError().0);
        }
        let job = CreateJobObjectW(None, PCWSTR::null()).ok();
        let in_job = match job {
            Some(j) => AssignProcessToJobObject(j, pi.hProcess).is_ok(),
            None => false,
        };
        let pid = pi.dwProcessId;
        ResumeThread(pi.hThread);
        let _ = CloseHandle(pi.hThread);

        let mut tree = ProcessTree::new(pid);
        let mut main_done = false;
        let mut outcome = RunOutcome {
            exit_code: None,
            stopped_waiting: false,
        };
        loop {
            if stop.load(Ordering::SeqCst) {
                outcome.stopped_waiting = true;
                break;
            }
            if !main_done {
                if WaitForSingleObject(pi.hProcess, 150) == WAIT_OBJECT_0 {
                    main_done = true;
                    let mut code = 0u32;
                    if GetExitCodeProcess(pi.hProcess, &mut code).is_ok() {
                        outcome.exit_code = Some(code);
                    }
                }
            } else {
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            let alive = match (in_job, job) {
                (true, Some(j)) => job_active(j).unwrap_or_else(|| tree.refresh()),
                _ => tree.refresh(),
            };
            if main_done && !alive {
                break;
            }
        }
        if let Some(j) = job {
            let _ = CloseHandle(j);
        }
        let _ = CloseHandle(pi.hProcess);
        Ok(outcome)
    }
}

unsafe fn job_active(job: HANDLE) -> Option<bool> {
    let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    QueryInformationJobObject(
        job,
        JobObjectBasicAccountingInformation,
        &mut info as *mut _ as *mut std::ffi::c_void,
        std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
        None,
    )
    .ok()?;
    Some(info.ActiveProcesses > 0)
}

fn run_via_shell(exe: &str, args: &str, stop: &AtomicBool) -> Result<RunOutcome, String> {
    let (file, params) = (wide(exe), wide(args));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: if args.trim().is_empty() {
            PCWSTR::null()
        } else {
            PCWSTR(params.as_ptr())
        },
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        if ShellExecuteExW(&mut info).is_err() {
            let code = GetLastError().0;
            return Err(match code {
                1223 => "You declined the administrator prompt, so the uninstaller did not start."
                    .to_string(),
                _ => format!("Windows could not start the uninstaller (error {code})."),
            });
        }
        let process = info.hProcess;
        if process.is_invalid() {
            // Started, but Windows gave us nothing to wait on.
            return Ok(RunOutcome {
                exit_code: None,
                stopped_waiting: false,
            });
        }
        let mut tree = ProcessTree::new(GetProcessId(process));
        let mut outcome = RunOutcome {
            exit_code: None,
            stopped_waiting: false,
        };
        let mut main_done = false;
        loop {
            if stop.load(Ordering::SeqCst) {
                outcome.stopped_waiting = true;
                break;
            }
            if !main_done {
                if WaitForSingleObject(process, 200) == WAIT_OBJECT_0 {
                    main_done = true;
                    let mut code = 0u32;
                    if GetExitCodeProcess(process, &mut code).is_ok() {
                        outcome.exit_code = Some(code);
                    }
                }
            } else {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            let alive = tree.refresh();
            if main_done && !alive {
                break;
            }
        }
        let _ = CloseHandle(process);
        Ok(outcome)
    }
}

/// Follows a process and its descendants using process snapshots. Used when a
/// job object is not available (for example for elevated uninstallers).
struct ProcessTree {
    root: u32,
    known: HashSet<u32>,
}

impl ProcessTree {
    fn new(root: u32) -> Self {
        let mut known = HashSet::new();
        known.insert(root);
        ProcessTree { root, known }
    }

    /// Updates the set of descendants; returns true while any descendant
    /// (other than the root itself) is still running.
    fn refresh(&mut self) -> bool {
        let mut alive = false;
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return false;
            };
            let mut entries: Vec<(u32, u32)> = Vec::new();
            let mut e = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap, &mut e).is_ok() {
                loop {
                    entries.push((e.th32ProcessID, e.th32ParentProcessID));
                    if Process32NextW(snap, &mut e).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
            // Children may appear in any order: iterate until the set stops growing.
            loop {
                let before = self.known.len();
                for (pid, parent) in &entries {
                    if *pid != 0 && self.known.contains(parent) {
                        self.known.insert(*pid);
                    }
                }
                if self.known.len() == before {
                    break;
                }
            }
            for (pid, _) in &entries {
                if *pid != self.root && self.known.contains(pid) {
                    alive = true;
                }
            }
        }
        alive
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines() {
        assert_eq!(command_line("msiexec.exe", "/X{A}"), "msiexec.exe /X{A}");
        assert_eq!(
            command_line("C:\\Program Files\\A\\u.exe", " /S "),
            "\"C:\\Program Files\\A\\u.exe\" /S"
        );
        assert_eq!(command_line("C:\\A\\u.exe", ""), "C:\\A\\u.exe");
        assert_eq!(
            command_line("C:\\A B\\remove.cmd", "/q"),
            "cmd.exe /d /c \"\"C:\\A B\\remove.cmd\" /q\""
        );
    }

    #[test]
    fn missing_uninstaller_is_reported() {
        let stop = AtomicBool::new(false);
        let err = run_and_wait("C:\\definitely\\missing\\unins000.exe", "", &stop).unwrap_err();
        assert!(err.contains("not found"), "{err}");
        assert!(run_and_wait("  ", "", &stop).is_err());
        assert!(run_and_wait("unforge-no-such-tool.exe", "", &stop).is_err());
    }

    #[test]
    fn waits_for_a_harmless_command() {
        let stop = AtomicBool::new(false);
        let out = run_and_wait("cmd.exe", "/c exit 7", &stop).expect("cmd runs");
        assert_eq!(out.exit_code, Some(7));
        assert!(!out.stopped_waiting);
    }
}
