//! Prepare parents before their children so one conflict decision applies to
//! the whole branch. Only exceptional destinations need a routing entry.

use super::{
    ConflictAction, ConflictResolver, CopyController, CopyErrorKind, CopyItem,
    CopyItemKind, CopySummary, ItemOutcome,
};
use futures::{StreamExt, stream};
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use tokio::fs;

enum Branch {
    Rename(PathBuf),
    Skip,
    Cancelled,
    Failed(CopyErrorKind, String),
}

#[derive(Default)]
pub(super) struct DirectoryPlan {
    branches: HashMap<PathBuf, Branch>,
    completed: usize,
}

impl DirectoryPlan {
    pub(super) async fn prepare(
        mut self,
        items: &[CopyItem],
        concurrency: usize,
        control: &CopyController,
        resolver: &ConflictResolver,
    ) -> Self {
        self.completed = 0;
        // A depth-first batch can only inherit conflicts from its first path.
        if let Some(first) = items.first() {
            self.branches.retain(|dst, _| first.dst.starts_with(dst));
        }
        let mut plan = self;
        let mut levels = BTreeMap::new();
        let mut directories = HashMap::new();
        for (i, item) in items.iter().enumerate() {
            if control.is_cancelled() {
                return plan;
            }
            if !matches!(item.kind, CopyItemKind::Directory) {
                continue;
            }
            let count = directories.entry(item.dst.as_path()).or_insert(0usize);
            *count += 1;
            if *count == 1 {
                levels
                    .entry(item.dst.components().count())
                    .or_insert_with(Vec::new)
                    .push(i);
            }
        }

        for level in levels.into_values() {
            if control.is_cancelled() {
                break;
            }
            let results: Vec<_> = stream::iter(level)
                .take_while(|_| std::future::ready(!control.is_cancelled()))
                .map(|i| {
                    let item = &items[i];
                    let mut dst = item.dst.clone();
                    let blocked = plan.route(&mut dst, true).is_some();
                    let is_root = !item
                        .dst
                        .parent()
                        .is_some_and(|p| directories.contains_key(p));
                    async move {
                        if blocked {
                            return None;
                        }
                        if !control.wait_until_resumed().await {
                            return None;
                        }
                        let _slot = control
                            .workers
                            .enter(super::workers::Stage::Directory)
                            .await;
                        let branch = prepare_one(
                            &item.src, &dst, control, resolver, items, is_root,
                        )
                        .await
                        .unwrap_or_else(|error| {
                            Some(Branch::Failed(
                                CopyErrorKind::classify(&error),
                                error.to_string(),
                            ))
                        });
                        Some((i, branch))
                    }
                })
                .buffer_unordered(concurrency.max(1))
                .filter_map(std::future::ready)
                .collect()
                .await;
            for (index, branch) in results {
                let dst = &items[index].dst;
                if matches!(branch, None | Some(Branch::Rename(_))) {
                    plan.completed += directories[dst.as_path()];
                }
                if let Some(branch) = branch {
                    plan.branches.insert(dst.clone(), branch);
                }
            }
        }
        plan
    }

    /// No leaf has started yet. Count prior decisions without scheduling
    /// the remaining tree just to report cancellation.
    pub(super) fn cancelled_summary(
        &self,
        items: &mut [CopyItem],
    ) -> CopySummary {
        let mut summary = CopySummary {
            copied: self.completed,
            was_cancelled: true,
            ..Default::default()
        };
        if self
            .branches
            .values()
            .any(|branch| matches!(branch, Branch::Skip | Branch::Failed(..)))
        {
            for item in items.iter_mut() {
                match self.route(
                    &mut item.dst,
                    matches!(item.kind, CopyItemKind::Directory),
                ) {
                    Some(ItemOutcome::Skipped) => summary.skipped += 1,
                    Some(ItemOutcome::Failed(kind, reason)) => {
                        summary.failed += 1;
                        summary.failures.push(super::CopyFailure::new(
                            item.clone(),
                            kind,
                            reason,
                        ));
                    },
                    _ => {},
                }
            }
        }
        summary.cancelled =
            items.len() - summary.copied - summary.failed - summary.skipped;
        summary
    }

    /// A blocked parent supplies the outcome for every descendant, including
    /// the directory itself. A renamed parent rewrites the destination prefix.
    pub(super) fn route(
        &self,
        dst: &mut PathBuf,
        include_self: bool,
    ) -> Option<ItemOutcome> {
        if self.branches.is_empty() {
            return None;
        }
        // An independent leaf with exactly the same basename is not part of
        // the directory. Only inherit decisions from its parents.
        for ancestor in dst.ancestors().skip(usize::from(!include_self)) {
            match self.branches.get(ancestor) {
                Some(Branch::Skip) => return Some(ItemOutcome::Skipped),
                Some(Branch::Cancelled) => return Some(ItemOutcome::Cancelled),
                Some(Branch::Failed(kind, message)) => {
                    return Some(ItemOutcome::Failed(*kind, message.clone()));
                },
                Some(Branch::Rename(path)) => {
                    let suffix = dst
                        .strip_prefix(ancestor)
                        .expect("ancestor is a prefix");
                    *dst = path.join(suffix);
                    break;
                },
                None => {},
            }
        }
        None
    }
}

async fn prepare_one(
    src: &Path,
    dst: &Path,
    control: &CopyController,
    resolver: &ConflictResolver,
    items: &[CopyItem],
    is_root: bool,
) -> io::Result<Option<Branch>> {
    if is_root && let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).await?;
    }
    if control.is_cancelled() {
        return Ok(Some(Branch::Cancelled));
    }
    match fs::create_dir(dst).await {
        Ok(()) => return Ok(None),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            // A directory link must never silently redirect a whole branch.
            let meta = fs::symlink_metadata(dst).await?;
            if meta.is_dir() && !meta.is_symlink() {
                return Ok(None);
            }
        },
        Err(error) => return Err(error),
    }
    let action = tokio::select! {
        _ = control.cancelled() => return Ok(Some(Branch::Cancelled)),
        choice = resolver.resolve_for(src, dst, true) => choice,
    };
    if !control.wait_until_resumed().await {
        return Ok(Some(Branch::Cancelled));
    }
    match action {
        ConflictAction::Skip => Ok(Some(Branch::Skip)),
        ConflictAction::Overwrite => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            crate::i18n::t(
                "Cannot replace a file or link with a folder. Choose Skip or Keep Both.",
            ),
        )),
        ConflictAction::Rename => {
            // Keep a planned sibling named "name - Copy" independent too.
            for candidate in super::walk::copy_candidates(dst, true) {
                if control.is_cancelled() {
                    return Ok(Some(Branch::Cancelled));
                }
                if items.iter().any(|item| item.dst == candidate)
                    || src
                        .with_file_name(candidate.file_name().unwrap())
                        .symlink_metadata()
                        .is_ok()
                {
                    continue;
                }
                match fs::create_dir(&candidate).await {
                    Ok(()) => return Ok(Some(Branch::Rename(candidate))),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        continue;
                    },
                    Err(e) => return Err(e),
                }
            }
            Err(io::Error::other(crate::i18n::t("No free copy name")))
        },
    }
}
