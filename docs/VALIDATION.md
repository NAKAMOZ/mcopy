# Platform validation checklist — 1.0.0

Automated tests cover the state machine, the escaping rules, the window
configuration and the shell-integration side effects. What they cannot cover is
anything that needs a real desktop session: whether a window actually appears in
the Dock, whether a click actually lands, whether a theme switch actually
repaints. Those are listed here.

Run each column on a clean user profile. `[CI]` marks rows already enforced by
an automated test; they are listed for completeness, not for re-testing by hand.

## Legend

| Mark   | Meaning                                              |
| ------ | ---------------------------------------------------- |
| `auto` | Covered by an automated test; no manual check needed |
| `☐`    | Needs a manual check on that platform                |
| `—`    | Not applicable                                       |

---

## Installation and launch

| #   | Check                                                                                                | Windows | macOS | Linux |
| --- | ---------------------------------------------------------------------------------------------------- | ------- | ----- | ----- |
| 1   | The installer completes without an administrator or root prompt                                      | ☐       | ☐     | ☐     |
| 2   | The app appears in the Start menu / Launchpad / applications menu                                    | ☐       | ☐     | ☐     |
| 3   | **Delete the installer, eject the `.dmg`, delete the tarball extraction, then launch the app** — it still starts | ☐       | ☐     | ☐     |
| 4   | Right-click menu entries still work after step 3                                                     | ☐       | ☐     | ☐     |
| 5   | Running from the download folder refuses to register menus and says why                              | auto    | auto  | auto  |
| 6   | Uninstall via Settings ▸ Apps / Trash / `./uninstall.sh` completes cleanly                            | ☐       | ☐     | ☐     |
| 7   | After uninstall: no shortcuts, no menu entries, no running processes                                 | ☐       | ☐     | ☐     |
| 8   | Reinstalling over an existing install works                                                          | ☐       | ☐     | ☐     |

Notes:

- For Windows, test the Store MSIX on Windows 11 x64 with a standard account.
  The download-folder checks apply only to the optional standalone installer.
  Keep local test installers out of public releases.
- On macOS, expect a Gatekeeper warning; use right-click ▸ Open the first time.
- On Linux, run the AppImage directly (no install step), or extract the
  tarball and run `install.sh` to place the binary and launcher under
  `~/.local`. The _menu_ entries are per-user and register themselves:
  `install.sh` does it for the tarball, and the AppImage does it on first run.
- On standalone builds, copy a file and move the same build to a different
  permanent location. Launch it there, remove one menu entry and launch it
  twice more. Check that Copy and Paste each appear once per context, invoke
  the new binary and still offer the original selection. Store registration
  belongs to the MSIX package.

## Windows 11 menu and conflict prompts

- Install the Store build. Check the version and package family with
  `Get-AppxPackage -Name NevzatELKKANAT.mcopy`. Open mcopy from Start,
  verify the usage instructions and run `mcopy --version` via its execution alias.
  Check Copy on a mixed selection of files and folders, including paths with
  spaces and Unicode names. Check Paste on a folder, its background and a drive
  root (22H2 or newer). Test with the clipboard empty and populated.
- For the Store build, uninstall from Settings and verify both Explorer verbs
  and the execution alias disappear. For the optional standalone build, check
  `io.github.nakamoz.mcopy` and test `shell-uninstall` and `shell-install` twice.
- Paste a folder containing several conflicts. Compare both paths and sizes,
  try each action, close a prompt, then use Apply to all. Check the destination
  contents. Cancel while a prompt is open and confirm both windows close.
- Run `mcopy copy --append --shell -- missing-file` twice with a nonexistent
  source and the first window still open. Confirm only one notice appears.
  Repeat without `--shell` and check for a nonzero exit with no window.

## Theme

| #   | Check                                                          | Windows | macOS | Linux |
| --- | -------------------------------------------------------------- | ------- | ----- | ----- |
| 9   | Light mode: the four logo bars are black                       | ☐       | ☐     | ☐     |
| 10  | Dark mode: the four logo bars are white                        | ☐       | ☐     | ☐     |
| 11  | **The green bar is `#22c55e` in both modes**                   | auto    | auto  | auto  |
| 12  | Switching the system theme with a window open repaints it live | ☐       | ☐     | ☐     |
| 13  | Text and buttons stay legible in both modes                    | auto    | auto  | auto  |

