mod controller;
mod error;
mod progress;
mod walk;

pub use controller::CopyController;
pub use error::CopyErrorKind;
pub use progress::{ProgressCallback, ProgressPhase, ProgressUpdate};
pub use walk::{CopyItem, CopyItemKind, collect_files, precreate_directories};

use crate::log_warn;

use futures::{StreamExt, stream};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Files at or above this size stream in chunks so Pause and Cancel respond
/// mid-file and the UI receives live byte progress.
const CHUNKED_COPY_THRESHOLD: u64 = 4 * 1024 * 1024;
const COPY_BUFFER_SIZE: usize = 256 * 1024;
/// Emit byte progress at most once per MiB per file so `Notify` does not wake
/// the UI on every read syscall.
const CHUNK_REPORT_INTERVAL: u64 = 1024 * 1024;

enum ItemOutcome {
    /// Bytes not yet reported via [`ProgressPhase::Chunk`].
    Copied(u64),
    Cancelled,
    Failed(CopyErrorKind, String),
}

/// Copy filesystem items while emitting progress callbacks.
pub async fn copy_files_with_progress(
    items: Vec<CopyItem>,
    concurrency: usize,
    callback: Option<ProgressCallback>,
    control: Option<CopyController>,
) -> anyhow::Result<()> {
    let items_processed = Arc::new(AtomicUsize::new(0));
    let control = control.unwrap_or_default();

    stream::iter(items.into_iter().map(|item| {
        let callback = callback.as_ref().map(|cb| cb as &ProgressCallback);
        let items_processed = items_processed.clone();
        let control = control.clone();

        async move {
            if control.is_cancelled() {
                return;
            }

            if !control.wait_until_resumed().await {
                return;
            }

            if control.is_cancelled() {
                return;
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
                    processed_files: items_processed.load(Ordering::Relaxed),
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

            match copy_item(&item, &control, &on_chunk).await {
                ItemOutcome::Copied(bytes) => {
                    let processed =
                        items_processed.fetch_add(1, Ordering::Relaxed) + 1;

                    if let Some(cb) = callback {
                        cb(ProgressUpdate {
                            phase: ProgressPhase::Finished,
                            processed_files: processed,
                            file_name,
                            file_bytes: bytes,
                            error: None,
                        });
                    }
                },
                ItemOutcome::Cancelled => {},
                ItemOutcome::Failed(kind, message) => {
                    log_warn!(
                        "copy failed ({kind:?}): {} -> {} | {message}",
                        item.src.display(),
                        item.dst.display(),
                    );

                    let processed =
                        items_processed.fetch_add(1, Ordering::Relaxed) + 1;
                    if let Some(cb) = callback {
                        cb(ProgressUpdate {
                            phase: ProgressPhase::Failed,
                            processed_files: processed,
                            file_name,
                            file_bytes: 0,
                            error: Some(kind),
                        });
                    }
                },
            }
        }
    }))
    .buffer_unordered(concurrency)
    .for_each(|_| async {})
    .await;

    Ok(())
}

async fn copy_item(
    item: &CopyItem,
    control: &CopyController,
    on_chunk: &dyn Fn(u64),
) -> ItemOutcome {
    match &item.kind {
        CopyItemKind::File => {
            if item.size >= CHUNKED_COPY_THRESHOLD {
                copy_file_chunked(item, control, on_chunk).await
            } else {
                match fs::copy(&item.src, &item.dst).await {
                    Ok(bytes) => {
                        preserve_mtime(&item.src, &item.dst);
                        ItemOutcome::Copied(bytes)
                    },
                    Err(e) => ItemOutcome::Failed(
                        CopyErrorKind::classify(&e),
                        e.to_string(),
                    ),
                }
            }
        },
        CopyItemKind::Directory => match fs::create_dir_all(&item.dst).await {
            Ok(()) => ItemOutcome::Copied(0),
            Err(e) => {
                ItemOutcome::Failed(CopyErrorKind::classify(&e), e.to_string())
            },
        },
        CopyItemKind::Symlink {
            target,
            target_is_dir,
        } => {
            if let Err(e) = remove_existing_file_or_symlink(&item.dst).await {
                return ItemOutcome::Failed(
                    CopyErrorKind::from_anyhow(&e),
                    e.to_string(),
                );
            }
            match create_symlink(target, &item.dst, *target_is_dir).await {
                Ok(()) => ItemOutcome::Copied(0),
                Err(e) => ItemOutcome::Failed(
                    CopyErrorKind::from_anyhow(&e),
                    e.to_string(),
                ),
            }
        },
        CopyItemKind::Unreadable {
            error_kind,
            message,
        } => ItemOutcome::Failed(*error_kind, message.clone()),
    }
}

async fn copy_file_chunked(
    item: &CopyItem,
    control: &CopyController,
    on_chunk: &dyn Fn(u64),
) -> ItemOutcome {
    let mut src = match fs::File::open(&item.src).await {
        Ok(file) => file,
        Err(e) => {
            return ItemOutcome::Failed(
                CopyErrorKind::classify(&e),
                e.to_string(),
            );
        },
    };

    let src_meta = src.metadata().await.ok();

    let mut dst = match fs::File::create(&item.dst).await {
        Ok(file) => file,
        Err(e) => {
            return ItemOutcome::Failed(
                CopyErrorKind::classify(&e),
                e.to_string(),
            );
        },
    };

    let mut buf = vec![0u8; COPY_BUFFER_SIZE];
    let mut pending_report: u64 = 0;

    loop {
        if control.is_cancelled() || !control.wait_until_resumed().await {
            drop(dst);
            let _ = fs::remove_file(&item.dst).await;
            return ItemOutcome::Cancelled;
        }

        let read = match src.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                drop(dst);
                let _ = fs::remove_file(&item.dst).await;
                return ItemOutcome::Failed(
                    CopyErrorKind::classify(&e),
                    e.to_string(),
                );
            },
        };

        if let Err(e) = dst.write_all(&buf[..read]).await {
            drop(dst);
            let _ = fs::remove_file(&item.dst).await;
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
        let _ = fs::remove_file(&item.dst).await;
        return ItemOutcome::Failed(CopyErrorKind::classify(&e), e.to_string());
    }

    drop(dst);

    if let Some(meta) = src_meta {
        let _ = fs::set_permissions(&item.dst, meta.permissions()).await;
        if let Ok(modified) = meta.modified() {
            set_file_modified(&item.dst, modified);
        }
    }

    // Return any leftover bytes not yet emitted via `on_chunk`.
    ItemOutcome::Copied(pending_report)
}

