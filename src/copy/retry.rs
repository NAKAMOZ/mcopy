use super::{
    CopyController, CopyErrorKind, CopyItem, CopyItemKind, CopySummary, walk,
};
use crate::util::path::canonical_entry;
use std::{
    fmt,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyFailure {
    pub item: CopyItem,
    pub kind: CopyErrorKind,
    pub reason: String,
    parent: Option<PathBuf>,
}

impl CopyFailure {
    pub(super) fn new(
        item: CopyItem,
        kind: CopyErrorKind,
        reason: String,
    ) -> Self {
        let parent = item.dst.parent().and_then(|p| p.canonicalize().ok());
        Self {
            item,
            kind,
            reason,
            parent,
        }
    }
}

impl fmt::Display for CopyFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} → {} — {}",
            self.item.src.display(),
            self.item.dst.display(),
            self.reason
        )
    }
}

impl CopySummary {
    /// Refresh only the failed entries. Directory preparation already reports
    /// blocked children individually. Only a failed scan needs a new walk.
    pub async fn retry_items(
        &self,
        control: &CopyController,
    ) -> anyhow::Result<Vec<CopyItem>> {
        let mut items = Vec::new();
        for failure in &self.failures {
            if control.is_cancelled() {
                break;
            }
            let item = &failure.item;
            let parent = item.dst.parent().unwrap_or(Path::new("."));
            if let Some(expected) = &failure.parent
                && parent.canonicalize().as_ref().ok() != Some(expected)
            {
                anyhow::bail!(crate::tf!(
                    "The destination folder changed. Check {} before pasting again.",
                    "Hedef klasör değişti. Yeniden yapıştırmadan önce kontrol edin: {}",
                    parent.display()
                ));
            }
            let refresh = async {
                let meta = tokio::fs::symlink_metadata(&item.src).await?;
                if let Ok(output) = canonical_entry(&item.dst)
                    && output == canonical_entry(&item.src)?
                {
                    anyhow::bail!(crate::i18n::t(
                        "The destination is now the source"
                    ));
                }
                if meta.is_dir() && !meta.is_symlink() {
                    if crate::clipboard::try_target_is_inside_sources(
                        parent,
                        std::slice::from_ref(&item.src),
                    )? {
                        anyhow::bail!(crate::i18n::t(
                            "The destination overlaps the source"
                        ));
                    }
                    if matches!(item.kind, CopyItemKind::Directory) {
                        return Ok(vec![item.clone()]);
                    }
                    if !matches!(item.kind, CopyItemKind::Unreadable { .. }) {
                        anyhow::bail!(crate::i18n::t(
                            "A file was replaced by a folder"
                        ));
                    }
                } else if matches!(item.kind, CopyItemKind::Directory) {
                    anyhow::bail!(crate::i18n::t("The source folder changed"));
                }
                walk::collect_at(&item.src, item.dst.clone(), meta, control)
                    .await
            }
            .await;
            match refresh {
                Ok(batch) => items.extend(batch),
                Err(error) => items.push(CopyItem::unreadable(
                    item.src.clone(),
                    item.dst.clone(),
                    CopyErrorKind::from_anyhow(&error),
                    error.to_string(),
                )),
            }
        }
        Ok(items)
    }
}
