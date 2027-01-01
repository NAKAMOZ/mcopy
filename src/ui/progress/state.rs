use crate::clipboard::{QueueMove, QueuePosition};
use crate::copy::CopyErrorKind;
use crate::ui::theme::AUTO_CLOSE_DELAY;
use crate::{CopyController, CopySummary, ProgressPhase, ProgressUpdate};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Notify, futures::Notified};

#[derive(Clone, PartialEq, Eq)]
enum TerminalState {
    Completed,
    Cancelled,
    Failed(String),
}

/// Fields that genuinely need exclusive access (the current filename string,
/// active elapsed timing, and the terminal markers); counters live in lock-free
/// atomics alongside.
struct CopyProgressShared {
    queued: Option<(QueuePosition, String)>,
    movement: Option<QueueMove>,
    space_notice: Option<String>,
    start: Option<tokio::sync::oneshot::Sender<bool>>,
    details: Arc<[String]>,
    current_file: String,
    terminal_state: Option<TerminalState>,
    terminal_since: Option<Instant>,
    /// Most specific failure cause seen so far, so the banner can name a reason
    /// instead of reporting an anonymous failure count.
    dominant_error: Option<CopyErrorKind>,
    /// Active (unpaused) transfer start time and accumulated active duration so
    /// pause intervals do not drag down the reported transfer speed.
    active_since: Option<Instant>,
    accumulated_active: Duration,
}

struct CopyProgressInner {
    retry: Notify,
    completed_files: AtomicUsize,
    skipped_files: AtomicUsize,
    failed_files: AtomicUsize,
    active_files: AtomicUsize,
    total_files: AtomicUsize,
    copied_bytes: AtomicU64,
    skipped_bytes: AtomicU64,
    total_bytes: AtomicU64,
    shared: Mutex<CopyProgressShared>,
    /// Wakes the UI refresh loop when the state actually changes, replacing the
    /// blind fixed-interval repaint.
    notify: Notify,
}

#[derive(Clone)]
pub struct CopyProgress {
    inner: Arc<CopyProgressInner>,
}

/// Saturating decrement for an `AtomicUsize` (never wraps below zero).
fn saturating_dec(counter: &AtomicUsize) {
    let mut current = counter.load(Ordering::Relaxed);
    while current > 0 {
        match counter.compare_exchange_weak(
            current,
            current - 1,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => return,
            Err(observed) => current = observed,
        }
    }
}

#[derive(Clone)]
pub(crate) struct CopyProgressSnapshot {
    pub queued: Option<(QueuePosition, String)>,
    space_notice: Option<String>,
    pub waiting_to_start: bool,
    pub details: Arc<[String]>,
    pub current_file: String,
    pub completed_files: usize,
    pub skipped_files: usize,
    pub failed_files: usize,
    pub active_files: usize,
    pub total_files: usize,
    pub copied_bytes: u64,
    pub total_bytes: u64,
    pub bytes_per_sec: Option<u64>,
    pub eta_seconds: Option<u64>,
    terminal_state: Option<TerminalState>,
    pub should_auto_close: bool,
    pub dominant_error: Option<CopyErrorKind>,
}

impl CopyProgress {
    pub fn new(total_files: usize) -> Self {
        Self::with_totals(total_files, 0)
    }

    pub fn preparing() -> Self {
        Self::with_totals(0, 0)
    }

    pub fn with_totals(total_files: usize, total_bytes: u64) -> Self {
        Self {
            inner: Arc::new(CopyProgressInner {
                retry: Notify::new(),
                completed_files: AtomicUsize::new(0),
                skipped_files: AtomicUsize::new(0),
                failed_files: AtomicUsize::new(0),
                active_files: AtomicUsize::new(0),
                total_files: AtomicUsize::new(total_files),
                copied_bytes: AtomicU64::new(0),
                skipped_bytes: AtomicU64::new(0),
                total_bytes: AtomicU64::new(total_bytes),
                shared: Mutex::new(CopyProgressShared {
                    queued: None,
                    movement: None,
                    space_notice: None,
                    start: None,
                    details: Arc::default(),
                    current_file: String::new(),
                    terminal_state: None,
                    terminal_since: None,
                    dominant_error: None,
                    active_since: None,
                    accumulated_active: Duration::ZERO,
                }),
                notify: Notify::new(),
            }),
        }
    }

