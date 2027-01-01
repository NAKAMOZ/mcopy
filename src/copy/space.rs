//! Admission check for regular files. Directory conflict routing has already
//! run, so a blocked subtree consumes no space and a rename uses its real volume.
use super::{
    ConflictPolicy, CopyController, CopyErrorKind, CopyItem, CopyItemKind,
    ItemOutcome, directories::DirectoryPlan,
};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
};

#[cfg(windows)]
type Volume = PathBuf;
#[cfg(unix)]
type Volume = u64;

#[cfg(unix)]
pub(super) fn available(dir: &Path) -> io::Result<(Volume, u64)> {
    use std::os::unix::fs::MetadataExt;
    let stats = rustix::fs::statvfs(dir)?;
    Ok((
        dir.metadata()?.dev(),
        stats.f_bavail.saturating_mul(stats.f_frsize),
    ))
}

#[cfg(windows)]
pub(super) fn available(dir: &Path) -> io::Result<(Volume, u64)> {
    use std::{
        ffi::OsString,
        os::windows::ffi::{OsStrExt, OsStringExt},
    };
    use windows_sys::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetVolumePathNameW,
    };
    let absolute = std::path::absolute(dir)?;
    let path: Vec<_> = absolute.as_os_str().encode_wide().chain([0]).collect();
    let mut root = vec![0u16; path.len().max(260) + 2];
    let mut bytes = 0;
    // SAFETY: path is NUL-terminated. Both writable buffers live through the
    // calls. Query the user's quota at the destination, not raw disk capacity.
    unsafe {
        if GetVolumePathNameW(
            path.as_ptr(),
            root.as_mut_ptr(),
            root.len() as u32,
        ) == 0
            || GetDiskFreeSpaceExW(
                path.as_ptr(),
                &mut bytes,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    let end = root.iter().position(|v| *v == 0).unwrap_or(root.len());
    Ok((PathBuf::from(OsString::from_wide(&root[..end])), bytes))
}

pub(super) fn notice(control: &CopyController, text: &str) {
    crate::log_warn!("{text}");
    if let Some(report) = &control.space_notice {
        report(crate::i18n::t(text).to_owned());
    }
}

pub(super) const UNKNOWN: &str =
    "Free space unavailable. Copying until the drive reports a problem.";

#[derive(Default)]
struct Budget {
    required: u64,
    available: u64,
}

impl Budget {
    fn shortage(&self) -> Option<ItemOutcome> {
        (self.required > self.available).then(|| ItemOutcome::Failed(
            CopyErrorKind::NoSpace,
            crate::tf!("Not enough free space. Estimated {} bytes needed, {} available.", "Yeterli boş alan yok. Tahmini gereken alan {} bayt, kullanılabilir alan {} bayt.", self.required,self.available)
        ))
    }
}

pub(super) fn prepare(
    items: Vec<CopyItem>,
    plan: &DirectoryPlan,
    policy: ConflictPolicy,
    control: &CopyController,
    probe: impl Fn(&Path) -> io::Result<(Volume, u64)>,
) -> Vec<(CopyItem, Option<ItemOutcome>)> {
    let mut directories: HashMap<PathBuf, Option<Volume>> = HashMap::new();
    let mut volumes = HashMap::<Volume, Budget>::new();
    let mut work = Vec::with_capacity(items.len());
    let mut incomplete = false;
    let mut unknown = false;
    for mut item in items {
        let mut blocked = plan
            .route(&mut item.dst, matches!(item.kind, CopyItemKind::Directory));
        if control.is_cancelled()
            && !matches!(item.kind, CopyItemKind::Directory)
        {
            blocked = blocked.or(Some(ItemOutcome::Cancelled));
        }
        let mut counted = false;
        if blocked.is_none()
            && matches!(item.kind, CopyItemKind::File)
            && item.size > 0
        {
            let existing = item.dst.symlink_metadata().ok();
            if existing.is_some() && policy == ConflictPolicy::Skip {
                blocked = Some(ItemOutcome::Skipped);
            } else if existing.is_some() && policy == ConflictPolicy::Ask {
                incomplete = true;
            } else if !(policy == ConflictPolicy::Overwrite
                && existing.is_some_and(|m| m.is_dir()))
            {
                let parent = item.dst.parent().unwrap_or(Path::new("."));
                let volume = directories
                    .entry(parent.to_owned())
                    .or_insert_with(|| match probe(parent) {
                        Ok((key, bytes)) => {
                            volumes
                                .entry(key.to_owned())
                                .and_modify(|v| {
                                    v.available = v.available.min(bytes)
                                })
                                .or_insert(Budget {
                                    available: bytes,
                                    required: 0,
                                });
                            Some(key)
                        },
                        Err(_) => {
                            unknown = true;
                            None
                        },
                    });
                if let Some(volume) = volume {
                    let budget = volumes.get_mut(volume).unwrap();
                    // A replacement must coexist with the old file. Its
                    // staging file is renamed, so count the new data once.
                    budget.required = budget.required.saturating_add(item.size);
                    counted = true;
                }
            }
        }
        work.push((item, blocked, counted));
    }
    if unknown {
        notice(control, UNKNOWN);
    } else if incomplete {
        notice(
            control,
            "Space estimate excludes unresolved conflicts. Checking them after each choice.",
        );
    }
    work.into_iter()
        .map(|(item, blocked, counted)| {
            if counted {
                let parent = item.dst.parent().unwrap_or(Path::new("."));
                let volume = directories[parent].as_ref().unwrap();
                let shortage = volumes[volume].shortage();
                (item, shortage)
            } else {
                (item, blocked)
            }
        })
        .collect()
}

/// Ask decisions are deliberately deferred until we know this file is wanted.
pub(super) async fn check_one(
    item: &CopyItem,
    control: &CopyController,
) -> Option<ItemOutcome> {
    if item.size == 0 {
        return None;
    }
    let dir = item.dst.parent()?.to_owned();
    match tokio::task::spawn_blocking(move || available(&dir)).await {
        Ok(Ok((_, bytes))) => Budget {
            required: item.size,
            available: bytes,
        }
        .shortage(),
        _ => {
            notice(control, UNKNOWN);
            None
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    fn file(dir: &Path, name: &str, size: u64) -> CopyItem {
        CopyItem {
            src: dir.join("src"),
            dst: dir.join(name),
            kind: CopyItemKind::File,
            size,
        }
    }

    #[test]
    fn replacement_needs_full_staging_space_but_skip_is_free() {
        let dir = tempfile::tempdir().unwrap();
        let old = file(dir.path(), "old", 8);
        fs::write(&old.dst, [0; 8]).unwrap();
        let check = |policy, free| {
            prepare(
                vec![old.clone(), file(dir.path(), "new", 4)],
                &DirectoryPlan::default(),
                policy,
                &CopyController::new(),
                |_| Ok((Volume::default(), free)),
            )
        };
        assert!(
            check(ConflictPolicy::Overwrite, 12)
                .iter()
                .all(|(_, r)| r.is_none())
        );
        assert!(check(ConflictPolicy::Overwrite, 11).iter().all(
            |(_, r)| matches!(
                r,
                Some(ItemOutcome::Failed(CopyErrorKind::NoSpace, _))
            )
        ));
        let skipped = check(ConflictPolicy::Skip, 4);
        assert!(matches!(skipped[0].1, Some(ItemOutcome::Skipped)));
        assert!(skipped[1].1.is_none());
    }

    #[test]
    fn unknown_capacity_warns_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let warned = Arc::new(AtomicBool::new(false));
        let flag = warned.clone();
        let control = CopyController::new()
            .with_space_notice(move |_| flag.store(true, Ordering::Relaxed));
        let work = prepare(
            vec![file(dir.path(), "new", 8)],
            &DirectoryPlan::default(),
            ConflictPolicy::Overwrite,
            &control,
            |_| Err(io::ErrorKind::Unsupported.into()),
        );
        assert!(warned.load(Ordering::Relaxed));
        assert!(work[0].1.is_none());
    }

    #[tokio::test]
    async fn preflight_and_late_storage_full_leave_old_destination_intact() {
        let dir = tempfile::tempdir().unwrap();
        let mut item = file(dir.path(), "old", u64::MAX);
        fs::write(
            &item.src,
            vec![1; super::super::CHUNKED_COPY_THRESHOLD as usize],
        )
        .unwrap();
        fs::write(&item.dst, b"original").unwrap();
        for late in [false, true] {
            let mut control = CopyController::new();
            if late {
                item.size = super::super::CHUNKED_COPY_THRESHOLD;
                control.simulate_disk_full = true;
            }
            let result = super::super::copy_files_with_progress(
                vec![item.clone()],
                1,
                None,
                Some(control),
            )
            .await
            .unwrap();
            assert_eq!((result.failed, result.copied), (1, 0));
            assert_eq!(result.failures[0].kind, CopyErrorKind::NoSpace);
            assert_eq!(result.failures[0].reason.contains("Estimated"), !late);
            assert_eq!(fs::read(&item.dst).unwrap(), b"original");
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        }
    }
}
