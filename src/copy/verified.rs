//! Stream into a private sibling and publish only after both rereads agree.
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

pub(super) async fn digest(
    path: &Path,
    control: &CopyController,
    buf: &mut [u8],
) -> io::Result<Option<[u8; 32]>> {
    let mut input = fs::File::open(path).await?;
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

pub(super) async fn copy(
    item: &CopyItem,
    control: &CopyController,
    on_chunk: &(dyn Fn(u64) + Sync),
    overwrite: bool,
) -> io::Result<ItemOutcome> {
    let mut input = fs::File::open(&item.src).await?;
    let input_slot = control.workers.opened();
    let before = input.metadata().await?;
    let dir = item.dst.parent().unwrap_or(Path::new("."));
    let temp = tempfile::Builder::new()
        .prefix(".mcopy-")
        .tempfile_in(dir)?;
    let _stage = control.workers.opened();
    let output_slot = control.workers.opened();
    let mut output = fs::File::from_std(temp.as_file().try_clone()?);
    let mut buf = vec![0; COPY_BUFFER_SIZE];
    let mut hash = Sha256::new();
    let mut pending = 0;
    loop {
        if !control.wait_until_resumed().await {
            return Ok(ItemOutcome::Cancelled);
        }
        let n = input.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        output.write_all(&buf[..n]).await?;
        pending += n as u64;
        if pending >= CHUNK_REPORT_INTERVAL {
            on_chunk(pending);
            pending = 0;
        }
    }
    output.flush().await?;
    drop(output);
    drop(input);
    drop(input_slot);
    drop(output_slot);
    let expected: [u8; 32] = hash.finalize().into();
    let Some(source) = digest(&item.src, control, &mut buf).await? else {
        return Ok(ItemOutcome::Cancelled);
    };
    let Some(written) = digest(temp.path(), control, &mut buf).await? else {
        return Ok(ItemOutcome::Cancelled);
    };
    let after = fs::symlink_metadata(&item.src).await?;
    if !after.is_file()
        || source != expected
        || before.len() != after.len()
        || before.modified().ok() != after.modified().ok()
    {
        return Ok(mismatch(CopyErrorKind::SourceChanged));
    }
    if written != expected {
        return Ok(mismatch(CopyErrorKind::VerificationFailed));
    }
    if !control.wait_until_resumed().await {
        return Ok(ItemOutcome::Cancelled);
    }
    preserve_metadata(temp.as_file(), Ok(before), temp.path());
    if overwrite {
        temp.persist(&item.dst)
    } else {
        temp.persist_noclobber(&item.dst)
    }
    .map_err(|error| error.error)?;
    Ok(ItemOutcome::Copied(pending))
}
