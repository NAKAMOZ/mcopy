//! Single resumable direct copy. The immutable plan is separate from the
//! small cursor so a checkpoint never rewrites the entire tree.
use super::{
    ConflictPolicy, ConflictResolver, CopyController, CopyItemKind,
    ItemOutcome, ProgressCallback, ProgressPhase, ProgressUpdate,
    directories::DirectoryPlan,
    space,
    verified::{digest, identity, open_file, open_regular},
};
use crate::clipboard::{ClipboardStore, PasteLock};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

const INTERVAL: u64 = 4 * 1024 * 1024;
type Hash = [u8; 32];
#[derive(Serialize, Deserialize, PartialEq)]
struct Stamp {
    size: u64,
    modified: SystemTime,
    hash: Hash,
}
#[derive(Serialize, Deserialize)]
struct Entry {
    src: PathBuf,
    dst: PathBuf,
    parent: PathBuf,
    source: Stamp,
    original: Option<Stamp>,
}
#[derive(Serialize, Deserialize)]
struct Plan {
    root: PathBuf,
    target: PathBuf,
    policy: ConflictPolicy,
    files: Vec<Entry>,
    directories: Vec<(PathBuf, PathBuf)>,
}
#[derive(Serialize, Deserialize)]
struct Partial {
    path: PathBuf,
    identity: (u64, u64),
    offset: u64,
    hash: Hash,
}
#[derive(Serialize, Deserialize, Default)]
struct Cursor {
    done: usize,
    stage: Option<Partial>,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum Action {
    Resume,
    Restart,
    Discard,
}

pub struct Recovery {
    dir: PathBuf,
    _lock: PasteLock,
}

fn directory() -> Result<PathBuf> {
    #[cfg(mcopy_store)]
    let base = crate::platform::store::data_dir();
    #[cfg(not(mcopy_store))]
    let base = dirs::data_local_dir()
        .context(crate::i18n::t("Cannot locate private app data"))?
        .join("mcopy");
    Ok(base.join("recovery-v1"))
}

pub fn pending() -> bool {
    directory().is_ok_and(|dir| dir.join("plan.json").is_file())
}

fn save(dir: &Path, name: &str, value: &impl Serialize) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut temp, value)?;
    temp.flush()?;
    temp.as_file().sync_all()?;
    temp.persist(dir.join(name))?;
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

async fn stamp(path: &Path, c: &CopyController) -> Result<Option<Stamp>> {
    let meta = match tokio::fs::symlink_metadata(path).await {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        meta.is_file(),
        crate::tf!(
            "Expected regular file at {}",
            "Normal bir dosya bekleniyordu: {}",
            path.display()
        )
    );
    #[cfg(windows)]
    ensure!(
        super::streams::names(path).await?.is_empty(),
        crate::tf!(
            "Resumable copies cannot checkpoint named streams. Use a direct copy for {}",
            "Adlandırılmış akışlar kurtarma kaydına eklenemez. Doğrudan kopyalayın: {}",
            path.display()
        )
    );
    let hash = digest(path, c)
        .await?
        .context(crate::i18n::t("Copy cancelled"))?;
    Ok(Some(Stamp {
        size: meta.len(),
        modified: meta.modified()?,
        hash,
    }))
}

impl Partial {
    fn open(&self, item: &Entry, writable: bool) -> Result<fs::File> {
        ensure!(
            self.path.parent() == Some(item.parent.as_path())
                && self
                    .path
                    .file_name()
                    .and_then(|v| v.to_str())
                    .is_some_and(|v| v.starts_with(".mcopy-part-"))
                && self.path != item.dst
                && self.path != item.src
                && item
                    .dst
                    .parent()
                    .context(crate::i18n::t("Missing parent"))?
                    .canonicalize()?
                    == item.parent,
            crate::i18n::t("Unsafe temporary path")
        );
        ensure!(
            self.path.symlink_metadata()?.is_file(),
            crate::i18n::t("Temporary file was replaced")
        );
        let file = open_file(&self.path, writable)?;
        ensure!(
            identity(&file)? == self.identity,
            crate::i18n::t("Temporary file identity changed")
        );
        Ok(file)
    }
}

impl Recovery {
    pub fn open() -> Result<Self> {
        Self::at(directory()?)
    }
    fn at(dir: PathBuf) -> Result<Self> {
        let store = ClipboardStore::at(dir.clone());
        let lock = store
            .try_lock_paste()?
            .context(crate::i18n::t("Another resumable copy is active"))?;
        Ok(Self { dir, _lock: lock })
    }

