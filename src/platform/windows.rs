//! Explorer context-menu integration.
//!
//! # Why HKCU
//!
//! Version 0.2 wrote these keys under `HKEY_LOCAL_MACHINE\SOFTWARE\Classes`,
//! which requires administrator rights. That is the root of the reported
//! "permissions granted at install time stop working" problem: UAC elevation is
//! a property of a *process token*, not a durable grant, so the later
//! non-elevated run had no way to touch the keys it had created — and the
//! failure surfaced as an opaque exit code from a hidden child process.
//!
//! Per-user shell verbs belong in `HKEY_CURRENT_USER\Software\Classes`, which
//! Explorer merges into `HKEY_CLASSES_ROOT` exactly the same way and which the
//! user can always write. The entire elevation path therefore disappears rather
//! than being made more robust.

use super::{ContextMenu, ContextMenuInstallState, PasteVisibility};
use crate::platform::state::CURRENT_VERSION;
use crate::{log_info, log_warn};
use std::path::Path;
use winreg::RegKey;
use winreg::enums::*;

const VERSION_VALUE: &str = "mcopyVersion";
const EXE_PATH_VALUE: &str = "mcopyExePath";

/// Explorer hides a verb whose key carries this value, whatever its contents.
///
/// The Windows 11 COM command also reads this bit from the background verb.
const LEGACY_DISABLE_VALUE: &str = "LegacyDisable";

/// One Explorer context-menu entry. The five registry installers used to be
/// near-identical functions; they are now rows in this single table, which also
/// feeds uninstall and the install-state probe so the paths never drift.
struct MenuEntry {
    /// Key path relative to the classes root.
    path: &'static str,
    /// Menu label shown in Explorer.
    label: &'static str,
    /// Command line; `{exe}` is replaced with the executable path.
    command_template: &'static str,
    /// Explorer should invoke the command once per selected item.
    multi_select: bool,
    /// Whether this entry is one of the paste verbs, and so participates in
    /// copy-state gating.
    is_paste: bool,
}

const MENU_ENTRIES: &[MenuEntry] = &[
    // "Copy with mcopy" for files.
    MenuEntry {
        path: r"Software\Classes\*\shell\mcopy_copy",
        label: "Copy with mcopy",
        command_template: r#""{exe}" copy --append --shell -- "%1""#,
        multi_select: true,
        is_paste: false,
    },
    // "Copy with mcopy" for directories.
    MenuEntry {
        path: r"Software\Classes\Directory\shell\mcopy_copy",
        label: "Copy with mcopy",
        command_template: r#""{exe}" copy --append --shell -- "%1""#,
        multi_select: true,
        is_paste: false,
    },
    // "Paste with mcopy" on the directory background.
    MenuEntry {
        path: r"Software\Classes\Directory\Background\shell\mcopy_paste",
        label: "Paste with mcopy",
        command_template: r#""{exe}" paste "%V""#,
        multi_select: false,
        is_paste: true,
    },
    // "Paste here with mcopy" on a directory entry.
    MenuEntry {
        path: r"Software\Classes\Directory\shell\mcopy_paste",
        label: "Paste here with mcopy",
        command_template: r#""{exe}" paste "%1""#,
        multi_select: false,
        is_paste: true,
    },
    // "Paste with mcopy" for drive roots such as D:\ or E:\.
    MenuEntry {
        path: r"Software\Classes\Drive\shell\mcopy_paste",
        label: "Paste with mcopy",
        command_template: r#""{exe}" paste "%1""#,
        multi_select: false,
        is_paste: true,
    },
];

/// The entry whose version we trust as the authoritative install marker.
const PRIMARY_MENU_PATH: &str =
    r"Software\Classes\Directory\Background\shell\mcopy_paste";

/// 0.2 installed these under HKLM. They are removed on upgrade when possible.
const LEGACY_HKLM_PATHS: &[&str] = &[
    r"SOFTWARE\Classes\*\shell\mcopy_copy",
    r"SOFTWARE\Classes\Directory\shell\mcopy_copy",
    r"SOFTWARE\Classes\Directory\Background\shell\mcopy_paste",
    r"SOFTWARE\Classes\Directory\shell\mcopy_paste",
    r"SOFTWARE\Classes\Drive\shell\mcopy_paste",
];

pub struct WindowsMenu;

