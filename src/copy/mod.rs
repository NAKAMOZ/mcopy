mod conflict;
mod controller;
mod directories;
mod error;
mod progress;
pub mod recovery;
mod retry;
mod space;
mod verified;
mod walk;
mod workers;
pub use workers::Peaks;

pub use conflict::{
    ConflictAction, ConflictDecision, ConflictInfo, ConflictPolicy,
    ConflictReceiver, ConflictRequest, ConflictResolver,
};
pub use controller::CopyController;
pub use error::CopyErrorKind;
pub use progress::{ProgressCallback, ProgressPhase, ProgressUpdate};
pub use retry::CopyFailure;
pub use walk::{
    CopyItem, CopyItemKind, collect_files, collect_files_with_control,
    precreate_directories, unique_copy_destination,
};

use crate::log_warn;

use futures::{StreamExt, stream};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Files at or above this size stream in chunks so Pause and Cancel respond
/// mid-file and the UI receives live byte progress.
const CHUNKED_COPY_THRESHOLD: u64 = 4 * 1024 * 1024;
const COPY_BUFFER_SIZE: usize = 256 * 1024;
/// Emit byte progress at most once per MiB per file so `Notify` does not wake
/// the UI on every read syscall.
const CHUNK_REPORT_INTERVAL: u64 = 1024 * 1024;

/// Final counts include directories and are available without a progress callback.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CopySummary {
    pub copied: usize,
    pub skipped: usize,
    pub failed: usize,
    pub failures: Vec<CopyFailure>,
    pub cancelled: usize,
    /// A cancel may arrive while the last non-interruptible write is finishing.
    pub was_cancelled: bool,
}

impl CopySummary {
    pub fn cancelled(total: usize) -> Self {
        Self {
            was_cancelled: true,
            cancelled: total,
            ..Self::default()
        }
    }

    pub fn succeeded(&self) -> bool {
        self.failed == 0 && self.cancelled == 0 && !self.was_cancelled
    }

    pub fn ensure_success(&self) -> anyhow::Result<()> {
        if !self.succeeded() {
            let status = if self.was_cancelled {
                "Copy cancelled"
            } else {
                "Copy incomplete"
            };
            anyhow::bail!(
                "{status}: {} copied, {} skipped, {} failed, {} cancelled{}",
                self.copied,
                self.skipped,
                self.failed,
                self.cancelled,
                self.failures
                    .iter()
                    .map(|f| format!("\n{f}"))
                    .collect::<String>()
            );
        }
        Ok(())
    }
}

enum ItemOutcome {
    /// Bytes not yet reported via [`ProgressPhase::Chunk`].
    Copied(u64),
    Skipped,
    Cancelled,
    Failed(CopyErrorKind, String),
}

/// Copy filesystem items while emitting progress callbacks.
pub async fn copy_files_with_progress(
    items: Vec<CopyItem>,
    concurrency: usize,
    callback: Option<ProgressCallback>,
    control: Option<CopyController>,
) -> anyhow::Result<CopySummary> {
    copy_files_with_options(
        items,
        concurrency,
        callback,
        control,
        ConflictResolver::default(),
    )
    .await
}

/// Copy filesystem items with explicit conflict resolution.
pub async fn copy_files_with_options(
    items: Vec<CopyItem>,
    concurrency: usize,
    callback: Option<ProgressCallback>,
    control: Option<CopyController>,
    conflict: ConflictResolver,
) -> anyhow::Result<CopySummary> {
    let mut batch = Batch::default();
    batch
        .run(
            items,
            concurrency,
            callback.as_ref(),
            &control.unwrap_or_default(),
            &conflict,
        )
        .await
}

