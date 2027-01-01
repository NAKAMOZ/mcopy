use std::fs;
use std::process::Command;

#[test]
fn direct_copy_honors_conflict_flags_with_and_without_progress() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("input.txt");
    let out = root.path().join("out");
    let dst = out.join("input.txt");
    fs::create_dir(&out).unwrap();
    fs::write(&src, b"new").unwrap();
    fs::write(&dst, b"old").unwrap();

    for choice in ["skip", "rename", "overwrite"] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mcopy"));
        if choice != "rename" {
            cmd.arg("--no-progress");
        }
        let result = cmd
            .arg(&src)
            .arg(&out)
            .args(["--on-conflict", choice])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let expected = if choice == "overwrite" {
            b"new"
        } else {
            b"old"
        };
        assert_eq!(fs::read(&dst).unwrap(), expected);
        if choice == "rename" {
            assert_eq!(fs::read(out.join("input - Copy.txt")).unwrap(), b"new");
        }
    }
    assert_eq!(fs::read(&src).unwrap(), b"new");
}

#[test]
fn direct_copy_rejects_nested_destinations_before_writing() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("tree");
    fs::create_dir_all(src.join("sub/tree")).unwrap();
    fs::write(src.join("a"), b"top").unwrap();
    fs::write(src.join("sub/tree/a"), b"original_nested").unwrap();

    for target in ["tree/sub", "tree", "tree/sub/../missing/new"] {
        let result = Command::new(env!("CARGO_BIN_EXE_mcopy"))
            .current_dir(root.path())
            .args(["tree", target, "-j", "1", "--no-progress"])
            .output()
            .unwrap();
        assert_eq!(fs::read(src.join("a")).unwrap(), b"top");
        assert_eq!(
            fs::read(src.join("sub/tree/a")).unwrap(),
            b"original_nested"
        );
        assert!(!result.status.success(), "{target}");
        assert!(!src.join("missing").exists());
        assert!(!src.join("sub/tree/sub").exists());
    }
    let result = Command::new(env!("CARGO_BIN_EXE_mcopy"))
        .current_dir(root.path())
        .args(["tree", ".", "--no-progress"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        fs::read(root.path().join("tree - Copy/sub/tree/a")).unwrap(),
        b"original_nested"
    );
}

fn assert_partial_copy_fails(src: &std::path::Path, dst: &std::path::Path) {
    for silent in [false, true] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mcopy"));
        cmd.args(["--language", "en"]).arg(src).arg(dst);
        if silent {
            cmd.arg("--no-progress");
        }
        let output = cmd.output().unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("1 failed"),
            "{output:?}"
        );
    }
}

#[test]
fn file_over_directory_returns_failure() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("file.txt");
    let dst = root.path().join("out");
    fs::write(&src, b"source").unwrap();
    fs::create_dir_all(dst.join("file.txt")).unwrap();
    assert_partial_copy_fails(&src, &dst);
    assert!(dst.join("file.txt").is_dir());
}

#[cfg(windows)]
#[test]
fn locked_source_returns_failure_but_copies_other_files() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("tree");
    let dst = root.path().join("out");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a"), b"copied").unwrap();
    fs::write(src.join("b"), b"locked").unwrap();
    let _lock = fs::File::options()
        .read(true)
        .share_mode(0)
        .open(src.join("b"))
        .unwrap();
    assert_partial_copy_fails(&src, &dst);
    assert_eq!(fs::read(dst.join("tree/a")).unwrap(), b"copied");
    assert!(!dst.join("tree/b").exists());
}

