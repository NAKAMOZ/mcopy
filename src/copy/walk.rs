use crate::calculate_concurrency;
use crate::copy::{CopyController, CopyErrorKind};
use crate::util::path::canonical_entry;
use futures::{StreamExt, stream};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use tokio::fs;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyItem {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub kind: CopyItemKind,
    /// Byte size of the source file (`0` for directories, symlinks, and errors).
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyItemKind {
    File,
    Directory,
    Symlink {
        target: PathBuf,
        target_is_dir: bool,
    },
    /// A source directory or entry that could not be read during planning.
    /// Recorded as an item so the copy queue surfaces it as a per-item failure
    /// instead of aborting the whole tree walk.
    Unreadable {
        error_kind: CopyErrorKind,
        message: String,
    },
}

impl CopyItem {
    fn file(src: PathBuf, dst: PathBuf, size: u64) -> Self {
        Self {
            src,
            dst,
            kind: CopyItemKind::File,
            size,
        }
    }

    fn directory(src: PathBuf, dst: PathBuf) -> Self {
        Self {
            src,
            dst,
            kind: CopyItemKind::Directory,
            size: 0,
        }
    }

    fn symlink(
        src: PathBuf,
        dst: PathBuf,
        target: PathBuf,
        target_is_dir: bool,
    ) -> Self {
        Self {
            src,
            dst,
            kind: CopyItemKind::Symlink {
                target,
                target_is_dir,
            },
            size: 0,
        }
    }

    pub fn source_failure(
        src: &Path,
        target: &Path,
        kind: CopyErrorKind,
        message: String,
    ) -> Self {
        Self::unreadable(
            src.to_owned(),
            target.join(src.file_name().unwrap_or_default()),
            kind,
            message,
        )
    }

    pub(super) fn unreadable(
        src: PathBuf,
        dst: PathBuf,
        error_kind: CopyErrorKind,
        message: String,
    ) -> Self {
        Self {
            src,
            dst,
            kind: CopyItemKind::Unreadable {
                error_kind,
                message,
            },
            size: 0,
        }
    }
}

/// Collect filesystem items recursively from a file or directory source.
pub async fn collect_files(
    src_root: &Path,
    dst_root: &Path,
) -> anyhow::Result<Vec<CopyItem>> {
    collect_files_with_control(src_root, dst_root, &CopyController::new()).await
}

/// Stop scheduling reads on cancellation. Drain outstanding filesystem calls
/// and discard any partial plan so it can never be submitted for copying.
pub async fn collect_files_with_control(
    src_root: &Path,
    dst_root: &Path,
    control: &CopyController,
) -> anyhow::Result<Vec<CopyItem>> {
    if control.is_cancelled() {
        return Ok(Vec::new());
    }
    let slot = control.workers.enter(super::workers::Stage::Scan).await;
    let metadata = fs::symlink_metadata(src_root).await?;

    if control.is_cancelled() {
        return Ok(Vec::new());
    }
    let Some(dst_path) =
        root_destination(src_root, dst_root, &metadata, control)
    else {
        return Ok(Vec::new());
    };
    drop(slot);
    collect_at(src_root, dst_path, metadata, control).await
}

fn root_destination(
    src_root: &Path,
    dst_root: &Path,
    metadata: &std::fs::Metadata,
    control: &CopyController,
) -> Option<PathBuf> {
    let mut dst_path = match src_root.file_name() {
        Some(src_name) => dst_root.join(src_name),
        None => dst_root.to_path_buf(),
    };

    // Pasting an item into its own parent directory would otherwise map `dst`
    // right back onto `src` and truncate or overwrite the source in place.
    if is_same_existing_path(src_root, &dst_path) {
        let free = copy_candidates(&dst_path, metadata.is_dir())
            .take_while(|_| !control.is_cancelled())
            .find(|candidate| candidate.symlink_metadata().is_err())?;
        dst_path = free;
    }

    Some(dst_path)
}

pub(super) async fn collect_at(
    src_root: &Path,
    dst_path: PathBuf,
    metadata: std::fs::Metadata,
    control: &CopyController,
) -> anyhow::Result<Vec<CopyItem>> {
    if control.is_cancelled() {
        return Ok(Vec::new());
    }
    if metadata.file_type().is_symlink() {
        let _slot = control.workers.enter(super::workers::Stage::Scan).await;
        let target = fs::read_link(src_root).await?;
        if control.is_cancelled() {
            return Ok(Vec::new());
        }
        let target_is_dir = directory_link(metadata.file_type());

        return Ok(vec![CopyItem::symlink(
            src_root.to_path_buf(),
            dst_path,
            target,
            target_is_dir,
        )]);
    }

    // Copy a single file directly.
    if metadata.is_file() {
        return Ok(vec![CopyItem::file(
            src_root.to_path_buf(),
            dst_path,
            metadata.len(),
        )]);
    }

    // Walk directory contents recursively, reading each tree level with bounded
    // concurrency so deep/wide trees overlap their (latency-bound) reads instead
    // of stat-ing one directory at a time.
    let mut result = vec![CopyItem::directory(
        src_root.to_path_buf(),
        dst_path.clone(),
    )];

    // Preserve the source root name when available.
    // For drive roots such as `D:\`, `file_name()` returns `None`, so we use
    // the target root directly.
    let initial_dst = dst_path;

    // Bound the fan-out to keep open file descriptors in check on huge trees.
    let concurrency = control.workers.limit;
    let mut current_level: Vec<(PathBuf, PathBuf)> =
        vec![(src_root.to_path_buf(), initial_dst)];

    while !current_level.is_empty() && !control.is_cancelled() {
        // Read every directory at this level concurrently.
        let level_results: Vec<DirContents> = stream::iter(current_level)
            .take_while(|_| std::future::ready(!control.is_cancelled()))
            .map(|(src, dst)| read_dir_contents(src, dst, control))
            .buffer_unordered(concurrency)
            .collect()
            .await;

        let mut next_level = Vec::new();
        for contents in level_results {
            if control.is_cancelled() {
                return Ok(Vec::new());
            }
            result.extend(contents.items);
            next_level.extend(contents.subdirs);
        }

        current_level = next_level;
    }

    if control.is_cancelled() {
        result.clear();
    }
    Ok(result)
}

// Windows encodes the link type on the entry itself, including broken
// directory links. Unix uses one symlink operation for both kinds.
#[cfg(windows)]
fn directory_link(kind: std::fs::FileType) -> bool {
    use std::os::windows::fs::FileTypeExt;
    kind.is_symlink_dir()
}

#[cfg(unix)]
fn directory_link(_: std::fs::FileType) -> bool {
    false
}

fn is_same_existing_path(src: &Path, dst: &Path) -> bool {
    let (Ok(canon_src), Ok(canon_dst)) =
        (canonical_entry(src), canonical_entry(dst))
    else {
        return false;
    };
    canon_src == canon_dst
}

/// Build a non-colliding sibling name (`file - Copy.ext`, `file - Copy (2).ext`).
pub fn unique_copy_destination(path: &Path, is_dir: bool) -> PathBuf {
    copy_candidates(path, is_dir)
        .find(|candidate| std::fs::symlink_metadata(candidate).is_err())
        .unwrap_or_else(|| path.to_owned())
}

pub(super) fn copy_candidates(
    path: &Path,
    is_dir: bool,
) -> impl Iterator<Item = PathBuf> + '_ {
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "copy".to_string());

    let (stem, ext) = if is_dir {
        (file_name.as_str(), None)
    } else {
        match (
            path.file_stem().and_then(|s| s.to_str()),
            path.extension().and_then(|e| e.to_str()),
        ) {
            (Some(stem), Some(ext)) if !stem.is_empty() => (stem, Some(ext)),
            _ => (file_name.as_str(), None),
        }
    };

    let stem = stem.to_owned();
    (1usize..).map(move |attempt| {
        let candidate_name = match (attempt, ext) {
            (1, Some(ext)) => format!("{stem} - Copy.{ext}"),
            (1, None) => format!("{stem} - Copy"),
            (n, Some(ext)) => format!("{stem} - Copy ({n}).{ext}"),
            (n, None) => format!("{stem} - Copy ({n})"),
        };
        parent.join(candidate_name)
    })
}

