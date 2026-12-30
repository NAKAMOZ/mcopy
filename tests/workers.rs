use mcopy::{
    CopyController, collect_files_with_control, copy_files_with_progress,
};
use std::fs;
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn roots_share_one_budget_from_scan_through_copy() {
    let root = tempfile::tempdir().unwrap();
    let mut sources = Vec::new();
    for n in 0..5 {
        let src = root.path().join(n.to_string());
        for d in 0..8 {
            let folder = src.join(d.to_string());
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("data"), [42; 65536]).unwrap();
        }
        sources.push(src);
    }
    for j in [1, 4] {
        let dst = root.path().join(format!("out{j}"));
        let control = CopyController::new().with_workers(Some(j));
        let items =
            futures::future::try_join_all(sources.iter().map(|source| {
                collect_files_with_control(source, &dst, &control)
            }))
            .await
            .unwrap();
        let result = copy_files_with_progress(
            items.into_iter().flatten().collect(),
            j,
            None,
            Some(control.clone()),
        )
        .await
        .unwrap();
        result.ensure_success().unwrap();
        assert_eq!(result.copied, 85);
        let p = control.peaks();
        eprintln!("j={j} {p:?}");
        assert_eq!(p.tasks, j);
        for peak in [p.scans, p.directories, p.copies] {
            assert!((1..=j).contains(&peak));
        }
        assert!((2..=j * 2).contains(&p.files));
    }
}
