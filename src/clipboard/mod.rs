//! Copy/paste state and its system-clipboard mirror.
//!
//! [`ClipboardStore`] is the source of truth; the system clipboard is a
//! best-effort interop write. That split is not an optimization: on Linux the
//! X11/Wayland selection is owned by a live process, so a copied selection
//! vanishes the moment the short-lived `mcopy copy` process exits. Only the
//! store makes copy-then-paste work across processes on every platform.

#[cfg(test)]
mod link_tests;
mod queue;
mod state;

pub use queue::{QueueMove, QueuePosition, WaitingPaste};

use crate::platform;
use crate::util::path::{
    canonical_entry, decode_file_uri, normalize_path, repair_shell_argument,
};
use crate::{log_debug, log_warn};
use arboard::Clipboard;
use std::path::{Path, PathBuf};

pub use state::{
    ClipboardState, ClipboardStore, PasteLock, SESSION_WINDOW, SessionId,
};

/// Why a paste cannot start.
///
/// Version 0.2 returned `Ok(())` for all of these, so the user right-clicked
/// Paste and nothing happened at all, with no way to tell a bug from an empty
/// clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasteRefusal {
    /// No copy has happened, or every copied source has since been deleted.
    NothingToPaste,
    /// Another paste is already running.
    AlreadyRunning,
    LockFailed,
}

impl PasteRefusal {
    pub fn message(&self) -> &'static str {
        match self {
            Self::NothingToPaste => crate::i18n::t(
                "Nothing to paste. Use \"Copy with mcopy\" first.",
            ),
            Self::LockFailed => crate::i18n::t(
                "Cannot open the paste lock. Check the mcopy data folder permissions.",
            ),
            Self::AlreadyRunning => crate::i18n::t(
                "A paste is already in progress. Wait for it to finish.",
            ),
        }
    }
}

/// Store `paths` as a new copy session, replacing whatever came before.
pub fn copy_paths_to_clipboard(paths: &[PathBuf]) -> anyhow::Result<()> {
    let store = ClipboardStore::new();
    let resolved = resolve_paths(paths);

    if resolved.is_empty() {
        anyhow::bail!(crate::i18n::t("No valid file paths were found to copy"));
    }

    let state = store.store(&resolved)?;
    SystemOutput.publish(&state);
    Ok(())
}

/// Extend the current copy session, or start a new one if it has expired.
///
/// Explorer and Finder invoke the copy verb once per selected item, so a
/// multi-item selection arrives as several processes in quick succession; the
/// session window is what stitches them back together.
pub fn append_paths_to_clipboard(paths: &[PathBuf]) -> anyhow::Result<()> {
    let store = ClipboardStore::new();
    let resolved = resolve_paths(paths);

    if resolved.is_empty() {
        anyhow::bail!(crate::i18n::t(
            "No valid file paths were found to append"
        ));
    }

    let state = store.append(&resolved, SESSION_WINDOW)?;
    SystemOutput.publish(&state);
    Ok(())
}

/// The current copy state, with vanished sources already filtered out.
pub fn current_state() -> ClipboardState {
    ClipboardStore::new().load()
}

/// Forget the copy state.
pub fn clear_clipboard() -> anyhow::Result<()> {
    let store = ClipboardStore::new();
    SystemOutput.sync_after(&store, store.clear())
}

/// Canonicalize the selection, dropping anything that cannot be resolved.
///
/// Canonicalization is what makes a copied path survive the user navigating
/// away, and it also resolves the relative paths some file managers pass.
fn resolve_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths
        .iter()
        .cloned()
        // Copy verbs receive full file paths, which do not hit Explorer's
        // trailing-separator quoting artifact today — but repairing here too
        // means a future registry change cannot silently reintroduce it.
        .map(decode_file_uri)
        .map(repair_shell_argument)
        .filter_map(|path| match canonical_entry(&path) {
            Ok(resolved) => Some(resolved),
            Err(error) => {
                log_warn!("skipping {}: {error}", path.display());
                None
            },
        })
        .collect()
}

// Only explicit Copy and Append publish text. Finishing or clearing a selection
// must leave any clipboard data written meanwhile by another app untouched.
trait ClipboardOutput {
    fn set_text(&mut self, text: String);
    fn show_paste(&mut self, available: bool);

    fn publish(&mut self, state: &ClipboardState) {
        let text = state
            .items()
            .iter()
            .map(|path| {
                normalize_path(path.clone()).to_string_lossy().into_owned()
            })
            .collect::<Vec<_>>()
            .join("\n");
        self.set_text(text);
        self.show_paste(!state.is_empty());
    }

    fn sync_after(
        &mut self,
        store: &ClipboardStore,
        result: anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        self.show_paste(store.has_payload());
        result
    }

    fn finish(
        &mut self,
        store: &ClipboardStore,
        pasted: &ClipboardState,
        summary: crate::CopySummary,
    ) -> anyhow::Result<()> {
        self.sync_after(store, store.settle_paste(pasted, summary))
    }
}

struct SystemOutput;