/// Files and subdirectories discovered in a single directory.
struct DirContents {
    items: Vec<CopyItem>,
    subdirs: Vec<(PathBuf, PathBuf)>,
}

/// Read one directory, mapping each entry's source path to its destination.
async fn read_dir_contents(
    src: PathBuf,
    dst: PathBuf,
    control: &CopyController,
) -> DirContents {
    let _slot = control.workers.enter(super::workers::Stage::Scan).await;
    let mut items = Vec::new();
    let mut subdirs = Vec::new();
    if control.is_cancelled() {
        return DirContents { items, subdirs };
    }
    let mut dir = match fs::read_dir(&src).await {
        Ok(dir) => dir,
        Err(error) => {
            items.push(CopyItem::unreadable(
                src,
                dst,
                CopyErrorKind::classify(&error),
                error.to_string(),
            ));
            return DirContents { items, subdirs };
        },
    };

    while !control.is_cancelled() {
        let entry = match dir.next_entry().await {
            Ok(Some(entry)) => entry,
            Ok(None) => break,
            Err(error) => {
                items.push(CopyItem::unreadable(
                    src.clone(),
                    dst.clone(),
                    CopyErrorKind::classify(&error),
                    error.to_string(),
                ));
                break;
            },
        };

        if control.is_cancelled() {
            break;
        }
        if let Some(item) = child(entry, &dst).await {
            if item.kind == CopyItemKind::Directory {
                subdirs.push((item.src.clone(), item.dst.clone()));
            }
            items.push(item);
        }
    }

    DirContents { items, subdirs }
}