On Linux, the theme is read from the XDG desktop portal `color-scheme` setting;
a session without a portal will report light mode and stay there.

## Copy progress window

| #   | Check                                                               | Windows | macOS | Linux |
| --- | ------------------------------------------------------------------- | ------- | ----- | ----- |
| 14  | Appears in the taskbar / Dock / window switcher during a copy       | ☐       | ☐     | ☐     |
| 15  | Can be minimized mid-copy and restored                              | ☐       | ☐     | ☐     |
| 16  | Alt-Tab / Cmd-Tab reaches it                                        | ☐       | ☐     | ☐     |
| 17  | Clicking it in the taskbar focuses it                               | ☐       | ☐     | ☐     |
| 18  | It is configured as a normal, minimizable window                    | auto    | auto  | auto  |
| 19  | Pause and Resume stop and restart the active paste                  | ☐       | ☐     | ☐     |
| 20  | Cancel stops only the active paste and shows "Cancelled"            | ☐       | ☐     | ☐     |
| 21  | A clean copy closes the window automatically                        | ☐       | ☐     | ☐     |
| 22  | A copy with failures leaves the window open with the reason visible | auto    | auto  | auto  |

Use a large enough source tree that the copy lasts several seconds; a copy that
finishes instantly cannot demonstrate rows 14–20.

Use a disposable profile and run the following checks in both English and
Turkish. Start with a 32 MiB file, set a 1 MiB/s limit and queue two more
pastes with different selections and destinations. Move the last one up
and remove the middle job. Check that its target was never created. Pause
the first paste, change its limit, resume and switch to unlimited. Verify
the first and third outputs and check that a newer clipboard selection
survived. Repeat with a name conflict, long paths and Turkish characters.

Run `cargo test --locked --test preferences` to exercise every language in
a fresh CLI process. Check a long German or Russian button label, Japanese
file names, both Chinese scripts, and Arabic and Urdu messages in the
desktop windows. Confirm that labels, digits and file paths stay readable
and that all actions remain reachable. Check the file manager labels
after switching languages and relaunching the standalone app.

In both the queued and active windows, check that the speed controls start
hidden. Click the bottom-right arrow. The window should expand downward
without moving the main buttons. Change the limit, collapse the panel and
open it again. Confirm the same value is shown. Click again during the
animation to check that it reverses smoothly.

Save preferences with `mcopy settings set --language tr --limit 8 --verify`
and relaunch. Confirm the standalone menus are refreshed. Check that a
single `--language en --limit 0` copy leaves saved preferences intact.
Enable history, copy, disable history and copy again. Only the first result
should appear and no paths should be present. Clear history while a job
is waiting and verify that the queue and files are unchanged.

## Updates

For Store installs, check that a bare launch opens instructions without
contacting GitHub. Install a higher MSIX version through a Store flight and
verify the same package family, one Explorer registration, the updated CLI
version and a usable copy session after the update. Verify a WinGet install
from `msstore` on a clean machine after the product is public.

The following checks apply to standalone builds. Testing the prompt needs
a newer GitHub release.

| #   | Check                                                                                   | Windows | macOS | Linux |
| --- | --------------------------------------------------------------------------------------- | ------- | ----- | ----- |
| 23  | **A newer release opens the prompt; running the latest opens nothing**                  | ☐       | ☐     | ☐     |
| 24  | The check happens at most once a day (second launch makes no request)                   | ☐       | ☐     | ☐     |
| 25  | Accepting downloads, verifies, and hands off to the platform installer                  | ☐       | ☐     | ☐     |
| 26  | A tampered `SHA256SUMS` entry aborts the install and deletes the download               | ☐       | ☐     | ☐     |
| 27  | "Not now" closes without downloading, and no `mcopy` process remains                    | ☐       | ☐     | ☐     |
| 28  | Linux: a tarball install offers the releases page rather than a download                | —       | —     | ☐     |
| 29  | Linux: the replaced AppImage runs the new version on the next launch                    | —       | —     | ☐     |
| 30  | Offline or unreachable GitHub is silent — no error window, app still works              | ☐       | ☐     | ☐     |