impl ClipboardOutput for SystemOutput {
    fn set_text(&mut self, text: String) {
        match Clipboard::new() {
            Ok(mut clipboard) => {
                if let Err(error) = clipboard.set_text(text) {
                    log_debug!("system clipboard write skipped: {error}");
                }
            },
            Err(error) => log_debug!("no system clipboard available: {error}"),
        }
    }
    fn show_paste(&mut self, available: bool) {
        platform::sync_paste_visibility(available);
    }
}

/// Begin a paste, taking the single-flight lock.
///
/// Returns the validated sources together with the lock guard and the session
/// id needed to consume the state afterwards. Holding the guard for the whole
/// paste is what stops two quick right-click Pastes from racing into the same
/// destination.
pub fn begin_paste() -> Result<(ClipboardState, PasteLock), PasteRefusal> {
    let store = ClipboardStore::new();

    let Some(lock) = store.try_lock_paste().map_err(|error| {
        log_warn!("could not open the paste lock: {error}");
        PasteRefusal::LockFailed
    })?
    else {
        return Err(PasteRefusal::AlreadyRunning);
    };

    // Load *after* taking the lock so a concurrent copy cannot slip a different
    // session in between the check and the read.
    match store.load() {
        state @ ClipboardState::Copied { .. } => Ok((state, lock)),
        ClipboardState::Empty => Err(PasteRefusal::NothingToPaste),
    }
}

/// Consume the copy state after a paste that fully succeeded.
pub fn finish_paste(
    pasted: &ClipboardState,
    summary: crate::CopySummary,
) -> anyhow::Result<()> {
    let store = ClipboardStore::new();
    SystemOutput.finish(&store, pasted, summary)
}

/// Re-assert menu visibility from the state on disk.
///
/// Called at startup so a stale Paste verb left by a crash, an interrupted
/// upgrade, or a reboot is corrected before the user sees it.
pub fn resync_paste_visibility() {
    ClipboardStore::new().resync_paste_visibility();
}

impl ClipboardStore {
    /// Installations start with Paste hidden. Reapply the saved selection
    /// after repairs as well as after a crash or reboot.
    #[cfg(not(mcopy_store))]
    pub fn prepare_context_menu(&self, exe: &Path) -> anyhow::Result<bool> {
        let changed = platform::install_or_update_context_menu(exe)?;
        self.resync_paste_visibility();
        Ok(changed)
    }

    fn resync_paste_visibility(&self) {
        // Prune stale records first, retaining visibility for locked selections.
        self.load();
        platform::sync_paste_visibility(self.has_payload());
    }
}

/// Whether a copy into `target` could overwrite a selected source.
///
/// Pasting a folder into itself would otherwise walk the copy it is making.
/// Comparison is on canonicalized paths so `..` segments and symlinks cannot be
/// used to slip past the check.
pub fn target_is_inside_sources(target: &Path, sources: &[PathBuf]) -> bool {
    try_target_is_inside_sources(target, sources).unwrap_or(true)
}

/// Resolve the nearest existing directory before creating anything. A missing
/// suffix of normal names cannot contain an already existing source.
pub fn try_target_is_inside_sources(
    target: &Path,
    sources: &[PathBuf],
) -> std::io::Result<bool> {
    check_overlap(target, sources, |_| false)
}

pub fn paste_overlaps_sources(
    target: &Path,
    selection: &ClipboardState,
) -> std::io::Result<bool> {
    check_overlap(target, selection.items(), |path| {
        selection.source_error(path).is_some()
    })
}

