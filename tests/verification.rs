use mcopy::{
    CopyController, CopyErrorKind, ProgressPhase, ProgressUpdate,
    collect_files, copy_files_with_progress,
};
use std::{fs, io::Write, process::Command};

#[tokio::test]
async fn equal_length_corruption_and_source_changes_are_distinct_retryable_failures()
 {
    for source_change in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("payload");
        let dst = root.path().join("out");
        fs::create_dir(&dst).unwrap();
        let old = dst.join("payload");
        fs::write(&old, "old data").unwrap();
        fs::write(&src, vec![7u8; 1024 * 1024]).unwrap();
        let items = collect_files(&src, &dst).await.unwrap();
        let stage_dir = dst.clone();
        let original = src.clone();
        let callback = move |update: ProgressUpdate| {
            if update.phase == ProgressPhase::Chunk {
                let path = if source_change {
                    original.clone()
                } else {
                    fs::read_dir(&stage_dir)
                        .unwrap()
                        .flatten()
                        .find(|e| {
                            e.file_name()
                                .to_string_lossy()
                                .starts_with(".mcopy-")
                        })
                        .unwrap()
                        .path()
                };
                fs::File::options()
                    .write(true)
                    .open(path)
                    .unwrap()
                    .write_all(b"x")
                    .unwrap();
            }
        };
        let control = CopyController::new().with_verification(true);
        let summary = copy_files_with_progress(
            items,
            1,
            Some(Box::new(callback)),
            Some(control.clone()),
        )
        .await
        .unwrap();
        assert_eq!(summary.failed, 1);
        assert_eq!(
            summary.failures[0].kind,
            if source_change {
                CopyErrorKind::SourceChanged
            } else {
                CopyErrorKind::VerificationFailed
            }
        );
        assert_eq!(summary.failures[0].item.dst, old);
        assert_eq!(fs::read(&old).unwrap(), b"old data");
        assert_eq!(fs::read_dir(&dst).unwrap().count(), 1);
        let retry = summary.retry_items(&control).await.unwrap();
        copy_files_with_progress(retry, 1, None, Some(control))
            .await
            .unwrap()
            .ensure_success()
            .unwrap();
        assert_eq!(fs::read(&old).unwrap(), fs::read(src).unwrap());
    }
}

#[test]
fn cli_verifies_empty_and_small_files() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("file");
    let dst = root.path().join("out");
    for contents in ["", "more"] {
        fs::write(&src, contents).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_mcopy"))
            .arg(&src)
            .arg(&dst)
            .args(["--verify", "--no-progress"])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(fs::read(dst.join("file")).unwrap(), contents.as_bytes());
    }
}
