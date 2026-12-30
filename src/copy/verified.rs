//! Stage every regular file before publishing it.
use super::{
    CHUNK_REPORT_INTERVAL, COPY_BUFFER_SIZE, CopyController, CopyErrorKind,
    CopyItem, ItemOutcome, preserve_metadata,
};
use sha2::{Digest, Sha256};
use std::{io, path::Path};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncWriteExt},
};

/// A regular entry may have changed since discovery. Open the leaf itself
/// and check its handle before reading any data from it.
pub(super) async fn open_regular(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        options
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    #[cfg(windows)]
    options.custom_flags(
        windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT,
    );
    let file = options.open(path).await?;
    if !file.metadata().await?.is_file() {
        return Err(io::Error::other("Expected a regular file"));
    }
    Ok(file)
}

pub(super) async fn digest(
    path: &Path,
    control: &CopyController,
    buf: &mut [u8],
) -> io::Result<Option<[u8; 32]>> {
    let file = open_regular(path).await?;
    let length = file.metadata().await?.len();
    let mut input = file.take(length.saturating_add(1));
    let _input = control.workers.opened();
    let mut hash = Sha256::new();
    while control.wait_until_resumed().await {
        let n = input.read(buf).await?;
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

/// Never follow a link when reopening a stage for writing or publication.
pub(super) fn open_stage(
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
        return Err(io::Error::other("Temporary file was replaced"));
    }
    Ok(file)
}

#[cfg(unix)]
pub(super) fn identity(file: &std::fs::File) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    if m.nlink() != 1 {
        return Err(io::Error::other("Stage has other hard links"));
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
        return Err(io::Error::other("Stage has other hard links"));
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
        let meta = match fs::symlink_metadata(path).await {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if meta.is_symlink() {
            return Ok(Some(Self::Link(fs::read_link(path).await?)));
        }
        if !meta.is_file() {
            return Ok(None);
        }
        let mut buf = vec![0; COPY_BUFFER_SIZE];
        let Some(hash) = digest(path, control, &mut buf).await? else {
            return Ok(None);
        };
        #[cfg(windows)]
        let Some(streams) =
            stream_hashes(path, None, control, &mut buf).await?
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
async fn transfer(
    mut input: fs::File,
    mut output: fs::File,
    control: &CopyController,
    buf: &mut [u8],
    on_chunk: &(dyn Fn(u64) + Sync),
) -> io::Result<Option<(Hash, u64)>> {
    let _input = control.workers.opened();
    let _output = control.workers.opened();
    let mut remaining = input.metadata().await?.len();
    let mut hash = Sha256::new();
    let mut pending = 0;
    while remaining != 0 {
        if !control.wait_until_resumed().await {
            return Ok(None);
        }
        let count = remaining.min(buf.len() as u64) as usize;
        let n = input.read(&mut buf[..count]).await?;
        if n == 0 {
            return Ok(None);
        }
        hash.update(&buf[..n]);
        output.write_all(&buf[..n]).await?;
        #[cfg(test)]
        if control.simulate_disk_full {
            return Err(io::ErrorKind::StorageFull.into());
        }
        remaining -= n as u64;
        pending += n as u64;
        if pending >= CHUNK_REPORT_INTERVAL {
            on_chunk(pending);
            pending = 0;
        }
    }
    output.flush().await?;
    output.sync_all().await?;
    Ok(Some((hash.finalize().into(), pending)))
}

#[cfg(windows)]
type StreamHashes = Vec<(std::ffi::OsString, Hash)>;

#[cfg(windows)]
async fn stream_hashes(
    file: &Path,
    stage: Option<&Path>,
    control: &CopyController,
    buf: &mut [u8],
) -> io::Result<Option<StreamHashes>> {
    use super::streams;
    let mut result = Vec::new();
    for name in streams::names(file).await? {
        let path = streams::path(file, &name);
        let hash = if let Some(stage) = stage {
            let input = open_regular(&path).await?;
            let output =
                fs::File::create_new(streams::path(stage, &name)).await?;
            transfer(input, output, control, buf, &|_| {})
                .await?
                .map(|(h, _)| h)
        } else {
            digest(&path, control, buf).await?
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

pub(super) async fn copy(
    item: &CopyItem,
    control: &CopyController,
    on_chunk: &(dyn Fn(u64) + Sync),
    original: Option<&Destination>,
) -> io::Result<ItemOutcome> {
    let before = fs::symlink_metadata(&item.src).await?;
    if !before.is_file() || before.len() != item.size {
        return Ok(source_changed(control));
    }
    let input = open_regular(&item.src).await?;
    let dir = item.dst.parent().unwrap_or(Path::new("."));
    let temp = tempfile::Builder::new()
        .prefix(".mcopy-")
        .tempfile_in(dir)?;
    let id = identity(temp.as_file())?;
    let (file, mut stage) = temp.into_parts();
    let mut buf = vec![0; COPY_BUFFER_SIZE];
    let Some((expected, pending)) =
        transfer(input, fs::File::from_std(file), control, &mut buf, on_chunk)
            .await?
    else {
        return Ok(source_changed(control));
    };

    #[cfg(windows)]
    let Some(streams) =
        stream_hashes(&item.src, Some(&stage), control, &mut buf).await?
    else {
        return Ok(source_changed(control));
    };
    // Even a source-only check must reject a mixture of two revisions.
    let Some(source) = digest(&item.src, control, &mut buf).await? else {
        return Ok(ItemOutcome::Cancelled);
    };
    if source != expected {
        return Ok(source_changed(control));
    }
    #[cfg(windows)]
    if stream_hashes(&item.src, None, control, &mut buf)
        .await?
        .as_ref()
        != Some(&streams)
    {
        return Ok(source_changed(control));
    }
    let file = open_stage(&stage, true)?;
    if identity(&file)? != id {
        stage.disable_cleanup(true);
        return Ok(mismatch(CopyErrorKind::VerificationFailed));
    }
    if control.verify {
        let Some(written) = digest(&stage, control, &mut buf).await? else {
            return Ok(ItemOutcome::Cancelled);
        };
        if written != expected {
            return Ok(mismatch(CopyErrorKind::VerificationFailed));
        }
    }
    #[cfg(windows)]
    if stream_hashes(&stage, None, control, &mut buf)
        .await?
        .as_ref()
        != Some(&streams)
    {
        return Ok(if control.is_cancelled() {
            ItemOutcome::Cancelled
        } else {
            mismatch(CopyErrorKind::VerificationFailed)
        });
    }

    if !control.wait_until_resumed().await {
        return Ok(ItemOutcome::Cancelled);
    }
    if let Some(original) = original
        && !original.unchanged(&item.dst, control).await?
    {
        return Ok(if control.is_cancelled() {
            ItemOutcome::Cancelled
        } else {
            destination_changed()
        });
    }
    let after = fs::symlink_metadata(&item.src).await?;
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
    if identity(&open_stage(&stage, false)?)? != id {
        stage.disable_cleanup(true);
        return Ok(mismatch(CopyErrorKind::VerificationFailed));
    }
    if control.is_cancelled() {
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