fn check_overlap(
    target: &Path,
    sources: &[PathBuf],
    unavailable: impl Fn(&Path) -> bool,
) -> std::io::Result<bool> {
    let mut ancestor = std::path::absolute(target)?;
    let resolved = loop {
        match ancestor.canonicalize() {
            Ok(path) => break path,
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && ancestor.file_name().is_some() =>
            {
                // Do not walk past a dangling link as if it were a missing directory.
                match ancestor.symlink_metadata() {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        ancestor.pop();
                    },
                    _ => return Err(error),
                }
            },
            Err(error) => return Err(error),
        }
    };
    let mut selected = Vec::with_capacity(sources.len());
    let mut outputs = std::collections::HashSet::new();
    for source in sources {
        // A temporarily offline source has no output of its own. Protect
        // its stored absolute location from other selected items.
        if unavailable(source) {
            if resolved.starts_with(source) {
                return Ok(true);
            }
            selected.push(source.clone());
            continue;
        }
        // A single file or symlink is copied as a leaf, never traversed.
        let directory = source.symlink_metadata()?.is_dir();
        if !directory && sources.len() == 1 {
            continue;
        }
        let canonical = canonical_entry(source)?;
        if directory && resolved.starts_with(&canonical) {
            return Ok(true);
        }
        // An exact match gets a new "- Copy" sibling in collect_files.
        let output = match source.file_name() {
            Some(name) => target.join(name),
            None => target.to_path_buf(),
        };
        if let Ok(root) = canonical_entry(&output)
            && root != canonical
        {
            outputs.insert(root);
        }
        selected.push(canonical);
    }
    // A different source may write over a selected file or one of its
    // ancestors. Compare all outputs independently of selection order.
    Ok(selected
        .iter()
        .any(|source| source.ancestors().any(|path| outputs.contains(path))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeOutput {
        text: String,
        visible: bool,
    }

    impl ClipboardOutput for FakeOutput {
        fn set_text(&mut self, text: String) {
            self.text = text;
        }
        fn show_paste(&mut self, available: bool) {
            self.visible = available;
        }
    }

    #[tokio::test]
    async fn finishing_a_transfer_preserves_new_system_text_and_late_items() {
        use crate::{ProgressPhase, collect_files, copy_files_with_progress};
        use std::sync::{Arc, Mutex};

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(ClipboardStore::at(dir.path().join("state")));
        let target = dir.path().join("dst");
        std::fs::create_dir(&target).unwrap();
        let first = dir.path().join("first");
        let late = dir.path().join("late");
        std::fs::write(&first, vec![42; 5 * 1024 * 1024]).unwrap();
        std::fs::write(&late, b"later").unwrap();
        let selection = store.store(std::slice::from_ref(&first)).unwrap();
        let output = Arc::new(Mutex::new(FakeOutput::default()));
        output.lock().unwrap().publish(&selection);
        let callback = {
            let store = store.clone();
            let output = output.clone();
            let late = late.clone();
            move |update: crate::ProgressUpdate| {
                if update.phase != ProgressPhase::Chunk {
                    return;
                }
                let mut output = output.lock().unwrap();
                if output.text == "other app" {
                    return;
                }
                let added = store
                    .append(std::slice::from_ref(&late), SESSION_WINDOW)
                    .unwrap();
                assert_eq!(added.items().len(), 2);
                output.publish(&added);
                output.text = "other app".into();
            }
        };
        let items = collect_files(&first, &target).await.unwrap();
        let summary =
            copy_files_with_progress(items, 1, Some(Box::new(callback)), None)
                .await
                .unwrap();
        let mut output = output.lock().unwrap();
        output.finish(&store, &selection, summary).unwrap();
        assert_eq!(output.text, "other app");
        assert!(output.visible);
        assert_eq!(store.load().items(), &[late]);
        assert!(!target.join("late").exists());
        output.sync_after(&store, store.clear()).unwrap();
        assert!(!output.visible);
        assert_eq!(output.text, "other app");
    }

    #[test]
    fn every_refusal_explains_itself() {
        for refusal in [
            PasteRefusal::NothingToPaste,
            PasteRefusal::AlreadyRunning,
            PasteRefusal::LockFailed,
        ] {
            assert!(!refusal.message().is_empty());
        }
        assert!(
            PasteRefusal::NothingToPaste
                .message()
                .contains("Copy with mcopy"),
            "the message should name the action that fixes it"
        );
    }

    #[test]
    fn resolve_paths_skips_entries_that_do_not_exist() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.txt");
        std::fs::write(&real, b"x").unwrap();
        let missing = dir.path().join("missing.txt");

        let resolved = resolve_paths(&[real.clone(), missing]);
        assert_eq!(resolved.len(), 1);
        assert!(resolved[0].ends_with("real.txt"));
    }

    #[test]
    fn resolve_paths_returns_nothing_for_an_all_missing_selection() {
        let dir = tempfile::tempdir().unwrap();
        assert!(resolve_paths(&[dir.path().join("nope")]).is_empty());
    }

    #[test]
    fn pasting_a_folder_into_itself_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let nested = source.join("nested");
        std::fs::create_dir_all(&nested).unwrap();

        assert!(target_is_inside_sources(
            &nested,
            std::slice::from_ref(&source)
        ));
        assert!(target_is_inside_sources(
            &source,
            std::slice::from_ref(&source)
        ));
    }

    #[test]
    fn output_must_not_overlap_any_other_selected_source() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out");
        let existing = target.join("tree");
        let incoming = dir.path().join("other/tree");
        for folder in [&existing, &incoming] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("a.txt"), b"contents").unwrap();
        }
        // A same-parent copy by itself is safe and gets a new name.
        assert!(
            !try_target_is_inside_sources(
                &target,
                std::slice::from_ref(&existing)
            )
            .unwrap()
        );
        for other in [existing.clone(), existing.join("a.txt")] {
            let mut selection = [incoming.clone(), other];
            assert!(try_target_is_inside_sources(&target, &selection).unwrap());
            selection.reverse();
            assert!(try_target_is_inside_sources(&target, &selection).unwrap());
        }

        let local_file = target.join("a.txt");
        std::fs::write(&local_file, b"original").unwrap();
        let selection = [incoming.join("a.txt"), local_file];
        assert!(try_target_is_inside_sources(&target, &selection).unwrap());
    }

    #[test]
    fn a_sibling_destination_is_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let destination = dir.path().join("destination");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&destination).unwrap();

        assert!(!target_is_inside_sources(&destination, &[source]));
    }

    /// A `..` route back into the source must not defeat the check.
    #[test]
    fn a_traversal_path_into_the_source_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        std::fs::create_dir_all(source.join("inner")).unwrap();

        let sneaky = source.join("inner").join("..").join("inner");
        assert!(target_is_inside_sources(&sneaky, &[source]));
    }
}
