<div align="center">

<img src="docs/assets/unforge-icon.png" alt="UnForge logo" width="128" height="128" />

# UnForge

### Uninstall programs completely, leftovers included.

A modern, thorough uninstaller for Windows, written in **Rust**.
It runs a program's own uninstaller, then finds the files, folders, registry entries, services and tasks it left behind, and lets you review them before anything is deleted.

<p>
  <img alt="Platform" src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D6?style=for-the-badge&logo=windows11&logoColor=white" />
  <img alt="Rust" src="https://img.shields.io/badge/Rust-stable-B7410E?style=for-the-badge&logo=rust&logoColor=white" />
  <img alt="License" src="https://img.shields.io/badge/License-MIT-10C98F?style=for-the-badge" />
  <img alt="EXE size" src="https://img.shields.io/badge/EXE-4.9%20MB-086FA8?style=for-the-badge" />
</p>

<p>
  <img alt="Setup and portable" src="https://img.shields.io/badge/setup%20%2B%20portable-no%20runtimes-10C98F?style=flat-square&logo=files&logoColor=white" />
  <img alt="No telemetry" src="https://img.shields.io/badge/telemetry-none-10C98F?style=flat-square&logo=shield&logoColor=white" />
  <img alt="Registry backup" src="https://img.shields.io/badge/registry-backed%20up%20first-086FA8?style=flat-square" />
  <img alt="Recycle Bin" src="https://img.shields.io/badge/deletes%20to-Recycle%20Bin-086FA8?style=flat-square" />
  <img alt="Tests" src="https://img.shields.io/badge/tests-127%20passing-10C98F?style=flat-square" />
  <img alt="Made by Zheer Khalid" src="https://img.shields.io/badge/made%20by-Zheer%20Khalid-FF5A4E?style=flat-square" />
  <a href="https://rustyard.store/apps/unforge/"><img src="https://rustyard.store/badge.svg" alt="Listed on Rustyard"></a>
</p>

