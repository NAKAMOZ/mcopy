use mcopy::{
    ConflictResolver, CopyController, collect_files, copy_files_with_options,
};
use std::{
    fs,
    time::{Duration, Instant},
};

#[tokio::test]
async fn limit_is_shared_by_one_or_many_writers() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    fs::create_dir(&src)?;
    for i in 0..4 {
        fs::write(src.join(i.to_string()), vec![42; 256 * 1024])?;
    }
    for workers in [1, 4] {
        let dst = tmp.path().join(workers.to_string());
        fs::create_dir(&dst)?;
        let items = collect_files(&src, &dst).await?;
        let control = CopyController::new().with_workers(Some(workers));
        control.set_speed_limit(1);
        let start = Instant::now();
        copy_files_with_options(
            items,
            workers,
            None,
            Some(control),
            ConflictResolver::default(),
        )
        .await?
        .ensure_success()?;
        let elapsed = start.elapsed();
        eprintln!("workers={workers} 1 MiB in {elapsed:?}");
        // Include scheduling / filesystem overhead on loaded CI machines.
        assert!(
            elapsed >= Duration::from_millis(980)
                && elapsed < Duration::from_secs(8)
        );
        for i in 0..4 {
            assert_eq!(
                fs::read(dst.join("src").join(i.to_string()))?,
                vec![42; 256 * 1024]
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn changing_a_live_limit_respects_pause_and_cancel() -> anyhow::Result<()>
{
    for cancel in [false, true] {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("input");
        let dst = tmp.path().join("out");
        fs::create_dir(&dst)?;
        fs::write(&src, vec![5; 2 * 1024 * 1024])?;
        fs::write(dst.join("input"), "old")?;
        let items = collect_files(&src, &dst).await?;
        let control = CopyController::new();
        control.set_speed_limit(1);
        let job = tokio::spawn(copy_files_with_options(
            items,
            1,
            None,
            Some(control.clone()),
            ConflictResolver::default(),
        ));
        tokio::time::sleep(Duration::from_millis(80)).await;
        control.pause();
        control.set_speed_limit(0);
        tokio::time::sleep(Duration::from_millis(310)).await;
        assert!(!job.is_finished());
        assert_eq!(fs::read(dst.join("input"))?, b"old");
        if cancel {
            control.cancel();
        } else {
            control.resume();
        }
        let summary =
            tokio::time::timeout(Duration::from_millis(1500), job).await???;
        assert_eq!(summary.was_cancelled, cancel);
        if cancel {
            assert_eq!(fs::read(dst.join("input"))?, b"old");
        } else {
            summary.ensure_success()?;
        }
    }
    Ok(())
}
