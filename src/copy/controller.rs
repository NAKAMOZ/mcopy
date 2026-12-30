use std::sync::{Arc, atomic::AtomicBool, atomic::Ordering};
use tokio::sync::Notify;

/// Cooperative control for copy operations.
///
/// This lets the app pause new work or cancel the remaining queue without
/// rewriting the underlying file-copy algorithm.
#[derive(Clone)]
pub struct CopyController {
    pub(super) workers: Arc<super::workers::Workers>,
    pub(super) space_notice: Option<Arc<dyn Fn(String) + Send + Sync>>,
    #[cfg(test)]
    pub(super) simulate_disk_full: bool,
    pub(super) verify: bool,
    paused: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    /// Wakes tasks parked in `wait_until_resumed` on resume or cancel, so the
    /// pause path parks instead of polling.
    notify: Arc<Notify>,
}

impl Default for CopyController {
    fn default() -> Self {
        Self {
            workers: super::workers::Workers::new(Some(
                crate::calculate_concurrency(None),
            )),
            #[cfg(test)]
            simulate_disk_full: false,
            space_notice: None,
            verify: true,
            paused: Arc::default(),
            cancelled: Arc::default(),
            notify: Arc::default(),
        }
    }
}
impl CopyController {
    /// Configure once before cloning the controller for multiple roots.
    pub fn with_workers(mut self, jobs: Option<usize>) -> Self {
        self.workers = super::workers::Workers::new(jobs);
        self
    }
    pub fn peaks(&self) -> super::Peaks {
        self.workers.peaks()
    }
    pub fn new() -> Self {
        Self::default()
    }

    /// Control the additional SHA-256 reread of staged output. Source
    /// consistency checks and staged publication always apply.
    pub fn with_verification(mut self, verify: bool) -> Self {
        self.verify = verify;
        self
    }

    pub fn with_space_notice(
        mut self,
        notice: impl Fn(String) + Send + Sync + 'static,
    ) -> Self {
        self.space_notice = Some(Arc::new(notice));
        self
    }

    pub fn pause(&self) {
        if !self.is_cancelled() {
            self.paused.store(true, Ordering::Release);
        }
    }

    pub fn resume(&self) {
        self.paused.store(false, Ordering::Release);
        self.notify.notify_waiters();
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub async fn cancelled(&self) {
        loop {
            let changed = self.notify.notified();
            if self.is_cancelled() {
                return;
            }
            changed.await;
        }
    }

    pub(crate) async fn wait_until_resumed(&self) -> bool {
        loop {
            if self.is_cancelled() {
                return false;
            }
            if !self.is_paused() {
                return true;
            }

            // Register interest before re-checking the flags so a resume/cancel
            // landing here cannot be missed (lost-wakeup safe), then park.
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            if !self.is_paused() || self.is_cancelled() {
                continue;
            }

            notified.await;
        }
    }
}