    pub fn set_queue(&self, queued: Option<(QueuePosition, String)>) {
        let mut shared = self.inner.shared.lock().unwrap();
        if shared.queued != queued {
            shared.queued = queued;
            self.inner.notify.notify_waiters();
        }
    }

    pub fn take_move(&self) -> Option<QueueMove> {
        self.inner.shared.lock().unwrap().movement.take()
    }

    pub(super) fn move_in_queue(&self, movement: QueueMove) {
        self.inner.shared.lock().unwrap().movement = Some(movement);
    }

    /// Populate totals once directory discovery finishes and start the active
    /// transfer clock.
    pub fn set_totals(&self, total_files: usize, total_bytes: u64) {
        self.inner.total_files.store(total_files, Ordering::Relaxed);
        self.inner.total_bytes.store(total_bytes, Ordering::Relaxed);
        {
            let mut shared = self
                .inner
                .shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if shared.active_since.is_none() {
                shared.active_since = Some(Instant::now());
            }
        }
        self.inner.notify.notify_waiters();
    }

    /// Pause or resume the active elapsed timer used for transfer speed.
    pub fn set_paused(&self, paused: bool) {
        let mut shared = self
            .inner
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if paused {
            if let Some(since) = shared.active_since.take() {
                shared.accumulated_active += since.elapsed();
            }
        } else if shared.active_since.is_none()
            && shared.terminal_state.is_none()
        {
            shared.active_since = Some(Instant::now());
        }
    }