/// Create destination directories ahead of time with bounded concurrency.
pub async fn precreate_directories(items: &[CopyItem]) -> anyhow::Result<()> {
    let unique_dirs: HashSet<PathBuf> = items
        .iter()
        .filter(|item| !matches!(item.kind, CopyItemKind::Unreadable { .. }))
        .filter_map(|item| item.dst.parent().map(|p| p.to_path_buf()))
        .collect();

    let concurrency = calculate_concurrency(None);
    let results: Vec<std::io::Result<()>> = stream::iter(unique_dirs)
        .map(|dir| async move { fs::create_dir_all(&dir).await })
        .buffer_unordered(concurrency)
        .collect()
        .await;

    for res in results {
        res?;
    }

    Ok(())
}

fn unreadable(src: PathBuf, dst: PathBuf, error: std::io::Error) -> CopyItem {
    CopyItem::unreadable(
        src,
        dst,
        CopyErrorKind::classify(&error),
        error.to_string(),
    )
}

async fn child(entry: fs::DirEntry, parent: &Path) -> Option<CopyItem> {
    let src = entry.path();
    let dst = parent.join(entry.file_name());
    let ty = match entry.file_type().await {
        Ok(ty) => ty,
        Err(e) => return Some(unreadable(src, dst, e)),
    };
    if ty.is_dir() {
        Some(CopyItem::directory(src, dst))
    } else if ty.is_file() {
        Some(match entry.metadata().await {
            Ok(meta) => CopyItem::file(src, dst, meta.len()),
            Err(e) => unreadable(src, dst, e),
        })
    } else if ty.is_symlink() {
        Some(match fs::read_link(&src).await {
            Ok(target) => {
                CopyItem::symlink(src, dst, target, directory_link(ty))
            },
            Err(e) => unreadable(src, dst, e),
        })
    } else {
        None
    }
}

