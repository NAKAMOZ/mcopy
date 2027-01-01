//! The owned copy/paste state model.
//!
//! Version 0.2 spread this across three uncoordinated things — `payload.tmp`,
//! `session.tmp`, and the system clipboard — with no single owner. The
//! consequences were all visible to users:
//!
//! - Nothing ever cleared the payload after a successful paste, so the Paste
//!   verb stayed armed forever (and, on Windows and macOS, across reboots,
//!   because the payload lived in the local-data directory).
//! - Sources that had since been deleted were silently dropped, so Paste could
//!   appear to work and then do nothing at all.
//! - Two quick Paste clicks started two processes copying into the same folder.
//! - The session window was computed with an unsigned subtraction of epoch
//!   seconds, which underflows if the clock steps backwards.
//!
//! This module owns all of it: one atomically-written file, validated on read,
//! consumed only on success, and guarded by a real lock.

use crate::CopyErrorKind;
use crate::{log_debug, log_info, log_warn};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{DirBuilder, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use std::os::unix::ffi::{OsStrExt, OsStringExt};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

/// How long a copy session stays open for additional `--append` invocations.
///
/// Explorer and Finder invoke the copy verb once per selected item, so a
/// multi-item selection arrives as a burst of separate processes. Anything
/// arriving inside this window joins the same session.
pub const SESSION_WINDOW: Duration = Duration::from_secs(2);

// A burst of selections queues behind one durable write per item.
const STATE_LOCK_TIMEOUT: Duration = Duration::from_secs(5);
const STATE_LOCK_RETRY_DELAY: Duration = Duration::from_millis(5);

const PAYLOAD_FILE: &str = "payload.v3";
const LOCK_FILE: &str = "paste.lock";
const STATE_LOCK_FILE: &str = "state.lock";
/// 0.2 artifacts, removed on first run so a stale payload cannot be revived.
const LEGACY_FILES: &[&str] = &["payload.tmp", "session.tmp"];

/// Monotonic counter mixed into [`SessionId`] so back-to-back sessions created
/// within the same clock tick never collide.
static SESSION_SEQ: AtomicU64 = AtomicU64::new(0);

/// Identifies one copy session, so appends can only extend the session that
/// created them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionId(u64);

impl SessionId {
    fn new() -> Self {
        let seq = SESSION_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos() as u64;
        // Mix PID, sub-second nanoseconds, and a per-process monotonic counter
        // so consecutive sessions within the same clock tick stay distinct.
        let low = (nanos ^ seq.wrapping_mul(0x9e37_79b9)) & 0xffff_ffff;
        Self((u64::from(std::process::id()) << 32) | low)
    }
}

/// What has been copied, if anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardState {
    /// Nothing to paste. The Paste verb is hidden in this state.
    Empty,
    /// A validated set of sources is ready to paste.
    Copied {
        items: Vec<PathBuf>,
        // Probe failures are transient and never serialized.
        unavailable: HashMap<PathBuf, CopyErrorKind>,
        created: SystemTime,
        session: SessionId,
    },
}

impl ClipboardState {
    pub fn items(&self) -> &[PathBuf] {
        match self {
            Self::Empty => &[],
            Self::Copied { items, .. } => items,
        }
    }

    pub fn source_error(&self, path: &Path) -> Option<CopyErrorKind> {
        match self {
            Self::Copied { unavailable, .. } => unavailable.get(path).copied(),
            Self::Empty => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.items().is_empty()
    }

    /// Whether an `--append` arriving now should extend this session rather
    /// than starting a new one.
    ///
    /// Uses [`SystemTime::elapsed`], whose `Err` case carries a clock that
    /// moved backwards. That is treated as "the session is over", which is the
    /// safe reading — and, unlike 0.2's `now - then` on `u64` seconds, it
    /// cannot underflow.
    pub fn accepts_append(&self, window: Duration) -> bool {
        match self {
            Self::Empty => false,
            Self::Copied { created, .. } => {
                created.elapsed().is_ok_and(|age| age <= window)
            },
        }
    }

    fn session(&self) -> Option<SessionId> {
        match self {
            Self::Empty => None,
            Self::Copied { session, .. } => Some(*session),
        }
    }
}

/// Reads and writes the copy state in a per-user private directory.
///
/// The directory is deliberately not the shared system temp dir: the payload
/// drives a real file copy, so a well-known path in `/tmp` would let another
/// local user pre-plant a symlink or seed attacker-chosen source paths. On Linux
/// this resolves to `$XDG_RUNTIME_DIR` (already 0700 and per-user); elsewhere to
/// a per-user local data directory, and only as a last resort the temp dir.
pub struct ClipboardStore {
    pub(super) dir: PathBuf,
}

impl Default for ClipboardStore {
    fn default() -> Self {
        Self::new()
    }
}

impl ClipboardStore {
    pub fn new() -> Self {
        #[cfg(mcopy_store)]
        let dir = crate::platform::store::data_dir();
        #[cfg(not(mcopy_store))]
        let dir = dirs::runtime_dir()
            .or_else(dirs::data_local_dir)
            .map(|base| base.join("mcopy"))
            .unwrap_or_else(|| {
                // Avoid a shared `/tmp/mcopy` collision when no per-user
                // runtime or local-data directory is configured.
                let user = std::env::var("USER")
                    .or_else(|_| std::env::var("USERNAME"))
                    .unwrap_or_else(|_| std::process::id().to_string());
                let sanitized: String = user
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .collect();
                std::env::temp_dir().join(format!("mcopy-{sanitized}"))
            });
        Self::at(dir)
    }

