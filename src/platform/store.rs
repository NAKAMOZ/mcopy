//! MSIX installs and removes the Explorer COM verbs with the package.
//! The DLL checks for the copy payload directly, including on first launch.

use super::{CURRENT_VERSION, ContextMenu, ContextMenuInstallState};
use std::path::PathBuf;
use windows::Storage::ApplicationData;

pub struct StoreMenu;

impl ContextMenu for StoreMenu {
    fn state() -> anyhow::Result<ContextMenuInstallState> {
        Ok(ContextMenuInstallState::Installed {
            version: Some(CURRENT_VERSION.into()),
        })
    }
}

/// LocalState survives Store updates and is removed with the package.
pub(crate) fn data_dir() -> PathBuf {
    ApplicationData::Current()
        .and_then(|data| data.LocalFolder())
        .and_then(|folder| folder.Path())
        .map(|path| PathBuf::from(path.to_os_string()).join("mcopy"))
        // Running the unpackaged executable in a test has no package identity.
        .unwrap_or_else(|_| std::env::temp_dir().join("mcopy-store"))
}