/// Copy one validated source with at most 128 queued entries. The caller
/// must reject destinations inside the source before beginning the walk.
pub async fn copy_streaming(
    src: &Path,
    target: &Path,
    concurrency: usize,
    callback: Option<ProgressCallback>,
    control: CopyController,
    conflict: ConflictResolver,
) -> anyhow::Result<CopySummary> {
    const WINDOW: usize = 128;
    if crate::clipboard::try_target_is_inside_sources(
        target,
        &[src.to_owned()],
    )? {
        anyhow::bail!("The destination overlaps a selected source.");
    }
    let mut summary = CopySummary::default();
    if !control.wait_until_resumed().await {
        return Ok(CopySummary::cancelled(1));
    }
    let mut scanner = walk::Scanner::new(src, target, &control).await?;
    let mut batch = Batch::default();
    loop {
        let mut items = Vec::with_capacity(WINDOW);
        while items.len() < WINDOW {
            let Some(item) = scanner.next(&control).await else {
                break;
            };
            items.push(item);
        }
        if control.is_cancelled() {
            summary.was_cancelled = true;
            summary.cancelled += items.len();
            break;
        }
        if items.is_empty() {
            break;
        }
        let result = batch
            .run(items, concurrency, callback.as_ref(), &control, &conflict)
            .await?;
        summary.copied += result.copied;
        summary.skipped += result.skipped;
        summary.failed += result.failed;
        summary.failures.extend(result.failures);
        summary.cancelled += result.cancelled;
        summary.was_cancelled = result.was_cancelled;
        if summary.was_cancelled {
            break;
        }
    }
    Ok(summary)
}

#[derive(Default)]
struct Batch {
    plan: directories::DirectoryPlan,
    processed: AtomicUsize,
    tuning: workers::Tuning,
}
impl Batch {
    async fn run(
        &mut self,
        mut items: Vec<CopyItem>,
        concurrency: usize,
        callback: Option<&ProgressCallback>,
        control: &CopyController,
        conflict: &ConflictResolver,
    ) -> anyhow::Result<CopySummary> {
        let mut summary = CopySummary::default();
        let items_processed = &self.processed;

        if control.is_cancelled() {
            return Ok(CopySummary::cancelled(items.len()));
        }
        let plan = std::mem::take(&mut self.plan)
            .prepare(&items, concurrency, control, conflict)
            .await;
        if control.is_cancelled() {
            return Ok(plan.cancelled_summary(&mut items));
        }
        let planning = control.clone();
        let policy = conflict.policy();
        let (plan, work) = tokio::task::spawn_blocking(move || {
            let work = space::prepare(
                items,
                &plan,
                policy,
                &planning,
                space::available,
            );
            (plan, work)
        })
        .await?;
        self.plan = plan;
        let adaptive = control.workers.adaptive
            && work
                .iter()
                .all(|(i, b)| b.is_none() && i.size < CHUNKED_COPY_THRESHOLD);
        let mut tasks = work.into_iter().map(|(mut item, blocked)| {
            let control = control.clone();
            let conflict = conflict.clone();

            async move {
                // Preparation already settled every directory and any blocked
                // descendants. A later cancel only stops work still pending.
                let pending = blocked.is_none()
                    && !matches!(item.kind, CopyItemKind::Directory);
                if matches!(blocked, Some(ItemOutcome::Cancelled))
                    || (pending && !control.wait_until_resumed().await)
                {
                    return None;
                }

                // Capture the file name early so failures can still update the UI.
                let file_name = item
                    .src
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("unknown")
                    .to_string();

                if let Some(cb) = callback {
                    cb(ProgressUpdate {
                        phase: ProgressPhase::Started,
                        processed_files: items_processed
                            .load(Ordering::Relaxed),
                        file_name: file_name.clone(),
                        file_bytes: 0,
                        error: None,
                    });
                }

                let on_chunk = |delta: u64| {
                    if let Some(cb) = callback {
                        cb(ProgressUpdate {
                            phase: ProgressPhase::Chunk,
                            processed_files: items_processed
                                .load(Ordering::Relaxed),
                            file_name: file_name.clone(),
                            file_bytes: delta,
                            error: None,
                        });
                    }
                };

                let outcome = match blocked {
                    Some(outcome) => outcome,
                    None => {
                        let _slot =
                            control.workers.enter(workers::Stage::Copy).await;
                        copy_item(&mut item, &control, &conflict, &on_chunk)
                            .await
                    },
                };
                let mut failure = None;
                let (phase, file_bytes, error) = match outcome {
                    ItemOutcome::Copied(bytes) => {
                        (ProgressPhase::Finished, bytes, None)
                    },
                    ItemOutcome::Skipped => {
                        (ProgressPhase::Skipped, item.size, None)
                    },
                    ItemOutcome::Cancelled => return None,
                    ItemOutcome::Failed(kind, message) => {
                        log_warn!(
                            "copy failed ({kind:?}): {} -> {} | {message}",
                            item.src.display(),
                            item.dst.display(),
                        );

                        failure = Some(CopyFailure::new(item, kind, message));
                        (ProgressPhase::Failed, 0, Some(kind))
                    },
                };
                let processed_files =
                    items_processed.fetch_add(1, Ordering::Relaxed) + 1;
                if let Some(cb) = callback {
                    cb(ProgressUpdate {
                        phase,
                        processed_files,
                        file_name,
                        file_bytes,
                        error,
                    });
                }
                Some((phase, failure))
            }
        });
        while tasks.len() > 0 {
            let width = if adaptive {
                self.tuning.width(concurrency.max(1))
            } else {
                concurrency.max(1)
            };
            let count = if adaptive {
                tasks.len().min(128)
            } else {
                tasks.len()
            };
            let start = std::time::Instant::now();
            let before = summary.copied;
            stream::iter(tasks.by_ref().take(count))
                .buffer_unordered(width)
                .for_each(|phase| {
                    match phase {
                        Some((ProgressPhase::Finished, _)) => {
                            summary.copied += 1
                        },
                        Some((ProgressPhase::Skipped, _)) => {
                            summary.skipped += 1
                        },
                        Some((ProgressPhase::Failed, Some(failure))) => {
                            summary.failed += 1;
                            summary.failures.push(failure);
                        },
                        None => summary.cancelled += 1,
                        _ => unreachable!(
                            "only terminal phases reach the summary"
                        ),
                    }
                    std::future::ready(())
                })
                .await;

            if adaptive && count == 128 && summary.copied - before == count {
                self.tuning.observe(width, start.elapsed());
            }
        }
        summary.was_cancelled = control.is_cancelled();
        Ok(summary)
    }
}