    /// Future that resolves the next time the state changes. The UI awaits this
    /// instead of polling on a timer.
    pub(crate) fn notified(&self) -> Notified<'_> {
        self.inner.notify.notified()
    }

    pub fn apply(&self, update: ProgressUpdate) {
        // Lock only to store the filename, fold in any failure cause, and read
        // the terminal flag; the counters are bumped lock-free.
        let is_terminal = {
            let mut shared = self
                .inner
                .shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            shared.current_file = update.file_name;
            if shared.active_since.is_none() && shared.terminal_state.is_none()
            {
                shared.active_since = Some(Instant::now());
            }
            if let Some(kind) = update.error {
                // Keep the most specific cause; see `CopyErrorKind::dominant`.
                shared.dominant_error = shared
                    .dominant_error
                    .map_or(Some(kind), |seen| Some(seen.max(kind)));
            }
            shared.terminal_state.is_some()
        };

        match update.phase {
            ProgressPhase::Started => {
                if !is_terminal {
                    self.inner.active_files.fetch_add(1, Ordering::Relaxed);
                }
            },
            ProgressPhase::Chunk => {
                if update.file_bytes > 0 {
                    self.inner
                        .copied_bytes
                        .fetch_add(update.file_bytes, Ordering::Relaxed);
                }
            },
            ProgressPhase::Finished => {
                saturating_dec(&self.inner.active_files);
                self.inner.completed_files.fetch_add(1, Ordering::Relaxed);
                if update.file_bytes > 0 {
                    self.inner
                        .copied_bytes
                        .fetch_add(update.file_bytes, Ordering::Relaxed);
                }
            },
            ProgressPhase::Skipped => {
                saturating_dec(&self.inner.active_files);
                self.inner.skipped_files.fetch_add(1, Ordering::Relaxed);
                self.inner
                    .skipped_bytes
                    .fetch_add(update.file_bytes, Ordering::Relaxed);
            },
            ProgressPhase::Failed => {
                saturating_dec(&self.inner.active_files);
                self.inner.failed_files.fetch_add(1, Ordering::Relaxed);
            },
        }

        self.inner.notify.notify_waiters();
    }

    /// Number of items that failed.
    ///
    /// The paste flow reads this to decide whether the copy state may be
    /// consumed: a run with failures is not a success, so the user keeps what
    /// they copied and can retry.
    pub fn failed_count(&self) -> usize {
        self.inner.failed_files.load(Ordering::Relaxed)
    }

    pub fn is_failed(&self) -> bool {
        let shared = self
            .inner
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        matches!(shared.terminal_state, Some(TerminalState::Failed(_)))
    }

    pub fn finish(&self, summary: CopySummary) {
        if !summary.was_cancelled && !summary.failures.is_empty() {
            let details =
                summary.failures.iter().map(ToString::to_string).collect();
            self.inner.shared.lock().unwrap().details = details;
        }
        self.inner
            .completed_files
            .store(summary.copied, Ordering::Relaxed);
        self.inner
            .failed_files
            .store(summary.failed, Ordering::Relaxed);
        self.inner
            .skipped_files
            .store(summary.skipped, Ordering::Relaxed);
        if summary.was_cancelled {
            self.cancelled();
        } else {
            self.complete();
        }
    }

    pub async fn choose_verification(&self) -> bool {
        let (tx, rx) = tokio::sync::oneshot::channel();
        {
            let mut shared = self.inner.shared.lock().unwrap();
            shared.active_since = None;
            shared.start = Some(tx);
        }
        self.inner.notify.notify_waiters();
        rx.await.unwrap_or(true)
    }

    pub fn space_notice(&self, message: String) {
        self.inner.shared.lock().unwrap().space_notice = Some(message);
        self.inner.notify.notify_waiters();
    }

    pub(super) fn start(&self, verify: bool) {
        if let Some(tx) = self.inner.shared.lock().unwrap().start.take() {
            let _ = tx.send(verify);
        }
    }

    pub async fn retry_requested(&self) {
        self.inner.retry.notified().await;
    }

    pub(super) fn request_retry(&self) {
        let mut shared = self.inner.shared.lock().unwrap();
        if shared.details.is_empty() || shared.terminal_state.is_none() {
            return;
        }
        shared.details = Arc::default();
        shared.terminal_since = None;
        shared.terminal_state = None;
        shared.dominant_error = None;
        shared.space_notice = None;
        shared.current_file.clear();
        shared.accumulated_active = Duration::ZERO;
        for count in [
            &self.inner.failed_files,
            &self.inner.completed_files,
            &self.inner.skipped_files,
            &self.inner.total_files,
        ] {
            count.store(0, Ordering::Relaxed);
        }
        for bytes in [
            &self.inner.total_bytes,
            &self.inner.skipped_bytes,
            &self.inner.copied_bytes,
        ] {
            bytes.store(0, Ordering::Relaxed);
        }
        self.inner.retry.notify_one();
        self.inner.notify.notify_waiters();
    }

    pub fn complete(&self) {
        self.mark_terminal(TerminalState::Completed);
    }

    pub fn cancelled(&self) {
        self.mark_terminal(TerminalState::Cancelled);
    }

    pub fn fail(&self, reason: impl Into<String>) {
        self.mark_terminal(TerminalState::Failed(reason.into()));
    }

    pub(crate) fn snapshot(&self) -> CopyProgressSnapshot {
        // Read the counters lock-free, then take the lock only for the filename
        // and terminal markers.
        let completed_files =
            self.inner.completed_files.load(Ordering::Relaxed);
        let failed_files = self.inner.failed_files.load(Ordering::Relaxed);
        let active_files = self.inner.active_files.load(Ordering::Relaxed);
        let total_files = self.inner.total_files.load(Ordering::Relaxed);
        let total_bytes = self
            .inner
            .total_bytes
            .load(Ordering::Relaxed)
            .saturating_sub(self.inner.skipped_bytes.load(Ordering::Relaxed));
        let copied_bytes = self.inner.copied_bytes.load(Ordering::Relaxed).min(
            if total_bytes > 0 {
                total_bytes
            } else {
                u64::MAX
            },
        );

        let shared = self
            .inner
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let active_elapsed = shared.accumulated_active
            + shared
                .active_since
                .map_or(Duration::ZERO, |since| since.elapsed());

        let (bytes_per_sec, eta_seconds) = if total_bytes > 0
            && copied_bytes > 0
            && active_elapsed >= Duration::from_millis(250)
            && shared.terminal_state.is_none()
        {
            let secs = active_elapsed.as_secs_f64();
            let rate = (copied_bytes as f64 / secs) as u64;
            let remaining = total_bytes.saturating_sub(copied_bytes);
            let eta = remaining.checked_div(rate);
            (Some(rate), eta)
        } else {
            (None, None)
        };

        let fatal_error =
            matches!(shared.terminal_state, Some(TerminalState::Failed(_)));

        CopyProgressSnapshot {
            queued: shared.queued.clone(),
            space_notice: shared.space_notice.clone(),
            waiting_to_start: shared.start.is_some()
                && shared.terminal_state.is_none(),
            details: shared.details.clone(),
            current_file: shared.current_file.clone(),
            completed_files,
            skipped_files: self.inner.skipped_files.load(Ordering::Relaxed),
            failed_files,
            active_files,
            total_files,
            copied_bytes,
            total_bytes,
            bytes_per_sec,
            eta_seconds,
            terminal_state: shared.terminal_state.clone(),
            // Auto-close is a convenience for the clean case only. When items
            // failed or a fatal error occurred, the window stays up so the
            // reason is actually readable.
            should_auto_close: failed_files == 0
                && !fatal_error
                && shared.terminal_since.is_some_and(|instant| {
                    instant.elapsed() >= AUTO_CLOSE_DELAY
                }),
            dominant_error: shared.dominant_error,
        }
    }

    /// Latch the outcome. First writer wins.
    ///
    /// A terminal state is terminal: once a run has been marked cancelled, a
    /// late `complete()` must not relabel it a success. `terminal_since`
    /// already behaved this way; the state itself did not, which left the
    /// window title and the auto-close timer able to disagree about what
    /// happened.
    fn mark_terminal(&self, terminal_state: TerminalState) {
        self.inner.active_files.store(0, Ordering::Relaxed);
        {
            let mut shared = self
                .inner
                .shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if shared.terminal_state.is_some() {
                return;
            }
            if let Some(since) = shared.active_since.take() {
                shared.accumulated_active += since.elapsed();
            }
            shared.terminal_state = Some(terminal_state);
            shared.queued = None;
            shared.terminal_since = Some(Instant::now());
        }

        self.inner.notify.notify_waiters();
    }
}