    fn checkpoint(&self, cursor: &Cursor) -> Result<()> {
        save(&self.dir, "cursor.json", cursor)
    }

    fn load(&self) -> Result<(Plan, Cursor)> {
        let plan: Plan = serde_json::from_reader(
            fs::File::open(self.dir.join("plan.json"))
                .context(crate::i18n::t("No interrupted copy"))?,
        )?;
        let cursor: Cursor = serde_json::from_reader(fs::File::open(
            self.dir.join("cursor.json"),
        )?)?;
        ensure!(
            cursor.done <= plan.files.len()
                && (cursor.stage.is_none() || cursor.done < plan.files.len()),
            crate::i18n::t("Invalid recovery cursor")
        );
        Ok((plan, cursor))
    }

    pub fn description(&self) -> Result<String> {
        let (plan, cursor) = self.load()?;
        Ok(crate::tf!(
            "{} → {} ({} of {} files complete)",
            "{} → {} ({}/{} dosya tamamlandı)",
            plan.root.display(),
            plan.target.display(),
            cursor.done,
            plan.files.len()
        ))
    }

    fn clear(&self, plan: &Plan, cursor: &Cursor) -> Result<()> {
        if let Some(stage) = &cursor.stage
            && stage.path.try_exists()?
        {
            let item = &plan.files[cursor.done];
            drop(stage.open(item, false)?);
            fs::remove_file(&stage.path)?;
        }
        fs::remove_file(self.dir.join("plan.json"))?;
        fs::remove_file(self.dir.join("cursor.json"))?;
        Ok(())
    }

    pub async fn recover(
        &self,
        action: Action,
        c: &CopyController,
        callback: Option<ProgressCallback>,
    ) -> Result<()> {
        let (plan, cursor) = self.load()?;
        match action {
            Action::Resume => self.run(plan, cursor, c, callback).await,
            Action::Discard => self.clear(&plan, &cursor),
            Action::Restart => {
                self.clear(&plan, &cursor)?;
                self.start(&plan.root, &plan.target, plan.policy, c, callback)
                    .await
            },
        }
    }

    pub async fn start(
        &self,
        root: &Path,
        target: &Path,
        policy: ConflictPolicy,
        c: &CopyController,
        callback: Option<ProgressCallback>,
    ) -> Result<()> {
        ensure!(
            !self.dir.join("plan.json").try_exists()?,
            crate::i18n::t(
                "An interrupted copy exists. Use mcopy recover resume, restart or discard."
            )
        );
        ensure!(
            policy != ConflictPolicy::Ask,
            crate::i18n::t(
                "Select a fixed conflict policy for resumable copies"
            )
        );
        let root = std::path::absolute(root)?;
        let target = target.canonicalize()?;
        ensure!(
            !crate::clipboard::try_target_is_inside_sources(
                &target,
                std::slice::from_ref(&root)
            )?,
            crate::i18n::t("Destination overlaps source")
        );
        let state = self.dir.canonicalize()?;
        ensure!(
            !state.starts_with(root.canonicalize()?)
                && !target.starts_with(&state),
            crate::i18n::t("Recovery data overlaps this copy")
        );
        let items =
            super::collect_files_with_control(&root, &target, c).await?;
        for item in &items {
            match &item.kind {
                CopyItemKind::File | CopyItemKind::Directory => {},
                CopyItemKind::Symlink { .. } => bail!(crate::tf!(
                    "Resumable copies require regular files and folders. Link at {}",
                    "Sürdürülebilir kopyalama yalnızca normal dosya ve klasörleri destekler. Bağlantı: {}",
                    item.src.display()
                )),
                CopyItemKind::Unreadable { message, .. } => {
                    bail!("{}: {message}", item.src.display())
                },
            }
        }
        let resolver = ConflictResolver::new(policy);
        let dirs = DirectoryPlan::default()
            .prepare(&items, c.workers.limit, c, &resolver)
            .await;
        let mut plan = Plan {
            root,
            target,
            policy,
            files: vec![],
            directories: vec![],
        };
        let mut names: std::collections::HashSet<_> =
            items.iter().map(|i| i.dst.clone()).collect();
        let mut skipped = 0usize;
        for (mut item, outcome) in
            space::prepare(items, &dirs, policy, c, space::available)
        {
            match outcome {
                Some(ItemOutcome::Skipped) => {
                    skipped += 1;
                    continue;
                },
                Some(ItemOutcome::Failed(_, message)) => {
                    bail!("{}: {message}", item.dst.display())
                },
                Some(ItemOutcome::Cancelled) => {
                    bail!(crate::i18n::t("Copy cancelled"))
                },
                _ => {},
            }
            if item.kind == CopyItemKind::Directory {
                plan.directories
                    .push((item.dst.clone(), item.dst.canonicalize()?));
                continue;
            }
            if item.dst.symlink_metadata().is_ok() {
                match policy {
                    ConflictPolicy::Skip => {
                        skipped += 1;
                        continue;
                    },
                    ConflictPolicy::Rename => {
                        let next =
                            super::walk::copy_candidates(&item.dst, false)
                                .find(|path| {
                                    !names.contains(path)
                                        && path.symlink_metadata().is_err()
                                })
                                .context(crate::i18n::t("No free copy name"))?;
                        item.dst = next;
                        names.insert(item.dst.clone());
                    },
                    _ => {},
                }
            }
            let source = stamp(&item.src, c)
                .await?
                .context(crate::i18n::t("Source disappeared"))?;
            let original = stamp(&item.dst, c).await?;
            let parent = item
                .dst
                .parent()
                .context(crate::i18n::t("Destination parent missing"))?
                .canonicalize()?;
            plan.files.push(Entry {
                src: item.src,
                dst: item.dst,
                parent,
                source,
                original,
            });
        }
        ensure!(!c.is_cancelled(), crate::i18n::t("Copy cancelled"));
        if skipped > 0 {
            space::notice(
                c,
                &crate::tf!(
                    "{skipped} skipped items were not verified.",
                    "Atlanan {skipped} öğe doğrulanmadı."
                ),
            );
        }
        let cursor = Cursor::default();
        self.checkpoint(&cursor)?;
        save(&self.dir, "plan.json", &plan)?;
        self.run(plan, cursor, c, callback).await
    }