impl WindowsMenu {
    /// Signed installers ship the identity package next to the executable.
    /// Keep package deployment separate from the cheap HKCU visibility updates.
    pub fn register_explorer_package(
        exe: &Path,
        install: bool,
    ) -> anyhow::Result<()> {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

        let root = exe.parent().ok_or_else(|| {
            anyhow::anyhow!(crate::i18n::t("Missing install folder"))
        })?;
        if !root.join("mcopy.msix").is_file() {
            return Ok(());
        }
        let windows = std::env::var_os("SystemRoot").ok_or_else(|| {
            anyhow::anyhow!(crate::i18n::t("Missing SystemRoot"))
        })?;
        let output = Command::new(
            Path::new(&windows)
                .join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
        )
        .creation_flags(CREATE_NO_WINDOW)
        .env("MCOPY_PACKAGE_ROOT", root)
        .env(
            "MCOPY_PACKAGE_ACTION",
            if install { "install" } else { "remove" },
        )
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("explorer.ps1"),
        ])
        .output()?;
        if !output.status.success() {
            anyhow::bail!(crate::tf!(
                "AppX deployment failed ({}): {}",
                "AppX kurulumu başarısız oldu ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(())
    }
}

impl ContextMenu for WindowsMenu {
    fn install(exe_path: &Path) -> anyhow::Result<()> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let exe_str = exe_path.to_str().ok_or_else(|| {
            anyhow::anyhow!(crate::i18n::t("The executable path is invalid"))
        })?;

        for entry in MENU_ENTRIES {
            install_entry(&hkcu, exe_str, entry)?;
        }

        // A fresh install has no copy state yet, so the paste verbs start
        // hidden and only appear once something has actually been copied.
        set_paste_hidden(&hkcu, true)?;

        remove_legacy_hklm_entries();

        log_info!("registered {} menu entries in HKCU", MENU_ENTRIES.len());
        Ok(())
    }

    fn uninstall() -> anyhow::Result<()> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);

        for entry in MENU_ENTRIES {
            delete_entry(&hkcu, entry)?;
        }

        remove_legacy_hklm_entries();

        log_info!("removed menu entries from HKCU");
        Ok(())
    }

    fn state() -> anyhow::Result<ContextMenuInstallState> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);

        if let Ok(key) =
            hkcu.open_subkey_with_flags(PRIMARY_MENU_PATH, KEY_READ)
        {
            return Ok(ContextMenuInstallState::Installed {
                version: read_version(&key),
            });
        }

        for entry in MENU_ENTRIES {
            if hkcu.open_subkey_with_flags(entry.path, KEY_READ).is_ok() {
                return Ok(ContextMenuInstallState::Installed {
                    version: None,
                });
            }
        }

        Ok(ContextMenuInstallState::NotInstalled)
    }

    fn matches_executable(exe: &Path) -> anyhow::Result<bool> {
        let Some(exe) = exe.to_str() else {
            return Ok(false);
        };
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        for entry in MENU_ENTRIES {
            let key = match hkcu.open_subkey_with_flags(entry.path, KEY_READ) {
                Ok(key) => key,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(false);
                },
                Err(error) => return Err(error.into()),
            };
            let command = key
                .open_subkey_with_flags("command", KEY_READ)
                .and_then(|cmd| cmd.get_value::<String, _>(""));
            if key.get_value::<String, _>("").ok().as_deref()
                != Some(crate::i18n::t(entry.label))
                || read_version(&key).as_deref() != Some(CURRENT_VERSION)
                || key.get_value::<String, _>(EXE_PATH_VALUE).ok().as_deref()
                    != Some(exe)
                || !command.is_ok_and(|value| {
                    value == entry.command_template.replace("{exe}", exe)
                })
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn set_paste_available(available: bool) -> anyhow::Result<PasteVisibility> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        set_paste_hidden(&hkcu, !available)?;
        Ok(PasteVisibility::Applied)
    }
}

