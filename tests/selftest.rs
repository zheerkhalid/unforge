//! End-to-end test of the uninstall flow against a fake program.
//!
//! Everything it touches is created by the test itself: a temp folder and the
//! throwaway registry key `HKCU\Software\UnForgeTest`. Both are removed again.

#[test]
fn fake_program_install_uninstall_scan_remove() {
    let recycle = std::env::var("UNFORGE_SELFTEST_RECYCLE").is_ok();
    match unforge::selftest::run(recycle) {
        Ok(log) => {
            for line in &log {
                println!("{line}");
            }
            assert!(log.len() >= 9, "every stage ran: {log:#?}");
        }
        Err(e) => panic!("{e}"),
    }
    // Nothing may be left behind.
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    assert!(
        hkcu.open_subkey("Software\\UnForgeTest").is_err(),
        "test registry key was removed"
    );
    let leftover = std::env::temp_dir().join(format!("unforge-selftest-{}", std::process::id()));
    assert!(!leftover.exists());
}
