use std::path::{Path, PathBuf};

/// Resolve aliases in the parent path, keeping a final symlink as an entry
/// even when it points to a missing file or back into the tree.
pub(crate) fn canonical_entry(path: &Path) -> std::io::Result<PathBuf> {
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
        // Strip a trailing separator before lstat (important on Unix).
        let entry = parent.join(name);
        if entry.symlink_metadata()?.is_symlink() {
            let parent = if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                parent
            };
            return Ok(parent.canonicalize()?.join(name));
        }
    }
    path.canonicalize()
}

/// Resolve the optimal concurrency.
///
/// Capped at 32 by default so high-core machines do not thrash HDDs, USB
/// drives, or network shares while still keeping NVMe queues busy. Explicit
/// `-j` overrides remain unrestricted (minimum 1).
pub fn calculate_concurrency(user_override: Option<usize>) -> usize {
    if let Some(n) = user_override {
        return n.max(1);
    }
    let cores = num_cpus::get();
    (cores * 2).clamp(4, 32)
}

/// Decode a `file://` URI (such as Nautilus's `NAUTILUS_SCRIPT_CURRENT_URI`)
/// into a local filesystem path. Non-URI inputs pass through unchanged.
pub fn decode_file_uri(path: PathBuf) -> PathBuf {
    let Some(raw) = path.to_str() else {
        return path;
    };

    let Some(rest) = raw.strip_prefix("file://") else {
        return path;
    };

    let body = if rest.starts_with("localhost/") {
        // Keep the leading `/` when stripping `localhost`.
        &rest["localhost".len()..]
    } else {
        rest
    };

    let Some(decoded) = percent_decode_utf8(body) else {
        return path;
    };

    if cfg!(windows) {
        let bytes = decoded.as_bytes();
        // `file:///C:/Users/me` -> `C:\Users\me`
        if bytes.len() >= 3
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b':'
        {
            return PathBuf::from(decoded[1..].replace('/', "\\"));
        }
        // `file://server/share/dir` -> `\\server\share\dir`
        if !decoded.starts_with('/') {
            return PathBuf::from(format!(
                "\\\\{}",
                decoded.replace('/', "\\")
            ));
        }
    }

    PathBuf::from(decoded)
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) =
                (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }

    String::from_utf8(out).ok()
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Shorten Windows disk and network paths for display only. Keep device
/// namespaces and non-Unicode paths intact. Filesystem I/O uses the original.
pub fn normalize_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    if let Some(rest) = path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        if let Some(share) = rest.strip_prefix(r"UNC\") {
            return PathBuf::from(format!(r"\\{share}"));
        }
        let bytes = rest.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1..3] == *br":\"
        {
            return PathBuf::from(rest);
        }
    }
    path
}

/// Repair a path mangled by Explorer's command-line quoting.
///
/// Context-menu verbs are registered as `"mcopy.exe" paste "%1"`. When the verb
/// targets a drive root, Explorer substitutes `C:\`, producing the command line
/// `"mcopy.exe" paste "C:\"`. `CommandLineToArgvW` then reads the `\"` as an
/// *escaped quote* rather than a terminator, so the argument mcopy receives is
/// the malformed `C:"` — which fails with a syntax error the moment anything
/// touches it. The same applies to the directory-background verb when the user
/// is browsing a drive root.
///
/// The registry side cannot express this unambiguously (the trailing separator
/// comes from Explorer, not from us), so the argument is repaired here. It is
/// safe to do so unconditionally: `"` is not a legal character in a Windows
/// path, so a trailing one is always this artifact and never real input.
///
/// Bare `C:` is then completed to `C:\`, because on Windows a drive letter with
/// no separator means "the current directory on that drive" rather than its
/// root — a subtle difference that would otherwise silently paste into the
/// wrong place.
pub fn repair_shell_argument(path: PathBuf) -> PathBuf {
    if !cfg!(windows) {
        return path;
    }

    let Some(text) = path.to_str() else {
        return path;
    };

    let trimmed = text.trim_end_matches('"');
    if trimmed == text {
        // No artifact, but a bare drive letter still needs its separator.
        return complete_drive_root(path);
    }

    complete_drive_root(PathBuf::from(trimmed))
}