// A pull-based queue applies backpressure without a background task. Each
// active ancestor retains one cursor. Siblings never accumulate in memory.
struct Frame {
    src: PathBuf,
    dst: PathBuf,
    entries: Option<fs::ReadDir>,
}

pub(super) struct Scanner {
    stack: Vec<Frame>,
    first: Option<CopyItem>,
}

impl Scanner {
    pub(super) async fn new(
        src: &Path,
        target: &Path,
        control: &CopyController,
    ) -> anyhow::Result<Self> {
        let meta = fs::symlink_metadata(src).await?;
        let first =
            if let Some(dst) = root_destination(src, target, &meta, control) {
                if meta.is_dir() {
                    Some(CopyItem::directory(src.to_owned(), dst))
                } else {
                    collect_at(src, dst, meta, control).await?.pop()
                }
            } else {
                None
            };
        Ok(Self {
            stack: Vec::new(),
            first,
        })
    }

    pub(super) async fn next(
        &mut self,
        control: &CopyController,
    ) -> Option<CopyItem> {
        let _slot = control.workers.enter(super::workers::Stage::Scan).await;
        while control.wait_until_resumed().await {
            let item = if let Some(root) = self.first.take() {
                root
            } else {
                let frame = self.stack.last_mut()?;
                if frame.entries.is_none() {
                    match fs::read_dir(&frame.src).await {
                        Ok(dir) => frame.entries = Some(dir),
                        Err(e) => {
                            let f = self.stack.pop().unwrap();
                            return Some(unreadable(f.src, f.dst, e));
                        },
                    }
                }
                match frame.entries.as_mut().unwrap().next_entry().await {
                    Ok(Some(entry)) => match child(entry, &frame.dst).await {
                        Some(i) => i,
                        None => continue,
                    },
                    Ok(None) => {
                        self.stack.pop();
                        continue;
                    },
                    Err(e) => {
                        let f = self.stack.pop().unwrap();
                        return Some(unreadable(f.src, f.dst, e));
                    },
                }
            };
            if item.kind == CopyItemKind::Directory {
                self.stack.push(Frame {
                    src: item.src.clone(),
                    dst: item.dst.clone(),
                    entries: None,
                });
            }
            return Some(item);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancellation_during_read_dir_does_not_queue_children() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_owned();
        for i in 0..128 {
            std::fs::create_dir(root.join(i.to_string())).unwrap();
        }
        let controller = CopyController::new();
        let (contents, ()) = tokio::join!(biased;
            read_dir_contents(root.clone(), root.join("out"), &controller),
            async { controller.cancel() }
        );
        assert!(contents.subdirs.is_empty());
        assert!(contents.items.is_empty());
    }

    #[tokio::test]
    async fn pasting_a_file_into_its_own_folder_renames_instead_of_overwriting()
    {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("notes.txt");
        std::fs::write(&src, b"keep me").unwrap();

        let items = collect_files(&src, dir.path()).await.unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].dst, dir.path().join("notes - Copy.txt"));
        assert_eq!(items[0].size, 7);
    }

    #[tokio::test]
    async fn unique_copy_destination_increments_when_copy_already_exists() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("notes.txt");
        let first_copy = dir.path().join("notes - Copy.txt");
        std::fs::write(&src, b"1").unwrap();
        std::fs::write(&first_copy, b"2").unwrap();

        let items = collect_files(&src, dir.path()).await.unwrap();
        assert_eq!(items[0].dst, dir.path().join("notes - Copy (2).txt"));
    }

    #[tokio::test]
    async fn pasting_a_folder_into_its_parent_uses_copy_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("project.v1");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.txt"), b"hi").unwrap();

        let items = collect_files(&folder, dir.path()).await.unwrap();
        assert_eq!(items[0].dst, dir.path().join("project.v1 - Copy"));
        assert_eq!(
            items[1].dst,
            dir.path().join("project.v1 - Copy").join("a.txt")
        );
    }
}
