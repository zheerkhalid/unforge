//! End-to-end self-test against a *fake* program.
//!
//! Everything happens inside a throwaway temp folder and the throwaway registry
//! key `HKCU\Software\UnForgeTest`: the test installs a fake program there
//! (files, an uninstall entry whose uninstaller is a harmless script, planted
//! leftovers and decoys), then runs the real uninstall flow against it and
//! checks that exactly the right things were removed. Nothing real is touched.

use crate::backup::{self, BackupSet};
use crate::env::{self, Env};
use crate::matcher::{Confidence, Depth, Guard};
use crate::model::{Program, RegKeyRef};
use crate::reg::sandbox::{set_dword, set_string, wipe, TEST_ROOT};
use crate::scan::{Action, Group, Leftover, ScanTarget};
use crate::{flow, lnk, programs, reg, remove, scan, startup};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

const FAKE: &str = "UnForgeTest Fake App";
const PUBLISHER: &str = "UnForgeTest Labs";

struct Ctx {
    base: PathBuf,
    env: Env,
    log: Vec<String>,
}

impl Ctx {
    fn step(&mut self, text: &str) {
        self.log.push(format!("ok  {text}"));
    }
    fn key(&self, rel: &str) -> RegKeyRef {
        RegKeyRef::new(&self.env.reg_roots[0], rel)
    }
}

