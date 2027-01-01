//! Each shell invocation owns its selection, options and window. Only the
//! FIFO of waiting tickets is shared. No job paths need to be persisted.
use super::{ClipboardStore, PasteLock};
use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::path::Path;
use tempfile::NamedTempFile;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueuePosition {
    pub place: usize,
    pub waiting: usize,
}

#[derive(Clone, Copy)]
pub enum QueueMove {
    Earlier,
    Later,
}

pub struct WaitingPaste<'a> {
    store: &'a ClipboardStore,
    lease: NamedTempFile,
    waiting: bool,
}

impl ClipboardStore {
    pub fn enqueue(&self) -> io::Result<WaitingPaste<'_>> {
        let lease = tempfile::Builder::new()
            .prefix("job-")
            .rand_bytes(16)
            .tempfile_in(&self.dir)?;
        lease.as_file().lock()?;
        let mut job = WaitingPaste {
            store: self,
            lease,
            waiting: false,
        };
        job.edit(|order, id| {
            order.push(id.to_owned());
            Ok(())
        })?;
        job.waiting = true;
        Ok(job)
    }
}

// A killed process leaves a name behind but releases its OS lock.
// Never interpret arbitrary paths from the queue file.
fn live(dir: &Path, id: &str) -> io::Result<bool> {
    if !id.strip_prefix("job-").is_some_and(|s| {
        s.len() == 16 && s.bytes().all(|b| b.is_ascii_alphanumeric())
    }) {
        return Ok(false);
    }
    let path = dir.join(id);
    let file = match File::options().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    match file.try_lock() {
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e),
        Ok(()) => {
            drop(file);
            let _ = fs::remove_file(path);
            Ok(false)
        },
    }
}

impl WaitingPaste<'_> {
    fn edit<T>(
        &self,
        change: impl FnOnce(&mut Vec<String>, &str) -> io::Result<T>,
    ) -> io::Result<T> {
        let dir = &self.store.dir;
        let mutex = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("queue.lock"))?;
        mutex.lock()?;
        let path = dir.join("queue.json");
        let old: Vec<String> = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        let id = self.lease.path().file_name().unwrap().to_str().unwrap();
        let mut order = Vec::new();
        for name in &old {
            if name == id || live(dir, name)? {
                order.push(name.clone());
            }
        }
        let result = change(&mut order, id)?;
        if order != old {
            let mut tmp = NamedTempFile::new_in(dir)?;
            serde_json::to_writer(&mut tmp, &order)?;
            tmp.flush()?;
            tmp.persist(path)?;
        }
        Ok(result)
    }

    /// Only the head can take the paste lock. Remove it from the editable
    /// list under the same mutex, leaving the active job out of reach.
    pub fn poll(
        &mut self,
        movement: Option<QueueMove>,
    ) -> io::Result<Result<PasteLock, QueuePosition>> {
        let result = self.edit(|order, id| {
            let mut index = order
                .iter()
                .position(|s| s == id)
                .ok_or(io::ErrorKind::NotFound)?;
            let next = match movement {
                Some(QueueMove::Earlier) => index.saturating_sub(1),
                Some(QueueMove::Later) => (index + 1).min(order.len() - 1),
                None => index,
            };
            order.swap(index, next);
            index = next;
            if index == 0
                && let Some(lock) = self.store.try_lock_paste()?
            {
                order.remove(0);
                return Ok(Ok(lock));
            }
            Ok(Err(QueuePosition {
                place: index + 1,
                waiting: order.len(),
            }))
        })?;
        self.waiting = result.is_err();
        Ok(result)
    }
}

impl Drop for WaitingPaste<'_> {
    fn drop(&mut self) {
        if self.waiting {
            // If cleanup fails the next edit prunes the unowned lease.
            let _ = self.edit(|order, id| {
                order.retain(|s| s != id);
                Ok(())
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ConflictPolicy, ConflictResolver, collect_files,
        copy_files_with_options,
    };

    #[test]
    fn process_exit_releases_a_waiting_ticket() -> anyhow::Result<()> {
        const ROOT: &str = "MCOPY_QUEUE_TEST_DIR";
        if let Some(dir) = std::env::var_os(ROOT) {
            let store = ClipboardStore::at(dir.into());
            let mut job = store.enqueue()?;
            assert_eq!(job.poll(None)?.err().unwrap().place, 1);
            // Exit without running destructors or unlinking the ticket.
            std::process::exit(0);
        }
        let tmp = tempfile::tempdir()?;
        let store = ClipboardStore::at(tmp.path().to_owned());
        let guard = store.try_lock_paste()?.unwrap();
        let status = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(ROOT, tmp.path())
            .status()?;
        assert!(status.success());
        assert!(tmp.path().join("queue.json").exists());
        let mut next = store.enqueue()?;
        assert_eq!(next.poll(None)?.err().unwrap().place, 1);
        drop(guard);
        assert!(next.poll(None)?.is_ok());
        Ok(())
    }

    #[tokio::test]
    async fn removing_the_middle_job_preserves_snapshots_order_and_later_clipboard()
    -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let store = ClipboardStore::at(root.join("state"));
        let submit = |name: &str, policy| -> anyhow::Result<_> {
            let src = root.join(name);
            let target = root.join(format!("out-{name}"));
            fs::write(&src, name)?;
            fs::create_dir(&target)?;
            fs::write(target.join(name), "old")?;
            Ok((
                store.enqueue()?,
                store.store(&[src])?,
                target,
                ConflictResolver::new(policy),
            ))
        };
        let mut first = submit("a", ConflictPolicy::Overwrite)?;
        let guard = first.0.poll(None)?.ok().unwrap();
        let mut second = submit("b", ConflictPolicy::Overwrite)?;
        let mut third = submit("c", ConflictPolicy::Rename)?;
        assert_eq!(third.0.poll(None)?.err().unwrap().place, 2);
        assert_eq!(
            third.0.poll(Some(QueueMove::Earlier))?.err().unwrap().place,
            1
        );
        assert_eq!(
            second
                .0
                .poll(Some(QueueMove::Earlier))?
                .err()
                .unwrap()
                .place,
            1
        );
        drop(second);
        assert_eq!(
            third.0.poll(None)?.err().unwrap(),
            QueuePosition {
                place: 1,
                waiting: 1
            }
        );
        let late = root.join("late");
        fs::write(&late, "unrelated")?;
        let selection = store.store(&[late])?;
        let mut lock = Some(guard);
        for (mut ticket, snapshot, target, resolver) in [first, third] {
            let _active = lock
                .take()
                .unwrap_or_else(|| ticket.poll(None).unwrap().ok().unwrap());
            assert!(store.try_lock_paste()?.is_none());
            let files = collect_files(&snapshot.items()[0], &target).await?;
            let summary =
                copy_files_with_options(files, 1, None, None, resolver).await?;
            store.settle_paste(&snapshot, summary)?;
        }
        assert_eq!(fs::read(root.join("out-a/a"))?, b"a");
        assert_eq!(fs::read(root.join("out-b/b"))?, b"old");
        assert_eq!(fs::read(root.join("out-c/c"))?, b"old");
        assert_eq!(fs::read(root.join("out-c/c - Copy"))?, b"c");
        assert_eq!(store.load(), selection);
        Ok(())
    }
}