    /// Build a store rooted at an explicit directory (used by tests).
    pub fn at(dir: PathBuf) -> Self {
        let mut builder = DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        builder.mode(0o700);
        let _ = builder.create(&dir);
        #[cfg(unix)]
        {
            // Enforce private permissions even if the directory pre-existed.
            let _ = std::fs::set_permissions(
                &dir,
                std::fs::Permissions::from_mode(0o700),
            );
        }

        let store = Self { dir };
        store.remove_legacy_files();
        store
    }

    fn payload_path(&self) -> PathBuf {
        self.dir.join(PAYLOAD_FILE)
    }

    fn lock_path(&self) -> PathBuf {
        self.dir.join(LOCK_FILE)
    }

    fn state_lock_path(&self) -> PathBuf {
        self.dir.join(STATE_LOCK_FILE)
    }

    /// Drop 0.2's payload rather than migrating it.
    ///
    /// The old format carried no session or timestamp, so a payload written
    /// before the upgrade cannot be validated the way 0.3 requires. Discarding
    /// costs the user one re-copy; importing it would resurrect exactly the
    /// stale state this release exists to eliminate.
    fn remove_legacy_files(&self) {
        for name in LEGACY_FILES {
            let path = self.dir.join(name);
            if path.exists() && fs_remove(&path) {
                log_info!("discarded mcopy 0.2 clipboard file {name}");
            }
        }
    }

    /// Load the current state, dropping sources that no longer exist.
    ///
    /// Validation happens here rather than at paste time so that the Paste verb
    /// and the paste command always agree about whether there is anything to do.
    pub fn load(&self) -> ClipboardState {
        self.load_inner(true)
    }

    fn load_inner(&self, can_clear_under_lock: bool) -> ClipboardState {
        self.load_with_probe(can_clear_under_lock, probe_source)
    }

    fn load_with_probe(
        &self,
        can_clear_under_lock: bool,
        probe: impl Fn(&Path) -> std::io::Result<()>,
    ) -> ClipboardState {
        let Ok(raw) = std::fs::read_to_string(self.payload_path()) else {
            return ClipboardState::Empty;
        };

        // Shell launches may have different working directories. Never
        // reinterpret a saved selection relative to the new process.
        let Some(mut record) = PayloadRecord::parse(&raw).filter(|record| {
            record.items.iter().all(|path| path.is_absolute())
        }) else {
            log_warn!("clipboard payload was unreadable; discarding it");
            self.prune_if_unchanged(&raw, can_clear_under_lock, None);
            return ClipboardState::Empty;
        };

        let total = record.items.len();
        let mut unavailable = HashMap::new();
        record.items.retain(|path| match probe(path) {
            Ok(()) => true,
            Err(error) => {
                let kind = CopyErrorKind::classify(&error);
                if kind == CopyErrorKind::NotFound {
                    return false;
                }
                log_warn!(
                    "keeping unavailable source {}: {error}",
                    path.display()
                );
                unavailable.insert(path.clone(), kind);
                true
            },
        });
        if record.items.len() != total {
            // Drop confirmed deletions from mixed records, too. A later
            // successful consume must not leave a stale menu entry behind.
            self.prune_if_unchanged(&raw, can_clear_under_lock, Some(&record));
        }
        if record.items.is_empty() {
            return ClipboardState::Empty;
        }
        ClipboardState::Copied {
            items: record.items,
            unavailable,
            created: record.created,
            session: record.session,
        }
    }

    /// Replace the state with a fresh copy session.
    pub fn store(&self, items: &[PathBuf]) -> anyhow::Result<ClipboardState> {
        let _lock = self.acquire_state_lock()?;
        self.write_state(items, SessionId::new(), SystemTime::now())
    }

    /// Add to the current session, or start a new one if it has expired.
    ///
    /// Returns the resulting state so callers do not have to re-read it.
    pub fn append(
        &self,
        items: &[PathBuf],
        window: Duration,
    ) -> anyhow::Result<ClipboardState> {
        // Hold the state lock across read -> merge -> write so parallel
        // `mcopy copy --append` invocations from Explorer or Nautilus never
        // overwrite each other's items.
        let arrived = Instant::now();
        let _lock = self.acquire_state_lock()?;
        let current = self.load_inner(false);
        // Count the selection's arrival, excluding time queued behind other
        // writers and time validating their paths on slow filesystems.
        let window = window.saturating_add(arrived.elapsed());

        let (mut merged, session, created) = if current.accepts_append(window) {
            let created = match &current {
                ClipboardState::Copied { created, .. } => *created,
                ClipboardState::Empty => SystemTime::now(),
            };
            (
                current.items().to_vec(),
                current.session().unwrap_or_else(SessionId::new),
                created,
            )
        } else {
            (Vec::new(), SessionId::new(), SystemTime::now())
        };

        // Preserve selection order while dropping duplicates. The list is a
        // user's selection, so it stays small enough that a linear contains
        // check is cheaper than building a hash set.
        for item in items {
            if !merged.contains(item) {
                merged.push(item.clone());
            }
        }

        self.write_state(&merged, session, created)
    }

