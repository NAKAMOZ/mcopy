//! Finder Services integration.
//!
//! # Paste-verb visibility
//!
//! Unlike Explorer and the Linux file managers, macOS offers no runtime switch
//! for a Service's visibility: `NSRequiredContext` is evaluated against the
//! selection, not against application state, and the only way to remove an
//! entry is to rewrite the workflow bundle and re-run `pbs -update` — which
//! takes seconds and is unreliable. The Paste service therefore stays listed on
//! macOS, and `mcopy paste` explains that there is nothing to paste instead of
//! exiting silently as 0.2 did.

use super::{ContextMenu, ContextMenuInstallState, home_dir};
use crate::log_info;
use crate::platform::state::CURRENT_VERSION;
use crate::util::shell::{escape_xml, quote_posix};
use std::fs;
use std::path::{Path, PathBuf};

const SERVICES_DIR: &str = "Library/Services";
const SUPPORT_DIR: &str = "Library/Application Support/mcopy";
const VERSION_FILE: &str = "install-version";
const COPY_SERVICE_NAME: &str = "Copy with mcopy";
const PASTE_SERVICE_NAME: &str = "Paste with mcopy";
const LEGACY_SERVICE_NAMES: &[&str] = &["mcopy Copy", "mcopy Paste"];

pub struct MacosMenu;

impl ContextMenu for MacosMenu {
    /// Install macOS Finder Services.
    fn install(exe_path: &Path) -> anyhow::Result<()> {
        let home = home_dir()?;
        let services_dir = PathBuf::from(&home).join(SERVICES_DIR);

        // Create the Services directory.
        fs::create_dir_all(&services_dir)?;

        let exe_str = exe_path.to_str().ok_or_else(|| {
            anyhow::anyhow!(crate::i18n::t("The executable path is invalid"))
        })?;

        // mcopy Copy workflow
        create_automator_workflow(
            &services_dir,
            COPY_SERVICE_NAME,
            exe_str,
            "copy",
        )?;

        // mcopy Paste workflow
        create_automator_workflow(
            &services_dir,
            PASTE_SERVICE_NAME,
            exe_str,
            "paste",
        )?;

        write_install_metadata(&home)?;

        log_info!("installed Finder Services in {}", services_dir.display());
        Ok(())
    }

    fn refresh() {
        // Nudge the pasteboard server to re-scan ~/Library/Services so the new
        // workflows show up without a re-login (best-effort).
        let _ = std::process::Command::new("/System/Library/CoreServices/pbs")
            .arg("-update")
            .status();
    }

    /// Remove macOS Finder Services.
    fn uninstall() -> anyhow::Result<()> {
        let home = home_dir()?;
        let services_dir = PathBuf::from(&home).join(SERVICES_DIR);

        // Remove current and legacy workflow bundles so renames do not leave
        // duplicate Finder Services behind.
        for name in current_and_legacy_service_names() {
            let workflow = workflow_path(&services_dir, name);
            if workflow.exists() {
                fs::remove_dir_all(workflow)?;
            }
        }

        remove_install_metadata(&home)?;

        log_info!("removed Finder Services");
        Ok(())
    }

