//! Stage every regular file before publishing it.
use super::{
    CHUNK_REPORT_INTERVAL, COPY_BUFFER_SIZE, CopyController, CopyErrorKind,
    CopyItem, ItemOutcome, preserve_metadata,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};
use tokio::sync::{mpsc, oneshot};

/// One blocking job per file instead of a round trip to Tokio for every
/// read, write and metadata query. Keep callbacks on the calling task.
/// Acknowledging each report preserves the pause/cancel boundary, including
/// when the callback itself cancels. Dropping the caller closes the channel.
struct Worker {
    control: CopyController,
    reports: mpsc::Sender<(Report, oneshot::Sender<()>)>,
}

enum Report {
    Progress(u64),
    BeforeWrite(usize),
}

async fn run_io<T: Send + 'static>(
    control: &CopyController,
    on_chunk: &(dyn Fn(u64) + Sync),
    work: impl FnOnce(&Worker) -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let (reports, mut rx) = mpsc::channel(1);
    let worker = Worker {
        control: control.clone(),
        reports,
    };
    let job = tokio::task::spawn_blocking(move || work(&worker));
    while let Some((report, ack)) = rx.recv().await {
        match report {
            Report::Progress(bytes) => {
                if bytes != 0 {
                    on_chunk(bytes);
                }
                control.wait_until_resumed().await;
            },
            Report::BeforeWrite(n) => {
                control.pace(n).await;
            },
        }
        let _ = ack.send(());
    }
    job.await?
}

impl Worker {
    fn cancelled(&self) -> bool {
        self.control.is_cancelled() || self.reports.is_closed()
    }

    fn proceed(&self, delta: u64) -> bool {
        if self.cancelled() {
            return false;
        }
        if delta == 0 && !self.control.is_paused() {
            return true;
        }
        self.report(Report::Progress(delta))
    }

    fn report(&self, report: Report) -> bool {
        let (ack, rx) = oneshot::channel();
        self.reports.blocking_send((report, ack)).is_ok()
            && rx.blocking_recv().is_ok()
            && !self.cancelled()
    }
}

// Open the leaf itself and check its handle before reading any data.
pub(super) async fn open_regular(path: &Path) -> io::Result<tokio::fs::File> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        open_file(&path, false).map(tokio::fs::File::from_std)
    })
    .await?
}

pub(super) async fn digest(
    path: &Path,
    control: &CopyController,
) -> io::Result<Option<Hash>> {
    let path = path.to_owned();
    run_io(control, &|_| {}, move |worker| {
        let file = open_file(&path, false)?;
        let mut buf = buffer(file.metadata()?.len());
        read_hash(&file, worker, &mut buf)
    })
    .await
}

fn buffer(len: u64) -> Vec<u8> {
    vec![0; len.clamp(4096, COPY_BUFFER_SIZE as u64) as usize]
}

fn read_hash(
    file: &File,
    worker: &Worker,
    buf: &mut [u8],
) -> io::Result<Option<Hash>> {
    let _input = worker.control.workers.opened();
    let length = file.metadata()?.len();
    let mut input = file.take(length.saturating_add(1));
    let mut hash = Sha256::new();
    while worker.proceed(0) {
        let n = input.read(buf)?;
        if n == 0 {
            return Ok(Some(hash.finalize().into()));
        }
        hash.update(&buf[..n]);
    }
    Ok(None)
}

fn mismatch(kind: CopyErrorKind) -> ItemOutcome {
    ItemOutcome::Failed(kind, kind.describe().into())
}

/// Never follow a link when opening a source, destination or stage.
pub(super) fn open_file(
    path: &Path,
    writable: bool,
) -> io::Result<std::fs::File> {
    let mut options = std::fs::File::options();
    options.read(true).write(writable);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
        };
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        if writable {
            // Allow the final rename but exclude other writers during verification.
            options.share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE);
        }
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(crate::i18n::t(
            "Expected a regular file",
        )));
    }
    Ok(file)
}