async fn copy_item(
    item: &mut CopyItem,
    control: &CopyController,
    conflict: &ConflictResolver,
    on_chunk: &(dyn Fn(u64) + Sync),
) -> ItemOutcome {
    match &item.kind {
        CopyItemKind::Directory => ItemOutcome::Copied(0),
        CopyItemKind::Unreadable {
            error_kind,
            message,
        } => ItemOutcome::Failed(*error_kind, message.clone()),
        _ => copy_leaf(item, control, conflict, on_chunk)
            .await
            .unwrap_or_else(failed),
    }
}

fn failed(e: std::io::Error) -> ItemOutcome {
    ItemOutcome::Failed(CopyErrorKind::classify(&e), e.to_string())
}

// Reserve new paths exclusively. Two workers may have the same basename or
// choose the same " - Copy" sibling before either has begun writing.
async fn copy_leaf(
    item: &mut CopyItem,
    control: &CopyController,
    conflict: &ConflictResolver,
    on_chunk: &(dyn Fn(u64) + Sync),
) -> std::io::Result<ItemOutcome> {
    use std::io::ErrorKind;
    let original = item.dst.clone();
    let mut rename = false;
    loop {
        let dst = &item.dst;
        let existing = match fs::symlink_metadata(dst).await {
            Ok(meta) => Some(meta),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        if let Some(meta) = existing.filter(|_| !rename) {
            let type_mismatch = meta.is_dir();
            let action = tokio::select! {
                _ = control.cancelled() => return Ok(ItemOutcome::Cancelled),
                decision = conflict.resolve_for(&item.src, dst, type_mismatch) => decision,
            };
            if !control.wait_until_resumed().await {
                return Ok(ItemOutcome::Cancelled);
            }
            match action {
                ConflictAction::Skip => return Ok(ItemOutcome::Skipped),
                ConflictAction::Rename => rename = true,
                ConflictAction::Overwrite if type_mismatch => {
                    return Err(std::io::Error::new(
                        ErrorKind::AlreadyExists,
                        "Cannot replace a folder with a file. Choose Skip or Keep Both.",
                    ));
                },
                ConflictAction::Overwrite => {
                    if conflict.policy() == ConflictPolicy::Ask
                        && let Some(failure) =
                            space::check_one(item, control).await
                    {
                        return Ok(failure);
                    }
                    if control.verify && matches!(item.kind, CopyItemKind::File)
                    {
                        return verified::copy(item, control, on_chunk, true)
                            .await;
                    }
                    // A failed or cancelled transfer must leave the old file
                    // intact. Rename replaces a link without following it.
                    let staging = tempfile::tempdir_in(
                        dst.parent().unwrap_or(Path::new(".")),
                    )?;
                    let path = staging.path().join("replacement");
                    let outcome =
                        write_new(item, &path, control, on_chunk).await?;
                    if control.is_cancelled() {
                        return Ok(ItemOutcome::Cancelled);
                    }
                    if matches!(outcome, ItemOutcome::Copied(_)) {
                        fs::rename(&path, dst).await?;
                    }
                    return Ok(outcome);
                },
            }
        }
        if rename {
            item.dst = unique_copy_destination(&original, false);
            if conflict.policy() == ConflictPolicy::Ask
                && let Some(failure) = space::check_one(item, control).await
            {
                return Ok(failure);
            }
        }
        if control.is_cancelled() {
            return Ok(ItemOutcome::Cancelled);
        }
        let result =
            if control.verify && matches!(item.kind, CopyItemKind::File) {
                verified::copy(item, control, on_chunk, false).await
            } else {
                write_new(item, &item.dst, control, on_chunk).await
            };
        match result {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            result => return result,
        }
    }
}

async fn write_new(
    item: &CopyItem,
    dst_path: &Path,
    control: &CopyController,
    on_chunk: &(dyn Fn(u64) + Sync),
) -> std::io::Result<ItemOutcome> {
    if let CopyItemKind::Symlink {
        target,
        target_is_dir,
    } = &item.kind
    {
        create_symlink(target, dst_path, *target_is_dir).await?;
        return Ok(ItemOutcome::Copied(0));
    }
    if item.size < CHUNKED_COPY_THRESHOLD {
        // One blocking task for a small file, including metadata and cleanup.
        let src = item.src.clone();
        let dst = dst_path.to_owned();
        let workers = control.workers.clone();
        return tokio::task::spawn_blocking(move || {
            let mut input = std::fs::File::open(src)?;
            let _input = workers.opened();
            let mut output = std::fs::File::create_new(&dst)?;
            let _output = workers.opened();
            match std::io::copy(&mut input, &mut output) {
                Ok(bytes) => {
                    preserve_metadata(&output, input.metadata(), &dst);
                    Ok(ItemOutcome::Copied(bytes))
                },
                Err(error) => {
                    drop(output);
                    let _ = std::fs::remove_file(dst);
                    Ok(failed(error))
                },
            }
        })
        .await?;
    }
    let mut src = fs::File::open(&item.src).await?;
    let _input = control.workers.opened();
    let src_meta = src.metadata().await;
    let dst = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst_path)
        .await?;
    let _output = control.workers.opened();
    Ok(
        copy_file_chunked(&mut src, dst, src_meta, dst_path, control, on_chunk)
            .await,
    )
}

