use super::*;
use crate::{collect_files, copy_files_with_progress};
use std::fs;
use std::time::Duration;

#[cfg(unix)]
use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
#[cfg(windows)]
use std::os::windows::fs::{symlink_dir, symlink_file};

fn assert_link(src: &Path, dst: &Path) {
    let ty = dst.symlink_metadata().unwrap().file_type();
    assert!(ty.is_symlink(), "{}", dst.display());
    assert_eq!(fs::read_link(src).unwrap(), fs::read_link(dst).unwrap());
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        assert_eq!(
            ty.is_symlink_dir(),
            src.symlink_metadata().unwrap().file_type().is_symlink_dir()
        );
    }
}

#[tokio::test]
async fn direct_and_nested_links_preserve_the_link_entry() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("src");
    fs::create_dir_all(src.join("folder")).unwrap();
    fs::write(src.join("file"), b"original").unwrap();
    let links = [
        "relative",
        "absolute",
        "directory",
        "missing",
        "missing-dir",
        "cycle",
    ];
    let first = symlink_file("file", src.join(links[0]));
    #[cfg(windows)]
    if first
        .as_ref()
        .is_err_and(|e| e.raw_os_error() == Some(1314))
    {
        eprintln!(
            "Creating symlinks requires Developer Mode or a symlink privilege"
        );
        return;
    }
    first.unwrap();
    symlink_file(src.join("file"), src.join("absolute")).unwrap();
    symlink_dir("folder", src.join("directory")).unwrap();
    symlink_file("gone", src.join("missing")).unwrap();
    symlink_dir("gone-dir", src.join("missing-dir")).unwrap();
    symlink_dir(".", src.join("cycle")).unwrap();
    let selection = resolve_paths(&links.map(|name| src.join(name)));
    assert_eq!(selection.len(), links.len());
    let store = ClipboardStore::at(root.path().join("state"));
    store.store(&selection).unwrap();
    let snapshot = store.load();
    assert_eq!(snapshot.items(), selection);
    let dst = root.path().join("dst");
    fs::create_dir(&dst).unwrap();
    assert!(!paste_overlaps_sources(&dst, &snapshot).unwrap());
    for link in snapshot.items() {
        let items = collect_files(link, &dst).await.unwrap();
        assert_eq!(items.len(), 1);
        assert!(
            copy_files_with_progress(items, 1, None, None)
                .await
                .unwrap()
                .succeeded()
        );
    }
    let tree =
        tokio::time::timeout(Duration::from_secs(5), collect_files(&src, &dst))
            .await
            .unwrap()
            .unwrap();
    assert_eq!(tree.len(), links.len() + 3);
    assert!(
        copy_files_with_progress(tree, 2, None, None)
            .await
            .unwrap()
            .succeeded()
    );
    for link in links {
        assert_link(&src.join(link), &dst.join(link));
        assert_link(&src.join(link), &dst.join("src").join(link));
    }
    let same = collect_files(&src.join("missing"), &src).await.unwrap();
    assert_eq!(same[0].dst, src.join("missing - Copy"));
    assert!(
        try_target_is_inside_sources(
            &src.join("cycle/new"),
            std::slice::from_ref(&src)
        )
        .unwrap()
    );
    assert!(!src.join("new").exists());
}