    fn write_state(
        &self,
        items: &[PathBuf],
        session: SessionId,
        created: SystemTime,
    ) -> anyhow::Result<ClipboardState> {
        let items = items.to_vec();

        if items.is_empty() {
            anyhow::bail!(crate::i18n::t(
                "No valid file paths were found to copy"
            ));
        }

        let record = PayloadRecord {
            items: items.clone(),
            created,
            session,
        };
        let rendered = record.render()?;
        self.write_atomic(&rendered)?;

        log_debug!("stored {} copied item(s)", items.len());
        Ok(ClipboardState::Copied {
            items,
            unavailable: HashMap::new(),
            created,
            session,
        })
    }

    /// Write the payload atomically.
    ///
    /// A crash or a concurrent reader must never observe a half-written list of
    /// paths, because each line becomes a real filesystem operation. Writing to
    /// a process-unique temporary file and renaming makes the swap atomic on
    /// every supported platform.
    fn write_atomic(&self, contents: &str) -> anyhow::Result<()> {
        let final_path = self.payload_path();
        // Create a fresh private file exclusively, even across PID reuse.
        let mut file = tempfile::Builder::new()
            .prefix(PAYLOAD_FILE)
            .tempfile_in(&self.dir)?;
        file.write_all(contents.as_bytes())?;
        file.as_file().sync_all()?;
        let staging_path = file.into_temp_path().keep()?;

        let renamed = replace_file(&staging_path, &final_path);

        if let Err(error) = renamed {
            let _ = std::fs::remove_file(&staging_path);
            anyhow::bail!(crate::tf!(
                "could not commit the clipboard payload: {error}",
                "pano seçimi kaydedilemedi: {error}"
            ));
        }

        Ok(())
    }

    /// Drop the state only after outstanding writes have completed.
    pub fn clear(&self) -> anyhow::Result<()> {
        let _lock = self.acquire_state_lock()?;
        self.clear_unlocked()
    }

    /// Preserve the Paste verb when the selection is temporarily locked.
    pub(super) fn has_payload(&self) -> bool {
        self.payload_path().try_exists().unwrap_or(true)
    }

    fn clear_unlocked(&self) -> anyhow::Result<()> {
        match std::fs::remove_file(self.payload_path()) {
            Ok(()) => log_debug!("cleared the clipboard payload"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
            Err(error) => anyhow::bail!(crate::tf!(
                "could not clear the clipboard selection: {error}",
                "pano seçimi temizlenemedi: {error}"
            )),
        }
        Ok(())
    }

    // An unlocked reader might have observed an obsolete record. Never
    // discard a selection written between that read and acquiring the lock.
    fn prune_if_unchanged(
        &self,
        raw: &str,
        acquire_lock: bool,
        remaining: Option<&PayloadRecord>,
    ) {
        let _lock = if acquire_lock {
            match self.try_lock_state() {
                Ok(Some(lock)) => Some(lock),
                _ => return,
            }
        } else {
            None // append already holds the state lock
        };
        if std::fs::read_to_string(self.payload_path()).as_deref().ok()
            != Some(raw)
        {
            return;
        }
        let result = match remaining {
            Some(record) if !record.items.is_empty() => {
                record.render().and_then(|text| self.write_atomic(&text))
            },
            _ => self.clear_unlocked(),
        };
        if let Err(error) = result {
            log_warn!("{error}");
        }
    }

    /// A paste consumes its snapshot only. A late --append can share the
    /// session id without ever having participated in this copy.
    pub fn consume(&self, pasted: &ClipboardState) -> anyhow::Result<()> {
        let _lock = self.acquire_state_lock()?;
        // Read the stored selection directly. A read error is not an empty
        // selection, and late additions must survive even if now offline.
        let raw = match std::fs::read_to_string(self.payload_path()) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(());
            },
            Err(error) => return Err(error.into()),
        };
        let mut record = PayloadRecord::parse(&raw).ok_or_else(|| {
            anyhow::anyhow!(crate::i18n::t(
                "could not read the clipboard selection"
            ))
        })?;
        if Some(record.session) != pasted.session() {
            log_info!("a newer copy replaced the pasted session; keeping it");
            return Ok(());
        }

        let consumed: std::collections::HashSet<_> =
            pasted.items().iter().collect();
        record.items.retain(|item| !consumed.contains(item));
        if record.items.is_empty() {
            self.clear_unlocked()?;
            log_info!("copy state consumed after a successful paste");
        } else {
            self.write_state(&record.items, record.session, record.created)?;
        }
        Ok(())
    }

    /// Use the same success policy for the command status and clipboard.
    pub fn settle_paste(
        &self,
        pasted: &ClipboardState,
        summary: crate::CopySummary,
    ) -> anyhow::Result<()> {
        summary.ensure_success()?;
        self.consume(pasted)
    }

    fn try_lock_state(&self) -> std::io::Result<Option<PasteLock>> {
        self.try_lock(self.state_lock_path())
    }