async fn copy_file_chunked(
    src: &mut fs::File,
    mut dst: fs::File,
    src_meta: std::io::Result<std::fs::Metadata>,
    dst_path: &Path,
    control: &CopyController,
    on_chunk: &(dyn Fn(u64) + Sync),
) -> ItemOutcome {
    let mut buf = vec![0u8; COPY_BUFFER_SIZE];
    let mut pending_report: u64 = 0;

    loop {
        if control.is_cancelled() || !control.wait_until_resumed().await {
            drop(dst);
            let _ = fs::remove_file(dst_path).await;
            return ItemOutcome::Cancelled;
        }

        let read = match src.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                drop(dst);
                let _ = fs::remove_file(dst_path).await;
                return ItemOutcome::Failed(
                    CopyErrorKind::classify(&e),
                    e.to_string(),
                );
            },
        };

        let written = dst.write_all(&buf[..read]).await;
        #[cfg(test)]
        let written = if control.simulate_disk_full {
            Err(std::io::ErrorKind::StorageFull.into())
        } else {
            written
        };
        if let Err(e) = written {
            drop(dst);
            let _ = fs::remove_file(dst_path).await;
            return ItemOutcome::Failed(
                CopyErrorKind::classify(&e),
                e.to_string(),
            );
        }

        pending_report += read as u64;
        if pending_report >= CHUNK_REPORT_INTERVAL {
            on_chunk(pending_report);
            pending_report = 0;
        }
    }

    if let Err(e) = dst.flush().await {
        drop(dst);
        let _ = fs::remove_file(dst_path).await;
        return ItemOutcome::Failed(CopyErrorKind::classify(&e), e.to_string());
    }

    let output = dst.into_std().await;
    let path = dst_path.to_owned();
    if let Err(error) = tokio::task::spawn_blocking(move || {
        preserve_metadata(&output, src_meta, &path);
    })
    .await
    {
        return failed(error.into());
    }

    // Return any leftover bytes not yet emitted via `on_chunk`.
    ItemOutcome::Copied(pending_report)
}

