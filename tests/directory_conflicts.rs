use mcopy::{
    ConflictAction, ConflictDecision, ConflictPolicy, ConflictResolver,
    CopyController, collect_files, copy_files_with_options,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Only "nested" collides. The project directory merges in both directions.
fn setup(root: &Path, source_is_dir: bool) -> (PathBuf, PathBuf) {
    let src = root.join("project");
    let dst = root.join("out/project");
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(src.join("sibling.txt"), b"sibling").unwrap();
    let (folder, file) = if source_is_dir {
        (&src, &dst)
    } else {
        (&dst, &src)
    };
    fs::create_dir(folder.join("nested")).unwrap();
    fs::write(folder.join("nested/a.txt"), b"inside").unwrap();
    fs::write(file.join("nested"), b"file").unwrap();
    (src, dst)
}

async fn check_conflict(
    source_is_dir: bool,
    action: ConflictAction,
    ask: bool,
) {
    let root = tempfile::tempdir().unwrap();
    let (src, dst) = setup(root.path(), source_is_dir);
    let items = collect_files(&src, dst.parent().unwrap()).await.unwrap();
    let summary = if ask {
        let (resolver, mut rx) = ConflictResolver::interactive();
        let copy = copy_files_with_options(items, 4, None, None, resolver);
        let prompt = async {
            let request =
                rx.recv().await.expect("missing type conflict prompt");
            assert!(request.info.type_mismatch);
            assert_eq!(request.info.src, src.join("nested"));
            assert_eq!(request.info.dst, dst.join("nested"));
            request
                .responder
                .send(ConflictDecision {
                    action,
                    apply_to_all: false,
                })
                .unwrap();
            assert!(rx.recv().await.is_none(), "prompted again for a child");
        };
        tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(copy, prompt).0.unwrap()
        })
        .await
        .expect("type conflict never settled")
    } else {
        let policy = match action {
            ConflictAction::Rename => ConflictPolicy::Rename,
            ConflictAction::Skip => ConflictPolicy::Skip,
            ConflictAction::Overwrite => ConflictPolicy::Overwrite,
        };
        copy_files_with_options(
            items,
            4,
            None,
            None,
            ConflictResolver::new(policy),
        )
        .await
        .unwrap()
    };

    assert_eq!(fs::read(dst.join("sibling.txt")).unwrap(), b"sibling");
    let renamed = dst.join("nested - Copy");
    let affected = if source_is_dir {
        assert_eq!(fs::read(dst.join("nested")).unwrap(), b"file");
        if action == ConflictAction::Rename {
            assert_eq!(fs::read(renamed.join("a.txt")).unwrap(), b"inside");
        }
        2 // Directory and its child
    } else {
        assert_eq!(fs::read(dst.join("nested/a.txt")).unwrap(), b"inside");
        if action == ConflictAction::Rename {
            assert_eq!(fs::read(&renamed).unwrap(), b"file");
        }
        1
    };
    assert_eq!(renamed.exists(), action == ConflictAction::Rename);
    // The project directory and its unaffected sibling always count as copied.
    let expected = match action {
        ConflictAction::Rename => (2 + affected, 0, 0),
        ConflictAction::Skip => (2, affected, 0),
        ConflictAction::Overwrite => (2, 0, affected),
    };
    assert_eq!((summary.copied, summary.skipped, summary.failed), expected);
    assert_eq!(summary.succeeded(), action != ConflictAction::Overwrite);
}

#[tokio::test]
async fn fixed_policies_isolate_type_conflicts_in_both_directions() {
    for source_is_dir in [true, false] {
        for action in [
            ConflictAction::Rename,
            ConflictAction::Skip,
            ConflictAction::Overwrite,
        ] {
            check_conflict(source_is_dir, action, false).await;
        }
    }
}

#[tokio::test]
async fn cancelling_a_nested_prompt_counts_the_prepared_parent() {
    let root = tempfile::tempdir().unwrap();
    let (src, dst) = setup(root.path(), true);
    let items = collect_files(&src, dst.parent().unwrap()).await.unwrap();
    let control = CopyController::new();
    let (resolver, mut rx) = ConflictResolver::interactive();
    let copy = copy_files_with_options(
        items,
        1,
        None,
        Some(control.clone()),
        resolver,
    );
    let cancel = async {
        let _request = rx.recv().await.expect("missing type conflict prompt");
        control.cancel();
    };
    let summary = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(copy, cancel).0.unwrap()
    })
    .await
    .unwrap();
    assert!(summary.was_cancelled);
    assert_eq!((summary.copied, summary.cancelled), (1, 3));
    assert_eq!((summary.failed, summary.skipped), (0, 0));
    assert_eq!(fs::read(dst.join("nested")).unwrap(), b"file");
    assert!(!dst.join("sibling.txt").exists());
}