    fn matches_executable(exe: &Path) -> anyhow::Result<bool> {
        let services = PathBuf::from(home_dir()?).join(SERVICES_DIR);
        let Some(exe) = exe.to_str() else {
            return Ok(false);
        };
        for (name, action) in
            [(COPY_SERVICE_NAME, "copy"), (PASTE_SERVICE_NAME, "paste")]
        {
            let plist =
                workflow_path(&services, name).join("Contents/Info.plist");
            if !fs::read_to_string(plist)?.contains(&format!(
                "<string>{}</string>",
                escape_xml(crate::i18n::t(name))
            )) {
                return Ok(false);
            }
            let path = workflow_path(&services, name)
                .join("Contents/Resources/document.wflow");
            let command = escape_xml(&workflow_command(exe, action)?);
            if !fs::read_to_string(path)?
                .contains(&format!("<string>{command}</string>"))
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn state() -> anyhow::Result<ContextMenuInstallState> {
        let home = home_dir()?;
        let version_path = version_file_path(&home);

        let services_dir = PathBuf::from(&home).join(SERVICES_DIR);

        if let Ok(version) = fs::read_to_string(&version_path) {
            let version = version.trim().to_string();
            if !version.is_empty() {
                if version == CURRENT_VERSION
                    && !workflows_are_current(&services_dir)
                {
                    return Ok(ContextMenuInstallState::Installed {
                        version: None,
                    });
                }

                return Ok(ContextMenuInstallState::Installed {
                    version: Some(version),
                });
            }
        }

        let copy_workflow = workflow_path(&services_dir, COPY_SERVICE_NAME);
        let paste_workflow = workflow_path(&services_dir, PASTE_SERVICE_NAME);

        if copy_workflow.exists() || paste_workflow.exists() {
            return Ok(ContextMenuInstallState::Installed { version: None });
        }

        Ok(ContextMenuInstallState::NotInstalled)
    }
}

fn write_install_metadata(home: &str) -> anyhow::Result<()> {
    let support_dir = PathBuf::from(home).join(SUPPORT_DIR);
    fs::create_dir_all(&support_dir)?;
    fs::write(support_dir.join(VERSION_FILE), CURRENT_VERSION)?;
    Ok(())
}

fn remove_install_metadata(home: &str) -> anyhow::Result<()> {
    let _ = fs::remove_file(version_file_path(home));
    Ok(())
}

fn version_file_path(home: &str) -> PathBuf {
    PathBuf::from(home).join(SUPPORT_DIR).join(VERSION_FILE)
}

fn workflow_path(services_dir: &Path, name: &str) -> PathBuf {
    services_dir.join(format!("{}.workflow", name))
}

fn current_and_legacy_service_names() -> impl Iterator<Item = &'static str> {
    [COPY_SERVICE_NAME, PASTE_SERVICE_NAME]
        .into_iter()
        .chain(LEGACY_SERVICE_NAMES.iter().copied())
}

fn workflows_are_current(services_dir: &Path) -> bool {
    workflow_is_current(services_dir, COPY_SERVICE_NAME)
        && workflow_is_current(services_dir, PASTE_SERVICE_NAME)
}

fn workflow_is_current(services_dir: &Path, name: &str) -> bool {
    let workflow_dir = workflow_path(services_dir, name);
    workflow_dir.join("Contents/Info.plist").is_file()
        && workflow_dir
            .join("Contents/Resources/document.wflow")
            .is_file()
}

fn create_automator_workflow(
    services_dir: &Path,
    name: &str,
    exe_path: &str,
    action: &str,
) -> anyhow::Result<()> {
    let workflow_dir = workflow_path(services_dir, name);
    let contents_dir = workflow_dir.join("Contents");
    let resources_dir = contents_dir.join("Resources");

    fs::create_dir_all(&resources_dir)?;

    let escaped_name = escape_xml(crate::i18n::t(name));
    // Each Service bundle needs its own identifier, scoped under the app's.
    let bundle_identifier = format!("{}.service.{}", crate::APP_ID, action);

    // Info.plist
    let info_plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleIdentifier</key>
    <string>{}</string>
    <key>CFBundleName</key>
    <string>{}</string>
    <key>CFBundleShortVersionString</key>
    <string>{}</string>
    <key>NSServices</key>
    <array>
        <dict>
            <key>NSMenuItem</key>
            <dict>
                <key>default</key>
                <string>{}</string>
            </dict>
            <key>NSMessage</key>
            <string>runWorkflowAsService</string>
            <key>NSRequiredContext</key>
            <dict>
                <key>NSApplicationIdentifier</key>
                <string>com.apple.finder</string>
            </dict>
            <key>NSSendFileTypes</key>
            <array>
                <string>public.item</string>
            </array>
        </dict>
    </array>
</dict>
</plist>"#,
        bundle_identifier, escaped_name, CURRENT_VERSION, escaped_name
    );
    fs::write(contents_dir.join("Info.plist"), info_plist)?;

    let command_string = workflow_command(exe_path, action)?;
    let command_string = escape_xml(&command_string);