#[cfg(unix)]
pub(super) fn identity(file: &std::fs::File) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    if m.nlink() != 1 {
        return Err(io::Error::other(crate::i18n::t(
            "Stage has other hard links",
        )));
    }
    Ok((m.dev(), m.ino()))
}
#[cfg(windows)]
pub(super) fn identity(file: &std::fs::File) -> io::Result<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: handle is borrowed from a live file, info points to writable storage.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) }
        == 0
    {
        return Err(io::Error::last_os_error());
    }
    if info.nNumberOfLinks != 1 {
        return Err(io::Error::other(crate::i18n::t(
            "Stage has other hard links",
        )));
    }
    Ok((
        info.dwVolumeSerialNumber.into(),
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}

pub(super) fn destination_changed() -> ItemOutcome {
    mismatch(CopyErrorKind::DestinationChanged)
}

type Hash = [u8; 32];

/// Observe the entry itself. In particular, never hash the target of a link
/// that is going to be replaced.
#[derive(PartialEq)]
pub(super) enum Destination {
    Link(std::path::PathBuf),
    File {
        length: u64,
        modified: std::time::SystemTime,
        hash: Hash,
        #[cfg(windows)]
        streams: StreamHashes,
    },
}

impl Destination {
    pub(super) async fn capture(
        path: &Path,
        control: &CopyController,
    ) -> io::Result<Option<Self>> {
        let path = path.to_owned();
        run_io(control, &|_| {}, move |worker| {
            Self::snapshot(&path, worker)
        })
        .await
    }

    fn snapshot(path: &Path, worker: &Worker) -> io::Result<Option<Self>> {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if meta.is_symlink() {
            return Ok(Some(Self::Link(fs::read_link(path)?)));
        }
        if !meta.is_file() {
            return Ok(None);
        }
        let mut buf = buffer(meta.len());
        let file = open_file(path, false)?;
        let Some(hash) = read_hash(&file, worker, &mut buf)? else {
            return Ok(None);
        };
        #[cfg(windows)]
        let Some(streams) = stream_hashes(&file, path, None, worker, &mut buf)?
        else {
            return Ok(None);
        };
        Ok(Some(Self::File {
            length: meta.len(),
            modified: meta.modified()?,
            hash,
            #[cfg(windows)]
            streams,
        }))
    }

    pub(super) async fn unchanged(
        &self,
        path: &Path,
        control: &CopyController,
    ) -> io::Result<bool> {
        Ok(Self::capture(path, control).await?.as_ref() == Some(self))
    }
}

/// Limit reads to the length observed at open. A growing file must not
/// consume the entire destination while we wait for EOF.
fn transfer(
    input: &File,
    mut output: File,
    worker: &Worker,
    buf: &mut Vec<u8>,
    report: bool,
) -> io::Result<Option<(Hash, u64)>> {
    let _input = worker.control.workers.opened();
    let _output = worker.control.workers.opened();
    let length = input.metadata()?.len();
    let mut copy =
        |update: &mut dyn FnMut(&mut Vec<u8>, usize) -> io::Result<()>| {
            write_data(input, &mut output, length, worker, buf, report, update)
        };

    // When there is spare capacity, hash the last buffer while the next
    // one is being copied. Only the hashing thread owns a submitted buffer.
    // Both buffers circulate in order and the writer cannot outrun the hash.
    if length >= super::CHUNKED_COPY_THRESHOLD
        && let Some(_slot) = worker.control.workers.spare_for_hashing()
    {
        use std::sync::mpsc::sync_channel;
        let result = std::thread::scope(|scope| -> io::Result<_> {
            let (submit, chunks) = sync_channel::<(Vec<u8>, usize)>(1);
            let (recycle, spare) = sync_channel(2);
            let Ok(task) =
                std::thread::Builder::new().spawn_scoped(scope, move || {
                    let mut hash = Sha256::new();
                    let _ = recycle.send(buffer(length));
                    for (chunk, n) in chunks {
                        hash.update(&chunk[..n]);
                        if recycle.send(chunk).is_err() {
                            break;
                        }
                    }
                    Hash::from(hash.finalize())
                })
            else {
                return Ok(None);
            };
            let pending = copy(&mut |buf: &mut Vec<u8>, n| {
                submit.send((std::mem::take(buf), n)).map_err(|_| {
                    io::Error::other(crate::i18n::t("Hash worker stopped"))
                })?;
                *buf = spare.recv().map_err(|_| {
                    io::Error::other(crate::i18n::t("Hash worker stopped"))
                })?;
                Ok(())
            })?;
            drop(submit);
            let hash = task.join().map_err(|_| {
                io::Error::other(crate::i18n::t("Hash worker failed"))
            })?;
            Ok(Some(pending.map(|bytes| (hash, bytes))))
        })?;
        if let Some(result) = result {
            return Ok(result);
        }
    }
    let mut hash = Sha256::new();
    let pending = copy(&mut |buf: &mut Vec<u8>, n| {
        hash.update(&buf[..n]);
        Ok(())
    })?;
    Ok(pending.map(|pending| (hash.finalize().into(), pending)))
}

fn write_data(
    mut input: &File,
    output: &mut File,
    mut remaining: u64,
    worker: &Worker,
    buf: &mut Vec<u8>,
    report: bool,
    update: &mut dyn FnMut(&mut Vec<u8>, usize) -> io::Result<()>,
) -> io::Result<Option<u64>> {
    let mut pending = 0;
    while remaining != 0 {
        if !worker.proceed(0) {
            return Ok(None);
        }
        let count = remaining.min(buf.len() as u64) as usize;
        let n = input.read(&mut buf[..count])?;
        if n == 0 {
            return Ok(None);
        }
        if worker.control.speed_limit() != 0
            && !worker.report(Report::BeforeWrite(n))
        {
            return Ok(None);
        }
        output.write_all(&buf[..n])?;
        update(buf, n)?;
        #[cfg(test)]
        if worker.control.simulate_disk_full {
            return Err(io::ErrorKind::StorageFull.into());
        }
        remaining -= n as u64;
        pending += n as u64;
        if report && pending >= CHUNK_REPORT_INTERVAL {
            if !worker.proceed(pending) {
                return Ok(None);
            }
            pending = 0;
        }
    }
    output.flush()?;
    output.sync_all()?;
    Ok(Some(pending))
}

#[cfg(windows)]
type StreamHashes = Vec<(std::ffi::OsString, Hash)>;

#[cfg(windows)]
fn stream_hashes(
    main: &File,
    file: &Path,
    stage: Option<&Path>,
    worker: &Worker,
    buf: &mut Vec<u8>,
) -> io::Result<Option<StreamHashes>> {
    use super::streams;
    let mut result = Vec::new();
    let names = streams::names_for(main, file)?;
    for name in names {
        let input = open_file(&streams::path(file, &name), false)?;
        let hash = if let Some(stage) = stage {
            let output = File::create_new(streams::path(stage, &name))?;
            transfer(&input, output, worker, buf, false)?.map(|(h, _)| h)
        } else {
            read_hash(&input, worker, buf)?
        };
        let Some(hash) = hash else { return Ok(None) };
        result.push((name, hash));
    }
    Ok(Some(result))
}

fn source_changed(control: &CopyController) -> ItemOutcome {
    if control.is_cancelled() {
        ItemOutcome::Cancelled
    } else {
        mismatch(CopyErrorKind::SourceChanged)
    }
}

/// Hash the two fresh reads independently. Never start verification before
/// the output has been flushed and synced. Explicit worker limits stay serial
/// within a file. If an extra thread is unavailable, use the same checks inline.
fn verify_main(
    source: &File,
    stage: &File,
    worker: &Worker,
    buf: &mut [u8],
    size: u64,
    expected: Hash,
) -> io::Result<Option<ItemOutcome>> {
    let control = &worker.control;
    let check_source = |buf: &mut [u8]| -> io::Result<Option<ItemOutcome>> {
        Ok((read_hash(source, worker, buf)? != Some(expected))
            .then(|| source_changed(control)))
    };
    let check_stage = |buf: &mut [u8]| -> io::Result<Option<ItemOutcome>> {
        Ok(match read_hash(stage, worker, buf)? {
            None => Some(ItemOutcome::Cancelled),
            Some(actual) if actual != expected => {
                Some(mismatch(CopyErrorKind::VerificationFailed))
            },
            _ => None,
        })
    };
    if !control.verify {
        return check_source(buf);
    }
    if size >= super::CHUNKED_COPY_THRESHOLD
        && let Some(_slot) = control.workers.spare_for_hashing()
    {
        return std::thread::scope(|scope| {
            let task = std::thread::Builder::new()
                .spawn_scoped(scope, || check_stage(&mut buffer(size)));
            let source_result = check_source(buf)?;
            let output_result = match task {
                Ok(task) => task.join().map_err(|_| {
                    io::Error::other(crate::i18n::t(
                        "Verification worker failed",
                    ))
                })?,
                Err(_) => check_stage(buf),
            };
            Ok(source_result.or(output_result?))
        });
    }
    match check_source(buf)? {
        None => check_stage(buf),
        failure => Ok(failure),
    }
}

pub(super) async fn copy(
    item: &CopyItem,
    control: &CopyController,
    on_chunk: &(dyn Fn(u64) + Sync),
    original: Option<Destination>,
) -> io::Result<ItemOutcome> {
    let item = item.clone();
    run_io(control, on_chunk, move |worker| {
        copy_file(&item, worker, original)
    })
    .await
}

fn copy_file(
    item: &CopyItem,
    worker: &Worker,
    original: Option<Destination>,
) -> io::Result<ItemOutcome> {
    let control = &worker.control;
    let before = fs::symlink_metadata(&item.src)?;
    if !before.is_file() || before.len() != item.size {
        return Ok(source_changed(control));
    }
    let input = open_file(&item.src, false)?;
    let dir = item.dst.parent().unwrap_or(Path::new("."));
    let temp = tempfile::Builder::new()
        .prefix(".mcopy-")
        .tempfile_in(dir)?;
    let id = identity(temp.as_file())?;
    let (file, mut stage) = temp.into_parts();
    let mut buf = buffer(item.size);
    let Some((expected, pending)) =
        transfer(&input, file, worker, &mut buf, true)?
    else {
        return Ok(source_changed(control));
    };
    #[cfg(windows)]
    let Some(streams) =
        stream_hashes(&input, &item.src, Some(&stage), worker, &mut buf)?
    else {
        return Ok(source_changed(control));
    };
    drop(input);

    // Reopen the source by name to detect replacement. Read back the
    // freshly opened stage through its checked, write-protected handle.
    let file = open_file(&stage, true)?;
    if identity(&file)? != id {
        stage.disable_cleanup(true);
        return Ok(mismatch(CopyErrorKind::VerificationFailed));
    }
    // Unix has no Windows-style deny-write share mode. Also catch changes
    // made after an early completion of the parallel output reread.
    #[cfg(unix)]
    let change_time = |meta: fs::Metadata| {
        use std::os::unix::fs::MetadataExt;
        (meta.ctime(), meta.ctime_nsec())
    };
    #[cfg(unix)]
    let staged_at = change_time(file.metadata()?);
    let source = open_file(&item.src, false)?;
    if let Some(failure) =
        verify_main(&source, &file, worker, &mut buf, item.size, expected)?
    {
        return Ok(failure);
    }
    #[cfg(windows)]
    if stream_hashes(&source, &item.src, None, worker, &mut buf)?.as_ref()
        != Some(&streams)
    {
        return Ok(source_changed(control));
    }
    drop(source);
    #[cfg(windows)]
    if stream_hashes(&file, &stage, None, worker, &mut buf)?.as_ref()
        != Some(&streams)
    {
        return Ok(if worker.cancelled() {
            ItemOutcome::Cancelled
        } else {
            mismatch(CopyErrorKind::VerificationFailed)
        });
    }

    if !worker.proceed(0) {
        return Ok(ItemOutcome::Cancelled);
    }
    if let Some(original) = original.as_ref()
        && Destination::snapshot(&item.dst, worker)?.as_ref() != Some(original)
    {
        return Ok(if worker.cancelled() {
            ItemOutcome::Cancelled
        } else {
            destination_changed()
        });
    }
    let after = fs::symlink_metadata(&item.src)?;
    if !after.is_file()
        || after.len() != before.len()
        || before.modified()? != after.modified()?
    {
        return Ok(source_changed(control));
    }

    // Only publish the file we created, even if the temporary path changed.
    let metadata = stage.symlink_metadata()?;
    if !metadata.is_file() || metadata.len() != item.size {
        return Ok(mismatch(CopyErrorKind::VerificationFailed));
    }
    #[cfg(unix)]
    if change_time(metadata) != staged_at {
        return Ok(mismatch(CopyErrorKind::VerificationFailed));
    }
    if identity(&open_file(&stage, false)?)? != id {
        stage.disable_cleanup(true);
        return Ok(mismatch(CopyErrorKind::VerificationFailed));
    }
    if worker.cancelled() {
        return Ok(ItemOutcome::Cancelled);
    }
    if original.is_some() {
        stage.persist(&item.dst)
    } else {
        stage.persist_noclobber(&item.dst)
    }
    .map_err(|error| error.error)?;
    // On Windows persist clears temporary attributes, including read-only.
    preserve_metadata(&file, Ok(before), &item.dst);
    Ok(ItemOutcome::Copied(pending))
}