impl CopyProgressSnapshot {
    pub fn processed_files(&self) -> usize {
        (self.completed_files + self.skipped_files + self.failed_files)
            .min(self.total_files)
    }

    pub fn percent(&self) -> f32 {
        if self.total_bytes > 0 {
            if self.total_files > 0
                && self.processed_files() == self.total_files
                && self.failed_files == 0
            {
                return 100.0;
            }
            return (self.copied_bytes.min(self.total_bytes) as f32
                / self.total_bytes as f32)
                * 100.0;
        }

        if self.total_files == 0 {
            return 0.0;
        }

        (self.processed_files() as f32 / self.total_files as f32) * 100.0
    }

    pub fn is_terminal(&self) -> bool {
        self.terminal_state.is_some()
    }

    pub fn is_failed(&self) -> bool {
        matches!(self.terminal_state, Some(TerminalState::Failed(_)))
    }

    pub fn is_cancelled_terminal(&self) -> bool {
        matches!(self.terminal_state, Some(TerminalState::Cancelled))
    }

    /// Compact transfer metrics line (`1.2 GB / 2.5 GB • 140 MB/s • 9s left`).
    pub fn transfer_stats(&self) -> Option<String> {
        if self.total_bytes == 0 {
            return None;
        }

        let mut parts = vec![format!(
            "{} / {}",
            format_bytes(self.copied_bytes),
            format_bytes(self.total_bytes)
        )];

        if let Some(rate) = self.bytes_per_sec {
            parts.push(tf!("{}/s", format_bytes(rate)));
        }
        if let Some(eta) = self.eta_seconds {
            parts.push(format_eta(eta));
        }

        Some(parts.join(" · "))
    }

    /// One line naming what went wrong, or `None` when nothing did.
    ///
    /// Replaces 0.2's bare "N items failed", which told the user that something
    /// was wrong but never what or what to do about it.
    pub fn failure_summary(&self) -> Option<String> {
        if let Some(TerminalState::Failed(reason)) = &self.terminal_state {
            return Some(reason.clone());
        }

        if self.failed_files == 0 {
            if !self.is_terminal() && self.space_notice.is_some() {
                return self.space_notice.clone();
            }
            return (self.skipped_files > 0)
                .then(|| tf!("{} skipped, not verified", self.skipped_files));
        }

        let kind = self.dominant_error.unwrap_or(CopyErrorKind::Other);
        let mut summary = if self.failed_files == 1 {
            tf!("{} item failed: {}", self.failed_files, kind.describe())
        } else {
            tf!("{} items failed: {}", self.failed_files, kind.describe())
        };

        if let Some(hint) = kind.hint() {
            summary.push(' ');
            summary.push_str(hint);
        }

        Some(summary)
    }

    /// Whether the failure banner should be styled as an error.
    pub fn failure_is_actionable(&self) -> bool {
        self.is_failed()
            || (self.failed_files > 0
                && self
                    .dominant_error
                    .is_some_and(CopyErrorKind::is_actionable))
    }

