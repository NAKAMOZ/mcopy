# Changelog

All notable user-facing changes to this project are documented in this file.

## [Unreleased]

## [1.1.0] - 2027-01-01

Queue transfers, limit their combined speed and retry only the items that
failed. The interface now supports 21 languages, and verified direct copies
can resume after an interruption.

### Added

- Queue Paste windows, move a waiting job up or down, or remove it without
  changing the selection. Only one paste transfers data at a time.
- Choose from 21 interface languages, including both Simplified and
  Traditional Chinese. The app, file manager actions and CLI help follow
  the system language or the saved `--language` preference.
- Set an aggregate transfer limit in MiB/s with `--limit`. Zero restores
  unlimited transfer speed. Use the arrow at the bottom right of the Paste
  window to show or hide the speed controls without changing the limit.
- Opt into local copy history with `mcopy history on`. View, disable or
  clear it without saving file paths.
- Save language, speed, verification and history with `mcopy settings set`.
  View or reset preferences and override them for individual transfers.
- Inspect failed paths in the progress window and retry just those items.
- Choose **Copy + verify** or pass `--verify` to check SHA-256 before
  publishing a file. A mismatch leaves existing content intact.
- Start a verified direct copy with `--resumable` and choose Resume,
  Restart or Discard on the next launch.
- Check available destination space and report incomplete estimates.
- Use `--stream` for bounded batches and a running item count on large trees.
- Share `-j` across source scans, folder preparation and copying. Automatic
  mode samples small-file throughput on the current destination.

### Fixed

- Detect changes to the source or destination during a copy and avoid
  overwriting concurrent edits.
- Repair missing file manager entries and stale executable paths on standalone
  launches, keeping Paste available for pending selections.
- Let slow update downloads finish while data keeps arriving. Discard incomplete
  or unverified downloads before handing the package to the installer.
- Leave newer system clipboard text intact when finishing or clearing a paste.
- Keep temporarily inaccessible selections available for retry and report
  which sources are unavailable in `mcopy status`.
- Stop scheduling new scans and directory preparation when a paste is cancelled.
- Preserve symbolic links consistently in terminal and file manager copies,
  including relative targets and broken directory links.
- Reject destinations inside a source folder before creating them. Protect
  selected files and folders from other items in the same paste.
- Report incomplete transfers, refusals and cancellations with a nonzero exit
  code, including when terminal progress is disabled.
- Keep new selections made during a paste. Report clipboard cleanup failures
  and keep the Paste command available while a selection remains.
- Keep the paste lock active for long transfers and release it on process exit.
- Preserve absolute Windows network paths and extended-length drive paths
  when saving and reading a selection.
- Resolve file and folder type conflicts for the affected branch while
  continuing to copy independent items.
- Preserve modification times when copying large read-only files.

### Build

- Use Rust 1.101 for GPUI 0.3 and check that toolchain in CI.
- Migrate window creation to GPUI's asynchronous platform API and remove the
  StackSafe workaround. Update the download client and SHA-256 verification
  for reqwest 0.13 and sha2 0.11.

## [1.0.0] - 2026-12-27

### Copy and paste

- Choose **Overwrite**, **Skip** or **Rename** when a file already exists.
  Apply the choice to the rest of the paste or use `--on-conflict` in scripts.
- Paste into the source folder to create a numbered copy without overwriting
  the original. Copies preserve file modification times.
- Track bytes transferred, speed and estimated time remaining. Pause or
  cancel while a large file is being copied.
- Concurrent selections share a locked clipboard state. Paste now honors
  `--concurrency` and handles escaped file URLs.

### Desktop integration

- The Windows 11 x64 Store edition adds commands to the File Explorer
  context menu and receives updates through Microsoft Store.
- macOS packages support both Apple silicon and Intel Macs.
- Open diagnostic logs from the progress window. Logs rotate automatically.

## [0.3.1] - 2026-08-16

Installation is now entirely the installer's job. mcopy no longer asks you to
finish setting it up, and it tells you when a new version is out.