/// Add or remove `LegacyDisable` on every paste verb.
///
/// Missing keys are skipped rather than treated as an error: the integration
/// may simply not be installed, and copy/paste must keep working regardless.
fn set_paste_hidden(root: &RegKey, hidden: bool) -> anyhow::Result<()> {
    for entry in MENU_ENTRIES.iter().filter(|entry| entry.is_paste) {
        let Ok(key) = root.open_subkey_with_flags(entry.path, KEY_SET_VALUE)
        else {
            continue;
        };

        let result = if hidden {
            key.set_value(LEGACY_DISABLE_VALUE, &"")
        } else {
            match key.delete_value(LEGACY_DISABLE_VALUE) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other,
            }
        };

        result.map_err(|e| {
            anyhow::anyhow!(
                "could not update the paste menu entry at {}: {}",
                entry.path,
                e
            )
        })?;
    }

    Ok(())
}

/// Best-effort cleanup of the 0.2 machine-wide keys.
///
/// Writing to HKLM needs elevation the 0.3 flow deliberately never requests, so
/// this succeeds only when mcopy happens to be running elevated. Leftovers are
/// harmless — HKCU entries take precedence in the merged view — but they are
/// logged so `mcopy shell-uninstall --all-users` can be recommended.
fn remove_legacy_hklm_entries() {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let mut remaining = Vec::new();

    for path in LEGACY_HKLM_PATHS {
        let Some((base_path, menu_name)) = path.rsplit_once('\\') else {
            continue;
        };

        match hklm.open_subkey_with_flags(base_path, KEY_WRITE) {
            Ok(key) => match key.delete_subkey_all(menu_name) {
                Ok(()) => log_info!("removed legacy HKLM entry {path}"),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {},
                Err(_) => remaining.push(*path),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {},
            Err(_) => remaining.push(*path),
        }
    }

    if !remaining.is_empty() {
        log_warn!(
            "{} legacy machine-wide entries from mcopy 0.2 remain; run \
             `mcopy shell-uninstall --all-users` from an elevated prompt to \
             remove them",
            remaining.len()
        );
    }
}

/// Whether any 0.2 machine-wide entry is still present.
pub fn legacy_hklm_entries_present() -> bool {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    LEGACY_HKLM_PATHS
        .iter()
        .any(|path| hklm.open_subkey_with_flags(path, KEY_READ).is_ok())
}

/// Remove the 0.2 machine-wide entries, reporting failures.
///
/// Only reachable through the explicit `--all-users` CLI path, which is the one
/// place where asking for administrator rights is justified.
pub fn uninstall_all_users() -> anyhow::Result<()> {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);

    for path in LEGACY_HKLM_PATHS {
        let (base_path, menu_name) =
            path.rsplit_once('\\').ok_or_else(|| {
                anyhow::anyhow!(crate::tf!(
                    "Invalid menu path: {path}",
                    "Geçersiz menü yolu: {path}"
                ))
            })?;

        match hklm.open_subkey_with_flags(base_path, KEY_WRITE) {
            Ok(key) => match key.delete_subkey_all(menu_name) {
                Ok(()) => {},
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {},
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                    anyhow::bail!(crate::tf!(
                        "Administrator rights are required to remove the machine-wide entry at {path}.",
                        "Sistem genelindeki {path} kaydını kaldırmak için yönetici hakları gerekiyor."
                    ))
                },
                Err(e) => anyhow::bail!(crate::tf!(
                    "could not remove {path}: {e}",
                    "{path} kaldırılamadı: {e}"
                )),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {},
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                anyhow::bail!(crate::tf!(
                    "Administrator rights are required to remove the machine-wide entry at {path}.",
                    "Sistem genelindeki {path} kaydını kaldırmak için yönetici hakları gerekiyor."
                ))
            },
            Err(e) => anyhow::bail!(crate::tf!(
                "could not open {path}: {e}",
                "{path} açılamadı: {e}"
            )),
        }
    }

    Ok(())
}

/// Create one menu entry plus its `command` subkey.
fn install_entry(
    root: &RegKey,
    exe_path: &str,
    entry: &MenuEntry,
) -> anyhow::Result<()> {
    let (key, _) = root.create_subkey(entry.path)?;
    key.set_value("", &crate::i18n::t(entry.label))?;
    write_metadata(&key, exe_path)?;

    // Explorer invokes the command once per selected item; `--append`
    // lets every invocation extend the shared clipboard session.
    if entry.multi_select {
        key.set_value("MultiSelectModel", &"Player")?;
    }

    let (cmd_key, _) =
        root.create_subkey(format!("{}\\command", entry.path))?;
    let command = entry.command_template.replace("{exe}", exe_path);
    cmd_key.set_value("", &command)?;

    Ok(())
}

