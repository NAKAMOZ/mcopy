use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use tokio::sync::{mpsc, oneshot};

/// How to handle an item whose destination path already exists.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Default,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum ConflictPolicy {
    #[value(help = crate::i18n::t("Replace the existing destination file"))]
    #[default]
    Overwrite,
    #[value(help = crate::i18n::t("Leave the existing destination file untouched and skip the item"))]
    Skip,
    #[value(help = crate::i18n::t("Keep both files by appending ` - Copy` (and a counter if needed)"))]
    Rename,
    #[value(help = crate::i18n::t("Prompt the caller interactively when a conflict is encountered"))]
    Ask,
}

/// Concrete decision applied to one conflicting file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictAction {
    Overwrite,
    Skip,
    Rename,
}

/// Metadata surfaced by an interactive conflict prompt.
#[derive(Clone, Debug)]
pub struct ConflictInfo {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub type_mismatch: bool,
    pub src_size: u64,
    pub dst_size: u64,
    pub src_modified: Option<SystemTime>,
    pub dst_modified: Option<SystemTime>,
}

/// Result returned by an interactive conflict prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConflictDecision {
    pub action: ConflictAction,
    pub apply_to_all: bool,
}

/// Request sent from a copy worker to the UI thread.
pub struct ConflictRequest {
    pub info: ConflictInfo,
    pub responder: oneshot::Sender<ConflictDecision>,
}

pub type ConflictReceiver = mpsc::UnboundedReceiver<ConflictRequest>;

/// Resolves destination collisions across concurrent copy workers.
#[derive(Clone, Default)]
pub struct ConflictResolver {
    policy: ConflictPolicy,
    apply_all: Arc<Mutex<Option<ConflictAction>>>,
    prompt_gate: Arc<tokio::sync::Mutex<()>>,
    prompt_tx: Option<mpsc::UnboundedSender<ConflictRequest>>,
}

impl ConflictResolver {
    pub(super) fn policy(&self) -> ConflictPolicy {
        self.policy
    }

    /// A retry must not silently reuse a previous "Replace all" decision.
    pub fn fresh_attempt(&self) -> Self {
        Self {
            apply_all: Arc::default(),
            ..self.clone()
        }
    }

    pub fn new(policy: ConflictPolicy) -> Self {
        Self {
            policy,
            apply_all: Arc::new(Mutex::new(None)),
            prompt_gate: Arc::new(tokio::sync::Mutex::new(())),
            prompt_tx: None,
        }
    }

    /// Create an interactive resolver paired with a receiver for the UI loop.
    pub fn interactive() -> (Self, ConflictReceiver) {
        let (tx, rx) = mpsc::unbounded_channel();
        let resolver = Self {
            policy: ConflictPolicy::Ask,
            apply_all: Arc::new(Mutex::new(None)),
            prompt_gate: Arc::new(tokio::sync::Mutex::new(())),
            prompt_tx: Some(tx),
        };
        (resolver, rx)
    }

    // A previous "Replace all" only applies to compatible files.
    fn applied_action(&self, type_mismatch: bool) -> Option<ConflictAction> {
        self.apply_all
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .filter(|action| {
                !type_mismatch || *action != ConflictAction::Overwrite
            })
    }

    pub async fn resolve(&self, src: &Path, dst: &Path) -> ConflictAction {
        self.resolve_for(src, dst, false).await
    }

    pub(super) async fn resolve_for(
        &self,
        src: &Path,
        dst: &Path,
        type_mismatch: bool,
    ) -> ConflictAction {
        match self.policy {
            ConflictPolicy::Overwrite => return ConflictAction::Overwrite,
            ConflictPolicy::Skip => return ConflictAction::Skip,
            ConflictPolicy::Rename => return ConflictAction::Rename,
            ConflictPolicy::Ask => {},
        }

        if let Some(action) = self.applied_action(type_mismatch) {
            return action;
        }

        // Serialize interactive prompts so concurrent workers do not open
        // multiple conflict panels simultaneously.
        let _gate = self.prompt_gate.lock().await;

        if let Some(action) = self.applied_action(type_mismatch) {
            return action;
        }

        let Some(tx) = &self.prompt_tx else {
            return ConflictAction::Skip;
        };

        let info = gather_conflict_info(src, dst, type_mismatch).await;
        let (responder, rx) = oneshot::channel();
        if tx.send(ConflictRequest { info, responder }).is_err() {
            return ConflictAction::Skip;
        }

        match rx.await {
            Ok(decision) => {
                if decision.apply_to_all {
                    *self.apply_all.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some(decision.action);
                }
                decision.action
            },
            Err(_) => ConflictAction::Skip,
        }
    }
}

async fn gather_conflict_info(
    src: &Path,
    dst: &Path,
    type_mismatch: bool,
) -> ConflictInfo {
    let src_meta = tokio::fs::metadata(src).await.ok();
    let dst_meta = tokio::fs::metadata(dst).await.ok();

    ConflictInfo {
        type_mismatch,
        src: src.to_path_buf(),
        dst: dst.to_path_buf(),
        src_size: src_meta.as_ref().map_or(0, |m| m.len()),
        dst_size: dst_meta.as_ref().map_or(0, |m| m.len()),
        src_modified: src_meta.and_then(|m| m.modified().ok()),
        dst_modified: dst_meta.and_then(|m| m.modified().ok()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fixed_policies_resolve_immediately() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.txt");
        let dst = dir.path().join("b.txt");

        assert_eq!(
            ConflictResolver::new(ConflictPolicy::Overwrite)
                .resolve(&src, &dst)
                .await,
            ConflictAction::Overwrite
        );
        assert_eq!(
            ConflictResolver::new(ConflictPolicy::Skip)
                .resolve(&src, &dst)
                .await,
            ConflictAction::Skip
        );
        assert_eq!(
            ConflictResolver::new(ConflictPolicy::Rename)
                .resolve(&src, &dst)
                .await,
            ConflictAction::Rename
        );
    }

    #[tokio::test]
    async fn interactive_apply_to_all_reuses_the_chosen_action() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.txt");
        let dst = dir.path().join("b.txt");
        std::fs::write(&src, b"new").unwrap();
        std::fs::write(&dst, b"old").unwrap();

        let (resolver, mut rx) = ConflictResolver::interactive();
        let ui_task = tokio::spawn(async move {
            let req = rx.recv().await.expect("first prompt");
            let _ = req.responder.send(ConflictDecision {
                action: ConflictAction::Rename,
                apply_to_all: true,
            });
            // No second request should arrive.
            assert!(rx.try_recv().is_err());
        });

        assert_eq!(resolver.resolve(&src, &dst).await, ConflictAction::Rename);
        assert_eq!(resolver.resolve(&src, &dst).await, ConflictAction::Rename);
        ui_task.await.unwrap();
    }
}