### Added

- **mcopy checks for updates.** Launching it on its own asks GitHub for a newer
  release, at most once a day, and offers to install one if it finds it. The
  download is verified against the release's published checksum before it runs;
  a file that does not match is discarded. Copy and paste never check — they run
  once per item from the file manager and must not wait on the network.
- Releases now publish a `SHA256SUMS` file alongside the installers.

### Changed

- **The setup window is gone.** Its Install button only ever registered the
  right-click entries, which now happens by itself: the installers do it as they
  install, and running mcopy registers or repairs them silently. A window
  appears only when something needs you — the entries cannot be registered, or
  an update is available.
- Linux packaging switched from a `.deb` to an AppImage, so the same downloaded
  file runs on any distribution instead of only Debian and Ubuntu. The portable
  tarball is unchanged.

### Fixed

- **The right-click entries can be registered from the AppImage.** An AppImage
  runs from a temporary mount that mcopy correctly refuses to register against,
  and it had no way to find the real file — so registering always failed, from
  the Install button as well as `mcopy shell-install`. It now resolves the
  `.AppImage` file itself, and the menu entries point at a path that survives
  the process exiting.

## [0.3.0] - 2026-08-04

Linux joins Windows and macOS as a supported platform, and mcopy now installs
like a normal desktop application instead of running from wherever it was
downloaded.

### Added

- Native installers for every platform: an Inno Setup installer on Windows, a
  `.pkg` and `.dmg` on macOS, and a `.deb` plus portable tarball on Linux. The
  downloaded file is no longer needed once installation finishes.
- Linux is now built, packaged and tested in CI alongside Windows and macOS.
- The logo follows the system theme: its black bars turn white in dark mode and
  back to black in light mode, updating live when the theme changes. The green
  section never changes color.
- Failed copies now say *why* — permission denied, out of space, read-only
  destination, missing source — with a platform-specific next step instead of a
  bare failure count.
- A message window explains refusals that previously did nothing at all, such as
  pasting with an empty clipboard or into an unwritable folder.
- A log file under the platform's standard location, controlled by `MCOPY_LOG`.
  It records paths and error kinds, never file contents.
- **The application now has an owner on every platform.** Windows File
  Properties, Add/Remove Programs, the macOS bundle, the Debian package and the
  Linux software centres all show NAKAMOZ as publisher and the MIT copyright.
  The Windows binary previously carried no version resource at all.
- Draft manifests for Winget, Homebrew and AppStream, generated from the built
  artifacts so their checksums always match what is being published.
- `mcopy status` prints what is currently copied.
- The destination is validated before a paste begins: it must exist or be
  creatable, be a directory, be writable, and not sit inside a copied source.

### Changed

- **The Windows context menu is now registered per-user under `HKEY_CURRENT_USER`
  instead of machine-wide under `HKEY_LOCAL_MACHINE`.** Installing and removing
  the integration no longer requires administrator rights at any point.
- `install` and `uninstall` are now `shell-install` and `shell-uninstall`, since
  application installation is the installer's job. The old names still work.
- The copy progress window and the setup window are ordinary application windows,
  so they appear in the taskbar, Dock and window switcher and can be minimized
  and restored during a long copy.
- Copy and paste state is a single, atomically written, validated record instead
  of three loosely coupled files.
- A paste that finds nothing to do now explains itself instead of exiting
  quietly.
- The progress window no longer closes itself when items failed, so the reason
  stays readable.
- macOS Finder Services now use `copy --append`, matching the other platforms
  for multi-item selections.
- Thunar support was removed. It was never actually installed — the previous
  version only printed setup instructions to a stream nobody could see.
- **The application identifier changed from `com.mcopy.app` to
  `io.github.nakamoz.mcopy`.** The old value implied ownership of a domain the
  project does not control. macOS treats the new identifier as a different
  application, so any privacy (TCC) permissions granted to 0.2 must be granted
  again. The Linux desktop entry, icon and AppStream component are all named
  after it now.