    fn acquire_state_lock(&self) -> anyhow::Result<PasteLock> {
        let started = Instant::now();
        loop {
            match self.try_lock_state() {
                Ok(Some(lock)) => return Ok(lock),
                Ok(None) => {},
                Err(e) => return Err(e.into()),
            }
            if started.elapsed() >= STATE_LOCK_TIMEOUT {
                break;
            }
            std::thread::sleep(STATE_LOCK_RETRY_DELAY);
        }
        anyhow::bail!(crate::i18n::t(
            "timed out waiting for another mcopy process to finish updating the clipboard state"
        ))
    }

    /// Take the single-flight paste lock.
    ///
    /// Returns `None` when another paste already holds it. Prevents two
    /// right-click Paste invocations from racing into the same destination.
    pub fn try_lock_paste(&self) -> std::io::Result<Option<PasteLock>> {
        self.try_lock(self.lock_path())
    }

    /// Classic Explorer invokes one process per item. Share one error window
    /// across that selection, independently of any paste in progress.
    pub fn try_lock_copy_notice(&self) -> std::io::Result<Option<PasteLock>> {
        self.try_lock(self.dir.join("copy-notice.lock"))
    }

    // The file stays in place. Unlinking it would let another process lock a
    // different inode while a previous handle is still alive.
    fn try_lock(&self, path: PathBuf) -> std::io::Result<Option<PasteLock>> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        options.mode(0o600);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
        }

        let file = match options.open(path) {
            Ok(file) => file,
            #[cfg(windows)]
            Err(error)
                if error.raw_os_error()
                    == Some(
                        windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION
                            as i32,
                    ) =>
            {
                return Ok(None);
            },
            Err(error) => return Err(error),
        };
        #[cfg(unix)]
        {
            use rustix::fs::{FlockOperation, flock};
            match flock(&file, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => {},
                Err(rustix::io::Errno::WOULDBLOCK) => return Ok(None),
                Err(error) => return Err(error.into()),
            }
        }
        Ok(Some(PasteLock { _file: file }))
    }
}

fn probe_source(path: &Path) -> std::io::Result<()> {
    match path.symlink_metadata() {
        Ok(_) => Ok(()),
        // A missing mapped drive or UNC root is not evidence of deletion.
        #[cfg(windows)]
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && path.is_absolute() =>
        {
            let root =
                path.ancestors().last().expect("absolute path has a root");
            if root.symlink_metadata().is_err() {
                return Err(std::io::ErrorKind::NotConnected.into());
            }
            Err(error)
        },
        Err(error) => Err(error),
    }
}

fn fs_remove(path: &Path) -> bool {
    std::fs::remove_file(path).is_ok()
}

/// Closing this handle releases the lock even when the process exits abruptly.
pub struct PasteLock {
    _file: std::fs::File,
}