    pub fn window_title(&self, controller: &CopyController) -> String {
        match &self.terminal_state {
            Some(TerminalState::Completed) if self.failed_files > 0 => {
                crate::i18n::t("mcopy - Copy incomplete").to_string()
            },
            Some(TerminalState::Completed) => {
                crate::i18n::t("mcopy - Completed").to_string()
            },
            Some(TerminalState::Cancelled) => {
                crate::i18n::t("mcopy - Cancelled").to_string()
            },
            Some(TerminalState::Failed(_)) => {
                crate::i18n::t("mcopy - Failed").to_string()
            },
            None if controller.is_cancelled() => {
                crate::i18n::t("mcopy - Cancelling").to_string()
            },
            None if controller.is_paused() => {
                crate::i18n::t("mcopy - Paused").to_string()
            },
            None if self.total_files == 0
                || (self.processed_files() == 0 && self.active_files == 0) =>
            {
                crate::i18n::t("mcopy - Preparing").to_string()
            },
            None => crate::i18n::t("mcopy - Copying").to_string(),
        }
    }
}

pub(crate) fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;

    let b = bytes as f64;
    crate::i18n::decimal(if b >= TIB {
        format!("{:.2} TB", b / TIB)
    } else if b >= GIB {
        format!("{:.2} GB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MB", b / MIB)
    } else if b >= KIB {
        format!("{:.0} KB", b / KIB)
    } else {
        format!("{bytes} B")
    })
}