### Fixed

- **The Paste entry no longer appears when nothing has been copied.** It is
  hidden until a copy happens, and hidden again as soon as a paste succeeds.
  Deleting the copied source also hides it. (Windows and Linux; macOS Services
  cannot be toggled at runtime — see Notes.)
- **The copy state is now cleared after a successful paste.** Previously nothing
  ever cleared it, so Paste stayed armed indefinitely, including across reboots.
- **Pasting into a drive root no longer fails with a path syntax error.**
  Explorer expands the verb to `paste "C:\"`, whose trailing separator escapes
  the closing quote and yields the malformed argument `C:"`.
- **The setup window closes on the first click.** Closing is now a single path:
  the previous version raced `PostQuitMessage` against pending input, silently
  vetoed the OS close button for the whole duration of an install, and left the
  close button disabled with no way out.
- The macOS app bundle no longer declares `LSUIElement`, which had made mcopy an
  accessory application with no Dock icon at all.
- Install and uninstall workers are now joined during shutdown instead of being
  detached, so no thread outlives its window.
- Elevated child processes are gone from the normal flow. The previous version
  launched a hidden elevated helper and waited on it forever, reporting every
  failure as an unexplained exit code.
- A cancelled copy can no longer be relabelled as completed by a late
  transition.
- Two rapid pastes no longer race into the same folder; the second is refused.
- Pasting a folder into itself is detected and refused.
- The copy-session window no longer underflows when the system clock steps
  backwards.
- Executable paths written into shell scripts, `.desktop` files and Automator
  workflows are now escaped for their target syntax.
- Printing no longer aborts the process when its output stream has been closed.
- mcopy refuses to register menu entries while running from a download folder,
  disk image, temporary directory or build directory, since those entries would
  break as soon as the location disappeared.
- The unused `mcopy.manifest` was removed. It was never embedded, so its
  `asInvoker` declaration described nothing.

### Notes

- Existing 0.2 machine-wide registry entries are removed automatically when
  mcopy happens to run elevated; otherwise run
  `mcopy shell-uninstall --all-users` from an elevated prompt once. Leftovers are
  harmless — the per-user entries take precedence.
- The 0.2 clipboard payload is discarded on first run rather than migrated,
  because it carries no session or timestamp to validate. Copy once after
  upgrading.
- macOS keeps the Paste service permanently listed: `NSServices` visibility is
  static, and toggling it would mean rewriting the workflow bundle and restarting
  the pasteboard server. Pasting with nothing copied now shows an explanation.
- Installers are not code-signed or notarized, so Windows SmartScreen and macOS
  Gatekeeper will warn on first launch.

## [0.2.0] - 2026-06-29

### Added

- Automated GitHub release publishing from `v*` tags.
- Release helper script for creating and pushing version tags safely.
- Changelog file for tracking user-facing release changes.
- Changelog helper script for drafting release entries from git commit subjects.
- macOS release packaging as a proper `.app` bundle inside a zip archive.
- Bundled Inter font for more consistent UI layout across platforms.

### Changed

- File discovery and copy planning now do more work concurrently.
- Progress updates are now event-driven instead of relying on fixed polling.
- Paused copy workers now wait on notifications instead of polling.
- Progress counters use cheaper atomic updates in hot paths.
- Clipboard append behavior now avoids duplicate entries more efficiently.
- The codebase is split into clearer clipboard, copy, platform, CLI, and UI modules.

### Fixed

- Clipboard session files now live in a private per-user directory.
- Linux paste can survive process exit by persisting copied paths to a session file.
- KDE service menu installation now covers both Plasma 5 and Plasma 6 paths.
- macOS Finder Services are refreshed after install.
- Home directory resolution now uses platform-aware user directory lookup.

### Notes

- GitHub Release notes are read from this changelog's matching version section.
- Windows and macOS builds are attached to the GitHub Release as zip files.
- macOS packages are not signed or notarized yet.
