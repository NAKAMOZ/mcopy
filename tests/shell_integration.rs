//! Run against a disposable registry hive on Windows or a child process
//! with its own home and XDG directories on Unix. No live menu needs restoring.

#![cfg(not(mcopy_store))]

use mcopy::clipboard::ClipboardStore;
use mcopy::platform::{
    self, ContextMenu, ContextMenuInstallState, PasteVisibility, Platform,
};
use std::path::PathBuf;

#[cfg(windows)]
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(windows)]
macro_rules! sandbox {
    () => {
        // Registry redirection is process-wide. Restore mappings before
        // unlocking, even on panic.
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let _registry = windows::TestRegistry::new();
    };
}

#[cfg(unix)]
fn run_in_home(home: &std::path::Path, name: &str) -> std::process::Output {
    std::fs::write(home.join("test-ready"), name).unwrap();
    std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("MCOPY_TEST_HOME", home)
        .env("HOME", home)
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_STATE_HOME", home.join(".local/state"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("XDG_RUNTIME_DIR", home.join("runtime"))
        .env("MCOPY_LOG", "off")
        .env_remove("APPIMAGE")
        .output()
        .unwrap()
}

#[cfg(unix)]
macro_rules! sandbox {
    () => {
        if let Some(home) = std::env::var_os("MCOPY_TEST_HOME") {
            let home = PathBuf::from(home);
            assert_eq!(dirs::home_dir().as_deref(), Some(home.as_path()));
            std::fs::rename(home.join("test-ready"), home.join("test-started"))
                .unwrap();
        } else {
            let dir = tempfile::tempdir().unwrap();
            let thread = std::thread::current();
            let output = run_in_home(dir.path(), thread.name().unwrap());
            assert!(
                output.status.success()
                    && dir.path().join("test-started").is_file(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
            return;
        }
    };
}

/// A path that classifies as a durable install location, so the guard against
/// registering volatile paths does not reject it.
fn stable_exe() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        dirs::data_local_dir()
            .expect("local data dir")
            .join("Programs")
            .join("mcopy")
            .join("mcopy.exe")
    }
    #[cfg(target_os = "macos")]
    {
        PathBuf::from("/Applications/mcopy.app/Contents/MacOS/mcopy")
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        PathBuf::from("/usr/bin/mcopy")
    }
}

#[test]
fn install_then_uninstall_leaves_no_trace() {
    sandbox!();

    Platform::uninstall().expect("start from a clean slate");

    Platform::install(&stable_exe()).expect("install must not need elevation");
    assert!(
        matches!(
            Platform::state().expect("read state"),
            ContextMenuInstallState::Installed { .. }
        ),
        "the integration should report itself installed"
    );

    Platform::uninstall().expect("uninstall must not need elevation");
    assert_eq!(
        Platform::state().expect("read state"),
        ContextMenuInstallState::NotInstalled,
        "uninstall must remove every trace"
    );
}

#[test]
fn a_fresh_install_reports_the_current_version() {
    sandbox!();

    Platform::uninstall().expect("clean slate");
    platform::install_or_update_context_menu(&stable_exe()).expect("install");

    let state = Platform::state().expect("read state");
    assert!(
        state.is_current_version(),
        "a fresh install should be marked with the running version, got {state:?}"
    );
}

#[test]
fn installing_twice_is_idempotent() {
    sandbox!();

    Platform::uninstall().expect("clean slate");
    let exe = stable_exe();

    assert!(
        platform::install_or_update_context_menu(&exe).expect("first install")
    );
    assert!(
        !platform::install_or_update_context_menu(&exe)
            .expect("second install")
    );

    assert!(Platform::state().expect("read state").is_current_version());
}