/// Keep the writable handle until both operations finish. Reopening the path
/// after setting read-only permissions can fail even for the creating user.
fn preserve_metadata(
    output: &std::fs::File,
    metadata: std::io::Result<std::fs::Metadata>,
    path: &Path,
) {
    let meta = match metadata {
        Ok(meta) => meta,
        Err(error) => {
            log_warn!(
                "could not read source metadata for {}: {error}",
                path.display()
            );
            return;
        },
    };
    if let Err(error) =
        meta.modified().and_then(|time| output.set_modified(time))
    {
        log_warn!(
            "could not preserve modification time for {}: {error}",
            path.display()
        );
    }
    if let Err(error) = output.set_permissions(meta.permissions()) {
        log_warn!(
            "could not preserve permissions for {}: {error}",
            path.display()
        );
    }
}

#[cfg(unix)]
async fn create_symlink(
    target: &std::path::Path,
    link: &std::path::Path,
    _target_is_dir: bool,
) -> std::io::Result<()> {
    tokio::fs::symlink(target, link).await
}

#[cfg(windows)]
async fn create_symlink(
    target: &std::path::Path,
    link: &std::path::Path,
    target_is_dir: bool,
) -> std::io::Result<()> {
    if target_is_dir {
        tokio::fs::symlink_dir(target, link).await?;
    } else {
        tokio::fs::symlink_file(target, link).await?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[cfg(windows)]
    #[tokio::test]
    async fn readonly_files_keep_contents_and_mtime_across_the_chunk_threshold()
    {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("out");
        std::fs::create_dir(&output).unwrap();
        let past = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        for size in [
            1024,
            CHUNKED_COPY_THRESHOLD - 1,
            CHUNKED_COPY_THRESHOLD,
            CHUNKED_COPY_THRESHOLD + 1,
        ] {
            let name = format!("file-{size}.bin");
            let source = dir.path().join(&name);
            let destination = output.join(&name);
            let data = vec![0x5a; size as usize];
            std::fs::write(&source, &data).unwrap();
            let original = source.metadata().unwrap().permissions();
            let mut readonly = original.clone();
            readonly.set_readonly(true);
            let file =
                std::fs::File::options().write(true).open(&source).unwrap();
            file.set_modified(past).unwrap();
            file.set_permissions(readonly).unwrap();
            drop(file);

            let items = collect_files(&source, &output).await.unwrap();
            let summary = copy_files_with_progress(items, 1, None, None)
                .await
                .unwrap();
            assert!(summary.succeeded());
            let meta = destination.metadata().unwrap();
            std::fs::set_permissions(&source, original.clone()).unwrap();
            std::fs::set_permissions(&destination, original).unwrap();
            assert!(meta.permissions().readonly(), "size {size}");
            assert_eq!(meta.modified().unwrap(), past, "size {size}");
            assert_eq!(std::fs::read(destination).unwrap(), data);
        }
    }

    #[tokio::test]
    async fn copy_preserves_modification_time() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.txt");
        let dst = dir.path().join("dst.txt");
        std::fs::write(&src, b"timestamped").unwrap();

        let past = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        std::fs::File::options()
            .write(true)
            .open(&src)
            .unwrap()
            .set_modified(past)
            .unwrap();

        let item = CopyItem {
            src: src.clone(),
            dst: dst.clone(),
            kind: CopyItemKind::File,
            size: 11,
        };
        copy_files_with_progress(vec![item], 1, None, None)
            .await
            .unwrap();

        let copied_mtime = std::fs::metadata(&dst).unwrap().modified().unwrap();
        let delta = copied_mtime
            .duration_since(past)
            .or_else(|_| past.duration_since(copied_mtime))
            .unwrap();
        assert!(delta < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn copy_controller_pause_and_resume_gates_work() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.txt");
        let dst = dir.path().join("dst.txt");
        std::fs::write(&src, b"data").unwrap();

        let controller = CopyController::new();
        controller.pause();

        let item = CopyItem {
            src,
            dst: dst.clone(),
            kind: CopyItemKind::File,
            size: 4,
        };

        let ctrl_clone = controller.clone();
        let handle = tokio::spawn(async move {
            copy_files_with_progress(vec![item], 1, None, Some(ctrl_clone))
                .await
        });

        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(!dst.exists(), "copy must not run while paused");

        controller.resume();
        handle.await.unwrap().unwrap();
        assert!(dst.exists(), "copy must complete after resume");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn copy_reproduces_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target.txt");
        let link = dir.path().join("link.txt");
        let dst_dir = dir.path().join("out");
        std::fs::write(&target, b"hello").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        std::fs::create_dir_all(&dst_dir).unwrap();

        let items = collect_files(&link, &dst_dir).await.unwrap();
        copy_files_with_progress(items, 1, None, None)
            .await
            .unwrap();

        let copied_link = dst_dir.join("link.txt");
        let meta = std::fs::symlink_metadata(&copied_link).unwrap();
        assert!(meta.file_type().is_symlink());
        assert_eq!(std::fs::read_link(&copied_link).unwrap(), target);
    }

    #[tokio::test]
    async fn concurrent_renames_keep_every_source() {
        let dir = tempfile::tempdir().unwrap();
        let dst = dir.path().join("out");
        std::fs::create_dir(&dst).unwrap();
        let mut items = Vec::new();
        for i in 0..8u8 {
            let src = dir.path().join(i.to_string()).join("same.txt");
            std::fs::create_dir(src.parent().unwrap()).unwrap();
            std::fs::write(&src, [i]).unwrap();
            items.extend(collect_files(&src, &dst).await.unwrap());
        }
        copy_files_with_options(
            items,
            8,
            None,
            None,
            ConflictResolver::new(ConflictPolicy::Rename),
        )
        .await
        .unwrap();
        let mut contents: Vec<_> = std::fs::read_dir(&dst)
            .unwrap()
            .map(|entry| std::fs::read(entry.unwrap().path()).unwrap()[0])
            .collect();
        contents.sort_unstable();
        assert_eq!(contents, (0..8).collect::<Vec<_>>());
    }

    #[tokio::test]
    async fn cancel_while_prompting_unblocks_workers_without_a_decision() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("input");
        let dst = dir.path().join("out");
        std::fs::create_dir(&dst).unwrap();
        std::fs::write(&src, b"new").unwrap();
        std::fs::write(dst.join("input"), b"old").unwrap();
        let items = collect_files(&src, &dst).await.unwrap();
        let controller = CopyController::new();
        let (resolver, mut rx) = ConflictResolver::interactive();
        let task = tokio::spawn(copy_files_with_options(
            items,
            1,
            None,
            Some(controller.clone()),
            resolver,
        ));
        let request = rx.recv().await.unwrap();
        controller.cancel();
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(request.responder.is_closed());
        assert_eq!(std::fs::read(dst.join("input")).unwrap(), b"old");
    }

    #[tokio::test]
    async fn cancelled_chunked_overwrite_preserves_previous_file() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("input");
        let dst = dir.path().join("out");
        std::fs::create_dir(&dst).unwrap();
        std::fs::File::create(&src)
            .unwrap()
            .set_len(CHUNKED_COPY_THRESHOLD)
            .unwrap();
        std::fs::write(dst.join("input"), b"old").unwrap();
        let items = collect_files(&src, &dst).await.unwrap();
        let controller = CopyController::new();
        let cancel = controller.clone();
        let callback = Box::new(move |update: ProgressUpdate| {
            if update.phase == ProgressPhase::Chunk {
                cancel.cancel();
            }
        });
        copy_files_with_progress(
            items,
            1,
            Some(callback),
            Some(controller.clone()),
        )
        .await
        .unwrap();
        assert!(controller.is_cancelled());
        assert_eq!(std::fs::read(dst.join("input")).unwrap(), b"old");
        assert_eq!(std::fs::read_dir(dst).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn conflict_skip_and_rename_policies_preserve_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src").join("doc.txt");
        let dst_dir = dir.path().join("dst");
        let existing = dst_dir.join("doc.txt");
        std::fs::create_dir_all(src.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&dst_dir).unwrap();
        std::fs::write(&src, b"new-content").unwrap();
        std::fs::write(&existing, b"original").unwrap();

        let items = collect_files(&src, &dst_dir).await.unwrap();
        copy_files_with_options(
            items.clone(),
            1,
            None,
            None,
            ConflictResolver::new(ConflictPolicy::Skip),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&existing).unwrap(), b"original");

        copy_files_with_options(
            items,
            1,
            None,
            None,
            ConflictResolver::new(ConflictPolicy::Rename),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&existing).unwrap(), b"original");
        assert_eq!(
            std::fs::read(dst_dir.join("doc - Copy.txt")).unwrap(),
            b"new-content"
        );
    }
}
