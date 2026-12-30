//! One shared I/O limit across roots. No permit is held while scheduling children.
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::sync::{Semaphore, SemaphorePermit};

#[derive(Default)]
struct Gauge {
    current: AtomicUsize,
    peak: AtomicUsize,
}
impl Gauge {
    fn enter(&self) -> Guard<'_> {
        self.peak
            .fetch_max(self.current.fetch_add(1, Relaxed) + 1, Relaxed);
        Guard(self)
    }
}
pub(super) struct Guard<'a>(&'a Gauge);
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.0.current.fetch_sub(1, Relaxed);
    }
}

#[derive(Debug)]
pub struct Peaks {
    pub tasks: usize,
    pub scans: usize,
    pub directories: usize,
    pub copies: usize,
    pub files: usize,
}

pub(super) enum Stage {
    Scan,
    Directory,
    Copy,
}

pub(super) struct Workers {
    pub limit: usize,
    pub adaptive: bool,
    slots: Semaphore,
    tasks: Gauge,
    scans: Gauge,
    dirs: Gauge,
    copies: Gauge,
    files: Gauge,
}

impl Workers {
    pub fn new(jobs: Option<usize>) -> Arc<Self> {
        let limit =
            crate::calculate_concurrency(jobs).min(Semaphore::MAX_PERMITS);
        Arc::new(Self {
            limit,
            adaptive: jobs.is_none(),
            slots: Semaphore::new(limit),
            tasks: Gauge::default(),
            scans: Gauge::default(),
            dirs: Gauge::default(),
            copies: Gauge::default(),
            files: Gauge::default(),
        })
    }

    pub async fn enter(
        &self,
        stage: Stage,
    ) -> (SemaphorePermit<'_>, Guard<'_>, Guard<'_>) {
        let permit = self
            .slots
            .acquire()
            .await
            .expect("job semaphore stays open");
        let gauge = match stage {
            Stage::Scan => &self.scans,
            Stage::Directory => &self.dirs,
            Stage::Copy => &self.copies,
        };
        (permit, self.tasks.enter(), gauge.enter())
    }
    pub fn opened(&self) -> Guard<'_> {
        self.files.enter()
    }
    /// Only overlap I/O and hashing when automatic mode has an idle slot.
    /// Never wait for a second permit while holding the first.
    pub fn spare_for_hashing(
        &self,
    ) -> Option<(SemaphorePermit<'_>, Guard<'_>)> {
        if !self.adaptive {
            return None;
        }
        let permit = self.slots.try_acquire().ok()?;
        Some((permit, self.tasks.enter()))
    }
    pub fn peaks(&self) -> Peaks {
        Peaks {
            tasks: self.tasks.peak.load(Relaxed),
            scans: self.scans.peak.load(Relaxed),
            directories: self.dirs.peak.load(Relaxed),
            copies: self.copies.peak.load(Relaxed),
            files: self.files.peak.load(Relaxed),
        }
    }
}

// Compare equal-size windows of small files on this destination. Keep the
// lower fan-out on a near tie. Large or mixed jobs keep the initial width.
#[derive(Default)]
pub(super) struct Tuning {
    sample: usize,
    best: Option<(usize, Duration)>,
}
impl Tuning {
    pub fn width(&self, limit: usize) -> usize {
        [4, 8, limit, 2]
            .get(self.sample)
            .copied()
            .or_else(|| self.best.map(|p| p.0))
            .unwrap_or(4)
            .min(limit)
    }
    pub fn observe(&mut self, width: usize, elapsed: Duration) {
        if self.sample >= 4 {
            return;
        }
        if self.best.is_none_or(|(n, t)| {
            elapsed < t.mul_f64(if width < n { 1.05 } else { 0.95 })
        }) {
            self.best = Some((width, elapsed));
        }
        self.sample += 1;
    }
}

#[test]
fn hashing_never_waits_for_capacity_or_expands_fixed_jobs() {
    assert!(Workers::new(Some(4)).spare_for_hashing().is_none());
    let workers = Workers::new(None);
    let slots: Vec<_> = (0..workers.limit)
        .map(|_| workers.spare_for_hashing().unwrap())
        .collect();
    assert!(workers.spare_for_hashing().is_none());
    assert_eq!(workers.peaks().tasks, workers.limit);
    drop(slots);
    assert!(workers.spare_for_hashing().is_some());
}

#[test]
fn slow_probe_does_not_increase_parallelism() {
    let mut t = Tuning::default();
    for ms in [10, 30, 30, 9] {
        t.observe(t.width(8), Duration::from_millis(ms));
    }
    assert_eq!(t.width(8), 2);
    assert_eq!(t.width(1), 1);
}
