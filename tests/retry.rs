use mcopy::{
    ConflictPolicy, ConflictResolver, CopyController, collect_files,
    copy_files_with_options,
};
use std::fs;

#[tokio::test]
async fn only_failed_files_are_retried() {
    let root = tempfile::tempdir().unwrap();
    let dst = root.path().join("out");
    fs::create_dir(&dst).unwrap();
    let mut plan = vec![];
    for name in ["good", "locked", "skip"] {
        let path = root.path().join(name);
        fs::write(&path, name).unwrap();
        plan.extend(collect_files(&path, &dst).await.unwrap());
    }
    fs::write(dst.join("skip"), "existing").unwrap();
    let locked = root.path().join("locked");
    #[cfg(windows)]
    let lock = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::File::options()
            .read(true)
            .share_mode(0)
            .open(&locked)
            .unwrap()
    };
    #[cfg(unix)]
    fs::remove_file(&locked).unwrap();
    let summary = copy_files_with_options(
        plan,
        2,
        None,
        None,
        ConflictResolver::new(ConflictPolicy::Skip),
    )
    .await
    .unwrap();
    assert_eq!((summary.copied, summary.failed, summary.skipped), (1, 1, 1));
    let failure = &summary.failures[0];
    assert_eq!(failure.item.src, locked);
    assert_eq!(failure.item.dst, dst.join("locked"));
    assert!(!failure.reason.is_empty());
    #[cfg(windows)]
    drop(lock);
    #[cfg(unix)]
    fs::write(&locked, "locked").unwrap();
    fs::write(dst.join("good"), "edited").unwrap();
    let retry = summary.retry_items(&CopyController::new()).await.unwrap();
    assert_eq!(retry.len(), 1);
    let (resolver, mut prompts) = ConflictResolver::interactive();
    let second = tokio::select! {
        result = copy_files_with_options(retry, 2, None, None, resolver.clone()) => result.unwrap(),
        _ = prompts.recv() => panic!("unexpected conflict for successful item"),
    };
    assert_eq!(second.copied, 1);
    assert!(second.succeeded());
    assert_eq!(fs::read(dst.join("locked")).unwrap(), b"locked");
    assert_eq!(fs::read(dst.join("skip")).unwrap(), b"existing");
    assert_eq!(fs::read(dst.join("good")).unwrap(), b"edited");

    // A new conflict at the failed path must go through policy again.
    fs::write(dst.join("locked"), "new").unwrap();
    let retry = summary.retry_items(&CopyController::new()).await.unwrap();
    let third = copy_files_with_options(
        retry,
        1,
        None,
        None,
        ConflictResolver::new(ConflictPolicy::Skip),
    )
    .await
    .unwrap();
    assert_eq!(third.skipped, 1);
    assert_eq!(fs::read(dst.join("locked")).unwrap(), b"new");
}
