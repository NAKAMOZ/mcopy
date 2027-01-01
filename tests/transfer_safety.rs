//! Exercise edits at a defined I/O boundary instead of racing a timer.
use mcopy::{
    ConflictAction, ConflictDecision, ConflictPolicy, ConflictResolver,
    CopyController, CopyErrorKind, CopySummary, ProgressPhase, ProgressUpdate,
    collect_files, copy::copy_streaming, copy_files_with_options,
    copy_files_with_progress,
};
use std::{
    fs,
    io::{Seek, SeekFrom, Write},
    path::Path,
    process::Command,
    sync::Once,
};

const MIB: usize = 1024 * 1024;

fn first_chunk(
    edit: impl Fn() + Send + Sync + 'static,
) -> mcopy::ProgressCallback {
    let once = Once::new();
    Box::new(move |update: ProgressUpdate| {
        if update.phase == ProgressPhase::Chunk {
            once.call_once(&edit);
        }
    })
}

fn check_failure(summary: CopySummary, kind: CopyErrorKind) {
    assert_eq!((summary.copied, summary.failed), (0, 1), "{summary:?}");
    assert_eq!(summary.failures[0].kind, kind);
    assert!(summary.ensure_success().is_err());
}

// Simulate a save by an editor preserving the timestamp. Checking just size
// and time would miss the mixed copy this produces.
fn edit_ends(path: &Path) {
    let time = path.metadata().unwrap().modified().unwrap();
    let mut file = fs::File::options().write(true).open(path).unwrap();
    file.write_all(b"B").unwrap();
    file.seek(SeekFrom::End(-1)).unwrap();
    file.write_all(b"B").unwrap();
    file.set_modified(time).unwrap();
}

#[tokio::test]
async fn mixed_revisions_never_replace_a_good_file() -> anyhow::Result<()> {
    for verify in [false, true] {
        let temp = tempfile::tempdir()?;
        let src = temp.path().join("data");
        let out = temp.path().join("out");
        fs::create_dir(&out)?;
        fs::write(&src, vec![b'A'; 4 * MIB + 1])?;
        fs::write(out.join("data"), b"original")?;
        let items = collect_files(&src, &out).await?;
        let summary = copy_files_with_progress(
            items,
            1,
            Some(first_chunk(move || edit_ends(&src))),
            Some(CopyController::new().with_verification(verify)),
        )
        .await?;
        check_failure(summary, CopyErrorKind::SourceChanged);
        assert_eq!(fs::read(out.join("data"))?, b"original");
        assert_eq!(fs::read_dir(&out)?.count(), 1);
    }
    Ok(())
}

#[tokio::test]
async fn automatic_large_rereads_distinguish_source_and_output_corruption()
-> anyhow::Result<()> {
    for change_source in [false, true] {
        let temp = tempfile::tempdir()?;
        let src = temp.path().join("data");
        let out = temp.path().join("out");
        fs::create_dir(&out)?;
        fs::write(&src, vec![b'A'; 4 * MIB + 1])?;
        fs::write(out.join("data"), b"old")?;
        let items = collect_files(&src, &out).await?;
        let dir = out.clone();
        let summary = copy_files_with_progress(
            items,
            4,
            Some(first_chunk(move || {
                if change_source {
                    edit_ends(&src);
                } else {
                    let stage = fs::read_dir(&dir)
                        .unwrap()
                        .map(|entry| entry.unwrap().path())
                        .find(|path| path != &dir.join("data"))
                        .unwrap();
                    edit_ends(&stage);
                }
            })),
            Some(CopyController::new().with_workers(None)),
        )
        .await?;
        check_failure(
            summary,
            if change_source {
                CopyErrorKind::SourceChanged
            } else {
                CopyErrorKind::VerificationFailed
            },
        );
        assert_eq!(fs::read(out.join("data"))?, b"old");
        assert_eq!(fs::read_dir(out)?.count(), 1);
    }
    Ok(())
}

