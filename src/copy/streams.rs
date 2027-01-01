//! Named NTFS data streams are part of the document. Keep their names as
//! native strings and write each stream on the same temporary file.
use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_HANDLE_EOF, ERROR_INVALID_PARAMETER, HANDLE, INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::{
        FileStreamInfo, FindClose, FindFirstStreamW, FindNextStreamW,
        FindStreamInfoStandard, GetFileInformationByHandleEx,
        WIN32_FIND_STREAM_DATA,
    },
};

struct Search(HANDLE);

impl Drop for Search {
    fn drop(&mut self) {
        // SAFETY: Search owns a successful FindFirstStreamW handle.
        unsafe {
            FindClose(self.0);
        }
    }
}

pub(super) fn path(file: &Path, stream: &OsStr) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(stream);
    PathBuf::from(name)
}

pub(super) async fn names(file: &Path) -> io::Result<Vec<OsString>> {
    let file = file.to_owned();
    tokio::task::spawn_blocking(move || enumerate(&file)).await?
}

/// Fast path for the common case. Query the handle we just read instead of
/// resolving and opening its path again. Only accept one exact unnamed entry.
/// Larger replies and unsupported queries use full enumeration below.
pub(super) fn names_for(
    file: &std::fs::File,
    path: &Path,
) -> io::Result<Vec<OsString>> {
    use std::os::windows::io::AsRawHandle;
    // FILE_STREAM_INFO with a fixed inline UTF-16 name buffer.
    #[repr(C, align(8))]
    #[derive(Default)]
    struct Entry {
        next: u32,
        name_bytes: u32,
        size: i64,
        allocation: i64,
        name: [u16; 8],
    }
    let mut entry = Entry::default();
    // SAFETY: the borrowed file lives through the call. Entry is an aligned,
    // writable FILE_STREAM_INFO buffer and we pass its exact size in bytes.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStreamInfo,
            std::ptr::from_mut(&mut entry).cast(),
            size_of::<Entry>() as u32,
        )
    };
    let default = b"::$DATA".map(u16::from);
    if ok != 0
        && entry.next == 0
        && entry.name_bytes as usize == size_of_val(&default)
        && entry.name.starts_with(&default)
    {
        return Ok(Vec::new());
    }
    enumerate(path)
}

fn enumerate(file: &Path) -> io::Result<Vec<OsString>> {
    let absolute = file.canonicalize()?;
    let wide: Vec<_> = absolute.as_os_str().encode_wide().chain([0]).collect();
    let mut data = WIN32_FIND_STREAM_DATA::default();
    // SAFETY: wide is NUL terminated and data is the output for Standard.
    let handle = unsafe {
        FindFirstStreamW(
            wide.as_ptr(),
            FindStreamInfoStandard,
            std::ptr::from_mut(&mut data).cast(),
            0,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let error = io::Error::last_os_error();
        return match error.raw_os_error().map(|code| code as u32) {
            // A filesystem without stream support reports INVALID_PARAMETER.
            Some(ERROR_HANDLE_EOF | ERROR_INVALID_PARAMETER) => Ok(Vec::new()),
            _ => Err(error),
        };
    }
    let search = Search(handle);
    let mut result = Vec::new();
    loop {
        let end =
            data.cStreamName
                .iter()
                .position(|&w| w == 0)
                .ok_or_else(|| {
                    io::Error::other(crate::i18n::t(
                        "Incomplete NTFS stream name",
                    ))
                })?;
        let name = &data.cStreamName[..end];
        // The unnamed stream is copied by the main transfer.
        let suffix = b":$DATA".map(u16::from);
        let Some(label) = name
            .strip_prefix(&[u16::from(b':')])
            .and_then(|n| n.strip_suffix(&suffix))
        else {
            return Err(io::Error::other(crate::i18n::t(
                "Unsupported NTFS stream type",
            )));
        };
        let forbidden = b"/:\\".map(u16::from);
        if label.iter().any(|w| forbidden.contains(w)) {
            return Err(io::Error::other(crate::i18n::t(
                "Invalid NTFS stream name",
            )));
        }
        if !label.is_empty() {
            result.push(OsString::from_wide(name));
        }
        // SAFETY: search is live and data remains writable until the call ends.
        if unsafe {
            FindNextStreamW(search.0, std::ptr::from_mut(&mut data).cast())
        } == 0
        {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_HANDLE_EOF as i32) {
                return Err(error);
            }
            break;
        }
    }
    result.sort();
    Ok(result)
}
