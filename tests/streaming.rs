use mcopy::{
    ConflictPolicy, ConflictResolver, CopyController, ProgressPhase,
    collect_files, copy::copy_streaming, copy_files_with_options,
};
use std::{
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

fn snapshot(path: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut result = vec![];
    for entry in fs::read_dir(path).unwrap() {
        let p = entry.unwrap().path();
        if p.is_dir() {
            result.push((p.file_name().unwrap().into(), vec![]));
            for (child, data) in snapshot(&p) {
                result.push((
                    p.file_name()
                        .map(std::path::Path::new)
                        .unwrap()
                        .join(child),
                    data,
                ));
            }
        } else {
            result.push((p.file_name().unwrap().into(), fs::read(p).unwrap()));
        }
    }
    result.sort();
    result
}

#[tokio::test]
async fn branch_decisions_and_counts_cross_batch_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("tree");
    fs::create_dir_all(src.join("branch/empty")).unwrap();
    fs::create_dir(src.join("branch - Copy")).unwrap();
    for i in 0..270 {
        fs::write(src.join("branch").join(i.to_string()), i.to_string())
            .unwrap();
    }
    fs::write(src.join("sibling"), "ok").unwrap();
    for policy in [
        ConflictPolicy::Skip,
        ConflictPolicy::Rename,
        ConflictPolicy::Overwrite,
    ] {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        for dst in [a.path(), b.path()] {
            fs::create_dir(dst.join("tree")).unwrap();
            fs::write(dst.join("tree/branch"), "original").unwrap();
        }
        let normal = copy_files_with_options(
            collect_files(&src, a.path()).await.unwrap(),
            4,
            None,
            None,
            ConflictResolver::new(policy),
        )
        .await
        .unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let updates = count.clone();
        let stream = copy_streaming(
            &src,
            b.path(),
            4,
            Some(Box::new(move |u| {
                updates.fetch_max(u.processed_files, Ordering::SeqCst);
            })),
            CopyController::new(),
            ConflictResolver::new(policy),
        )
        .await
        .unwrap();
        assert_eq!(
            count.load(Ordering::SeqCst),
            normal.copied + normal.failed + normal.skipped
        );
        assert_eq!(
            (stream.copied, stream.failed, stream.skipped),
            (normal.copied, normal.failed, normal.skipped)
        );
        assert_eq!(snapshot(a.path()), snapshot(b.path()));
    }
}

#[tokio::test]
async fn paused_scanner_wakes_on_cancel_and_stops_between_batches() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    fs::create_dir(&src).unwrap();
    for i in 0..260 {
        fs::write(src.join(i.to_string()), "a").unwrap();
    }
    let dst = dir.path().join("dst");
    let control = CopyController::new();
    control.pause();
    let cancel = control.clone();
    let task = copy_streaming(&src, &dst, 1, None, control, Default::default());
    let (result, _) = tokio::join!(task, async {
        tokio::task::yield_now().await;
        cancel.cancel();
    });
    assert!(result.unwrap().was_cancelled);
    assert!(!dst.exists());

    let control = CopyController::new();
    let stop = control.clone();
    let result = copy_streaming(
        &src,
        &dst,
        1,
        Some(Box::new(move |u| {
            if u.phase == ProgressPhase::Finished && u.processed_files == 128 {
                stop.cancel();
            }
        })),
        control,
        Default::default(),
    )
    .await
    .unwrap();
    assert!(result.was_cancelled);
    assert_eq!(fs::read_dir(dst.join("src")).unwrap().count(), 127);
}