fn preserve_mtime(src: &Path, dst: &Path) {
    if let Ok(meta) = std::fs::metadata(src)
        && let Ok(modified) = meta.modified()
    {
        set_file_modified(dst, modified);
    }
}

fn set_file_modified(path: &Path, modified: std::time::SystemTime) {
    #[cfg(unix)]
    let opened = std::fs::File::open(path);
    #[cfg(not(unix))]
    let opened = std::fs::OpenOptions::new().write(true).open(path);

    if let Ok(file) = opened {
        let _ = file.set_modified(modified);
    }
}

async fn remove_existing_file_or_symlink(
    path: &std::path::Path,
) -> anyhow::Result<()> {
    let Ok(metadata) = fs::symlink_metadata(path).await else {
        return Ok(());
    };

    if metadata.file_type().is_symlink() || metadata.is_file() {
        fs::remove_file(path).await?;
    }

    Ok(())
}

#[cfg(unix)]
async fn create_symlink(
    target: &std::path::Path,
    link: &std::path::Path,
    _target_is_dir: bool,
) -> anyhow::Result<()> {
    Ok(tokio::fs::symlink(target, link).await?)
}

#[cfg(windows)]
async fn create_symlink(
    target: &std::path::Path,
    link: &std::path::Path,
    target_is_dir: bool,
) -> anyhow::Result<()> {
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
}