/// Turn a bare `C:` into `C:\`.
fn complete_drive_root(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };

    let bytes = text.as_bytes();
    if bytes.len() == 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return PathBuf::from(format!("{text}\\"));
    }

    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrency_respects_an_explicit_override() {
        assert_eq!(calculate_concurrency(Some(8)), 8);
    }

    #[test]
    fn concurrency_never_drops_to_zero() {
        // A zero would stall `buffer_unordered` forever.
        assert_eq!(calculate_concurrency(Some(0)), 1);
    }

    #[test]
    fn concurrency_stays_within_bounds() {
        let resolved = calculate_concurrency(None);
        assert!((4..=128).contains(&resolved), "got {resolved}");
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_unc_display_keeps_the_network_root() {
        let path = normalize_path(PathBuf::from(r"\\?\UNC\server\share\dir"));
        assert_eq!(path, PathBuf::from(r"\\server\share\dir"));
        assert!(path.is_absolute());
        let device = PathBuf::from(r"\\?\Volume{guid}\dir");
        assert_eq!(normalize_path(device.clone()), device);
    }

    #[cfg(windows)]
    #[test]
    fn normalize_strips_the_verbatim_disk_prefix() {
        assert_eq!(
            normalize_path(PathBuf::from(r"\\?\C:\Users\me")),
            PathBuf::from(r"C:\Users\me")
        );
    }

    #[test]
    fn normalize_leaves_ordinary_paths_untouched() {
        for path in [r"C:\Users\me", "/home/me", "relative/path"] {
            assert_eq!(
                normalize_path(PathBuf::from(path)),
                PathBuf::from(path)
            );
        }
    }

    #[test]
    fn normalize_preserves_a_unc_network_path() {
        // `\\server\share` is a real path, not the `\\?\` verbatim prefix.
        assert_eq!(
            normalize_path(PathBuf::from(r"\\server\share\dir")),
            PathBuf::from(r"\\server\share\dir")
        );
    }

    #[cfg(windows)]
    mod windows {
        use super::*;

        /// The exact argument Explorer delivers for a drive-root paste.
        #[test]
        fn repairs_a_drive_root_mangled_by_argv_quoting() {
            assert_eq!(
                repair_shell_argument(PathBuf::from(r#"C:""#)),
                PathBuf::from(r"C:\")
            );
        }

        #[test]
        fn repairs_a_directory_path_mangled_by_argv_quoting() {
            assert_eq!(
                repair_shell_argument(PathBuf::from(r#"C:\Users\me""#)),
                PathBuf::from(r"C:\Users\me")
            );
        }

        #[test]
        fn completes_a_bare_drive_letter_to_its_root() {
            // `C:` means "current directory on C:", which is not what the user
            // right-clicked on.
            assert_eq!(
                repair_shell_argument(PathBuf::from("C:")),
                PathBuf::from(r"C:\")
            );
            assert_eq!(
                repair_shell_argument(PathBuf::from("d:")),
                PathBuf::from(r"d:\")
            );
        }

        #[test]
        fn leaves_a_well_formed_path_untouched() {
            for path in [
                r"C:\",
                r"C:\Users\me",
                r"C:\Users\me\folder with spaces",
                r"\\server\share",
            ] {
                assert_eq!(
                    repair_shell_argument(PathBuf::from(path)),
                    PathBuf::from(path),
                    "{path} should pass through unchanged"
                );
            }
        }

        #[test]
        fn strips_repeated_trailing_quotes() {
            assert_eq!(
                repair_shell_argument(PathBuf::from(r#"C:\dir"""#)),
                PathBuf::from(r"C:\dir")
            );
        }

        /// A quote inside the path is not the artifact and must not be touched;
        /// only a trailing one is. (Such a path cannot exist on Windows, but the
        /// function must not corrupt input it does not understand.)
        #[test]
        fn leaves_interior_quotes_alone() {
            assert_eq!(
                repair_shell_argument(PathBuf::from(r#"C:\a"b"#)),
                PathBuf::from(r#"C:\a"b"#)
            );
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn shell_repair_is_a_no_op_off_windows() {
        // A quote is a legal filename character on Unix, so nothing is stripped.
        for path in ["/tmp/dir", r#"/tmp/we"ird"#, "/"] {
            assert_eq!(
                repair_shell_argument(PathBuf::from(path)),
                PathBuf::from(path)
            );
        }
    }

    #[test]
    fn decode_file_uri_leaves_ordinary_paths_alone() {
        for path in ["/home/u/dir", r"C:\Users\me", "relative/path"] {
            assert_eq!(
                decode_file_uri(PathBuf::from(path)),
                PathBuf::from(path)
            );
        }
    }

    #[test]
    fn decode_file_uri_decodes_spaces_and_utf8() {
        let decoded = decode_file_uri(PathBuf::from(
            "file:///home/user/My%20Klas%C3%B6r/a%2Bb",
        ));
        assert_eq!(decoded, PathBuf::from("/home/user/My Klasör/a+b"));
    }

    #[test]
    fn decode_file_uri_strips_localhost_authority() {
        assert_eq!(
            decode_file_uri(PathBuf::from("file://localhost/tmp/test%20dir")),
            PathBuf::from("/tmp/test dir")
        );
    }

    #[test]
    fn decode_file_uri_preserves_invalid_percent_sequences() {
        assert_eq!(
            decode_file_uri(PathBuf::from("file:///tmp/100%ZZok")),
            PathBuf::from("/tmp/100%ZZok")
        );
    }

    #[cfg(windows)]
    #[test]
    fn decode_file_uri_converts_windows_drive_and_unc_uris() {
        assert_eq!(
            decode_file_uri(PathBuf::from("file:///C:/Users/My%20Docs")),
            PathBuf::from(r"C:\Users\My Docs")
        );
        assert_eq!(
            decode_file_uri(PathBuf::from("file://server/share/My%20Dir")),
            PathBuf::from(r"\\server\share\My Dir")
        );
    }
}