#[tokio::test]
async fn pausing_at_a_chunk_stops_writes_until_resume_or_cancel()
-> anyhow::Result<()> {
    use std::sync::Arc;
    use tokio::sync::Notify;
    for cancel in [false, true] {
        let temp = tempfile::tempdir()?;
        let src = temp.path().join("data");
        let out = temp.path().join("out");
        fs::create_dir(&out)?;
        fs::write(&src, vec![7; 4 * MIB])?;
        let items = collect_files(&src, &out).await?;
        let control = CopyController::new().with_workers(None);
        let paused = Arc::new(Notify::new());
        let signal = paused.clone();
        let handle = control.clone();
        let copying = copy_files_with_progress(
            items,
            4,
            Some(first_chunk(move || {
                handle.pause();
                signal.notify_one();
            })),
            Some(control.clone()),
        );
        let decide = async {
            paused.notified().await;
            let stage = fs::read_dir(&out).unwrap().next().unwrap().unwrap();
            // Windows directory enumeration can cache the initial size
            // until the writer closes. Inspect the actual bytes instead.
            assert_eq!(fs::read(stage.path()).unwrap().len(), MIB);
            assert!(!out.join("data").exists());
            if cancel {
                control.cancel()
            } else {
                control.resume()
            }
        };
        let (result, ()) = tokio::join!(copying, decide);
        let result = result?;
        assert_eq!(result.was_cancelled, cancel);
        if !cancel {
            result.ensure_success()?;
            assert!(fs::read(out.join("data"))? == fs::read(&src)?);
        }
        assert_eq!(fs::read_dir(out)?.count(), usize::from(!cancel));
    }
    Ok(())
}

#[cfg(windows)]
#[tokio::test]
async fn an_unexpected_named_stream_on_the_stage_prevents_publication()
-> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("data");
    let out = temp.path().join("out");
    fs::create_dir(&out)?;
    fs::write(&src, vec![7; 2 * MIB])?;
    let items = collect_files(&src, &out).await?;
    let dir = out.clone();
    let result = copy_files_with_progress(
        items,
        1,
        Some(first_chunk(move || {
            let stage = fs::read_dir(&dir).unwrap().next().unwrap().unwrap();
            let mut name = stage.path().into_os_string();
            name.push(":extra");
            fs::write(name, b"extra").unwrap();
        })),
        None,
    )
    .await?;
    check_failure(result, CopyErrorKind::VerificationFailed);
    assert_eq!(fs::read_dir(out)?.count(), 0);
    Ok(())
}

#[tokio::test]
async fn streaming_detects_growth_and_truncation_and_cleans_up()
-> anyhow::Result<()> {
    for length in [MIB, 6 * MIB] {
        let temp = tempfile::tempdir()?;
        let src = temp.path().join("data");
        let out = temp.path().join("out");
        fs::create_dir(&out)?;
        fs::write(&src, vec![1; 4 * MIB])?;
        let source = src.clone();
        let result = copy_streaming(
            &src,
            &out,
            1,
            Some(first_chunk(move || {
                fs::File::options()
                    .write(true)
                    .open(&source)
                    .unwrap()
                    .set_len(length as u64)
                    .unwrap();
            })),
            CopyController::new(),
            ConflictResolver::default(),
        )
        .await?;
        check_failure(result, CopyErrorKind::SourceChanged);
        assert_eq!(fs::read_dir(&out)?.count(), 0);
    }
    Ok(())
}

#[tokio::test]
async fn changed_length_between_scan_and_open_requires_a_new_plan()
-> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("data");
    let out = temp.path().join("out");
    fs::create_dir(&out)?;
    fs::write(&src, b"")?;
    let items = collect_files(&src, &out).await?;
    fs::write(&src, b"changed")?;
    check_failure(
        copy_files_with_progress(items, 1, None, None).await?,
        CopyErrorKind::SourceChanged,
    );
    assert_eq!(fs::read_dir(out)?.count(), 0);
    Ok(())
}