#[tokio::test]
async fn library_creates_missing_destination_for_a_tree() {
    let root = tempfile::tempdir().unwrap();
    let (src, _) = setup(root.path(), true);
    let dst = root.path().join("missing/out");
    let items = collect_files(&src, &dst).await.unwrap();
    let summary = copy_files_with_options(
        items,
        2,
        None,
        None,
        ConflictResolver::default(),
    )
    .await
    .unwrap();
    assert!(summary.succeeded());
    assert_eq!(
        fs::read(dst.join("project/nested/a.txt")).unwrap(),
        b"inside"
    );
}

#[tokio::test]
async fn skipped_folder_cannot_hide_an_unavailable_selection() {
    let root = tempfile::tempdir().unwrap();
    let (src, dst) = setup(root.path(), true);
    let mut items = collect_files(&src.join("nested"), &dst).await.unwrap();
    items.push(mcopy::CopyItem::source_failure(
        &root.path().join("offline/nested"),
        &dst,
        mcopy::CopyErrorKind::Unavailable,
        "offline".into(),
    ));
    let summary = copy_files_with_options(
        items,
        2,
        None,
        None,
        ConflictResolver::new(ConflictPolicy::Skip),
    )
    .await
    .unwrap();
    assert_eq!((summary.skipped, summary.failed), (2, 1));
    assert!(!summary.succeeded());
}

#[tokio::test]
async fn blocked_folder_does_not_block_a_separate_file_of_the_same_name() {
    let root = tempfile::tempdir().unwrap();
    let (src, dst) = setup(root.path(), true);
    let file = root.path().join("nested");
    fs::write(&file, b"new file").unwrap();
    let mut items = collect_files(&src.join("nested"), &dst).await.unwrap();
    items.extend(collect_files(&file, &dst).await.unwrap());
    let summary = copy_files_with_options(
        items,
        2,
        None,
        None,
        ConflictResolver::default(),
    )
    .await
    .unwrap();
    assert_eq!((summary.copied, summary.failed), (1, 2));
    assert_eq!(fs::read(dst.join("nested")).unwrap(), b"new file");
}

#[cfg(unix)]
#[tokio::test]
async fn destination_link_cannot_redirect_a_directory_into_the_source() {
    let root = tempfile::tempdir().unwrap();
    let (src, dst) = setup(root.path(), true);
    fs::remove_file(dst.join("nested")).unwrap();
    fs::write(src.join("a.txt"), b"preserve").unwrap();
    std::os::unix::fs::symlink(&src, dst.join("nested")).unwrap();
    let items = collect_files(&src, dst.parent().unwrap()).await.unwrap();
    let summary = copy_files_with_options(
        items,
        2,
        None,
        None,
        ConflictResolver::default(),
    )
    .await
    .unwrap();
    assert_eq!(summary.failed, 2);
    assert_eq!(fs::read(src.join("a.txt")).unwrap(), b"preserve");
}

#[tokio::test]
async fn interactive_type_conflicts_prompt_once_per_branch() {
    for source_is_dir in [true, false] {
        for action in [ConflictAction::Rename, ConflictAction::Skip] {
            check_conflict(source_is_dir, action, true).await;
        }
    }
}

#[test]
fn direct_copy_reaches_conflict_policy_before_creating_nested_folders() {
    for policy in ["rename", "skip", "overwrite"] {
        let root = tempfile::tempdir().unwrap();
        let (src, dst) = setup(root.path(), true);
        let result = Command::new(env!("CARGO_BIN_EXE_mcopy"))
            .env("MCOPY_LOG", "off")
            .arg(src)
            .arg(dst.parent().unwrap())
            .args(["--no-progress", "--on-conflict", policy])
            .output()
            .unwrap();
        assert_eq!(
            result.status.success(),
            policy != "overwrite",
            "{result:?}"
        );
        assert_eq!(fs::read(dst.join("sibling.txt")).unwrap(), b"sibling");
        assert_eq!(fs::read(dst.join("nested")).unwrap(), b"file");
        if policy == "rename" {
            assert_eq!(
                fs::read(dst.join("nested - Copy/a.txt")).unwrap(),
                b"inside"
            );
        }
    }
}