fn check(cond: bool, what: &str) -> Result<(), String> {
    if cond {
        Ok(())
    } else {
        Err(format!("FAILED: {what}"))
    }
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Runs the whole self-test. `test_recycle_bin` additionally sends one tiny
/// test file to the real Recycle Bin to exercise that code path.
/// Returns the log of passed steps, or the first failure.
pub fn run(test_recycle_bin: bool) -> Result<Vec<String>, String> {
    let base = std::env::temp_dir().join(format!("unforge-selftest-{}", std::process::id()));
    let prefix = format!("{TEST_ROOT}\\SelfTest{}\\Software", std::process::id());
    let _ = std::fs::remove_dir_all(&base);
    let mut ctx = Ctx {
        env: Env::sandbox(&base, &prefix),
        base,
        log: Vec::new(),
    };
    let result = run_inner(&mut ctx, test_recycle_bin);

    // Always clean up, pass or fail.
    env::set_demo(false);
    let _ = std::fs::remove_dir_all(&ctx.base);
    let wiped = wipe();
    let result = result.and_then(|()| {
        wiped.map_err(|e| format!("FAILED: could not remove the test registry key: {e}"))
    });
    result.and_then(|()| {
        check(!ctx.base.exists(), "temp folder removed")?;
        ctx.step("cleaned up the temp folder and the test registry key");
        Ok(ctx.log)
    })
}

fn run_inner(ctx: &mut Ctx, test_recycle_bin: bool) -> Result<(), String> {
    let base = ctx.base.clone();
    let install = base.join("Program Files").join(FAKE);
    let other_install = base.join("Program Files").join(PUBLISHER).join("Other App");
    let roaming = base.join("AppData\\Roaming");
    let local = base.join("AppData\\Local");
    let program_data = base.join("ProgramData");
    let start_menu = ctx.env.start_menus[0].clone();
    let desktop = ctx.env.desktops[0].clone();
    let startup_folder = ctx.env.startup_folders[0].0.clone();

    // ---- 1. Install the fake program -------------------------------------------------
    write(&install.join("app.exe"), b"MZ this is not a real program")?;
    write(&install.join("data\\big.bin"), &vec![7u8; 4096])?;
    write(
        &install.join("uninstall.cmd"),
        b"@echo off\r\nstart \"\" /b cmd.exe /d /c \"%~dp0child.cmd\"\r\necho parent> \"%~dp0..\\..\\parent-done.txt\"\r\n",
    )?;
    write(
        &install.join("child.cmd"),
        b"@echo off\r\nping -n 2 127.0.0.1 >nul\r\necho child> \"%~dp0..\\..\\child-done.txt\"\r\n",
    )?;
    // Another program by the same publisher that must survive untouched.
    write(&other_install.join("other.exe"), b"MZ other")?;
    write(&other_install.join("unins000.exe"), b"MZ other uninstaller")?;

    // Leftovers that should be found...
    let left_roaming = roaming.join(PUBLISHER).join(FAKE);
    write(
        &left_roaming.join("settings.ini"),
        b"[fake]\r\nkey=value\r\n",
    )?;
    let left_local = local.join(FAKE);
    write(&left_local.join("cache\\c.bin"), &vec![1u8; 1000])?;
    let left_medium = program_data.join("Fake App UnForgeTest");
    write(&left_medium.join("shared.dat"), b"maybe")?;
    let menu_folder = start_menu.join(FAKE);
    write(
        &menu_folder.join("Fake App.lnk"),
        &lnk::build(&s(&install.join("app.exe"))),
    )?;
    let menu_link = start_menu.join("Launch Fake.lnk");
    write(&menu_link, &lnk::build(&s(&install.join("app.exe"))))?;
    let desktop_link = desktop.join(format!("{FAKE}.lnk"));
    write(&desktop_link, &lnk::build(&s(&install.join("app.exe"))))?;
    // ...and decoys that must never be proposed.
    let decoy_other_data = roaming.join(PUBLISHER).join("Other App");
    write(&decoy_other_data.join("keep.ini"), b"keep")?;
    let decoy_extras = program_data.join(format!("{FAKE} Extras"));
    write(&decoy_extras.join("x.bin"), b"keep")?;
    let decoy_link = start_menu.join("Other App.lnk");
    write(
        &decoy_link,
        &lnk::build(&s(&other_install.join("other.exe"))),
    )?;
    let decoy_note = desktop.join("notes.txt");
    write(&decoy_note, b"keep")?;
    write(
        &startup_folder.join("Other App.lnk"),
        &lnk::build(&s(&other_install.join("other.exe"))),
    )?;

    let uninstall = "Microsoft\\Windows\\CurrentVersion\\Uninstall";
    let fake_key = ctx.key(&format!("{uninstall}\\UnForgeTestFakeApp"));
    set_string(&fake_key, "DisplayName", FAKE)?;
    set_string(&fake_key, "Publisher", PUBLISHER)?;
    set_string(&fake_key, "DisplayVersion", "1.2.3")?;
    set_string(&fake_key, "InstallLocation", &format!("{}\\", s(&install)))?;
    set_string(
        &fake_key,
        "UninstallString",
        &format!("cmd.exe /d /c \"{}\"", s(&install.join("uninstall.cmd"))),
    )?;
    set_string(&fake_key, "InstallDate", "20250102")?;
    set_dword(&fake_key, "EstimatedSize", 2048)?;
    let other_key = ctx.key(&format!("{uninstall}\\UnForgeTestOtherApp"));
    set_string(&other_key, "DisplayName", "Other App")?;
    set_string(&other_key, "Publisher", PUBLISHER)?;
    set_string(&other_key, "InstallLocation", &s(&other_install))?;
    set_string(
        &other_key,
        "UninstallString",
        &format!("\"{}\"", s(&other_install.join("unins000.exe"))),
    )?;
    set_string(
        &ctx.key(&format!("{uninstall}\\NoName")),
        "UninstallString",
        "nothing.exe",
    )?;
    let system_key = ctx.key(&format!("{uninstall}\\UnForgeTestRuntime"));
    set_string(&system_key, "DisplayName", "UnForgeTest Runtime")?;
    set_dword(&system_key, "SystemComponent", 1)?;

    let vendor_fake = ctx.key(&format!("{PUBLISHER}\\{FAKE}"));
    set_string(&vendor_fake, "Theme", "dark")?;
    let vendor_other = ctx.key(&format!("{PUBLISHER}\\Other App"));
    set_string(&vendor_other, "Keep", "yes")?;
    let run_key = ctx.key("Microsoft\\Windows\\CurrentVersion\\Run");
    set_string(
        &run_key,
        "FakeAppTray",
        &format!("\"{}\" --tray", s(&install.join("app.exe"))),
    )?;
    set_string(
        &run_key,
        "OtherThing",
        &format!("\"{}\"", s(&other_install.join("other.exe"))),
    )?;
    set_string(
        &run_key,
        "UnForgeTestStartupOnly",
        "\"C:\\UnForge-missing-folder\\tray.exe\" -min",
    )?;
    let app_path = ctx.key("Microsoft\\Windows\\CurrentVersion\\App Paths\\fakeapp.exe");
    set_string(&app_path, "", &s(&install.join("app.exe")))?;
    let open_with = ctx.key("Classes\\Applications\\fakeapp.exe");
    set_string(
        &ctx.key("Classes\\Applications\\fakeapp.exe\\shell\\open\\command"),
        "",
        &format!("\"{}\" \"%1\"", s(&install.join("app.exe"))),
    )?;
    let prog_id = ctx.key("Classes\\UnForgeTest.Document");
    set_string(
        &ctx.key("Classes\\UnForgeTest.Document\\shell\\open\\command"),
        "",
        &format!("\"{}\" \"%1\"", s(&install.join("app.exe"))),
    )?;
    let extension = ctx.key("Classes\\.unforgetest");
    set_string(&extension, "", "UnForgeTest.Document")?;
    ctx.step("installed a fake program with planted leftovers and decoys");

    // ---- 2. The program list ---------------------------------------------------------
    let list = programs::load(&ctx.env);
    check(
        list.len() == 3,
        &format!("three named entries are listed (got {})", list.len()),
    )?;
    let fake: Program = list
        .iter()
        .find(|p| p.name == FAKE)
        .cloned()
        .ok_or("FAILED: fake program not listed")?;
    check(
        fake.publisher == PUBLISHER && fake.version == "1.2.3",
        "publisher and version are read",
    )?;
    check(
        fake.size_bytes == Some(2048 * 1024),
        "EstimatedSize is read as kilobytes",
    )?;
    check(
        fake.install_date.map(|d| d.iso()).as_deref() == Some("2025-01-02"),
        "InstallDate is parsed",
    )?;
    check(
        !fake.is_system,
        "the fake program is not a system component",
    )?;
    check(
        list.iter()
            .any(|p| p.name == "UnForgeTest Runtime" && p.is_system),
        "system components are flagged",
    )?;
    check(
        programs::find_broken(&list).is_empty(),
        "nothing is reported broken while everything exists",
    )?;
    let cancel = AtomicBool::new(false);
    let measured = programs::folder_size(&install, &cancel).unwrap_or(0);
    check(measured > 4096, "the install folder can be measured")?;
    ctx.step("read the fake uninstall entries (name, version, size, date, system flag)");

    // ---- 3. Startup manager ----------------------------------------------------------
    let entries = startup::list(&ctx.env);
    let tray = entries
        .iter()
        .find(|e| e.name == "FakeAppTray")
        .ok_or("FAILED: Run entry not listed")?;
    check(
        tray.enabled && !tray.file_missing,
        "the Run entry is enabled and its file exists",
    )?;
    let ghost = entries
        .iter()
        .find(|e| e.name == "UnForgeTestStartupOnly")
        .ok_or("FAILED: second Run entry missing")?;
    check(ghost.file_missing, "an entry whose file is gone is flagged")?;
    check(
        entries
            .iter()
            .any(|e| matches!(e.origin, startup::Origin::File { .. }) && e.name == "Other App"),
        "Startup folder shortcuts are listed",
    )?;
    startup::set_enabled(tray, false)?;
    let (approved_key, approved_name) = tray
        .approved
        .clone()
        .ok_or("FAILED: no approved location")?;
    let bytes = reg::get_binary(&approved_key, &approved_name)
        .ok_or("FAILED: approved flag was not written")?;
    check(
        bytes.len() == 12 && bytes[0] == 3 && bytes[4..].iter().any(|b| *b != 0),
        "disabling writes 03 + timestamp",
    )?;
    let again = startup::list(&ctx.env);
    check(
        again.iter().any(|e| e.name == "FakeAppTray" && !e.enabled),
        "the entry now reads as disabled",
    )?;
    startup::set_enabled(tray, true)?;
    let bytes = reg::get_binary(&approved_key, &approved_name).unwrap_or_default();
    check(
        bytes == startup::approved_bytes(true, 0),
        "enabling writes 02 and zeroes",
    )?;
    startup::delete(&ctx.env, ghost)?;
    check(
        !startup::list(&ctx.env)
            .iter()
            .any(|e| e.name == "UnForgeTestStartupOnly"),
        "deleting removes the Run value",
    )?;
    ctx.step("startup entries: listed, disabled, re-enabled and deleted");

    // ---- 4. Demo mode blocks every change -------------------------------------------
    env::set_demo(true);
    let stop = AtomicBool::new(false);
    let blocked = [
        reg::delete_key(&vendor_fake).is_err(),
        reg::delete_value(&run_key, "FakeAppTray").is_err(),
        startup::set_enabled(tray, false).is_err(),
        crate::runner::run_and_wait("cmd.exe", "/c exit 0", &stop).is_err(),
        BackupSet::create(&ctx.env, "demo").is_err(),
        remove::delete_path(
            &left_local,
            &Guard::new(ctx.env.rules.clone(), Vec::new()),
            false,
        )
        .is_err(),
        crate::appx::remove("Nothing_1.0.0.0_x64__none").is_err(),
        backup::create_restore_point("demo").is_err(),
    ];
    env::set_demo(false);
    check(
        blocked.iter().all(|b| *b),
        "demo mode refuses every destructive operation",
    )?;
    check(
        left_local.exists() && reg::exists(&vendor_fake),
        "demo mode changed nothing",
    )?;
    ctx.step("demo mode refuses to change anything");

    // ---- 5. Backup + run the (harmless) uninstaller ---------------------------------
    let mut backup_set = Some(BackupSet::create(&ctx.env, FAKE)?);
    let report = flow::uninstall_program(&fake, false, &mut backup_set, &stop);
    check(
        report.error.is_none(),
        &format!("the uninstaller ran ({:?})", report.error),
    )?;
    check(
        report.backup_errors.is_empty(),
        "the uninstall entry was backed up",
    )?;
    check(
        report.exit_code == Some(0),
        &format!("exit code 0 (got {:?})", report.exit_code),
    )?;
    check(
        base.join("parent-done.txt").exists(),
        "the uninstaller script ran",
    )?;
    check(
        base.join("child-done.txt").exists(),
        "UnForge waited for the uninstaller's child process",
    )?;
    check(
        report.still_installed,
        "a leftover uninstall entry is detected",
    )?;
    let backup_dir = backup_set
        .as_ref()
        .map(|b| b.dir.clone())
        .ok_or("FAILED: no backup set")?;
    check(
        backup_dir.starts_with(&ctx.base),
        "the backup lives in the sandbox",
    )?;
    let exported = backup::read_manifest(&backup_dir)?;
    check(exported.len() == 1, "one registry backup file is listed")?;
    let reg_text = std::fs::read(backup_dir.join(&exported[0].file)).map_err(|e| e.to_string())?;
    check(reg_text.len() > 100, "the .reg backup file has content")?;
    ctx.step("backed up the entry, ran the fake uninstaller and waited for its child process");

    // ---- 6. Leftover scan ------------------------------------------------------------
    let removing: HashSet<String> = [fake.id.clone()].into_iter().collect();
    let others = scan::others_from(&list, &removing);
    let target = ScanTarget::from_program(&fake);
    let found = flow::scan_all(
        &ctx.env,
        std::slice::from_ref(&target),
        &others,
        Depth::Deep,
        &cancel,
        &mut |_| {},
    );
    let has_path = |items: &[Leftover], p: &Path, conf: Confidence| {
        items
            .iter()
            .any(|i| matches!(&i.action, Action::Path(x) if x == p) && i.confidence == conf)
    };
    let has_key = |items: &[Leftover], k: &RegKeyRef, conf: Confidence| {
        items
            .iter()
            .any(|i| matches!(&i.action, Action::Key(x) if x == k) && i.confidence == conf)
    };
    check(
        has_path(&found, &install, Confidence::High),
        "install folder found (Safe)",
    )?;
    check(
        has_path(&found, &left_roaming, Confidence::High),
        "data folder under the publisher found (Safe)",
    )?;
    check(
        has_path(&found, &left_local, Confidence::High),
        "data folder named after the program found (Safe)",
    )?;
    check(
        has_path(&found, &left_medium, Confidence::Medium),
        "loosely named folder found as Likely",
    )?;
    check(
        has_path(&found, &menu_folder, Confidence::High),
        "Start Menu folder found",
    )?;
    check(
        has_path(&found, &menu_link, Confidence::High),
        "Start Menu shortcut into the install folder found",
    )?;
    check(
        has_path(&found, &desktop_link, Confidence::High),
        "desktop shortcut found",
    )?;
    check(
        has_key(&found, &fake_key, Confidence::High),
        "uninstall entry found",
    )?;
    check(
        has_key(&found, &vendor_fake, Confidence::High),
        "vendor settings key found",
    )?;
    check(
        has_key(&found, &app_path, Confidence::High),
        "App Paths registration found",
    )?;
    check(
        has_key(&found, &open_with, Confidence::Medium),
        "Open-with registration found as Likely",
    )?;
    check(
        has_key(&found, &prog_id, Confidence::Medium),
        "file-type handler found as Likely",
    )?;
    check(
        found.iter().any(
            |i| matches!(&i.action, Action::Value(k, n) if *k == run_key && n == "FakeAppTray"),
        ),
        "start-up value found",
    )?;
    let install_item = found
        .iter()
        .find(|i| matches!(&i.action, Action::Path(x) if *x == install))
        .ok_or("FAILED")?;
    check(install_item.size >= 4096, "leftover sizes are measured")?;

    // Decoys and shared locations must not appear at any depth.
    let forbidden_paths = [
        other_install.clone(),
        base.join("Program Files").join(PUBLISHER),
        roaming.join(PUBLISHER),
        decoy_other_data.clone(),
        decoy_extras.clone(),
        decoy_link.clone(),
        decoy_note.clone(),
        base.join("Program Files"),
        roaming.clone(),
        local.clone(),
        program_data.clone(),
        start_menu.clone(),
        desktop.clone(),
        base.clone(),
    ];
    for f in &forbidden_paths {
        check(
            !found
                .iter()
                .any(|i| matches!(&i.action, Action::Path(x) if x == f)),
            &format!("{} is not proposed", f.display()),
        )?;
    }
    let forbidden_keys = [
        other_key.clone(),
        vendor_other.clone(),
        ctx.key(PUBLISHER),
        extension.clone(),
        system_key.clone(),
        run_key.clone(),
    ];
    for k in &forbidden_keys {
        check(
            !found
                .iter()
                .any(|i| matches!(&i.action, Action::Key(x) if x == k)),
            &format!("{} is not proposed", k.display()),
        )?;
    }
    check(
        !found
            .iter()
            .any(|i| matches!(&i.action, Action::Value(_, n) if n == "OtherThing")),
        "another program's start-up entry is not proposed",
    )?;
    check(
        !found
            .iter()
            .any(|i| matches!(i.group, Group::Services | Group::Tasks)),
        "no services or tasks in the sandbox",
    )?;
    // Every proposed path is inside the sandbox.
    for i in &found {
        if let Action::Path(p) = &i.action {
            check(
                p.starts_with(&ctx.base),
                &format!("{} is inside the sandbox", p.display()),
            )?;
        }
        if let Action::Key(k) | Action::Value(k, _) = &i.action {
            check(
                k.api_path().starts_with(TEST_ROOT),
                &format!("{} is inside the test key", k.display()),
            )?;
        }
    }
    // The Safe depth is a strict subset.
    let safe_only = flow::scan_all(
        &ctx.env,
        &[target],
        &others,
        Depth::Safe,
        &cancel,
        &mut |_| {},
    );
    check(
        !safe_only.is_empty() && safe_only.iter().all(|i| i.confidence == Confidence::High),
        "Safe depth lists only Safe items",
    )?;
    check(safe_only.len() < found.len(), "Deep finds more than Safe")?;
    ctx.step(&format!(
        "leftover scan found {} items and none of the {} decoys",
        found.len(),
        forbidden_paths.len() + forbidden_keys.len() + 1
    ));

    // ---- 7. Remove the Safe items ----------------------------------------------------
    let guard = Guard::new(
        ctx.env.rules.clone(),
        others.iter().map(|o| o.install_dir.clone()),
    );
    let mut selected: Vec<Leftover> = found
        .iter()
        .filter(|i| i.confidence == Confidence::High)
        .cloned()
        .collect();
    if test_recycle_bin {
        // One tiny shortcut goes through the real Recycle Bin code path.
        let pos = selected
            .iter()
            .position(|i| matches!(&i.action, Action::Path(x) if *x == desktop_link))
            .ok_or("FAILED")?;
        let item = selected.remove(pos);
        let s1 = remove::remove(
            &[item],
            &guard,
            true,
            &mut backup_set,
            &cancel,
            &mut |_, _, _| {},
        );
        check(
            s1.failed() == 0 && !desktop_link.exists(),
            "a file can be sent to the Recycle Bin",
        )?;
        ctx.step("sent one test shortcut to the Recycle Bin");
    }
    let summary = remove::remove(
        &selected,
        &guard,
        false,
        &mut backup_set,
        &cancel,
        &mut |_, _, _| {},
    );
    let failures: Vec<String> = summary
        .outcomes
        .iter()
        .filter_map(|o| o.error.as_ref().map(|e| format!("{}: {e}", o.display)))
        .collect();
    check(
        summary.failed() == 0,
        &format!("nothing failed to delete ({failures:?})"),
    )?;
    check(
        summary.removed() == selected.len(),
        "every selected item is reported removed",
    )?;
    check(
        summary.bytes_freed >= 4096 + 1000,
        "freed space is added up",
    )?;
    for gone in [
        &install,
        &left_roaming,
        &left_local,
        &menu_folder,
        &menu_link,
        &desktop_link,
    ] {
        check(!gone.exists(), &format!("{} is gone", gone.display()))?;
    }
    for k in [&fake_key, &vendor_fake, &app_path] {
        check(!reg::exists(k), &format!("{} is gone", k.display()))?;
    }
    check(
        reg::get_string(&run_key, "FakeAppTray").is_none(),
        "the start-up value is gone",
    )?;
    // Unchecked (Likely) items and all decoys are still there.
    for kept in [
        &left_medium,
        &other_install,
        &decoy_other_data,
        &decoy_extras,
        &decoy_link,
        &decoy_note,
    ] {
        check(kept.exists(), &format!("{} was kept", kept.display()))?;
    }
    for k in [
        &open_with,
        &prog_id,
        &other_key,
        &vendor_other,
        &extension,
        &system_key,
    ] {
        check(reg::exists(k), &format!("{} was kept", k.display()))?;
    }
    check(
        reg::get_string(&run_key, "OtherThing").is_some(),
        "the other start-up value was kept",
    )?;
    let manifest = backup::read_manifest(&backup_dir)?;
    check(
        manifest.len() >= 4,
        &format!(
            "every deleted key was backed up first ({} files)",
            manifest.len()
        ),
    )?;
    let entry = flow::history_entry(&[FAKE.to_string()], false, &[report], &summary, &backup_set);
    backup::append_history(&ctx.env, entry)?;
    let history = backup::load_history(&ctx.env);
    check(
        history.len() == 1
            && history[0].removed == selected.len()
            && history[0].backup_dir.is_some(),
        "the run is logged in the history",
    )?;
    ctx.step(&format!(
        "removed {} Safe items; unchecked items and decoys were kept; history written",
        selected.len()
    ));

    // ---- 8. Restore the registry backup, then clean the broken entry ----------------
    let restored = backup::restore(&backup_dir)?;
    check(restored == manifest.len(), "every backup file was imported")?;
    check(
        reg::exists(&fake_key) && reg::exists(&vendor_fake) && reg::exists(&app_path),
        "deleted keys are back after the restore",
    )?;
    check(
        reg::get_string(&vendor_fake, "Theme").as_deref() == Some("dark"),
        "restored values are intact",
    )?;
    check(
        reg::get_string(&run_key, "FakeAppTray").is_some(),
        "the start-up value is back after the restore",
    )?;
    ctx.step("restored the registry backup");

    let list = programs::load(&ctx.env);
    let broken = programs::find_broken(&list);
    check(
        broken.len() == 1 && broken[0].program.name == FAKE,
        "the entry without files is reported as broken",
    )?;
    check(
        broken[0].reasons.len() == 1,
        "the reason names the missing install folder",
    )?;
    let mut entry_backup = BackupSet::create(&ctx.env, "broken entry")?;
    for key in &broken[0].program.reg_keys {
        entry_backup.export_key(key)?;
        reg::delete_key(key)?;
    }
    check(
        !programs::load(&ctx.env).iter().any(|p| p.name == FAKE),
        "the broken entry is removed from the list",
    )?;
    ctx.step("found the broken entry and removed it after a backup");

    // ---- 9. Forced uninstall of a folder --------------------------------------------
    let forced_dir = base.join("Program Files\\UnForgeTest Portable Tool");
    write(&forced_dir.join("tool.exe"), b"MZ portable")?;
    let forced_data = roaming.join("UnForgeTest Portable Tool");
    write(&forced_data.join("state.json"), b"{}")?;
    let forced_target = ScanTarget::from_folder(&forced_dir, None);
    check(
        forced_target.name == "UnForgeTest Portable Tool",
        "the folder name becomes the program name",
    )?;
    let others = scan::others_from(&list, &HashSet::new());
    let forced_found = flow::scan_all(
        &ctx.env,
        &[forced_target],
        &others,
        Depth::Moderate,
        &cancel,
        &mut |_| {},
    );
    check(
        has_path(&forced_found, &forced_dir, Confidence::High),
        "forced: the chosen folder is found",
    )?;
    check(
        has_path(&forced_found, &forced_data, Confidence::High),
        "forced: its data folder is found",
    )?;
    let guard = Guard::new(
        ctx.env.rules.clone(),
        others.iter().map(|o| o.install_dir.clone()),
    );
    let mut no_backup = None;
    let forced_summary = remove::remove(
        &forced_found,
        &guard,
        false,
        &mut no_backup,
        &cancel,
        &mut |_, _, _| {},
    );
    check(
        forced_summary.failed() == 0 && !forced_dir.exists() && !forced_data.exists(),
        "forced: leftovers removed",
    )?;
    // A protected folder can never be force-removed.
    let protected = ScanTarget::from_folder(&base.join("Program Files"), None);
    let nothing = flow::scan_all(
        &ctx.env,
        &[protected],
        &others,
        Depth::Deep,
        &cancel,
        &mut |_| {},
    );
    check(
        !nothing
            .iter()
            .any(|i| matches!(&i.action, Action::Path(p) if *p == base.join("Program Files"))),
        "forced: a shared folder is refused",
    )?;
    check(
        other_install.join("other.exe").exists(),
        "the other program is still intact at the end",
    )?;
    ctx.step("forced uninstall of a folder works and refuses shared folders");
    Ok(())
}

/// Name of the fake program used by the window self-test.
pub const UI_FAKE: &str = "UnForgeTest Window App";

/// Self-test of the *window*: plants a small fake program in the sandbox, lets
/// `window` open UnForge on that sandbox with the autopilot switched on (it
/// drives the wizard from "Uninstall" to "Done"), then checks the result.
///
/// `window` receives the sandbox environment, the name of the program to
/// uninstall and a shared log the autopilot writes its observations to.
pub fn run_ui(
    window: impl FnOnce(Env, String, Arc<Mutex<Vec<String>>>) -> Result<(), String>,
) -> Result<Vec<String>, String> {
    let base = std::env::temp_dir().join(format!("unforge-uitest-{}", std::process::id()));
    let prefix = format!("{TEST_ROOT}\\UiTest{}\\Software", std::process::id());
    let _ = std::fs::remove_dir_all(&base);
    let mut ctx = Ctx {
        env: Env::sandbox(&base, &prefix),
        base,
        log: Vec::new(),
    };
    let result = run_ui_inner(&mut ctx, window);
    env::set_demo(false);
    let _ = std::fs::remove_dir_all(&ctx.base);
    let wiped = wipe();
    result?;
    wiped?;
    ctx.step("cleaned up the temp folder and the test registry key");
    Ok(ctx.log)
}

fn run_ui_inner(
    ctx: &mut Ctx,
    window: impl FnOnce(Env, String, Arc<Mutex<Vec<String>>>) -> Result<(), String>,
) -> Result<(), String> {
    let base = ctx.base.clone();
    let install = base.join("Program Files").join(UI_FAKE);
    let data = base.join("AppData\\Roaming").join(UI_FAKE);
    let decoy = base.join("AppData\\Roaming").join("UnForgeTest Unrelated");
    write(&install.join("app.exe"), b"MZ not a real program")?;
    write(&install.join("lib\\data.bin"), &vec![3u8; 2048])?;
    write(
        &install.join("uninstall.cmd"),
        b"@echo off\r\necho ran> \"%~dp0..\\..\\uninstaller-ran.txt\"\r\n",
    )?;
    write(&data.join("settings.ini"), b"x=1")?;
    write(&decoy.join("keep.txt"), b"keep")?;
    let entry = ctx.key("Microsoft\\Windows\\CurrentVersion\\Uninstall\\UnForgeTestWindowApp");
    set_string(&entry, "DisplayName", UI_FAKE)?;
    set_string(&entry, "Publisher", "UnForgeTest Windows")?;
    set_string(&entry, "DisplayVersion", "2.0")?;
    set_string(&entry, "InstallLocation", &s(&install))?;
    set_string(
        &entry,
        "UninstallString",
        &format!("cmd.exe /d /c \"{}\"", s(&install.join("uninstall.cmd"))),
    )?;
    let vendor = ctx.key(UI_FAKE);
    set_string(&vendor, "Setting", "1")?;
    let run_key = ctx.key("Microsoft\\Windows\\CurrentVersion\\Run");
    set_string(
        &run_key,
        "WindowAppTray",
        &format!("\"{}\"", s(&install.join("app.exe"))),
    )?;
    set_string(
        &run_key,
        "Unrelated",
        "\"C:\\UnForge-missing-folder\\x.exe\"",
    )?;
    ctx.step("planted a fake program for the window test");

    let shared = Arc::new(Mutex::new(Vec::new()));
    window(ctx.env.clone(), UI_FAKE.to_string(), shared.clone())?;
    let seen = shared.lock().map(|l| l.clone()).unwrap_or_default();
    for line in &seen {
        ctx.log.push(format!("    window: {line}"));
    }
    check(
        seen.iter().any(|l| l.starts_with("done")),
        "the wizard reached its last step",
    )?;
    check(
        !seen.iter().any(|l| l.starts_with("error")),
        "the autopilot hit no error",
    )?;
    ctx.step("the window listed the fake program and drove the wizard to the end");

    check(
        base.join("uninstaller-ran.txt").exists(),
        "the wizard ran the uninstaller",
    )?;
    check(!install.exists(), "the install folder was removed")?;
    check(!data.exists(), "the data folder was removed")?;
    check(!reg::exists(&entry), "the uninstall entry was removed")?;
    check(!reg::exists(&vendor), "the settings key was removed")?;
    check(
        reg::get_string(&run_key, "WindowAppTray").is_none(),
        "the start-up value was removed",
    )?;
    check(
        decoy.join("keep.txt").exists(),
        "an unrelated folder was kept",
    )?;
    check(
        reg::get_string(&run_key, "Unrelated").is_some(),
        "an unrelated start-up value was kept",
    )?;
    let history = backup::load_history(&ctx.env);
    check(history.len() == 1, "one history entry was written")?;
    check(
        history[0].removed >= 4 && history[0].failed == 0,
        "the history entry counts the removed items",
    )?;
    let dir = history[0]
        .backup_dir
        .clone()
        .ok_or("FAILED: no backup folder recorded")?;
    check(
        backup::read_manifest(Path::new(&dir))?.len() >= 3,
        "registry backups were written",
    )?;
    ctx.step("files, registry entries and history match what the wizard reported");
    Ok(())
}
