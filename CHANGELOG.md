# Changelog

All notable changes to UnForge are listed here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [1.2.0] - 2026-12-23

### Added

- **Change or repair**: programs whose setup can change or repair the installation have a "Change or repair…" button in the details panel and in the right-click menu. It opens the program's own setup, as Windows' list of apps does.
- **Who is using it**: when a file or folder cannot be removed because it is open, the summary names the program that has it open.
- **Try again** on the last page: close that program and remove what was left, without scanning again.

### Changed

- Services and scheduled tasks are now removed before the files, and UnForge waits for a service to stop, so its files are no longer in use when their turn comes.
- The leftover scan reads the list of installed programs again just before it starts, so a program installed in the meantime is respected.
- "Restart as administrator" is switched off while something is being uninstalled or removed.

### Fixed

- **A shared folder could be ticked as Safe** when a program has the same name as its publisher and other programs of that publisher stay installed. It is now shown as Unsure, with the reason.
- **An install folder that holds more than the program**, such as a folder directly on a drive or in your user folder, was offered as Safe. It is now Likely, unticked, with the reason.
- **Leftovers of programs that do not name their install folder** were missed. The folder is now taken from the uninstaller or the icon.
- **Files too large for the Recycle Bin** could be deleted for good without a word. Windows now asks first, and a file you keep is reported as kept.
- **Closing the window during an uninstall or removal** lost the history entry. UnForge now stops after the current item, writes the history and then closes.
- **The history could be lost** when its file could not be read at that moment or was damaged. It is no longer overwritten, and a damaged file is kept next to the new one.
- Settings and history are saved in one step, so a crash or a full disk cannot leave half a file.
- Windows' own tools are started by their full path in System32, and their messages are readable on PCs whose language is not English.

## [1.1.1] - 2026-12-19

### Changed

- Updated dependencies: security fixes (serde_json, url) and replacements for yanked crates (serde, serde_derive, serde_core, pin-project-lite, owned_ttf_parser).
- `scripts\package.ps1` builds with `--locked`, so the published files match `Cargo.lock`.

## [1.1.0] - 2026-11-24

### Added

- **Browser extensions** tab: every add-on installed in Chrome, Edge, Brave, Vivaldi, Opera and Firefox, for every profile, with version, size and whether it is switched off. Each one has a button to show its files and one to open its store page. UnForge only lists extensions; it does not remove them.
- **Changes** tab: UnForge notes the list of installed programs each time it is opened and shows what was installed, updated or removed in between. A program that is still installed can be uninstalled straight from that list.
- **"Still running" warning** before an uninstall: if the program is open, the Prepare step names what is running from its install folder and offers **Close them now** and **Check again**. An open program is the usual reason an uninstaller fails or leftover files cannot be deleted.
- **Right-click menu** on every program: Uninstall, Forced uninstall, add to the selection, Open install folder, Open in Registry Editor, Search online, Copy name, Copy details.
- **Right-click menu on leftovers** in the review step: open the folder, show the file in its folder, or open the key in Registry Editor before you decide, and copy its path.
- **Keyboard control of the list**: arrow keys, Page Up/Down, Home and End move the highlight, Space ticks a program, Enter starts the uninstall, Ctrl+A ticks everything that is shown.
- **Taskbar and Quick Launch pins** that open a file in the install folder are now found as leftovers.
- **Export as JSON**, next to CSV and HTML.

### Changed

- A folder or key whose name differs from the program's only by a symbol (a plain name next to one ending in `++` or `#`) is now Likely instead of Safe, so it is shown but not ticked for you.
- The selection bar counts every ticked program and says how many are hidden by the current search or filter.
- Confirmation dialogs keep their buttons in a fixed-height row, which rules out a layout fault that can stretch a dialog down the window.

### Fixed

- **Batch uninstall skipped ticked programs** that the current search or filter was hiding, although the button counted them. Everything that is ticked is now uninstalled.
- **Leftovers shared with another installed version were ticked as Safe.** When another version or edition of the same program stays installed (a 3.11 next to a 3.12, or the 32-bit next to the 64-bit one), folders and registry keys that carry only the shared name are now shown as Unsure in a Deep scan, unticked, and the reason names the version that still uses them.
- **Kurdish, Arabic, Persian and Hebrew** names and paths were drawn as separate letters in the wrong order. The program list, the details panel and the uninstall steps now show them joined up and right to left.
- `scripts\package.ps1` and the installer script now work when cargo's output folder is set with `CARGO_TARGET_DIR`.

## [1.0.0] - 2026-11-15

First release.

### Added

- One list of desktop programs (64-bit, 32-bit, per-user) and Microsoft Store apps, with search, sortable columns, filters, real icons and a details panel.
- A guided uninstall in five steps: Prepare, Uninstall, Scan, Review, Finish, with an optional System Restore point and silent uninstall where the program supports it.
- A leftover scan at three depths (Safe, Moderate, Deep) for files, folders, shortcuts, registry entries, services and scheduled tasks, each labelled Safe, Likely or Unsure.
- Batch uninstall, forced uninstall, a startup manager, a broken-entries cleaner, and a history with registry backups that can be restored.
- Export of the program list to CSV and HTML.
- A hard denylist for shared and system locations, Recycle Bin by default, and a registry backup before every deletion.
- Installer (Inno Setup) and portable ZIP.

[1.1.0]: https://github.com/zheerkhalid/unforge/releases/tag/v1.1.0
[1.0.0]: https://github.com/zheerkhalid/unforge/releases/tag/v1.0.0