/// Delete one menu entry, splitting its path into base key + entry name.
fn delete_entry(root: &RegKey, entry: &MenuEntry) -> anyhow::Result<()> {
    let (base_path, menu_name) =
        entry.path.rsplit_once('\\').ok_or_else(|| {
            anyhow::anyhow!(crate::tf!(
                "Invalid menu path: {}",
                "Geçersiz menü yolu: {}",
                entry.path
            ))
        })?;
    delete_menu_entry(root, base_path, menu_name)
}

fn write_metadata(key: &RegKey, exe_path: &str) -> anyhow::Result<()> {
    key.set_value(VERSION_VALUE, &CURRENT_VERSION)?;
    key.set_value(EXE_PATH_VALUE, &exe_path)?;
    key.set_value("Icon", &format!("\"{}\",0", exe_path))?;
    Ok(())
}

fn read_version(key: &RegKey) -> Option<String> {
    key.get_value::<String, _>(VERSION_VALUE)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

/// Delete a single menu entry if it exists.
fn delete_menu_entry(
    root: &RegKey,
    base_path: &str,
    menu_name: &str,
) -> anyhow::Result<()> {
    match root.open_subkey_with_flags(base_path, KEY_WRITE) {
        Ok(key) => match key.delete_subkey_all(menu_name) {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(anyhow::anyhow!(crate::tf!(
                "Registry delete error: {}",
                "Kayıt defterinden silinemedi: {}",
                e
            ))),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::anyhow!(crate::tf!(
            "Registry open error: {}",
            "Kayıt defteri açılamadı: {}",
            e
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression guard for issue 5: any HKLM path in the active table would
    /// reintroduce the elevation requirement this release removes.
    #[test]
    fn every_active_entry_lives_under_the_per_user_classes_root() {
        for entry in MENU_ENTRIES {
            assert!(
                entry.path.starts_with(r"Software\Classes\"),
                "{} is not under the per-user classes root",
                entry.path
            );
            assert!(
                !entry.path.starts_with("SOFTWARE\\Classes\\"),
                "{} uses the 0.2 machine-wide casing",
                entry.path
            );
        }
    }

    #[test]
    fn the_primary_marker_is_one_of_the_installed_entries() {
        assert!(
            MENU_ENTRIES
                .iter()
                .any(|entry| entry.path == PRIMARY_MENU_PATH),
            "the install-state marker must be a key we actually create"
        );
    }

    #[test]
    fn exactly_the_paste_verbs_are_gated() {
        let gated: Vec<_> = MENU_ENTRIES
            .iter()
            .filter(|entry| entry.is_paste)
            .map(|entry| entry.path)
            .collect();

        assert_eq!(gated.len(), 3, "all three paste verbs must be gated");
        assert!(gated.iter().all(|path| path.ends_with("mcopy_paste")));

        // Copy must never be gated: it is what creates the state in the first
        // place, and Explorer already scopes it to files and folders.
        assert!(
            MENU_ENTRIES
                .iter()
                .filter(|entry| !entry.is_paste)
                .all(|entry| entry.path.ends_with("mcopy_copy"))
        );
    }

    #[test]
    fn every_command_template_carries_the_exe_placeholder() {
        for entry in MENU_ENTRIES {
            assert!(
                entry.command_template.contains("{exe}"),
                "{} has no executable placeholder",
                entry.path
            );
            // The path is quoted so a `Program Files` install still parses as
            // one argument.
            assert!(
                entry.command_template.starts_with(r#""{exe}""#),
                "{} does not quote the executable path",
                entry.path
            );
        }
    }

    #[test]
    fn only_copy_entries_opt_into_multi_select() {
        for entry in MENU_ENTRIES {
            assert_eq!(
                entry.multi_select, !entry.is_paste,
                "{} has the wrong multi-select setting",
                entry.path
            );
        }
    }

    #[test]
    fn legacy_cleanup_covers_every_entry_the_previous_version_created() {
        assert_eq!(LEGACY_HKLM_PATHS.len(), MENU_ENTRIES.len());
        for path in LEGACY_HKLM_PATHS {
            assert!(path.starts_with(r"SOFTWARE\Classes\"));
        }
    }
}
