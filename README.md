# mcopy

Fast, queue-aware file and folder copying built around the native right-click
workflow, on Windows, macOS and Linux.

`mcopy` makes large copy operations feel lighter and more controlled. Instead of
forcing a terminal-first flow, it turns the familiar copy/paste gesture in your
file manager into an async pipeline with a live progress window, cooperative
pause/resume/cancel controls, and a clean separation between shell integration,
copy state, copy orchestration, and UI.

## Contents

- [What mcopy Is](#what-mcopy-is)
- [Install](#install)
- [Using It](#using-it)
- [Commands](#commands)
- [How It Works](#how-it-works)
- [Permissions](#permissions)
- [Architecture](#architecture)
- [Development](#development)
- [Publishing to package registries](#publishing-to-package-registries)
- [Upgrading from 0.2](#upgrading-from-02)
- [Troubleshooting](#troubleshooting)
- [Limitations](#limitations)

## What mcopy Is

A Rust copy tool focused on three things:

- A file-manager-native copy/paste experience
- Async, concurrent file copying
- Visibility and control during long-running operations

The flow is:

1. Select files or folders.
2. Choose **Copy with mcopy**.
3. Navigate to the destination.
4. Choose **Paste with mcopy**.
5. Watch and control the operation in a dedicated progress window.

The **Paste** entry only appears once something has actually been copied, and
disappears again as soon as the paste completes.

## Install

Windows distribution and updates use Microsoft Store. For macOS and Linux,
download the appropriate package from [GitHub Releases](https://github.com/NAKAMOZ/mcopy/releases).

### Windows 11 x64

Once the product is published in your region, install from
[Microsoft Store](https://apps.microsoft.com/detail/9PNT1QPQSQBJ) or use WinGet.

```powershell
winget install --id 9PNT1QPQSQBJ --source msstore --exact
```

Windows registers **Copy with mcopy**, **Paste with mcopy** and the
`mcopy.exe` execution alias. Explorer may group the commands under mcopy.
Uninstall from **Settings → Apps**. If you already have the standalone
installer version, uninstall it before switching to avoid duplicate commands.
See the [Store privacy notice](docs/PRIVACY.md).

### macOS

Open `mcopy-<version>.dmg` and drag **mcopy** to Applications, or run
`mcopy-<version>.pkg` for a guided install.

The build is unsigned and un-notarized, so Gatekeeper will refuse the first
launch. Right-click the app and choose **Open**, then confirm. To remove mcopy,
drag it to the Trash — run `mcopy shell-uninstall` first if you want the Finder
Services removed too.

### Linux

Download `mcopy-<version>-x86_64.AppImage`, make it executable and run it — it
works on any distribution, no installation or root access required:

```bash
chmod +x mcopy-<version>-x86_64.AppImage
./mcopy-<version>-x86_64.AppImage
```

Alternatively, use the portable tarball to install into `~/.local`:

```bash
tar xzf mcopy-<version>-x86_64.tar.gz
cd mcopy-<version>
./install.sh                 # installs into ~/.local, no root needed
```

The file-manager entries register themselves: the tarball's `install.sh` does it
as it installs, and the AppImage does it the first time you run it. Removal is
`mcopy shell-uninstall` followed by deleting the AppImage, or `./uninstall.sh`
for a tarball install.

Launching a standalone build again repairs missing menu entries and updates
the registered path if you moved the application. Pending selections remain
available after a repair.

Nautilus (GNOME) and Dolphin (KDE) are supported. Thunar is not — see
[Limitations](#limitations).

### Building from source

Use Rust 1.101.0 or newer. With rustup, [rust-toolchain.toml](rust-toolchain.toml)
selects 1.101.0 for this repository. CI checks that version on Windows and
runs the test suite with stable Rust on all three platforms.

```bash
cargo build --release --locked
```

On Linux you will need the development packages gpui links against:

```bash
sudo apt install libx11-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev \
                 libwayland-dev libfontconfig1-dev libfreetype6-dev \
                 libvulkan-dev libssl-dev pkg-config
```

## Using It

Select files or folders, right-click, and choose **Copy with mcopy**. Multi-item
selections are supported: the file manager invokes the verb once per item, and
mcopy stitches them into a single copy session.

Navigate to the destination, right-click, and choose **Paste with mcopy**. A
progress window opens showing the current file, an overall counter, and Pause and
Cancel controls. It appears in the taskbar, Dock or window switcher, so you can
minimize it and come back to it during a long copy.

Each new Paste gets its own window and keeps the selection, destination and
conflict policy from when you started it. One paste runs at a time. A
**Queued** window shows the job's position among waiting jobs. Choose
**Move up**, **Move down** or **Remove** there. **Pause**, **Resume** and
**Cancel** affect only the active window. If a job needs a decision, resolve
the prompt or close the job before the next one starts.

Direct copies, including `--stream`, use **Copy + verify** by default.
For Paste, choose **Copy + verify** or use `mcopy paste backup --verify`
to skip the prompt. mcopy writes each regular file to a temporary sibling,
then compares the SHA-256 of the transferred bytes with fresh reads of the
source and output. The secondary **Copy** option skips the additional read
of the main output data. Links are copied as links.

Before replacing a file, mcopy checks the existing destination again. An
unexpected change stops that item. These checks add disk reads and require
room for the temporary file. A forced exit can leave a temporary sibling.
The clipboard stores paths. Edits before the first read can become part of
the copy, and another process can still write after the last check.

On Windows, regular copies also copy and verify named NTFS data streams.
If a stream cannot be written, the item fails. Use a regular copy for these
files because `--resumable` rejects named streams.

### Recovering an interrupted direct copy

```sh
mcopy photos backup --resumable
mcopy recover resume
mcopy recover restart
mcopy recover discard
```

Start with the first command. After an interruption, choose **one** of
the last three commands or launch mcopy without arguments to see the
recovery window. **Resume** checks the source, completed outputs, existing
destination and temporary file before continuing. **Restart** removes
the partial file and scans again using the original conflict policy.
**Discard** removes the partial file and the record. Published files and
created folders remain. The window's **Cancel** also clears the pending job.
An abrupt process exit leaves the last safe checkpoint available.

This opt-in mode handles one direct copy of regular files and directories
at a time. It requires Unicode paths and a fixed conflict policy. It does
not support links, `--stream` or clipboard Paste. It stores paths and hashes
in per-user application data and writes a temporary sibling on the target.
Files are copied sequentially with SHA-256 checks and a checkpoint after
each 4 MiB of flushed data. This adds reads and synchronization overhead.
If a consistency check fails, inspect the files before restarting.

### Throughput and space

Set `-j 4` to share four workers across all source scans, directory preparation
and transfers. Automatic mode samples small-file throughput on the current
destination. A worker can have both a source and a destination file open.

`--limit 8` caps all workers in one job at a combined 8 MiB/s (one MiB is
1,048,576 bytes). Use a whole number or `--limit 0` for unlimited speed.
The limit covers data written by direct, streaming, resumable and clipboard
copies, including Windows named streams. Scanning and verification reads
are outside the limit.

In a Paste window, click the **down arrow** at the bottom right to show
the speed controls, even while the job is queued. **−** starts at 8 MiB/s
when unlimited, then halves the limit down to 1. **+** doubles it and
**Unlimited** removes it. Click the **up arrow** to hide the controls.
The selected limit stays in effect for that job only.

Use `mcopy photos backup --stream` for a large tree. Direct copies in this
mode scan up to 128 entries at a time, display a running count and check
free space per batch. The remaining total is unknown. Earlier batches may
finish before an insufficient-space error. See [measurements](docs/PERFORMANCE.md).

Before transferring, mcopy estimates required space per destination volume.
Skipped branches cost nothing. A replacement needs space for the entire new
file while the old file still exists. Pending prompts are checked after your
choice. This estimate excludes filesystem overhead and concurrent writes.
When a share cannot report free space, mcopy warns and continues. A full
drive during a write is reported as a failed copy and keeps the old file.

### Completing a paste

When the copy finishes cleanly the window closes itself. If any items failed it
stays open and lists each failed source, destination and reason. Choose
**Retry failed** after fixing the problem. mcopy rechecks conflicts and only
retries failed items. Successful copies and intentional skips stay untouched.

When another folder contains a file with the same name, Paste offers
**Replace**, **Skip** and **Keep Both**. Keep Both creates `report - Copy.txt`,
then `report - Copy (2).txt`, and so on. Closing the prompt skips that item.
**Apply to all remaining conflicts** lasts for this paste only. Existing folders
merge and conflicts are resolved for the files inside. If a file and folder
share a name, Skip leaves the affected branch alone and Keep Both renames
the entire branch. Replace is disabled for these conflicts. The CLI overwrite
policy reports a failure for the branch and continues with other items.
Pasting an item into its own parent creates a new sibling automatically.

A failed **Copy with mcopy** opens an error window. Concurrent selections
share that window. Terminal `mcopy copy` reports errors without opening it.

## Commands

mcopy is usable from a terminal as well as from the file manager.

| Command | Purpose |
| --- | --- |
| `mcopy` | Show Explorer instructions on Store builds, register menus and check for updates on standalone builds |
| `mcopy shell-install` | Register the file-manager entries for the current user (standalone) |
| `mcopy shell-uninstall` | Remove them (standalone) |
| `mcopy shell-uninstall --all-users` | Remove machine-wide entries left by 0.2 (standalone Windows, needs admin) |
| `mcopy copy <paths…>` | Copy paths into the mcopy clipboard |
| `mcopy copy --append <paths…>` | Add to the current copy session |
| `mcopy paste <target>` | Paste the copied items into `target` |
| `mcopy status` | Show what is currently copied |
| `mcopy clear` | Forget the copied items |
| `mcopy <src> <dst>` | Direct terminal copy with progress bars |
| `mcopy <src> <dst> --stream` | Scan and copy in bounded batches |
| `mcopy <src> <dst> --resumable` | Save a verified job for recovery |
| `mcopy recover <resume\|restart\|discard>` | Act on an interrupted job |
| `mcopy settings [show]` | Show saved preferences, including whether history records paths |
| `mcopy settings set <options>` | Save the supplied preferences for this user |
| `mcopy settings reset` | Restore defaults while keeping existing history |
| `mcopy history [show]` | List recent local results, newest first |
| `mcopy history on` / `mcopy history off` | Enable or stop recording |
| `mcopy history clear` | Delete saved results, leaving the selection, jobs and files intact |

The Store build omits manual shell commands. On standalone builds, `install`
and `uninstall` remain aliases for `shell-install` and `shell-uninstall`.

Use `-j/--concurrency <n>` to set the worker limit and `--no-progress`
to suppress terminal progress bars. Direct copies still accept `--verify`.

Use `--on-conflict overwrite`, `--on-conflict skip` or `--on-conflict rename`
on either copy path. The graphical paste defaults to `ask`. Direct terminal
copies keep the previous overwrite default.

A successful copy exits with code `0`, including items intentionally skipped
by the conflict policy. Skipped items are reported as unverified, even
with `--verify`. A refusal, cancellation or failed item returns a
nonzero code, including with `--no-progress`. Normal copies continue with other readable items. Resumable copies stop at the first error.
A completed data transfer preserves file modification times and permissions
where the destination supports them. Metadata warnings go to the log and do
not change the copy exit code.

A partial paste keeps the selection available for retry. Both commands reject
a destination inside a source directory before creating it. A paste also stops
if one selected item could overwrite another selected source.

```console
mcopy paste Downloads --on-conflict rename
mcopy photos backup --on-conflict skip --no-progress
```

### Language, preferences and history

```sh
mcopy settings set --language tr --limit 8 --verify
mcopy photos backup --language en --limit 0 --no-verify --no-history
mcopy settings show
mcopy history on
mcopy history
mcopy history off
mcopy history clear
mcopy settings reset
```

Command options override saved choices for one invocation. Only
`settings set`, `settings reset` and `history on/off` change preferences.
Missing values use defaults. Unreadable, damaged or unsupported settings
fall back to defaults and remain untouched until you save or reset.

- `--language auto` follows the system locale and falls back to English.
  Commands and options keep their spelling in every language. After saving a
  language, launch the standalone app once without arguments to refresh
  the file manager menus.
- The initial speed is unlimited. `--verify` enables output verification
  and `--no-verify` skips the optional main output reread. By default direct
  copies verify and Paste asks. Resumable transfers always verify.
- History is off by default. `--history` and `--no-history` override it for
  one copy. Each entry holds the UTC time, operation, elapsed time and
  result. It contains no paths. Viewing or adding entries prunes records
  older than 30 days and keeps at most 100. Turning history off keeps
  earlier records until cleared or expired. Diagnostic logs are separate
  and can include paths. See the [privacy notice](docs/PRIVACY.md).

`settings.json` and `history.json` live under the user's local application
data in `mcopy` (Store LocalState, Windows LocalAppData, macOS Application
Support or Linux XDG data home). An absolute `MCOPY_PROFILE_DIR` selects a
separate directory for these two files when testing the CLI.

### Interface languages

Run `mcopy settings set --language de` to save German, or try
`mcopy --language ja --help` for one invocation in Japanese.
Use `mcopy settings set --language auto` to follow the system again.

| Code | Language | Code | Language |
| --- | --- | --- | --- |
| `en` | English | `tr` | Türkçe |
| `de` | Deutsch | `es` | Español |
| `it` | Italiano | `nl` | Nederlands |
| `ru` | Русский | `fr` | Français |
| `zh` | 简体中文 | `zh-TW` | 繁體中文 |
| `ja` | 日本語 | `pt` | Português (Brasil) |
| `ko` | 한국어 | `pl` | Polski |
| `uk` | Українська | `id` | Bahasa Indonesia |
| `ar` | العربية | `hi` | हिन्दी |
| `vi` | Tiếng Việt | `bn` | বাংলা |
| `th` | ไทย | `ur` | اردو |

Automatic selection uses the base language for regional locales such as
`es-MX`. Chinese uses the script when specified, otherwise Taiwan, Hong Kong
and Macao use Traditional Chinese and other regions use Simplified Chinese.
The translations are bundled with the app and work offline.

## How It Works

1. **Copy** records absolute paths for the selected entries.
2. The Paste entries in the file manager become visible.
3. **Paste** validates the destination, then expands the selection into a flat
   copy plan.
4. Parent folders are prepared before their children, resolving type conflicts.
5. The queue copies independent files concurrently.
6. On success only the pasted items are removed from the selection.

### Symbolic links

Direct terminal copies, `mcopy copy` and the file manager commands preserve
symbolic links. This applies both to selected links and links inside folders.
mcopy resolves the parent path to locate an entry, then recreates the link
with its stored target. It never descends into a directory link while scanning.
A broken link stays a link. A relative target is interpreted from the link's
new location and may point somewhere different after copying.

Destination folders are resolved before copying, so a link back into a
selected source tree cannot bypass the overlap check. On Windows, creating
a symbolic link requires Developer Mode or the appropriate permission.
If creation fails, mcopy reports the error and leaves the target untouched.

### Copy state

The copy session is a single record in a private per-user directory, written
atomically. It is the source of truth; the system clipboard is written too, but
only for interoperability. That split matters on Linux, where the X11/Wayland
selection belongs to a live process and would vanish the moment the short-lived
`copy` command exits. Completing a paste or running `mcopy clear` leaves
any newer system clipboard content alone.

When a session is read, confirmed deletions are removed. A permission error or
disconnected share keeps the selection available. Check `mcopy status` for
unavailable sources. Paste processes the remaining files and reports the error.
Restore access and retry the selection. Use Skip to avoid copying existing
files again.

Cancelled or incomplete pastes keep the selection for retry. Items added during
a paste stay available even when that paste succeeds. If a transfer finishes but
the selection cannot be cleared, the window reports the cleanup error and the
command exits with a nonzero code. The Paste entries stay visible while a
selection remains. Use `mcopy clear` to retry cleanup without copying again.

The queue stores only temporary ticket identifiers. Each window owns its
paths and decisions in memory. The operating system releases its locks on
process exit. A waiting job disappears when its process exits. Use
`--resumable` for a direct copy that must survive an interruption.

### Concurrency

The automatic ceiling is CPU cores × 2, clamped to between 4 and 32.
For small files mcopy measures successive batches and keeps the faster
worker count. Use `-j` to set a fixed limit.

### Updates

**Windows Store installations**, including those installed through WinGet's
`msstore` source, receive updates through Microsoft Store. Automatic updates
follow your Store settings and device policy. You can also check for updates
in the Store. The Store build excludes the GitHub updater.

**macOS, Linux and optional standalone Windows builds** check GitHub at most
once a day on a bare launch. Copy and paste skip this check. The check has a
six-second deadline. Downloads allow ten seconds to connect and thirty seconds
between reads, so a transfer can continue as long as data keeps arriving.
The updater accepts HTTPS links for assets from the selected GitHub release.
It limits the release metadata and checksum list to 2 MiB each and checks
the download against `SHA256SUMS` before installation. Standalone Windows
builds also require valid Authenticode signatures with matching publisher
names on mcopy and the installer. Unsigned builds require a manual update.
Tarball installs link to the release page.

## Permissions

**mcopy never requires administrator or root rights for normal operation.**

The Store package declares per-user Explorer commands. Standalone builds
use `HKEY_CURRENT_USER\Software\Classes` on Windows, `~/Library/Services` on
macOS and `~/.local/share` on Linux. Removing old machine-wide Windows entries
with the standalone `shell-uninstall --all-users` command requires elevation.

If a copy hits a permission problem, the progress window names it and suggests a
next step, rather than reporting an anonymous failure count. On macOS a denial in
`~/Desktop`, `~/Documents` or `~/Downloads` is usually a privacy (TCC)
restriction, and the window says so.

### Logging

mcopy writes a log to:

| Platform | Location |
| --- | --- |
| Windows (Store) | `%LOCALAPPDATA%\Packages\NevzatELKKANAT.mcopy_c50wd2bnj9knr\LocalState\mcopy\logs\mcopy.log` |
| Windows (standalone) | `%LOCALAPPDATA%\mcopy\logs\mcopy.log` |
| macOS | `~/Library/Logs/mcopy/mcopy.log` |
| Linux | `$XDG_STATE_HOME/mcopy/mcopy.log` (usually `~/.local/state`) |

Set `MCOPY_LOG` to `debug`, `info`, `warn`, `error` or `off`. It records
filesystem paths and error kinds; it never records file contents or clipboard
payloads.

## Architecture

```text
src/
├── main.rs              command routing; owns the Tokio runtime
├── lib.rs               public surface
├── cli/                 argument parsing and command implementations
├── clipboard/
│   ├── mod.rs           copy/paste API and the system-clipboard mirror
│   └── state.rs         the owned copy-state model, lock, and on-disk format
├── copy/
│   ├── mod.rs           the concurrent copy engine
│   ├── controller.rs    cooperative pause / resume / cancel
│   ├── error.rs         failure classification
│   ├── progress.rs      progress event types
│   └── walk.rs          directory traversal and copy planning
├── platform/
│   ├── mod.rs           the ContextMenu trait — the single #[cfg] seam
│   ├── location.rs      is this executable somewhere durable?
│   ├── windows.rs       Classic Explorer verbs and sparse MSIX deployment
│   ├── store.rs         Microsoft Store package data and menu state
│   ├── macos.rs         Finder Services
│   └── linux.rs         Nautilus scripts and Dolphin service menus
├── ui/
│   ├── theme.rs         light/dark palettes
│   ├── widgets.rs       shared elements, including the logo
│   ├── shutdown.rs      the single shutdown path
│   ├── progress/        the copy progress window
│   ├── update_prompt.rs the update-available window
│   └── notice.rs        one-message window
├── update/
│   ├── mod.rs           the release check, download and verification
│   ├── cache.rs         the once-a-day throttle
│   ├── github.rs        the Releases API client
│   ├── asset.rs         artifact selection and checksum matching
│   └── installer.rs     the UpdateInstaller trait — the single #[cfg] seam
└── util/                paths, shell escaping, logging, safe output
```

Platform differences live behind the `ContextMenu` trait, selected in exactly one
place in `platform/mod.rs`. Nothing else in the codebase branches on the OS.

### Project identity

Packaging uses the following identity information.

| Value | Declared in |
| --- | --- |
| App id `io.github.nakamoz.mcopy` | `mcopy::APP_ID` in `src/lib.rs` |
| Publisher `NAKAMOZ` | `mcopy::APP_PUBLISHER` |
| Copyright | `mcopy::APP_COPYRIGHT` |
| Version, description, repository URL, license, author | `Cargo.toml` `[package]` |
| Store name and publisher | `packaging/windows/store/AppxManifest.xml` |
| Store product ID, family and SID | `packaging/windows/store/Product.json` |

The standalone packaging helpers read the repository metadata. For Store
submissions, the reserved Partner Center product determines the Windows
package name and publisher. The build checks the package family and SID.

The app id is load-bearing rather than decorative. It is simultaneously the macOS
`CFBundleIdentifier` and installer package id, the Wayland/X11 `app_id`, the
`.desktop` file's name, the AppStream component id, and the Finder Services
bundle prefix. A mismatch between any two shows up as a window with no icon or an
application a software centre cannot attribute.

## Publishing to package registries

**Microsoft Store and WinGet** use the same Windows package. Follow the
[Partner Center checklist](docs/MICROSOFT-STORE.md) for each submission.
WinGet's `msstore` source uses the Store ID directly. The separate
`package-winget.ps1` script is only for an optional standalone installer
published to the community repository.

**Homebrew** — `scripts/package-macos.sh` writes `dist/mcopy.rb` alongside the
disk image, with that image's SHA256 already filled in:

```bash
brew audit --cask --new --online dist/mcopy.rb
```

Submit it to [homebrew-cask](https://github.com/Homebrew/homebrew-cask), or host
it in a personal tap.

**Linux distributions** — the AppImage bundles an AppStream component and
desktop entry so GNOME Software, KDE Discover and AppImage catalogues like
[AppImageHub](https://appimage.github.io) can show the developer, description
and license. `scripts/package-linux.sh` validates both the AppStream metadata
and the desktop entry when `appstreamcli` and `desktop-file-validate` are
available; CI installs them so validation always runs there.

### Tech stack

Rust 2024 · Tokio · Futures · Clap · Indicatif · GPUI · arboard · dirs

## Development

```bash
cargo fmt --all
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

### Windows SMB test

Run [test-smb.ps1](scripts/test-smb.ps1) from PowerShell 7.2 or newer. It
tests both Windows builds, copying files to the share and back over ordinary
and extended UNC paths. The extended path also exercises `--verify` with a
Unicode filename. The test uses temporary directories on both ends.

```powershell
# Local Docker Desktop with Linux containers
./scripts/test-smb.ps1

# Or use an existing writable scratch directory
./scripts/test-smb.ps1 -Share '\\server\scratch'
```

Docker mode needs [alternate SMB ports](https://learn.microsoft.com/en-us/windows-server/storage/file-server/smb-ports)
on Windows 11 24H2 or later, or Windows Server 2025 or later. It runs Samba
on a random loopback port with a disposable account and requires SMB 3
encryption. The script removes its mapping and container on exit. To measure
network throughput, use a separate host and the [benchmark guide](docs/PERFORMANCE.md).

### Checking before you push

`scripts/preflight.sh` runs what CI runs, in about three seconds against a warm
`target/`:

```bash
./scripts/preflight.sh          # fmt, clippy, tests, CLI smoke test
./scripts/preflight.sh --full   # also builds and packages, and runs the AppImage
```

It keeps going after a failure, so one run reports every problem rather than
making you fix and re-run.

The preflight script covers Linux. CI also builds the platform-specific code
for **Windows and macOS**. Cross-checking those targets requires a native C
toolchain for dependencies such as `aws-lc-sys`. Installing the Rust target
alone won't provide the MSVC or Apple build tools.

For the packaging job in a clean environment, or a build history to look back
at, there is a local Jenkins in [ci/jenkins/](ci/jenkins/):

```bash
./ci/jenkins/jenkinsctl.sh up       # first time
./ci/jenkins/jenkinsctl.sh build
```

It runs the same stages against a fresh checkout, in ~40 seconds once its cache
is warm. It builds what is *committed*, and — like preflight — it is Linux
only.

To run the workflow files themselves, use [act](https://github.com/nektos/act),
which executes GitHub Actions in Docker:

```bash
act -j check -P ubuntu-latest=catthehacker/ubuntu:act-latest
```

Worth it when you have edited a workflow and want to know the YAML is right.
Not worth it as a routine pre-push check: act only emulates the Linux runners,
gets no `Swatinem/rust-cache`, and reinstalls the apt build dependencies and
recompiles gpui from scratch each run.

For Windows 11 x64, install Visual C++ build tools and the Windows SDK
10.0.22621 or newer. Build the Store submission with PowerShell.

```powershell
.\scripts\package-store.ps1
```

See [Microsoft Store publishing](docs/MICROSOFT-STORE.md) for the full MSIX,
validation and versioning. [Standalone signing](docs/WINDOWS-SIGNING.md)
covers local Inno Setup builds and optional standalone releases.

```bash
./scripts/package-macos.sh           # macOS only; uses built-in tools
./scripts/package-linux.sh           # needs rsvg-convert (librsvg2-bin), fetches appimagetool
```

The package version in `Cargo.toml` is the source for the Windows version
resource, the Inno installer, the `.app` bundle, the AppImage filename and the
registry manifests.

Manual test coverage that CI cannot reach is listed in
[docs/VALIDATION.md](docs/VALIDATION.md).

### Releasing

Bump `version` in `Cargo.toml`, refresh `Cargo.lock` with `cargo check`, and
update `CHANGELOG.md` and the Linux AppStream release history. Commit the
changes and run the release script from `main`:

```bash
scripts/release.sh                   # or --dry-run to preview
```

Tag builds run the test suite, prepare the Windows submission and publish
the macOS and Linux installers on GitHub. Complete the Windows release in
[Partner Center](docs/MICROSOFT-STORE.md) using the `partner-center-msix`
workflow artifact.

## Upgrading from 0.2

- **Windows Store migration.** Remove old standalone menu entries and the old
  installer before installing from Microsoft Store. The next two steps describe
  the standalone installer only.
- **Run the new installer.** 0.3 refuses to register menu entries while running
  from a download folder, disk image, temporary directory or build directory,
  because those entries break as soon as the location disappears.
- **Windows entries moved from `HKEY_LOCAL_MACHINE` to `HKEY_CURRENT_USER`.**
  0.3 removes the old machine-wide keys when it happens to run elevated. If it
  cannot, run `mcopy shell-uninstall --all-users` once from an elevated prompt.
  Leftovers are harmless; the per-user entries take precedence.
- **Menus are now per-user.** Other accounts on the machine register their own.
- **Copy once after upgrading.** The 0.2 clipboard payload is discarded rather
  than migrated, because it carries no session or timestamp to validate.
- **Paste now clears after a successful paste.** This is the point of the
  release, but it is a visible behavior change if you relied on pasting the same
  selection repeatedly. Copy again to paste again.
- **macOS: reinstall the app bundle.** 0.3 removes `LSUIElement`, which had
  suppressed the Dock icon entirely. The bundle identifier also changed from
  `com.mcopy.app` to `io.github.nakamoz.mcopy`, so macOS treats it as a new
  application and any privacy (Full Disk Access) permission must be granted
  again.
- **`install` / `uninstall` are now `shell-install` / `shell-uninstall`.** The
  old names still work.
- **Thunar users:** support was removed. It never actually worked; the previous
  version only printed instructions to a stream nobody could see.

## Troubleshooting

**The right-click menu does not appear.**
For the Store build, check `Get-AppxPackage -Name NevzatELKKANAT.mcopy`,
restart File Explorer, and check the mcopy group. Windows registers these
commands during installation. On standalone builds, run `mcopy shell-install`
from the installed directory and check *Show more options*.

**The Paste entry is missing.**
That is deliberate: it only appears after a successful copy. Run `mcopy status`
to see what is currently copied. It also hides if the copied sources have since
been deleted.

**The menu opens an older build.**
Remove any old standalone Windows installation before installing the Store version.
For other builds, run `mcopy shell-uninstall`, then install the current version.

**Items failed during a copy.**
The progress window names the cause and stays open so you can read it. The log
has the full paths.

**Nothing happens when I click Paste.**
0.3 always shows a window explaining why a paste cannot start. If you see nothing
at all, check the log.

**macOS says the app is damaged or from an unidentified developer.**
The build is unsigned. Right-click the app and choose Open, or run
`xattr -dr com.apple.quarantine /Applications/mcopy.app`.

## Limitations

- Unsigned standalone Windows builds can trigger a SmartScreen warning. macOS builds
  are unsigned and unnotarized.
- **macOS keeps the Paste service permanently listed.** `NSServices` visibility
  is static, and toggling it would mean rewriting the workflow bundle and
  restarting the pasteboard server on every copy. Pasting with nothing copied
  shows an explanation instead.
- The drive context menu command requires Windows 11 22H2 or later.
- **Thunar is not supported.**
- Nautilus 43+ de-emphasizes `~/.local/share/nautilus/scripts`. The entries work
  but are less discoverable than a native extension would be.
- gpui requires a working Vulkan driver on Linux. Software rendering (llvmpipe)
  works but is slow.
- Client-side decorations and window transparency render inconsistently across
  Wayland compositors; some tiling window managers ignore taskbar hints.
- The application icon itself is not theme-aware — only the logo drawn inside the
  windows is. Operating systems do not offer a cheap way to swap an app icon per
  theme.
- On Windows the binary is GUI-subsystem, so terminal output is best-effort. It
  is visible when run interactively, but capturing it into a variable from
  PowerShell is unreliable. Scripts should use exit codes.
- Windows and Linux releases publish `x86_64` builds only; macOS releases
  publish universal (`arm64` + `x86_64`) binaries.