    // document.wflow - Shell script action
    let wflow = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>AMApplicationBuild</key>
    <string>523</string>
    <key>AMApplicationVersion</key>
    <string>2.10</string>
    <key>AMDocumentVersion</key>
    <string>2</string>
    <key>actions</key>
    <array>
        <dict>
            <key>action</key>
            <dict>
                <key>AMAccepts</key>
                <dict>
                    <key>Container</key>
                    <string>List</string>
                    <key>Optional</key>
                    <true/>
                    <key>Types</key>
                    <array>
                        <string>com.apple.cocoa.path</string>
                    </array>
                </dict>
                <key>AMActionVersion</key>
                <string>1.0.2</string>
                <key>AMApplication</key>
                <array>
                    <string>Automator</string>
                </array>
                <key>AMCategory</key>
                <string>AMCategoryUtilities</string>
                <key>AMIconName</key>
                <string>RunShellScript</string>
                <key>AMName</key>
                <string>Run Shell Script</string>
                <key>AMProvides</key>
                <dict>
                    <key>Container</key>
                    <string>List</string>
                    <key>Types</key>
                    <array>
                        <string>com.apple.cocoa.string</string>
                    </array>
                </dict>
                <key>ActionBundlePath</key>
                <string>/System/Library/Automator/Run Shell Script.action</string>
                <key>ActionName</key>
                <string>Run Shell Script</string>
                <key>ActionParameters</key>
                <dict>
                    <key>COMMAND_STRING</key>
                    <string>{}</string>
                    <key>CheckedForUserDefaultShell</key>
                    <true/>
                    <key>inputMethod</key>
                    <integer>1</integer>
                    <key>shell</key>
                    <string>/bin/zsh</string>
                    <key>source</key>
                    <string></string>
                </dict>
                <key>BundleIdentifier</key>
                <string>com.apple.RunShellScript</string>
                <key>CFBundleVersion</key>
                <string>1.0.2</string>
                <key>CanShowSelectedItemsWhenRun</key>
                <false/>
                <key>CanShowWhenRun</key>
                <true/>
                <key>Category</key>
                <array>
                    <string>AMCategoryUtilities</string>
                </array>
                <key>Class Name</key>
                <string>RunShellScriptAction</string>
                <key>InputUUID</key>
                <string>0</string>
                <key>Keywords</key>
                <array>
                    <string>Shell</string>
                    <string>Script</string>
                    <string>Command</string>
                    <string>Run</string>
                    <string>Unix</string>
                </array>
                <key>OutputUUID</key>
                <string>0</string>
                <key>UUID</key>
                <string>0</string>
                <key>UnlocalizedApplications</key>
                <array>
                    <string>Automator</string>
                </array>
                <key>arguments</key>
                <dict/>
                <key>conversionLabel</key>
                <integer>0</integer>
                <key>isViewVisible</key>
                <integer>1</integer>
                <key>location</key>
                <string>309.000000:253.000000</string>
                <key>nibPath</key>
                <string>/System/Library/Automator/Run Shell Script.action/Contents/Resources/Base.lproj/main.nib</string>
            </dict>
            <key>isViewVisible</key>
            <integer>1</integer>
        </dict>
    </array>
    <key>connectors</key>
    <dict/>
    <key>workflowMetaData</key>
    <dict>
        <key>serviceApplicationBundleID</key>
        <string>com.apple.finder</string>
        <key>serviceApplicationPath</key>
        <string>/System/Library/CoreServices/Finder.app</string>
        <key>serviceInputTypeIdentifier</key>
        <string>com.apple.Automator.fileSystemObject</string>
        <key>serviceOutputTypeIdentifier</key>
        <string>com.apple.Automator.nothing</string>
        <key>serviceProcessesInput</key>
        <integer>1</integer>
        <key>workflowTypeIdentifier</key>
        <string>com.apple.Automator.servicesMenu</string>
    </dict>
</dict>
</plist>"#,
        command_string
    );
    fs::write(resources_dir.join("document.wflow"), wflow)?;
    let _ = fs::remove_file(contents_dir.join("document.wflow"));

    Ok(())
}

fn workflow_command(exe_path: &str, action: &str) -> anyhow::Result<String> {
    let exe = quote_posix(exe_path);

    match action {
        // `--append` matches the other platforms: Finder passes the whole
        // selection at once, and appending keeps a multi-item selection in one
        // copy session.
        "copy" => Ok(format!("{exe} copy --append --shell -- \"$@\"")),
        // Paste targets a single directory; running once per selected item
        // would consume the clipboard on the first folder and fail on the rest.
        "paste" => {
            Ok(format!("if [ \"$#\" -gt 0 ]; then {exe} paste \"$1\"; fi"))
        },
        _ => anyhow::bail!("Unsupported macOS workflow action: {action}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_command_appends_to_the_session() {
        let command = workflow_command(
            "/Applications/mcopy.app/Contents/MacOS/mcopy",
            "copy",
        )
        .expect("copy is a supported action");
        assert!(command.contains("copy --append"));
    }

    #[test]
    fn the_paste_command_invokes_paste_once_on_the_first_target() {
        let command = workflow_command(
            "/Applications/mcopy.app/Contents/MacOS/mcopy",
            "paste",
        )
        .expect("paste is a supported action");
        assert!(command.contains("paste \"$1\""));
        assert!(!command.contains("for f in"));
    }

    #[test]
    fn workflow_commands_quote_a_hostile_path() {
        let command =
            workflow_command("/Apps/My mcopy'; rm -rf ~; echo '", "copy")
                .expect("copy is a supported action");
        // The injected command must survive as inert data inside one word.
        assert!(
            command.starts_with(r"'/Apps/My mcopy'\''; rm -rf ~; echo '\'''")
        );
    }

    #[test]
    fn unknown_actions_are_rejected() {
        assert!(workflow_command("/bin/mcopy", "delete").is_err());
    }

    #[test]
    fn service_names_are_xml_escaped_for_the_plist() {
        assert_eq!(escape_xml("Copy & paste"), "Copy &amp; paste");
    }

    /// Service identifiers must sit under the application's, so macOS
    /// attributes the Services to mcopy rather than to an unknown vendor.
    #[test]
    fn service_identifiers_are_scoped_under_the_app_id() {
        for action in ["copy", "paste"] {
            let identifier = format!("{}.service.{action}", crate::APP_ID);
            assert!(identifier.starts_with("io.github.nakamoz.mcopy."));
        }
    }

    #[test]
    fn uninstall_covers_renamed_services_from_earlier_versions() {
        let names: Vec<_> = current_and_legacy_service_names().collect();
        assert!(names.contains(&COPY_SERVICE_NAME));
        assert!(names.contains(&PASTE_SERVICE_NAME));
        for legacy in LEGACY_SERVICE_NAMES {
            assert!(
                names.contains(legacy),
                "{legacy} would be orphaned by uninstall"
            );
        }
    }
}