#[cfg(unix)]
#[test]
fn failed_child_leaves_the_existing_registration_untouched() {
    sandbox!();
    let home = dirs::home_dir().unwrap();
    if home.join("interrupt").exists() {
        Platform::install(&stable_exe()).unwrap();
        Platform::uninstall().unwrap();
        panic!("simulated interruption");
    }

    let original = PathBuf::from("/opt/Existing App/mcopy");
    Platform::install(&original).unwrap();
    Platform::set_paste_available(true).unwrap();
    #[cfg(target_os = "linux")]
    let marker = home.join(".local/share/mcopy/install-exe");
    #[cfg(target_os = "macos")]
    let marker = home.join("Library/Services/Copy with mcopy.workflow/Contents/Resources/document.wflow");
    let previous = std::fs::read(&marker).unwrap();
    let child = tempfile::tempdir().unwrap();
    std::fs::write(child.path().join("interrupt"), "").unwrap();
    let output =
        run_in_home(child.path(), std::thread::current().name().unwrap());
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("simulated interruption")
    );
    child.close().unwrap();
    assert_eq!(dirs::home_dir().unwrap(), home);
    assert_eq!(std::fs::read(marker).unwrap(), previous);
    assert!(Platform::matches_executable(&original).unwrap());
}

#[test]
fn same_version_repairs_a_move_and_a_missing_entry_without_losing_paste() {
    sandbox!();
    let root = tempfile::tempdir().unwrap();
    let store = ClipboardStore::at(root.path().join("clipboard"));
    let source = root.path().join("source");
    std::fs::write(&source, "selection").unwrap();
    let selection = store.store(&[source]).unwrap();
    let first = stable_exe();
    #[cfg(target_os = "linux")]
    let moved = PathBuf::from("/opt/My Apps/mcopy.AppImage");
    #[cfg(not(target_os = "linux"))]
    let moved = first.with_file_name("moved mcopy");
    assert!(store.prepare_context_menu(&first).unwrap());
    assert!(store.prepare_context_menu(&moved).unwrap());
    assert!(Platform::matches_executable(&moved).unwrap());
    assert!(!Platform::matches_executable(&first).unwrap());

    #[cfg(windows)]
    windows::remove_copy_command();
    #[cfg(target_os = "linux")]
    std::fs::remove_file(
        dirs::home_dir()
            .unwrap()
            .join(".local/share/nautilus/scripts/mcopy-copy"),
    )
    .unwrap();
    #[cfg(target_os = "macos")]
    std::fs::remove_file(dirs::home_dir().unwrap().join(
        "Library/Services/Paste with mcopy.workflow/Contents/Info.plist",
    ))
    .unwrap();

    assert!(store.prepare_context_menu(&moved).unwrap());
    assert_eq!(store.load().items(), selection.items());
    assert!(Platform::matches_executable(&moved).unwrap());
    #[cfg(windows)]
    windows::assert_paste_visible();
    #[cfg(target_os = "linux")]
    linux::assert_paste_visible(&moved);
    assert!(!store.prepare_context_menu(&moved).unwrap());
}

#[test]
fn uninstalling_when_nothing_is_installed_succeeds() {
    sandbox!();

    Platform::uninstall().expect("first uninstall");
    // Idempotent: removing an absent integration is a no-op, not an error.
    Platform::uninstall().expect("second uninstall");
    assert_eq!(
        Platform::state().expect("read state"),
        ContextMenuInstallState::NotInstalled
    );
}

/// Registering menu entries that embed a path which is about to disappear was
/// the silent failure at the heart of issue 3.
#[test]
fn installing_from_a_volatile_path_is_refused() {
    sandbox!();

    let volatile = std::env::temp_dir().join("mcopy-download").join("mcopy");
    let error = platform::install_or_update_context_menu(&volatile)
        .expect_err("a temp-directory path must be rejected");

    let message = error.to_string();
    assert!(
        message.contains("will not persist"),
        "the error should explain the problem, got: {message}"
    );
}

/// Issue 6: the Paste entry must only be offered when pasting would do
/// something. macOS has no runtime mechanism for this and reports
/// `Unsupported`, which is a documented limitation rather than a failure.
#[test]
fn paste_visibility_can_be_toggled_where_the_platform_allows_it() {
    sandbox!();

    Platform::uninstall().expect("clean slate");
    Platform::install(&stable_exe()).expect("install");

    let hidden = Platform::set_paste_available(false)
        .expect("hiding the paste entry must not fail");
    let shown = Platform::set_paste_available(true)
        .expect("showing the paste entry must not fail");

    if cfg!(target_os = "macos") {
        assert_eq!(hidden, PasteVisibility::Unsupported);
        assert_eq!(shown, PasteVisibility::Unsupported);
    } else {
        assert_eq!(hidden, PasteVisibility::Applied);
        assert_eq!(shown, PasteVisibility::Applied);
    }

    // Toggling visibility must never disturb the install itself.
    assert!(Platform::state().expect("read state").is_current_version());
}