    async fn run(
        &self,
        plan: Plan,
        mut cursor: Cursor,
        c: &CopyController,
        callback: Option<ProgressCallback>,
    ) -> Result<()> {
        let result = self.transfer(&plan, &mut cursor, c, callback).await;
        if result.is_ok() || c.is_cancelled() {
            self.clear(&plan, &cursor)?;
        }
        result
    }

    async fn transfer(
        &self,
        plan: &Plan,
        cursor: &mut Cursor,
        c: &CopyController,
        callback: Option<ProgressCallback>,
    ) -> Result<()> {
        let mut buf = vec![0; super::COPY_BUFFER_SIZE];
        for (dir, expected) in &plan.directories {
            ensure!(
                dir.symlink_metadata()?.is_dir()
                    && dir.canonicalize()? == *expected,
                crate::tf!(
                    "Destination directory changed: {}",
                    "Hedef klasör değişti: {}",
                    dir.display()
                )
            );
        }
        for (index, item) in plan.files.iter().enumerate() {
            ensure!(
                item.dst
                    .parent()
                    .context(crate::i18n::t("Missing parent"))?
                    .canonicalize()?
                    == item.parent,
                crate::i18n::t("Destination directory changed")
            );
            ensure!(
                stamp(&item.src, c).await?.as_ref() == Some(&item.source),
                crate::tf!(
                    "Source changed: {}",
                    "Kaynak değişti: {}",
                    item.src.display()
                )
            );
            let dst = stamp(&item.dst, c).await?;
            let published =
                dst.as_ref().is_some_and(|s| s.hash == item.source.hash);
            if index < cursor.done {
                ensure!(
                    published,
                    crate::tf!(
                        "Completed destination changed: {}",
                        "Tamamlanan hedef değişti: {}",
                        item.dst.display()
                    )
                );
                continue;
            }
            // A kill can land between the atomic rename and cursor advance.
            if published
                && let Some(stage) = &cursor.stage
                && stage.offset == item.source.size
                && !stage.path.try_exists()?
            {
                cursor.done += 1;
                cursor.stage = None;
                self.checkpoint(cursor)?;
                continue;
            }
            ensure!(
                dst == item.original,
                crate::tf!(
                    "Destination changed: {}",
                    "Hedef değişti: {}",
                    item.dst.display()
                )
            );
            let offset = cursor.stage.as_ref().map_or(0, |s| s.offset);
            ensure!(
                offset <= item.source.size,
                crate::i18n::t("Invalid recovery offset")
            );
            let remaining = item.source.size - offset;
            match space::available(&item.parent) {
                Ok((_, free)) => ensure!(
                    remaining <= free,
                    crate::tf!(
                        "Not enough free space for {}",
                        "Yeterli boş alan yok: {}",
                        item.dst.display()
                    )
                ),
                Err(_) => space::notice(c, space::UNKNOWN),
            }
            if cursor.stage.is_none() {
                let temp = tempfile::Builder::new()
                    .prefix(".mcopy-part-")
                    .tempfile_in(&item.parent)?;
                let id = identity(temp.as_file())?;
                cursor.stage = Some(Partial {
                    path: temp.path().to_owned(),
                    identity: id,
                    offset: 0,
                    hash: Sha256::digest([]).into(),
                });
                self.checkpoint(cursor)?;
                temp.keep()?;
            }
            let stage = cursor.stage.as_ref().unwrap();
            let path = stage.path.clone();
            let mut out = tokio::fs::File::from_std(stage.open(item, true)?);
            let mut input = open_regular(&item.src).await?;
            let mut hash = Sha256::new();
            let mut prefix = (&mut out).take(offset);
            while prefix.limit() > 0 {
                ensure!(
                    c.wait_until_resumed().await,
                    crate::i18n::t("Copy cancelled")
                );
                let n = prefix.read(&mut buf).await?;
                ensure!(n > 0, crate::i18n::t("Temporary file truncated"));
                hash.update(&buf[..n]);
            }
            ensure!(
                Hash::from(hash.clone().finalize()) == stage.hash,
                crate::i18n::t("Temporary file changed")
            );
            // An uncommitted tail may have been buffered at process death.
            out.set_len(offset).await?;
            out.seek(io::SeekFrom::Start(offset)).await?;
            input.seek(io::SeekFrom::Start(offset)).await?;
            let mut written = offset;
            let report = |phase, bytes| {
                if let Some(cb) = &callback {
                    cb(ProgressUpdate {
                        phase,
                        processed_files: index
                            + usize::from(phase == ProgressPhase::Finished),
                        file_name: item
                            .src
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned(),
                        file_bytes: bytes,
                        error: None,
                    });
                }
            };
            report(ProgressPhase::Started, offset);
            while written < item.source.size {
                ensure!(
                    c.wait_until_resumed().await,
                    crate::i18n::t("Copy cancelled")
                );
                let n = input.read(&mut buf).await?;
                ensure!(
                    n > 0 && written + n as u64 <= item.source.size,
                    crate::i18n::t("Source changed")
                );
                ensure!(c.pace(n).await, crate::i18n::t("Copy cancelled"));
                out.write_all(&buf[..n]).await?;
                hash.update(&buf[..n]);
                written += n as u64;
                let stage = cursor.stage.as_mut().unwrap();
                let delta = written - stage.offset;
                if delta >= INTERVAL || written == item.source.size {
                    out.flush().await?;
                    out.sync_all().await?;
                    stage.offset = written;
                    stage.hash = hash.clone().finalize().into();
                    self.checkpoint(cursor)?;
                    report(ProgressPhase::Chunk, delta);
                }
            }
            ensure!(
                Hash::from(hash.finalize()) == item.source.hash
                    && stamp(&item.src, c).await?.as_ref()
                        == Some(&item.source),
                crate::tf!(
                    "Source changed: {}",
                    "Kaynak değişti: {}",
                    item.src.display()
                )
            );
            ensure!(
                digest(&path, c).await? == Some(item.source.hash),
                crate::i18n::t("Output verification failed")
            );
            #[cfg(windows)]
            ensure!(
                super::streams::names(&path).await?.is_empty(),
                crate::i18n::t("Unexpected named stream on temporary file")
            );
            ensure!(
                stamp(&item.dst, c).await? == item.original,
                crate::tf!(
                    "Destination changed: {}",
                    "Hedef değişti: {}",
                    item.dst.display()
                )
            );
            ensure!(
                c.wait_until_resumed().await,
                crate::i18n::t("Copy cancelled")
            );
            let file = out.into_std().await;
            drop(cursor.stage.as_ref().unwrap().open(item, false)?);

            if item.original.is_some() {
                fs::rename(&path, &item.dst)?;
            } else {
                let mut temp = tempfile::TempPath::try_from_path(&path)?;
                temp.disable_cleanup(true);
                temp.persist_noclobber(&item.dst)?;
            }
            super::preserve_metadata(&file, item.src.metadata(), &item.dst);
            drop(file);
            cursor.done += 1;
            cursor.stage = None;
            self.checkpoint(cursor)?;
            report(ProgressPhase::Finished, 0);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        process::Command,
        sync::{
            Arc,
            atomic::{AtomicU64, Ordering},
        },
        time::{Duration, Instant},
    };

    const CHILD: &str = "MCOPY_RECOVERY_TEST_ROOT";

    #[cfg(windows)]
    #[tokio::test]
    async fn unsupported_streams_do_not_leave_a_pending_job_or_replace_data()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let job = Recovery::at(root.join("private"))?;
        let src = root.join("document");
        let dst = root.join("dst");
        fs::create_dir(&dst)?;
        fs::write(&src, "new")?;
        fs::write(root.join("document:note"), "important")?;
        fs::write(dst.join("document"), "original")?;
        let error = job
            .start(
                &src,
                &dst,
                ConflictPolicy::Overwrite,
                &CopyController::new(),
                None,
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("named streams"));
        assert_eq!(fs::read(dst.join("document"))?, b"original");
        assert!(!job.dir.join("plan.json").exists());
        assert_eq!(fs::read_dir(dst)?.count(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn resumable_skip_reports_unverified_items_including_empty_files()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let job = Recovery::at(root.join("private"))?;
        let src = root.join("tree");
        let dst = root.join("dst");
        fs::create_dir(&src)?;
        fs::create_dir_all(dst.join("tree"))?;
        for name in ["empty", "full"] {
            fs::write(
                src.join(name),
                if name == "empty" { "" } else { "new" },
            )?;
            fs::write(dst.join("tree").join(name), "original")?;
        }
        let notices = Arc::new(std::sync::Mutex::new(Vec::new()));
        let received = notices.clone();
        let control = CopyController::new().with_space_notice(move |msg| {
            received.lock().unwrap().push(msg.to_owned());
        });
        job.start(&src, &dst, ConflictPolicy::Skip, &control, None)
            .await?;
        assert!(
            notices
                .lock()
                .unwrap()
                .iter()
                .any(|m| m == "2 skipped items were not verified.")
        );
        assert_eq!(fs::read(dst.join("tree/empty"))?, b"original");
        assert_eq!(fs::read(dst.join("tree/full"))?, b"original");
        Ok(())
    }
    #[tokio::test]
    async fn child_transfer() -> Result<()> {
        let Some(path) = std::env::var_os(CHILD) else {
            return Ok(());
        };
        let root = PathBuf::from(path);
        let marker = root.join("checkpoint");
        let job = Recovery::at(root.join("private"))?;
        job.start(
            &root.join("src"),
            &root.join("dst"),
            ConflictPolicy::Overwrite,
            &CopyController::new(),
            Some(Box::new(move |u| {
                if u.processed_files == 1 && u.phase == ProgressPhase::Chunk {
                    fs::write(&marker, b"ready").unwrap();
                    std::thread::sleep(Duration::from_secs(45));
                }
            })),
        )
        .await
    }

    fn interrupt() -> Result<tempfile::TempDir> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("src"))?;
        fs::create_dir_all(root.join("dst/src"))?;
        for name in ["one", "two"] {
            fs::write(
                root.join("src").join(name),
                vec![9; INTERVAL as usize + 128],
            )?;
            fs::write(root.join("dst/src").join(name), b"old")?;
        }
        let mut child = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "copy::recovery::tests::child_transfer",
                "--nocapture",
            ])
            .env(CHILD, root)
            .spawn()?;
        let start = Instant::now();
        while !root.join("checkpoint").exists() {
            if let Some(code) = child.try_wait()? {
                bail!("child exited before checkpoint: {code}");
            }
            if start.elapsed() > Duration::from_secs(30) {
                child.kill()?;
                child.wait()?;
                bail!("checkpoint timed out");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let busy = Recovery::at(root.join("private")).is_err();
        child.kill()?;
        child.wait()?;
        assert!(busy);
        Ok(temp)
    }

    #[tokio::test]
    async fn killed_child_resumes_verified_prefix_without_rewriting_completed_file()
    -> Result<()> {
        let temp = interrupt()?;
        let job = Recovery::at(temp.path().join("private"))?;
        let (plan, cursor) = job.load()?;
        let stage = cursor.stage.unwrap();
        assert_eq!((cursor.done, stage.offset), (1, INTERVAL));
        let first = &plan.files[0];
        let second = &plan.files[1];
        assert_eq!(fs::read(&second.dst)?, b"old");
        let c = CopyController::new();
        let modify = |path: &Path, b| {
            fs::OpenOptions::new()
                .write(true)
                .open(path)?
                .write_all(&[b])
        };
        let mtime = second.src.metadata()?.modified()?;
        modify(&second.src, 8)?;
        assert!(
            job.recover(Action::Resume, &c, None)
                .await
                .unwrap_err()
                .to_string()
                .contains("Source changed")
        );
        modify(&second.src, 9)?;
        fs::File::options()
            .write(true)
            .open(&second.src)?
            .set_modified(mtime)?;
        let mtime = second.dst.metadata()?.modified()?;
        modify(&second.dst, b'x')?;
        assert!(
            job.recover(Action::Resume, &c, None)
                .await
                .unwrap_err()
                .to_string()
                .contains("Destination changed")
        );
        modify(&second.dst, b'o')?;
        fs::File::options()
            .write(true)
            .open(&second.dst)?
            .set_modified(mtime)?;
        modify(&stage.path, 7)?;
        assert!(
            job.recover(Action::Resume, &c, None)
                .await
                .unwrap_err()
                .to_string()
                .contains("Temporary file changed")
        );
        modify(&stage.path, 9)?;
        fs::File::options()
            .append(true)
            .open(&stage.path)?
            .write_all(b"uncommitted")?;
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(123456789);
        fs::File::options()
            .write(true)
            .open(&first.dst)?
            .set_modified(old)?;
        let bytes = Arc::new(AtomicU64::default());
        let tally = bytes.clone();
        job.recover(
            Action::Resume,
            &c,
            Some(Box::new(move |u| {
                if u.phase == ProgressPhase::Chunk {
                    tally.fetch_add(u.file_bytes, Ordering::Relaxed);
                }
            })),
        )
        .await?;
        assert_eq!(bytes.load(Ordering::Relaxed), 128);
        assert_eq!(first.dst.metadata()?.modified()?, old);
        for f in plan.files {
            assert_eq!(fs::read(f.src)?, fs::read(f.dst)?);
        }
        assert!(!stage.path.exists() && !job.dir.join("plan.json").exists());
        Ok(())
    }

    #[tokio::test]
    async fn restart_rescans_and_discard_preserves_published_data() -> Result<()>
    {
        for action in [Action::Discard, Action::Restart] {
            let temp = interrupt()?;
            let job = Recovery::at(temp.path().join("private"))?;
            let (plan, cursor) = job.load()?;
            let second = &plan.files[1];
            fs::write(&second.src, "new")?;
            job.recover(action, &CopyController::new(), None).await?;
            assert_eq!(
                fs::read(&second.dst)?,
                if matches!(action, Action::Discard) {
                    b"old"
                } else {
                    b"new"
                }
            );
            assert_eq!(
                fs::read(&plan.files[0].dst)?,
                fs::read(&plan.files[0].src)?
            );
            assert!(
                !cursor.stage.unwrap().path.exists()
                    && !job.dir.join("plan.json").exists()
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn explicit_cancel_removes_checkpoint_and_stage() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let job = Recovery::at(root.join("private"))?;
        let c = CopyController::new();
        let stop = c.clone();
        fs::create_dir(root.join("dst"))?;
        fs::write(root.join("input"), vec![3; INTERVAL as usize + 1])?;
        let result = job
            .start(
                &root.join("input"),
                &root.join("dst"),
                ConflictPolicy::Overwrite,
                &c,
                Some(Box::new(move |u| {
                    if u.phase == ProgressPhase::Chunk {
                        stop.cancel();
                    }
                })),
            )
            .await;
        assert!(result.is_err() && c.is_cancelled());
        assert!(!job.dir.join("plan.json").exists());
        assert_eq!(root.join("dst").read_dir()?.count(), 0);
        job.start(
            &root.join("input"),
            &root.join("dst"),
            ConflictPolicy::Overwrite,
            &CopyController::new(),
            None,
        )
        .await?;
        assert_eq!(
            fs::read(root.join("input"))?,
            fs::read(root.join("dst/input"))?
        );
        Ok(())
    }
}