[**Features**](#-features) ·
[**Screenshots**](#%EF%B8%8F-screenshots) ·
[**Download**](#-download) ·
[**Safety**](#%EF%B8%8F-how-unforge-stays-safe) ·
[**Build**](#%EF%B8%8F-build-from-source) ·
[**Changelog**](CHANGELOG.md) ·
[**Developer**](#-developer)

<img src="docs/screenshots/programs.png" alt="UnForge programs list" width="900" />

</div>

---

## ✨ Features

<table>
<tr>
<td width="50%" valign="top">

### 📦 Every program in one list
- Desktop programs (64-bit, 32-bit and per-user) and **Microsoft Store apps**
- Instant search, sortable columns, real icons
- Filters: Large, Recently installed, Installed long ago, Store apps, System components
- Details panel: install folder, uninstall command, registry key
- Right-click any program: uninstall, **change or repair**, open its folder or registry key, copy its details
- Arrow keys, Space and Enter work in the list
- Export the list to **CSV**, **HTML** or **JSON**

</td>
<td width="50%" valign="top">

### 🧭 A guided uninstall
- Five clear steps: **Prepare → Uninstall → Scan → Review → Finish**
- Optional System Restore point
- Warns when the program is **still running** and can close it for you
- Runs the program's own uninstaller, quietly when it supports that
- Scans for leftovers at three depths: **Safe**, **Moderate**, **Deep**
- A summary of what was removed and how much space you got back
- Names the program that still has a file open, with **Try again** once you have closed it

</td>
</tr>
<tr>
<td valign="top">

### 🔍 Leftover scan
- Files and folders in Program Files, ProgramData and AppData
- Start Menu and desktop shortcuts, taskbar and Quick Launch pins
- Registry keys and values, Run entries, App Paths, file-type entries
- Services and scheduled tasks that point into the install folder
- Every item is labelled **Safe**, **Likely** or **Unsure**; only Safe items are ticked for you
- Right-click a leftover to open its folder or registry key before you decide

</td>
<td valign="top">

### 🧰 More tools
- **Batch uninstall**: several programs, one combined review
- **Forced uninstall** for programs with a broken or missing uninstaller
- **Startup manager**: enable, disable or delete startup entries
- **Browser extensions**: every add-on in Chrome, Edge, Brave, Vivaldi, Opera and Firefox, per profile
- **Changes**: what was installed, updated or removed since UnForge was last opened
- **Broken entries**: clean up programs that are listed but no longer there
- **History**: every uninstall is logged, with one-click registry restore

</td>
</tr>
</table>

## 🖼️ Screenshots

<table>
<tr>
<td colspan="2" align="center"><b>Review leftovers before anything is deleted</b><br><img src="docs/screenshots/wizard-review.png" alt="Leftover review" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Program details</b><br><img src="docs/screenshots/program-details.png" alt="Program details" /></td>
<td width="50%" align="center"><b>Batch selection</b><br><img src="docs/screenshots/batch-selection.png" alt="Batch selection" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Startup manager</b><br><img src="docs/screenshots/startup.png" alt="Startup manager" /></td>
<td width="50%" align="center"><b>Store apps</b><br><img src="docs/screenshots/store-apps.png" alt="Store apps" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Browser extensions</b><br><img src="docs/screenshots/extensions.png" alt="Browser extensions" /></td>
<td width="50%" align="center"><b>Changes since last time</b><br><img src="docs/screenshots/changes.png" alt="Changes" /></td>
</tr>
<tr>
<td colspan="2" align="center"><b>A warning when the program is still open</b><br><img src="docs/screenshots/still-running.png" alt="Still running warning" /></td>
</tr>
<tr>
<td colspan="2" align="center"><b>What could not be removed, and which program has it open</b><br><img src="docs/screenshots/wizard-failed.png" alt="Items in use" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Broken entries</b><br><img src="docs/screenshots/broken-entries.png" alt="Broken entries" /></td>
<td width="50%" align="center"><b>History and backups</b><br><img src="docs/screenshots/history.png" alt="History" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Settings</b><br><img src="docs/screenshots/settings.png" alt="Settings" /></td>
<td width="50%" align="center"><b>Light theme</b><br><img src="docs/screenshots/light-theme.png" alt="Light theme" /></td>
</tr>
</table>

<sub>Screenshots use the built-in demo mode (<code>UnForge.exe --demo</code>), which shows an invented program list and cannot delete anything.</sub>

## 📥 Download

Get it from the [**latest release**](https://github.com/zheerkhalid/unforge/releases/latest):

| File | What it is |
|---|---|
| `UnForge-Setup.exe` | Installer with Start Menu and desktop shortcuts and an uninstaller |
| `UnForge-x.y.z-portable-x64.zip` | Portable: unzip and run, nothing is installed |
| `UnForge.exe` | The bare 4.9 MB EXE |

Windows asks for administrator rights when you start it. UnForge needs them to remove files in Program Files and system-wide registry entries. Without them it still works for per-user programs, and the header shows a **Restart as administrator** button.

| Key | Action |
|---|---|
| `Ctrl+F` | Search |
| `↑` `↓` `PgUp` `PgDn` `Home` `End` | Move through the list |
| `Space` | Tick or untick the highlighted program |
| `Ctrl+A` | Tick every program that is shown |
| `Enter` or `Del` | Uninstall the selected program(s) |
| Right-click | More actions for a program or a leftover |
| `F5` | Refresh the list |
| `Esc` | Close the current panel |

## 🛡️ How UnForge stays safe

Deleting the wrong folder is the worst thing an uninstaller can do, so the design is conservative:

- **You review first.** Nothing is deleted until you have seen the list and pressed *Delete selected*. Only items marked **Safe** are ticked in advance.
- **A hard denylist.** UnForge never proposes shared or system locations such as `Windows`, `Program Files\Common Files`, drive roots, your user profile folder, or a publisher folder that still holds another installed program. The delete code checks the denylist again just before every removal.
- **Registry backup.** Every key is exported to `%LOCALAPPDATA%\UnForge\backups` before it is removed, and **History** can restore it.
- **Recycle Bin by default.** Files go to the Recycle Bin unless you choose permanent deletion.
- **Token matching, not guessing.** Leftovers are matched on the program name and publisher, with the install folder as the strongest signal.
- **Other versions are respected.** When another version or edition of the same program stays installed, folders and keys that carry only the shared name are never ticked for you.

Good to know:

- UnForge warns when the program is still open and can close it. Files that are locked by something else are reported with the program that has them open, and **Try again** removes them once it is closed; there is no delete-on-restart yet.
- **Close them now** ends a program at once, without asking it: save your work in it first.
- Browser extensions are listed, not removed: remove them in the browser, so that it does not put them back.
- The Changes tab compares the program list between two starts of UnForge. It does not watch installers while they run.
- For Store apps, the leftover scan covers the app's own data folder.
- As with any uninstaller, look through **Likely** and **Unsure** items before ticking them.

## 🏗️ Build from source

Requires Rust (stable, MSVC toolchain) on Windows.

```powershell
git clone https://github.com/zheerkhalid/unforge
cd unforge
cargo build --release
# -> target\release\UnForge.exe
cargo test
```

What changed in each version is in the [changelog](CHANGELOG.md).

Useful switches:

| Command | What it does |
|---|---|
| `UnForge.exe --demo` | Invented program list; nothing destructive can run |
| `UnForge.exe --dry-run "<name>" --depth deep` | Print what the leftover scan would propose for a program, without deleting |
| `UnForge.exe --selftest` | Install a fake program in a temp folder, uninstall it end to end, verify, and clean up |
| `UnForge.exe --screenshot out.png` | Render the window to a PNG and exit |

```
src/
  lib.rs / main.rs   library with a thin binary
  matcher.rs         leftover matching and the denylist (pure, unit-tested)
  extensions.rs      browser-extension listing (read-only)
  snapshot.rs        the installed-list snapshots behind the Changes tab
  …                  registry reading, uninstall runner, scanner, startup manager,
                     history and backups, export, settings, and the egui interface
tests/selftest.rs    the fake-program end-to-end test
```

The icon is drawn in code at build time (`build.rs`, using tiny-skia). The C runtime is linked statically, so the EXE runs on a clean Windows install.

## 👨‍💻 Developer

<table>
<tr>
<td align="center" width="140">
  <a href="https://zheer.dev">
    <img src="docs/assets/zheer-logo.png" alt="Zheer Khalid logo" width="110" />
  </a>
</td>
<td>

**Designed and developed by [Zheer Khalid](https://zheer.dev)**

🌐 Website: **[zheer.dev](https://zheer.dev)**  
🐙 GitHub: **[@zheerkhalid](https://github.com/zheerkhalid)**  
🧩 Also by Zheer: **[SnapForge](https://github.com/zheerkhalid/snapforge)** (screen capture and recording) and **[ReelForge](https://github.com/zheerkhalid/reelforge)** (video converter)

If UnForge saves you time, a ⭐ on the repo is appreciated.

</td>
</tr>
</table>

## 📄 License

MIT © 2026 [Zheer Khalid](https://zheer.dev). See [`LICENSE`](LICENSE).

<div align="center">
<sub>Built with 🦀 Rust and ❤️ by <a href="https://zheer.dev">zheer.dev</a></sub>
</div>
