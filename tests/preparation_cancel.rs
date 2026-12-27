//! Cancellation latency is diagnostic only. The assertions cover work and state.
use mcopy::clipboard::ClipboardStore;
use mcopy::{
    CopyController, CopySummary, collect_files, copy_files_with_progress,
};
use std::fs;
use std::time::Instant;

#[tokio::test]
async fn cancel_during_scan_and_directory_preparation() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("tree");
    let dst = dir.path().join("dst");
    fs::create_dir(&dst).unwrap();
    for i in 0..128 {
        let folder = src.join(i.to_string());
        fs::create_dir_all(&folder).unwrap();
        for j in 0..8 {
            fs::write(folder.join(j.to_string()), b"data").unwrap();
        }
    }
    let store = ClipboardStore::at(dir.path().join("state"));
    let selection = store.store(std::slice::from_ref(&src)).unwrap();
    let control = CopyController::new();
    // Poll the operation first. Cancel at its first async suspension,
    // without depending on scheduler speed or a wall-clock timeout.
    let (scan, since) = tokio::join!(biased;
        mcopy::collect_files_with_control(&src, &dst, &control),
        async { control.cancel(); Instant::now() }
    );
    let items = scan.unwrap();
    eprintln!("scan {:?}, {} planned", since.elapsed(), items.len());
    assert!(items.is_empty());
    assert!(
        store
            .settle_paste(&selection, CopySummary::cancelled(items.len()))
            .is_err()
    );
    assert_eq!(store.load(), selection);
    assert!(!dst.join("tree").exists());

    let items = collect_files(&src, &dst).await.unwrap();
    let total = items.len();
    assert_eq!(total, 1153);
    let control = CopyController::new();
    let (result, since) = tokio::join!(biased;
        copy_files_with_progress(items, 1, None, Some(control.clone())),
        async { control.cancel(); Instant::now() }
    );
    let summary = result.unwrap();
    eprintln!("prepare {:?}, {summary:?}", since.elapsed());
    assert!(summary.was_cancelled);
    assert_eq!(summary.copied + summary.cancelled, total);
    assert!(summary.copied <= 1);
    assert!(!dst.join("tree/0").exists());
    assert!(store.settle_paste(&selection, summary).is_err());
    assert_eq!(store.load(), selection);
}