/// Run with MCOPY_TEST_SHARE set to a writable UNC test directory.
#[cfg(windows)]
#[test]
#[ignore = "requires a writable UNC test share in MCOPY_TEST_SHARE"]
fn unc_copy_round_trip() {
    use std::path::{Component, PathBuf, Prefix};
    let share = PathBuf::from(std::env::var_os("MCOPY_TEST_SHARE").unwrap());
    assert!(
        matches!(share.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)))
    );
    let remote = tempfile::tempdir_in(share).unwrap();
    let local = tempfile::tempdir().unwrap();
    let verbatim = remote.path().canonicalize().unwrap();
    assert!(
        matches!(verbatim.components().next(), Some(Component::Prefix(p))
        if matches!(p.kind(), Prefix::VerbatimUNC(..)))
    );

    // Exercise both the ordinary copy and the verified staging path over SMB.
    let data: Vec<u8> = (0..=255).cycle().take(512 * 1024 + 7).collect();
    for (network, name, verify) in [
        (remote.path(), "sample.bin", false),
        (verbatim.as_path(), "doğrulama örneği.bin", true),
    ] {
        let input = local.path().join(name);
        let output = local.path().join("out");
        fs::write(&input, &data).unwrap();
        let copy = |src: &std::path::Path, dst: &std::path::Path| {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_mcopy"));
            cmd.arg(src).arg(dst).arg("--no-progress");
            if verify {
                cmd.arg("--verify");
            }
            let result = cmd.output().unwrap();
            assert!(result.status.success(), "{cmd:?}: {result:?}");
            assert!(fs::read(dst.join(name)).unwrap() == data, "{cmd:?}");
        };
        copy(&input, network);
        copy(&network.join(name), &output);
    }
    remote.close().unwrap();
}

#[test]
fn direct_copy_preserves_sources_when_output_would_be_an_ancestor() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("tree/tree");
    fs::create_dir_all(src.join("tree")).unwrap();
    fs::write(src.join("a"), b"top").unwrap();
    fs::write(src.join("tree/a"), b"inner").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_mcopy"))
        .current_dir(root.path())
        .args(["tree/tree", ".", "-j", "1"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(fs::read(src.join("a")).unwrap(), b"top");
    let result = Command::new(env!("CARGO_BIN_EXE_mcopy"))
        .current_dir(&src)
        .args([".", "..", "-j", "1"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(fs::read(src.join("a")).unwrap(), b"top");
    assert_eq!(
        fs::read(root.path().join("tree/tree - Copy/tree/a")).unwrap(),
        b"inner"
    );
}

#[test]
fn terminal_copy_preserves_links_and_rejects_targets_back_into_the_tree() {
    #[cfg(unix)]
    use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
    #[cfg(windows)]
    use std::os::windows::fs::{symlink_dir, symlink_file};

    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("tree");
    let out = root.path().join("out");
    fs::create_dir_all(source.join("folder")).unwrap();
    fs::write(source.join("original"), b"safe").unwrap();
    let link = symlink_file("original", source.join("alias"));
    #[cfg(windows)]
    if link.as_ref().is_err_and(|e| e.raw_os_error() == Some(1314)) {
        eprintln!(
            "Creating symlinks requires Developer Mode or a symlink privilege"
        );
        return;
    }
    link.unwrap();
    symlink_file("missing", source.join("broken")).unwrap();
    symlink_dir("folder", source.join("dir-link")).unwrap();
    symlink_dir(".", source.join("back")).unwrap();
    let copy = |src: &std::path::Path, dst: &std::path::Path| {
        Command::new(env!("CARGO_BIN_EXE_mcopy"))
            .arg(src)
            .arg(dst)
            .arg("--no-progress")
            .output()
            .unwrap()
    };
    let rejected = copy(&source, &source.join("back/new"));
    assert!(!rejected.status.success());
    assert!(!source.join("new").exists());
    for name in ["alias", "broken", "dir-link", "back"] {
        let src = source.join(name);
        let result = copy(&src, &out);
        assert!(result.status.success(), "{result:?}");
        assert_eq!(
            fs::read_link(out.join(name)).unwrap(),
            fs::read_link(src).unwrap()
        );
    }
    let result = copy(&source.join("broken"), &source);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        fs::read_link(source.join("broken - Copy")).unwrap(),
        std::path::Path::new("missing")
    );
    assert_eq!(fs::read(source.join("original")).unwrap(), b"safe");
}
