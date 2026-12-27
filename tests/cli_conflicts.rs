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