#[test]
fn toggling_paste_visibility_without_an_install_is_harmless() {
    sandbox!();

    Platform::uninstall().expect("clean slate");
    // Nothing is installed, so there is no menu to gate. This must be a quiet
    // no-op: copy and paste have to keep working regardless.
    Platform::set_paste_available(true).expect("no install, no error");
    Platform::set_paste_available(false).expect("no install, no error");
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;
    use windows_sys::Win32::System::Registry::RegOverridePredefKey;
    use winreg::RegKey;
    use winreg::enums::*;

    pub struct TestRegistry {
        _hive: RegKey,
        _dir: tempfile::TempDir,
    }

    impl TestRegistry {
        pub fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let hive = RegKey::load_app_key(dir.path().join("test.dat"), true)
                .unwrap();
            let guard = Self {
                _hive: hive,
                _dir: dir,
            };
            for (root, name) in
                [(HKEY_CURRENT_USER, "user"), (HKEY_LOCAL_MACHINE, "machine")]
            {
                let (key, _) = guard._hive.create_subkey(name).unwrap();
                // SAFETY: the handle is valid and Windows retains a reference
                // to the key. All tests in this process hold SERIAL.
                assert_eq!(
                    unsafe { RegOverridePredefKey(root, key.raw_handle()) },
                    0
                );
            }
            guard
        }
    }

    impl Drop for TestRegistry {
        fn drop(&mut self) {
            for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
                // SAFETY: a null replacement restores the predefined mapping.
                unsafe {
                    RegOverridePredefKey(root, std::ptr::null_mut());
                }
            }
        }
    }

    const PASTE_KEYS: &[&str] = &[
        r"Software\Classes\Directory\Background\shell\mcopy_paste",
        r"Software\Classes\Directory\shell\mcopy_paste",
        r"Software\Classes\Drive\shell\mcopy_paste",
    ];
    const COPY_KEYS: &[&str] = &[
        r"Software\Classes\*\shell\mcopy_copy",
        r"Software\Classes\Directory\shell\mcopy_copy",
    ];

    pub fn remove_copy_command() {
        RegKey::predef(HKEY_CURRENT_USER)
            .delete_subkey_all(format!(r"{}\command", COPY_KEYS[1]))
            .unwrap();
    }

    pub fn assert_paste_visible() {
        for path in PASTE_KEYS {
            assert!(!paste_hidden(path));
        }
    }

    fn paste_hidden(path: &str) -> bool {
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags(path, KEY_READ)
            .ok()
            .is_some_and(|key| {
                key.get_value::<String, _>("LegacyDisable").is_ok()
            })
    }

    /// The whole privilege fix: these keys live under HKCU, so no step of the
    /// normal flow can require administrator rights.
    #[test]
    fn the_integration_is_written_under_the_current_user() {
        sandbox!();

        Platform::uninstall().expect("clean slate");
        Platform::install(&stable_exe()).expect("install");

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        for path in COPY_KEYS.iter().chain(PASTE_KEYS) {
            assert!(
                hkcu.open_subkey_with_flags(*path, KEY_READ).is_ok(),
                "{path} was not created under HKCU"
            );
        }
    }

    #[test]
    fn the_paste_verbs_start_hidden_and_follow_the_copy_state() {
        sandbox!();

        Platform::uninstall().expect("clean slate");
        Platform::install(&stable_exe()).expect("install");

        // Fresh install: nothing has been copied, so Paste must be hidden.
        for path in PASTE_KEYS {
            assert!(
                paste_hidden(path),
                "{path} should start hidden on a fresh install"
            );
        }

        Platform::set_paste_available(true).expect("show");
        for path in PASTE_KEYS {
            assert!(
                !paste_hidden(path),
                "{path} should be visible after a copy"
            );
        }

        Platform::set_paste_available(false).expect("hide");
        for path in PASTE_KEYS {
            assert!(
                paste_hidden(path),
                "{path} should be hidden again after the paste completes"
            );
        }
    }

    /// Copy is what creates the state, so it must never be gated.
    #[test]
    fn the_copy_verbs_are_never_hidden() {
        sandbox!();

        Platform::uninstall().expect("clean slate");
        Platform::install(&stable_exe()).expect("install");
        Platform::set_paste_available(false).expect("hide paste");

        for path in COPY_KEYS {
            assert!(
                !paste_hidden(path),
                "{path} must stay visible whatever the copy state"
            );
        }
    }

    #[test]
    fn the_registered_command_points_at_the_installed_executable() {
        sandbox!();

        Platform::uninstall().expect("clean slate");
        let exe = stable_exe();
        Platform::install(&exe).expect("install");

        let command: String = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags(
                r"Software\Classes\Directory\Background\shell\mcopy_paste\command",
                KEY_READ,
            )
            .expect("command key")
            .get_value("")
            .expect("command value");

        assert!(
            command.contains(exe.to_str().unwrap()),
            "the verb should invoke the installed binary, got: {command}"
        );
        assert!(command.starts_with('"'), "the path must be quoted");
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;

    fn home() -> PathBuf {
        dirs::home_dir().expect("home directory")
    }

    fn nautilus_paste_script() -> PathBuf {
        home().join(".local/share/nautilus/scripts/mcopy-paste")
    }

    fn dolphin_service() -> PathBuf {
        home().join(".local/share/kio/servicemenus/mcopy.desktop")
    }

    pub fn assert_paste_visible(exe: &std::path::Path) {
        let script = std::fs::read_to_string(nautilus_paste_script()).unwrap();
        assert!(script.contains(exe.to_str().unwrap()));
        let service = std::fs::read_to_string(dolphin_service()).unwrap();
        assert_eq!(service.matches("[Desktop Action mcopy_paste]").count(), 1);
    }

    #[test]
    fn the_paste_affordances_follow_the_copy_state() {
        sandbox!();

        Platform::uninstall().expect("clean slate");
        Platform::install(&stable_exe()).expect("install");

        // Fresh install: nothing copied yet.
        assert!(
            !nautilus_paste_script().exists(),
            "the Nautilus paste script should not exist before a copy"
        );
        let service = std::fs::read_to_string(dolphin_service()).unwrap();
        assert!(!service.contains("mcopy_paste"));

        Platform::set_paste_available(true).expect("show");
        assert!(nautilus_paste_script().exists());
        let service = std::fs::read_to_string(dolphin_service()).unwrap();
        assert!(service.contains("[Desktop Action mcopy_paste]"));

        Platform::set_paste_available(false).expect("hide");
        assert!(!nautilus_paste_script().exists());
        let service = std::fs::read_to_string(dolphin_service()).unwrap();
        assert!(!service.contains("[Desktop Action mcopy_paste]"));
    }

    #[test]
    fn uninstall_removes_every_integration_file() {
        sandbox!();

        Platform::install(&stable_exe()).expect("install");
        Platform::set_paste_available(true).expect("show paste");
        Platform::uninstall().expect("uninstall");

        assert!(!nautilus_paste_script().exists());
        assert!(!dolphin_service().exists());
        assert!(
            !home()
                .join(".local/share/nautilus/scripts/mcopy-copy")
                .exists()
        );
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;

    fn services_dir() -> PathBuf {
        dirs::home_dir().expect("home").join("Library/Services")
    }

    #[test]
    fn the_workflow_bundles_are_well_formed() {
        sandbox!();

        Platform::uninstall().expect("clean slate");
        Platform::install(&stable_exe()).expect("install");

        for name in ["Copy with mcopy", "Paste with mcopy"] {
            let bundle = services_dir().join(format!("{name}.workflow"));
            let info = bundle.join("Contents/Info.plist");
            let document = bundle.join("Contents/Resources/document.wflow");

            assert!(info.is_file(), "{name}: Info.plist missing");
            assert!(document.is_file(), "{name}: document.wflow missing");

            // plutil is the authority on whether Finder can read these.
            for plist in [&info, &document] {
                let status = std::process::Command::new("plutil")
                    .arg("-lint")
                    .arg(plist)
                    .status()
                    .expect("run plutil");
                assert!(
                    status.success(),
                    "{}: malformed property list",
                    plist.display()
                );
            }
        }
    }
}