#[tokio::test]
async fn concurrent_edits_deletions_and_creations_survive_overwrite()
-> anyhow::Result<()> {
    for verify in [false, true] {
        for change in ["edit", "delete", "create"] {
            let temp = tempfile::tempdir()?;
            let src = temp.path().join("data");
            let out = temp.path().join("out");
            let dst = out.join("data");
            fs::create_dir(&out)?;
            fs::write(&src, vec![1; 2 * MIB])?;
            if change != "create" {
                fs::write(&dst, b"AAAA")?;
            }
            let items = collect_files(&src, &out).await?;
            let target = dst.clone();
            let result = copy_files_with_progress(
                items,
                1,
                Some(first_chunk(move || match change {
                    "edit" => edit_ends(&target),
                    "delete" => fs::remove_file(&target).unwrap(),
                    _ => fs::write(&target, b"BAAB").unwrap(),
                })),
                Some(CopyController::new().with_verification(verify)),
            )
            .await?;
            check_failure(result, CopyErrorKind::DestinationChanged);
            if change == "delete" {
                assert!(!dst.exists());
            } else {
                assert_eq!(fs::read(&dst)?, b"BAAB");
            }
            assert_eq!(fs::read_dir(&out)?.count(), usize::from(dst.exists()));
        }
    }
    Ok(())
}

#[tokio::test]
async fn overwrite_decision_does_not_cover_an_edit_during_the_prompt()
-> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("data");
    let out = temp.path().join("out");
    let dst = out.join("data");
    fs::create_dir(&out)?;
    fs::write(&src, b"new")?;
    fs::write(&dst, b"AAAA")?;
    let items = collect_files(&src, &out).await?;
    let (resolver, mut rx) = ConflictResolver::interactive();
    let copy = copy_files_with_options(items, 1, None, None, resolver);
    let reply = async {
        let request = rx.recv().await.unwrap();
        edit_ends(&dst);
        request
            .responder
            .send(ConflictDecision {
                action: ConflictAction::Overwrite,
                apply_to_all: true,
            })
            .unwrap();
    };
    let (result, ()) = tokio::join!(copy, reply);
    check_failure(result?, CopyErrorKind::DestinationChanged);
    assert_eq!(fs::read(&dst)?, b"BAAB");
    Ok(())
}

#[tokio::test]
async fn default_controller_verifies_staged_bytes_and_keeps_going()
-> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("data");
    let sibling = temp.path().join("ok");
    let out = temp.path().join("out");
    fs::create_dir(&out)?;
    fs::write(&src, vec![1; 2 * MIB])?;
    fs::write(&sibling, b"other")?;
    let mut items = collect_files(&src, &out).await?;
    items.extend(collect_files(&sibling, &out).await?);
    let dir = out.clone();
    let result = copy_files_with_progress(
        items,
        1,
        Some(first_chunk(move || {
            let stage =
                fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
            assert_ne!(stage, dir.join("data"));
            fs::File::options()
                .write(true)
                .open(stage)
                .unwrap()
                .write_all(b"x")
                .unwrap();
        })),
        None,
    )
    .await?;
    assert_eq!((result.copied, result.failed), (1, 1));
    assert_eq!(result.failures[0].kind, CopyErrorKind::VerificationFailed);
    assert_eq!(fs::read(out.join("ok"))?, b"other");
    assert_eq!(fs::read_dir(out)?.count(), 1);
    Ok(())
}

#[tokio::test]
async fn a_stage_with_an_extra_hard_link_is_not_published() -> anyhow::Result<()>
{
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("data");
    let out = temp.path().join("out");
    let alias = temp.path().join("alias");
    fs::create_dir(&out)?;
    fs::write(&src, vec![7; 2 * MIB])?;
    let plan = collect_files(&src, &out).await?;
    let dir = out.clone();
    let summary = copy_files_with_progress(
        plan,
        1,
        Some(first_chunk(move || {
            let stage =
                fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
            fs::hard_link(stage, &alias).unwrap();
        })),
        None,
    )
    .await?;
    assert!(summary.ensure_success().is_err());
    assert_eq!(fs::read_dir(out)?.count(), 0);
    assert_eq!(
        fs::metadata(temp.path().join("alias"))?.len(),
        (2 * MIB) as u64
    );
    Ok(())
}