#[cfg(windows)]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::iter::once;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let src: Vec<u16> = from.as_os_str().encode_wide().chain(once(0)).collect();
    let dst: Vec<u16> = to.as_os_str().encode_wide().chain(once(0)).collect();
    let started = Instant::now();
    loop {
        // SAFETY: both NUL-terminated buffers live through the call.
        let ok = unsafe {
            MoveFileExW(
                src.as_ptr(),
                dst.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok != 0 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        // A reader may briefly deny deletion of the destination.
        if !matches!(error.raw_os_error(), Some(5 | 32))
            || started.elapsed() >= Duration::from_millis(250)
        {
            return Err(error);
        }
        std::thread::sleep(STATE_LOCK_RETRY_DELAY);
    }
}

#[cfg(not(windows))]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

/// On-disk representation.
///
/// Serialized as JSON so paths containing newlines or spaces on Unix survive
/// losslessly. Also reads the 0.3.1 line-oriented `mcopy-clipboard-v3` format
/// so an in-flight copy survives an upgrade without breaking.
struct PayloadRecord {
    items: Vec<PathBuf>,
    created: SystemTime,
    session: SessionId,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum StoredPath {
    Utf8(String),
    Bytes(Vec<u8>),
}

impl StoredPath {
    fn from_path(path: &Path) -> Self {
        match path.to_str() {
            Some(s) => Self::Utf8(s.to_owned()),
            None => {
                #[cfg(unix)]
                {
                    Self::Bytes(path.as_os_str().as_bytes().to_vec())
                }
                #[cfg(not(unix))]
                {
                    Self::Utf8(path.to_string_lossy().into_owned())
                }
            },
        }
    }

    fn into_path(self) -> PathBuf {
        match self {
            Self::Utf8(s) => PathBuf::from(s),
            Self::Bytes(bytes) => {
                #[cfg(unix)]
                {
                    PathBuf::from(std::ffi::OsString::from_vec(bytes))
                }
                #[cfg(not(unix))]
                {
                    PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
                }
            },
        }
    }
}

#[derive(Serialize, Deserialize)]
struct JsonPayload {
    version: u32,
    session: u64,
    created: u64,
    #[serde(default)]
    created_nanos: u32,
    items: Vec<StoredPath>,
}

impl PayloadRecord {
    const VERSION: u32 = 3;
    const LEGACY_HEADER: &'static str = "mcopy-clipboard-v3";

    fn render(&self) -> anyhow::Result<String> {
        let created =
            self.created.duration_since(UNIX_EPOCH).unwrap_or_default();

        let json = JsonPayload {
            version: Self::VERSION,
            session: self.session.0,
            created: created.as_secs(),
            created_nanos: created.subsec_nanos(),
            items: self
                .items
                .iter()
                .map(|p| StoredPath::from_path(p))
                .collect(),
        };
        Ok(serde_json::to_string(&json)?)
    }

    fn parse(raw: &str) -> Option<Self> {
        if let Ok(json) = serde_json::from_str::<JsonPayload>(raw) {
            if json.version != Self::VERSION {
                return None;
            }
            let items: Vec<PathBuf> =
                json.items.into_iter().map(StoredPath::into_path).collect();
            return Some(Self {
                items,
                created: UNIX_EPOCH
                    .checked_add(Duration::from_secs(json.created))?
                    .checked_add(Duration::from_nanos(
                        json.created_nanos.into(),
                    ))?,
                session: SessionId(json.session),
            });
        }

        Self::parse_legacy_v3(raw)
    }

    fn parse_legacy_v3(raw: &str) -> Option<Self> {
        let mut lines = raw.lines();
        if lines.next()? != Self::LEGACY_HEADER {
            return None;
        }

        let session = lines.next()?.strip_prefix("session=")?.parse().ok()?;
        let created_secs: u64 =
            lines.next()?.strip_prefix("created=")?.parse().ok()?;

        let items: Vec<PathBuf> = lines
            .filter(|line| !line.trim().is_empty())
            .map(PathBuf::from)
            .collect();

        Some(Self {
            items,
            created: UNIX_EPOCH
                .checked_add(Duration::from_secs(created_secs))?,
            session: SessionId(session),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        store: ClipboardStore,
        _dir: tempfile::TempDir,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = ClipboardStore::at(dir.path().join("state"));
        Fixture { store, _dir: dir }
    }

    fn make_file(fixture: &Fixture, name: &str) -> PathBuf {
        let path = fixture._dir.path().join(name);
        std::fs::write(&path, b"contents").expect("write source file");
        path
    }

    #[test]
    fn a_fresh_store_is_empty() {
        let fixture = fixture();
        assert_eq!(fixture.store.load(), ClipboardState::Empty);
        assert!(fixture.store.load().is_empty());
    }

    #[test]
    fn stored_items_round_trip() {
        let fixture = fixture();
        let a = make_file(&fixture, "a.txt");
        let b = make_file(&fixture, "b.txt");

        fixture.store.store(&[a.clone(), b.clone()]).unwrap();

        let loaded = fixture.store.load();
        assert_eq!(loaded.items(), &[a, b]);
    }

    #[test]
    fn storing_nothing_is_an_error_rather_than_an_empty_session() {
        let fixture = fixture();
        assert!(fixture.store.store(&[]).is_err());
        assert_eq!(fixture.store.load(), ClipboardState::Empty);
    }

    #[cfg(windows)]
    #[test]
    fn clear_and_consume_report_locked_payload_and_allow_retry() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        let fixture = fixture();
        let store = &fixture.store;
        let state = store.store(&[make_file(&fixture, "locked")]).unwrap();
        for share_mode in [FILE_SHARE_READ, 0] {
            let guard = OpenOptions::new()
                .read(true)
                .share_mode(share_mode)
                .open(store.payload_path())
                .unwrap();
            assert!(store.clear().is_err());
            assert!(store.consume(&state).is_err());
            assert!(store.has_payload());
            drop(guard);
            assert_eq!(store.load(), state);
        }
        store.consume(&state).unwrap();
        assert!(!store.has_payload());
        store.store(state.items()).unwrap();
        store.clear().unwrap();
        assert!(!store.has_payload());
        store.clear().unwrap();
        store.consume(&state).unwrap();
    }

    #[test]
    fn discarded_payload_cannot_remove_a_newer_copy() {
        let fixture = fixture();
        let store = &fixture.store;
        let stale = "invalid record";
        std::fs::write(store.payload_path(), stale).unwrap();
        let fresh = store.store(&[make_file(&fixture, "new")]).unwrap();
        store.prune_if_unchanged(stale, true, None);
        assert_eq!(store.load(), fresh);
    }

    #[test]
    fn consume_preserves_late_items_without_checking_availability() {
        let fixture = fixture();
        let store = &fixture.store;
        let first = store.store(&[make_file(&fixture, "first")]).unwrap();
        let late = make_file(&fixture, "late");
        store
            .append(std::slice::from_ref(&late), SESSION_WINDOW)
            .unwrap();
        std::fs::remove_file(&late).unwrap();
        store.consume(&first).unwrap();
        std::fs::write(&late, b"back online").unwrap();
        assert_eq!(store.load().items(), &[late]);
    }

    #[test]
    fn consume_clears_the_state() {
        let fixture = fixture();
        let a = make_file(&fixture, "a.txt");
        let state = fixture.store.store(&[a]).unwrap();

        fixture.store.consume(&state).unwrap();
        assert_eq!(fixture.store.load(), ClipboardState::Empty);
    }

    /// A restart must not resurrect a consumed session.
    #[test]
    fn a_consumed_session_stays_gone_across_reloads() {
        let fixture = fixture();
        let a = make_file(&fixture, "a.txt");
        let state = fixture.store.store(&[a]).unwrap();
        fixture.store.consume(&state).unwrap();

        // A second store instance models a fresh process.
        let reopened = ClipboardStore::at(fixture.store.dir.clone());
        assert_eq!(reopened.load(), ClipboardState::Empty);
    }

    /// A copy made while a paste was running represents newer intent and must
    /// survive that paste's completion.
    #[test]
    fn consume_keeps_a_newer_session() {
        let fixture = fixture();
        let a = make_file(&fixture, "a.txt");
        let b = make_file(&fixture, "b.txt");

        let old = fixture.store.store(&[a]).unwrap();
        let new = fixture.store.store(std::slice::from_ref(&b)).unwrap();
        assert_ne!(old.session(), new.session());

        fixture.store.consume(&old).unwrap();

        assert_eq!(fixture.store.load().items(), &[b]);
    }

    #[test]
    fn load_drops_sources_that_no_longer_exist() {
        let fixture = fixture();
        let kept = make_file(&fixture, "kept.txt");
        let removed = make_file(&fixture, "removed.txt");

        fixture
            .store
            .store(&[kept.clone(), removed.clone()])
            .unwrap();
        std::fs::remove_file(&removed).unwrap();

        assert_eq!(fixture.store.load().items(), &[kept]);
    }

    #[test]
    fn access_denied_is_retryable_even_when_it_is_the_only_source() {
        let fixture = fixture();
        let path = make_file(&fixture, "private");
        let state = fixture.store.store(std::slice::from_ref(&path)).unwrap();
        let denied = fixture.store.load_with_probe(true, |_| {
            Err(std::io::ErrorKind::PermissionDenied.into())
        });
        assert_eq!(denied.items(), state.items());
        assert_eq!(
            denied.source_error(&path),
            Some(CopyErrorKind::PermissionDenied)
        );
        assert_eq!(fixture.store.load(), state);
    }

    #[test]
    fn disconnected_share_survives_pruning_and_recovers_in_the_same_session() {
        let fixture = fixture();
        let online = make_file(&fixture, "online");
        let offline = make_file(&fixture, "remote");
        let deleted = make_file(&fixture, "gone");
        let state = fixture
            .store
            .store(&[online.clone(), offline.clone(), deleted.clone()])
            .unwrap();
        std::fs::remove_file(&deleted).unwrap();
        let probed = fixture.store.load_with_probe(true, |path| {
            if path == offline {
                #[cfg(windows)]
                return Err(std::io::Error::from_raw_os_error(53));
                #[cfg(not(windows))]
                return Err(std::io::ErrorKind::NetworkUnreachable.into());
            }
            probe_source(path)
        });
        assert_eq!(
            probed.source_error(&offline),
            Some(CopyErrorKind::Unavailable)
        );
        assert_eq!(probed.items(), &[online.clone(), offline.clone()]);
        std::fs::write(&deleted, b"different file").unwrap();
        let recovered = fixture.store.load();
        assert_eq!(recovered.session(), state.session());
        assert_eq!(recovered.items(), &[online, offline.clone()]);
        assert_eq!(recovered.source_error(&offline), None);
    }

    #[test]
    fn load_becomes_empty_when_every_source_is_gone() {
        let fixture = fixture();
        let only = make_file(&fixture, "only.txt");
        fixture.store.store(std::slice::from_ref(&only)).unwrap();
        std::fs::remove_file(&only).unwrap();

        assert_eq!(fixture.store.load(), ClipboardState::Empty);
        // The stale payload is removed so the Paste verb does not linger.
        assert!(!fixture.store.payload_path().exists());
    }

    #[test]
    fn a_corrupt_payload_is_discarded_rather_than_trusted() {
        let fixture = fixture();
        std::fs::write(fixture.store.payload_path(), "garbage\nlines\n")
            .unwrap();

        assert_eq!(fixture.store.load(), ClipboardState::Empty);
        assert!(!fixture.store.payload_path().exists());
    }

    #[test]
    fn invalid_selection_is_rejected_before_any_filesystem_probe() {
        let fixture = fixture();
        for raw in [
            r#"{"version":3,"session":1,"created":0,"items":["relative.txt"]}"#,
            "mcopy-clipboard-v3\nsession=1\ncreated=18446744073709551615\nrelative.txt\n",
        ] {
            std::fs::write(fixture.store.payload_path(), raw).unwrap();
            let result = fixture
                .store
                .load_with_probe(true, |_| panic!("unexpected probe"));
            assert!(result.is_empty());
            assert!(!fixture.store.payload_path().exists());
        }
    }

    #[test]
    fn saving_a_selection_leaves_preexisting_staging_names_alone() {
        let fixture = fixture();
        let old = fixture
            .store
            .dir
            .join(format!("{PAYLOAD_FILE}.{}", std::process::id()));
        std::fs::write(&old, "unrelated").unwrap();
        let fresh = fixture.store.store(&[make_file(&fixture, "new")]).unwrap();
        assert_eq!(std::fs::read(&old).unwrap(), b"unrelated");
        assert_eq!(fixture.store.load(), fresh);
    }

    #[test]
    fn append_extends_a_live_session() {
        let fixture = fixture();
        let a = make_file(&fixture, "a.txt");
        let b = make_file(&fixture, "b.txt");

        let first = fixture
            .store
            .append(std::slice::from_ref(&a), SESSION_WINDOW)
            .unwrap();
        let second = fixture
            .store
            .append(std::slice::from_ref(&b), SESSION_WINDOW)
            .unwrap();

        assert_eq!(second.items(), &[a, b]);
        assert_eq!(first.session(), second.session());
    }

    #[test]
    fn append_starts_a_new_session_once_the_window_closes() {
        let fixture = fixture();
        let a = make_file(&fixture, "a.txt");
        let b = make_file(&fixture, "b.txt");

        let first = fixture.store.append(&[a], SESSION_WINDOW).unwrap();
        // A zero-length window makes any prior session expired.
        let second = fixture
            .store
            .append(std::slice::from_ref(&b), Duration::from_secs(0))
            .unwrap();

        assert_eq!(second.items(), &[b]);
        assert_ne!(first.session(), second.session());
    }

    #[test]
    fn append_does_not_duplicate_an_item() {
        let fixture = fixture();
        let a = make_file(&fixture, "a.txt");

        fixture
            .store
            .append(std::slice::from_ref(&a), SESSION_WINDOW)
            .unwrap();
        let state = fixture
            .store
            .append(std::slice::from_ref(&a), SESSION_WINDOW)
            .unwrap();

        assert_eq!(state.items(), &[a]);
    }

    /// 0.2 computed the session window as `now - then` on `u64` seconds, which
    /// underflows when the clock steps backwards.
    #[test]
    fn a_future_timestamp_closes_the_session_instead_of_underflowing() {
        let state = ClipboardState::Copied {
            items: vec![PathBuf::from("/tmp/x")],
            unavailable: HashMap::new(),
            created: SystemTime::now() + Duration::from_secs(3600),
            session: SessionId::new(),
        };

        assert!(!state.accepts_append(SESSION_WINDOW));
    }

    #[test]
    fn an_empty_state_never_accepts_an_append() {
        assert!(!ClipboardState::Empty.accepts_append(SESSION_WINDOW));
    }

    #[test]
    fn paste_lock_survives_age_and_releases_on_process_exit() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};

        // Run only this test in a child process. Closing stdin asks it to
        // finish normally, killing it exercises OS cleanup without Drop.
        const CHILD_DIR: &str = "MCOPY_TEST_LOCK_CHILD_DIR";
        if let Some(root) = std::env::var_os(CHILD_DIR) {
            let store = ClipboardStore::at(root.into());
            let lock = store.try_lock_paste().unwrap().unwrap();
            lock._file
                .set_modified(SystemTime::now() - Duration::from_secs(3700))
                .unwrap();
            println!("lock-ready");
            std::io::stdin().read_line(&mut String::new()).unwrap();
            return;
        }

        let fixture = fixture();
        for abrupt in [false, true] {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "clipboard::state::tests::paste_lock_survives_age_and_releases_on_process_exit", "--nocapture"])
                .env(CHILD_DIR, &fixture.store.dir)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn().unwrap();
            let mut output = BufReader::new(child.stdout.take().unwrap());
            let mut line = String::new();
            while !line.contains("lock-ready") {
                line.clear();
                assert_ne!(
                    output.read_line(&mut line).unwrap(),
                    0,
                    "child failed to acquire the lock"
                );
            }
            for _ in 0..2 {
                assert!(fixture.store.try_lock_paste().unwrap().is_none());
            }
            let _notice =
                fixture.store.try_lock_copy_notice().unwrap().unwrap();
            let _state = fixture.store.acquire_state_lock().unwrap();
            if abrupt {
                child.kill().unwrap();
            }
            let status = child.wait().unwrap();
            assert_eq!(status.success(), !abrupt);
            let _next = fixture.store.try_lock_paste().unwrap().unwrap();
            assert!(fixture.store.try_lock_paste().unwrap().is_none());
        }
    }

    #[test]
    fn lock_io_errors_are_not_contention() {
        let fixture = fixture();
        std::fs::create_dir(fixture.store.lock_path()).unwrap();
        assert!(fixture.store.try_lock_paste().is_err());
    }

    #[test]
    fn the_paste_lock_admits_one_holder() {
        let fixture = fixture();

        let first = fixture.store.try_lock_paste().unwrap();
        assert!(first.is_some(), "the first paste should acquire the lock");
        assert!(
            fixture.store.try_lock_paste().unwrap().is_none(),
            "a concurrent paste must be rejected"
        );

        drop(first);
        assert!(
            fixture.store.try_lock_paste().unwrap().is_some(),
            "the lock must be released when the guard drops"
        );
    }

    #[test]
    fn the_paste_lock_is_released_on_unwind() {
        let fixture = fixture();
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _guard = fixture.store.try_lock_paste().unwrap().unwrap();
                panic!("simulated failure during paste");
            }));

        assert!(result.is_err());
        assert!(
            fixture.store.try_lock_paste().unwrap().is_some(),
            "a panicking paste must not wedge the lock forever"
        );
    }

    #[test]
    fn legacy_files_are_discarded_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("state");
        std::fs::create_dir_all(&root).unwrap();
        for name in LEGACY_FILES {
            std::fs::write(root.join(name), "/some/old/path\n").unwrap();
        }

        let store = ClipboardStore::at(root.clone());

        for name in LEGACY_FILES {
            assert!(
                !root.join(name).exists(),
                "{name} from 0.2 should not survive the upgrade"
            );
        }
        assert_eq!(store.load(), ClipboardState::Empty);
    }

    #[test]
    fn writing_leaves_no_staging_file_behind() {
        let fixture = fixture();
        let a = make_file(&fixture, "a.txt");
        fixture.store.store(&[a]).unwrap();

        let staging: Vec<_> = std::fs::read_dir(&fixture.store.dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| {
                name.starts_with(PAYLOAD_FILE) && name != PAYLOAD_FILE
            })
            .collect();

        assert!(
            staging.is_empty(),
            "temporary payload files leaked: {staging:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_survive_storage_before_existence_checks() {
        let fixture = fixture();
        let items = vec![
            PathBuf::from(r"\\server\share\dir"),
            PathBuf::from(r"\\?\UNC\server\share\dir"),
            PathBuf::from(r"C:\"),
            PathBuf::from(r"\\?\C:\"),
            PathBuf::from(format!(
                r"\\?\C:\{}file.txt",
                r"long name\".repeat(40)
            )),
        ];
        fixture.store.store(&items).unwrap();
        // Read the actual on-disk record without probing a fictional server.
        let raw =
            std::fs::read_to_string(fixture.store.payload_path()).unwrap();
        let record = PayloadRecord::parse(&raw).unwrap();
        assert_eq!(record.items, items);
        assert!(record.items.iter().all(|path| path.is_absolute()));
    }

    #[cfg(windows)]
    #[test]
    fn local_verbatim_path_survives_load() {
        let fixture = fixture();
        let source = make_file(&fixture, "source.txt").canonicalize().unwrap();
        fixture.store.store(std::slice::from_ref(&source)).unwrap();
        assert_eq!(fixture.store.load().items(), &[source]);
    }

    #[test]
    fn payload_records_round_trip_through_the_file_format() {
        let record = PayloadRecord {
            items: vec![PathBuf::from("/tmp/a b"), PathBuf::from("/tmp/c")],
            created: UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            session: SessionId(42),
        };

        let rendered = record.render().expect("renders");
        let parsed = PayloadRecord::parse(&rendered).expect("parses");
        assert_eq!(parsed.items, record.items);
        assert_eq!(parsed.created, record.created);
        assert_eq!(parsed.session, record.session);
    }

    #[test]
    fn payload_round_trips_a_filename_containing_a_newline() {
        let record = PayloadRecord {
            items: vec![PathBuf::from("/tmp/line1\nline2.txt")],
            created: UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            session: SessionId(7),
        };

        let rendered = record.render().expect("renders");
        let parsed = PayloadRecord::parse(&rendered).expect("parses");
        assert_eq!(parsed.items, record.items);
    }

    #[test]
    fn legacy_line_v3_payload_is_still_accepted() {
        let legacy =
            "mcopy-clipboard-v3\nsession=42\ncreated=1700000000\n/tmp/a b\n";
        let parsed = PayloadRecord::parse(legacy).expect("parses legacy v3");
        assert_eq!(parsed.items, vec![PathBuf::from("/tmp/a b")]);
        assert_eq!(parsed.session, SessionId(42));
    }

    #[test]
    fn a_payload_from_an_unknown_version_is_rejected() {
        assert!(PayloadRecord::parse("mcopy-clipboard-v2\n/tmp/a\n").is_none());
        assert!(
            PayloadRecord::parse(
                r#"{"version":2,"session":1,"created":0,"items":[]}"#
            )
            .is_none()
        );
        assert!(PayloadRecord::parse("").is_none());
    }

    #[test]
    fn append_waits_for_a_slow_writer_without_splitting_the_selection() {
        let fixture = fixture();
        let store = &fixture.store;
        let a = make_file(&fixture, "first.txt");
        let b = make_file(&fixture, "second.txt");
        store.store(std::slice::from_ref(&a)).unwrap();
        let lock = store.acquire_state_lock().unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(1250));
                drop(lock);
            });
            let state = store
                .append(std::slice::from_ref(&b), Duration::from_secs(1))
                .unwrap();
            assert_eq!(state.items(), &[a, b]);
        });
    }

    #[test]
    fn concurrent_appends_do_not_drop_items() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store_dir = dir.path().join("state");
        let mut files = Vec::new();
        for i in 0..8 {
            let p = dir.path().join(format!("f{i}.txt"));
            std::fs::write(&p, b"x").unwrap();
            files.push(p);
        }

        let handles: Vec<_> = files
            .iter()
            .cloned()
            .map(|file| {
                let store_dir = store_dir.clone();
                std::thread::spawn(move || {
                    let store = ClipboardStore::at(store_dir);
                    store.append(&[file], SESSION_WINDOW).unwrap();
                })
            })
            .collect();

        for handle in handles {
            handle.join().expect("worker panicked");
        }

        let loaded = ClipboardStore::at(store_dir).load();
        assert_eq!(loaded.items().len(), 8);
    }
}