## Permissions

| #   | Check                                                                                   | Windows | macOS | Linux |
| --- | --------------------------------------------------------------------------------------- | ------- | ----- | ----- |
| 31  | **Registering the menu never prompts for administrator or root**                        | auto    | auto  | auto  |
| 32  | Menu entries are written under the current user only                                    | auto    | —     | auto  |
| 33  | Pasting into a protected folder shows a named reason, not a bare count                  | ☐       | ☐     | ☐     |
| 34  | macOS: pasting into `~/Desktop` or `~/Documents` either works or names Full Disk Access | —       | ☐     | —     |
| 35  | Pasting into a read-only volume fails before starting, with a reason                    | ☐       | ☐     | ☐     |
| 36  | Pasting a folder into itself is refused                                                 | auto    | auto  | auto  |
| 37  | Upgrading from 0.2 removes or reports the old machine-wide entries                      | ☐       | —     | —     |

For row 33 on Windows, use a folder protected by Controlled Folder Access, or
any directory whose ACL denies write.

## Copy and paste state

| #   | Check                                                        | Windows | macOS | Linux |
| --- | ------------------------------------------------------------ | ------- | ----- | ----- |
| 38  | Fresh profile: **no Paste entry before anything is copied**  | ☐       | n/a   | ☐     |
| 39  | After Copy: the Paste entry appears                          | ☐       | n/a   | ☐     |
| 40  | After a successful Paste: the entry disappears               | ☐       | n/a   | ☐     |
| 41  | Delete the copied source, reopen the menu: the entry is gone | ☐       | n/a   | ☐     |
| 42  | A cancelled paste keeps the entry, so it can be retried      | auto    | auto  | auto  |
| 43  | A failed paste keeps the entry                               | auto    | auto  | auto  |
| 44  | Reboot after a successful paste: the entry stays hidden      | ☐       | n/a   | ☐     |
| 45  | Only a new copy brings the entry back                        | auto    | auto  | auto  |
| 46  | Two rapid pastes run one at a time in queue order            | auto    | auto  | auto  |
| 47  | Multi-select copy of several files produces one session      | auto    | auto  | auto  |
| 48  | Pasting into a drive root (`D:\`) works                      | ☐       | —     | —     |
| 49  | macOS: Paste with nothing copied shows "Nothing to paste"    | —       | ☐     | —     |

Rows 38–41 and 44 are marked `n/a` for macOS: `NSServices` visibility is static,
so the Paste service stays listed there by design. Row 49 is its replacement.

## Linux desktop environments

Row 14 and rows 38–41 depend on the desktop environment. Check at least:

| Environment            | Taskbar presence | Nautilus menu | Dolphin menu |
| ---------------------- | ---------------- | ------------- | ------------ |
| GNOME / Wayland        | ☐                | ☐             | —            |
| GNOME / X11            | ☐                | ☐             | —            |
| KDE Plasma / Wayland   | ☐                | —             | ☐            |
| KDE Plasma / X11       | ☐                | —             | ☐            |
| A tiling WM (sway, i3) | ☐                | —             | —            |<>

Client-side decorations and window transparency render inconsistently across
compositors, and some tiling window managers ignore taskbar hints entirely.
Record what you observe rather than treating a difference as a failure.

---

## Reproducing the automated coverage

```bash
cargo test --locked          # unit + integration
cargo clippy --all-targets --locked -- -D warnings
cargo fmt --all --check
```

`cargo test --locked --test shell_integration` uses a temporary registry hive
for HKCU and HKLM on Windows. On Linux and macOS each test runs in a child
process with a disposable home and XDG directories. The tests skip the macOS
Services refresh and check that a failing child leaves an existing installation
in the parent profile intact. No desktop session or elevation is needed.

After packaging on Linux, run
`bash scripts/test-appimage-menus.sh dist/mcopy-*-x86_64.AppImage` to exercise
the launcher, a move and a missing Nautilus script. This creates a temporary
profile and a copy of the package under the home directory. The script
disables desktop clipboard access and skips the daily update request.