#[cfg(windows)]
#[tokio::test]
async fn an_edit_to_only_a_destination_stream_stops_replacement()
-> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("data");
    let out = temp.path().join("out");
    let dst = out.join("data");
    let note = out.join("data:note");
    fs::create_dir(&out)?;
    fs::write(&src, vec![7; 2 * MIB])?;
    fs::write(&dst, b"original")?;
    fs::write(&note, b"AAAA")?;
    let plan = collect_files(&src, &out).await?;
    let summary = copy_files_with_progress(
        plan,
        1,
        Some(first_chunk(move || edit_ends(&note))),
        None,
    )
    .await?;
    check_failure(summary, CopyErrorKind::DestinationChanged);
    assert_eq!(fs::read(dst)?, b"original");
    assert_eq!(fs::read(out.join("data:note"))?, b"BAAB");
    assert_eq!(fs::read_dir(out)?.count(), 1);
    Ok(())
}

#[tokio::test]
async fn abrupt_exit_does_not_publish_partial_data() -> anyhow::Result<()> {
    // The parent owns the temporary directory. Exit only this test child,
    // bypassing destructors as a real interruption would.
    const CHILD: &str = "MCOPY_TEST_ABRUPT";
    if let Some(mode) = std::env::var_os(CHILD) {
        let root = std::env::current_dir()?;
        let items =
            collect_files(&root.join("data"), &root.join("out")).await?;
        copy_files_with_progress(
            items,
            1,
            Some(first_chunk(|| std::process::exit(73))),
            Some(CopyController::new().with_verification(mode == "verify")),
        )
        .await?;
        anyhow::bail!("child did not copy a chunk");
    }
    for mode in ["copy", "verify"] {
        for replace in [false, true] {
            let temp = tempfile::tempdir()?;
            let out = temp.path().join("out");
            fs::create_dir(&out)?;
            let dst = out.join("data");
            let src = temp.path().join("data");
            fs::write(&src, vec![7; 4 * MIB])?;
            if replace {
                fs::write(&dst, b"old")?;
            }
            let child = Command::new(std::env::current_exe()?)
                .args(["--exact", "abrupt_exit_does_not_publish_partial_data"])
                .env(CHILD, mode)
                .current_dir(temp.path())
                .output()?;
            assert_eq!(child.status.code(), Some(73), "{child:?}");
            if replace {
                assert_eq!(fs::read(&dst)?, b"old");
            } else {
                assert!(!dst.exists());
            }
            let items = collect_files(&src, &out).await?;
            copy_files_with_options(
                items,
                1,
                None,
                None,
                ConflictResolver::new(ConflictPolicy::Overwrite),
            )
            .await?
            .ensure_success()?;
            assert!(fs::read(&src)? == fs::read(&dst)?);
        }
    }
    Ok(())
}

#[test]
fn cli_reports_skips_as_unverified() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let src = root.path().join("data");
    let out = root.path().join("out");
    fs::create_dir(&out)?;
    fs::write(&src, b"complete")?;
    fs::write(out.join("data"), b"part")?;
    for stream in [false, true] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mcopy"));
        cmd.args(["--language", "en"]).arg(&src).arg(&out).args([
            "--no-progress",
            "--verify",
            "--on-conflict",
            "skip",
        ]);
        if stream {
            cmd.arg("--stream");
        }
        let run = cmd.output()?;
        assert!(run.status.success(), "{run:?}");
        assert!(
            String::from_utf8_lossy(&run.stderr).contains("not verified"),
            "{run:?}"
        );
        assert_eq!(fs::read(out.join("data"))?, b"part");
    }
    Ok(())
}

#[cfg(windows)]
#[tokio::test]
async fn named_streams_survive_create_and_replace() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let src = root.join("data");
    let out = root.join("out");
    fs::create_dir(&out)?;
    fs::write(&src, b"document")?;
    fs::write(root.join("data:empty"), b"")?;
    for verify in [true, false] {
        let note = if verify { b"first" } else { b"later" };
        fs::write(root.join("data:notlar-ç"), note)?;
        let plan = collect_files(&src, &out).await?;
        copy_files_with_progress(
            plan,
            1,
            None,
            Some(CopyController::new().with_verification(verify)),
        )
        .await?
        .ensure_success()?;
        assert_eq!(fs::read(out.join("data"))?, b"document");
        assert_eq!(fs::read(out.join("data:notlar-ç"))?, note);
        assert!(fs::read(out.join("data:empty"))?.is_empty());
    }
    Ok(())
}