pub(crate) fn format_eta(seconds: u64) -> String {
    if seconds >= 3600 {
        let h = seconds / 3600;
        let m = (seconds % 3600) / 60;
        tf!("{h}h {m}m left", h = h, m = m)
    } else if seconds >= 60 {
        let m = seconds / 60;
        let s = seconds % 60;
        tf!("{m}m {s}s left", m = m, s = s)
    } else {
        tf!("{seconds}s left", seconds = seconds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn update(
        phase: ProgressPhase,
        error: Option<CopyErrorKind>,
    ) -> ProgressUpdate {
        ProgressUpdate {
            phase,
            processed_files: 0,
            file_name: "item.txt".to_string(),
            file_bytes: 0,
            error,
        }
    }

    #[test]
    fn skipping_excludes_bytes_without_recording_a_copy_or_failure() {
        let progress = CopyProgress::with_totals(2, 100);
        let mut skipped = update(ProgressPhase::Skipped, None);
        skipped.file_bytes = 70;
        progress.apply(skipped);
        let snapshot = progress.snapshot();
        assert_eq!(snapshot.total_bytes, 30);
        assert_eq!(
            snapshot.failure_summary().as_deref(),
            Some("1 skipped, not verified")
        );
        assert_eq!(snapshot.processed_files(), 1);
        assert_eq!(snapshot.completed_files, 0);
        assert_eq!(snapshot.copied_bytes, 0);
        assert_eq!(snapshot.failed_files, 0);
    }

    #[test]
    fn counts_successes_and_failures_separately() {
        let progress = CopyProgress::new(3);
        progress.apply(update(ProgressPhase::Finished, None));
        progress.apply(update(
            ProgressPhase::Failed,
            Some(CopyErrorKind::NotFound),
        ));

        let snapshot = progress.snapshot();
        assert_eq!(snapshot.completed_files, 1);
        assert_eq!(snapshot.failed_files, 1);
        assert_eq!(snapshot.processed_files(), 2);
    }

    #[test]
    fn active_count_never_goes_negative() {
        let progress = CopyProgress::new(1);
        // A Finished without a matching Started would underflow a naive counter.
        progress.apply(update(ProgressPhase::Finished, None));
        assert_eq!(progress.snapshot().active_files, 0);
    }

    #[test]
    fn percent_is_zero_for_an_empty_queue() {
        assert_eq!(CopyProgress::new(0).snapshot().percent(), 0.0);
    }

    #[test]
    fn percent_reaches_one_hundred_when_every_item_is_processed() {
        let progress = CopyProgress::new(2);
        progress.apply(update(ProgressPhase::Finished, None));
        progress.apply(update(ProgressPhase::Finished, None));
        assert_eq!(progress.snapshot().percent(), 100.0);
    }

    #[test]
    fn no_summary_when_nothing_failed() {
        let progress = CopyProgress::new(1);
        progress.apply(update(ProgressPhase::Finished, None));
        assert_eq!(progress.snapshot().failure_summary(), None);
    }

    #[test]
    fn summary_names_the_dominant_cause() {
        let progress = CopyProgress::new(2);
        progress.apply(update(
            ProgressPhase::Failed,
            Some(CopyErrorKind::NotFound),
        ));
        progress.apply(update(
            ProgressPhase::Failed,
            Some(CopyErrorKind::PermissionDenied),
        ));

        let snapshot = progress.snapshot();
        let summary =
            snapshot.failure_summary().expect("failures were recorded");
        assert!(summary.starts_with("2 items failed: permission denied"));
        // The actionable next step must ride along with the cause.
        assert!(summary.len() > "2 items failed: permission denied".len());
        assert!(snapshot.failure_is_actionable());
    }

    #[test]
    fn summary_is_singular_for_one_failure() {
        let progress = CopyProgress::new(1);
        progress
            .apply(update(ProgressPhase::Failed, Some(CopyErrorKind::NoSpace)));
        assert!(
            progress
                .snapshot()
                .failure_summary()
                .unwrap()
                .starts_with("1 item failed:")
        );
    }

    #[test]
    fn incomplete_summary_updates_title_and_counts() {
        let progress = CopyProgress::new(3);
        progress.finish(CopySummary {
            copied: 1,
            skipped: 1,
            failed: 1,
            ..Default::default()
        });
        let snapshot = progress.snapshot();
        assert_eq!(snapshot.processed_files(), 3);
        assert_eq!(snapshot.failed_files, 1);
        assert_eq!(
            snapshot.window_title(&CopyController::new()),
            "mcopy - Copy incomplete"
        );
        assert!(!snapshot.should_auto_close);
    }

    #[test]
    fn a_clean_run_is_eligible_for_auto_close() {
        let progress = CopyProgress::new(1);
        progress.apply(update(ProgressPhase::Finished, None));
        progress.complete();

        let snapshot = progress.snapshot();
        assert!(snapshot.is_terminal());
        // The delay has not elapsed yet, but nothing blocks it either.
        assert_eq!(snapshot.failed_files, 0);
    }

    /// Regression guard: an error banner that auto-dismisses after 900ms is a
    /// silent failure with extra steps.
    #[test]
    fn a_run_with_failures_never_auto_closes() {
        let progress = CopyProgress::new(1);
        progress.apply(update(
            ProgressPhase::Failed,
            Some(CopyErrorKind::PermissionDenied),
        ));
        progress.complete();

        std::thread::sleep(AUTO_CLOSE_DELAY + Duration::from_millis(50));

        let snapshot = progress.snapshot();
        assert!(snapshot.is_terminal());
        assert!(
            !snapshot.should_auto_close,
            "the window must stay up so the failure reason stays readable"
        );
    }

    #[test]
    fn cancelled_discovery_shows_cancelled_even_before_totals() {
        let progress = CopyProgress::preparing();
        let controller = CopyController::new();
        controller.cancel();
        progress.finish(CopySummary::cancelled(1));
        let snapshot = progress.snapshot();
        assert!(snapshot.is_cancelled_terminal());
        assert_eq!(snapshot.window_title(&controller), "mcopy - Cancelled");
    }

    #[test]
    fn terminal_state_is_latched_on_first_transition() {
        let progress = CopyProgress::new(1);
        progress.cancelled();
        progress.complete();

        // Cancellation won the race, so the window must not claim success.
        let controller = CopyController::new();
        assert_eq!(
            progress.snapshot().window_title(&controller),
            "mcopy - Cancelled"
        );
    }

    #[test]
    fn window_title_tracks_controller_state() {
        let progress = CopyProgress::new(4);
        let controller = CopyController::new();

        assert_eq!(
            progress.snapshot().window_title(&controller),
            "mcopy - Preparing"
        );

        progress.apply(update(ProgressPhase::Started, None));
        assert_eq!(
            progress.snapshot().window_title(&controller),
            "mcopy - Copying"
        );

        controller.pause();
        assert_eq!(
            progress.snapshot().window_title(&controller),
            "mcopy - Paused"
        );

        controller.cancel();
        assert_eq!(
            progress.snapshot().window_title(&controller),
            "mcopy - Cancelling"
        );
    }

    #[test]
    fn byte_progress_weights_percent_by_bytes_transferred() {
        let progress = CopyProgress::with_totals(2, 1_000);
        progress.apply(ProgressUpdate {
            phase: ProgressPhase::Chunk,
            processed_files: 0,
            file_name: "big.bin".to_string(),
            file_bytes: 250,
            error: None,
        });
        assert!((progress.snapshot().percent() - 25.0).abs() < 0.01);

        progress.apply(ProgressUpdate {
            phase: ProgressPhase::Finished,
            processed_files: 1,
            file_name: "big.bin".to_string(),
            file_bytes: 750,
            error: None,
        });
        assert!((progress.snapshot().percent() - 100.0).abs() < 0.01);
    }

    #[test]
    fn fatal_failure_never_auto_closes_and_surfaces_reason() {
        let progress = CopyProgress::preparing();
        progress.fail("Disk is full");

        std::thread::sleep(AUTO_CLOSE_DELAY + Duration::from_millis(50));

        let snapshot = progress.snapshot();
        assert!(snapshot.is_failed());
        assert!(!snapshot.should_auto_close);
        assert_eq!(snapshot.failure_summary().as_deref(), Some("Disk is full"));
        assert!(snapshot.failure_is_actionable());
        assert_eq!(
            snapshot.window_title(&CopyController::new()),
            "mcopy - Failed"
        );
    }

    #[test]
    fn localized_window_text_and_queue_controls() {
        // Language is process-wide. Keep English regression tests isolated.
        const CHILD: &str = "MCOPY_LOCALIZED_WINDOW_TEST";
        if std::env::var_os(CHILD).is_none() {
            let status =
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", std::thread::current().name().unwrap()])
                    .env(CHILD, "1")
                    .status()
                    .unwrap();
            assert!(status.success());
            return;
        }
        crate::i18n::Language::Tr.select();
        let control = CopyController::new();
        let progress = CopyProgress::preparing();
        let position = QueuePosition {
            place: 2,
            waiting: 3,
        };
        let name = "Çalışma alanı İÖÜĞŞç/".repeat(24);
        progress.set_queue(Some((position, name.clone())));
        progress.move_in_queue(QueueMove::Later);
        assert!(matches!(progress.take_move(), Some(QueueMove::Later)));
        assert!(progress.take_move().is_none());
        assert_eq!(progress.snapshot().queued, Some((position, name)));
        progress.set_queue(None);
        assert_eq!(
            progress.snapshot().window_title(&control),
            "mcopy - Hazırlanıyor"
        );
        assert_eq!(format_bytes(1572864), "1,5 MB");
        assert_eq!(format_eta(3665), "1 sa 1 dk kaldı");
        assert_eq!(format_eta(125), "2 dk 5 sn kaldı");
        assert_eq!(crate::i18n::duration(1250), "1,25 sn");
        assert_eq!(
            crate::i18n::t("Apply to all remaining conflicts"),
            "Kalan tüm çakışmalara uygula"
        );
        assert_eq!(crate::i18n::t("Paste with mcopy"), "mcopy ile yapıştır");
        progress.cancelled();
        assert_eq!(
            progress.snapshot().window_title(&control),
            "mcopy - İptal edildi"
        );
        use crate::i18n::{Language, format_timestamp};
        use std::time::UNIX_EPOCH;
        Language::De.select();
        assert_eq!(format_eta(125), "Noch 2 Min. 5 Sek.");
        assert_eq!(format_bytes(1572864), "1,5 MB");
        assert_eq!(format_timestamp(Some(UNIX_EPOCH)), "01.01.1970 00:00 UTC");
        Language::Ja.select();
        assert_eq!(format_eta(125), "残り 2 分 5 秒");
        assert_eq!(format_bytes(1572864), "1.5 MB");
        assert_eq!(
            format_timestamp(Some(UNIX_EPOCH)),
            "1970年01月01日 00:00 UTC"
        );
        assert!(!crate::ui::assets::right_to_left());
        Language::Ar.select();
        assert!(crate::ui::assets::right_to_left());
        assert_eq!(
            progress.snapshot().window_title(&control),
            "mcopy - تم الإلغاء"
        );
    }

    #[test]
    fn byte_and_eta_formatting_are_human_readable() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_eta(45), "45s left");
        assert_eq!(format_eta(125), "2m 5s left");
        assert_eq!(format_eta(3665), "1h 1m left");
    }
}
