//! Durable user preferences and optional path-free transfer history. These
//! files are independent of the clipboard, waiting tickets and recovery plan.
use crate::i18n::Language;
#[cfg(not(mcopy_store))]
use anyhow::Context;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io,
    path::PathBuf,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const SETTINGS: &str = "settings.json";
const HISTORY: &str = "history.json";
const MAX_AGE: u64 = 30 * 86400;
const MAX_ENTRIES: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    version: u32,
    pub language: Language,
    pub limit: u32,
    // None keeps the original behavior: verify direct copies, ask on paste.
    pub verify: Option<bool>,
    pub history: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: 1,
            language: Language::Auto,
            limit: 0,
            verify: None,
            history: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum Operation {
    Copy,
    Paste,
    Recovery,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Record {
    pub timestamp: u64,
    pub operation: Operation,
    pub elapsed_ms: u64,
    pub succeeded: bool,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub struct Profile(PathBuf);

impl Profile {
    pub fn current() -> Result<Self> {
        // An explicit private directory is useful for portable profiles and
        // subprocess tests. Never resolve a relative path against a selection.
        if let Some(dir) = std::env::var_os("MCOPY_PROFILE_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            return Ok(Self(dir));
        }
        #[cfg(mcopy_store)]
        let dir = crate::platform::store::data_dir();
        #[cfg(not(mcopy_store))]
        let dir = dirs::data_local_dir()
            .context(crate::i18n::t("Cannot locate private app data"))?
            .join("mcopy");
        Ok(Self(dir))
    }

    pub fn load(&self) -> Settings {
        let Some(mut settings) = fs::read(self.0.join(SETTINGS))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Settings>(&bytes).ok())
            .filter(|v| v.version <= 1)
        else {
            return Settings::default();
        };
        settings.version = 1;
        settings
    }

    fn lock(&self) -> Result<File> {
        let mut dir = fs::DirBuilder::new();
        dir.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir.mode(0o700);
        }
        dir.create(&self.0)?;
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.0.join("profile.lock"))?;
        file.lock()?;
        Ok(file)
    }

    fn write(&self, name: &str, value: &impl Serialize) -> Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(&self.0)?;
        serde_json::to_writer(&mut file, value)?;
        file.as_file().sync_all()?;
        file.persist(self.0.join(name))?;
        Ok(())
    }

    pub fn update(&self, edit: impl FnOnce(&mut Settings)) -> Result<Settings> {
        let _lock = self.lock()?;
        let mut settings = self.load();
        edit(&mut settings);
        self.write(SETTINGS, &settings)?;
        Ok(settings)
    }

    pub fn clear_history(&self) -> Result<()> {
        let _lock = self.lock()?;
        match fs::remove_file(self.0.join(HISTORY)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => Ok(result?),
        }
    }

    pub fn history(&self) -> Result<Vec<Record>> {
        self.records(None, None)
    }

    fn records(
        &self,
        record: Option<Record>,
        requested: Option<bool>,
    ) -> Result<Vec<Record>> {
        let _lock = self.lock()?;
        // Turning history off during an active job also stops that job's
        // entry, unless it explicitly requested a one-time override.
        if record.is_some() && !requested.unwrap_or_else(|| self.load().history)
        {
            return Ok(vec![]);
        }
        let mut entries: Vec<Record> = match fs::read(self.0.join(HISTORY)) {
            Ok(raw) => serde_json::from_slice(&raw)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        let old_len = entries.len();
        let current = now();
        entries.retain(|r| {
            r.timestamp <= current && current - r.timestamp < MAX_AGE
        });
        let adding = record.is_some();
        if let Some(record) = record {
            entries.insert(0, record);
        }
        entries.truncate(MAX_ENTRIES);
        if adding || old_len != entries.len() {
            self.write(HISTORY, &entries)?;
        }
        Ok(entries)
    }

    /// History failures must never change the result of a file operation.
    pub fn record(
        &self,
        requested: Option<bool>,
        operation: Operation,
        start: Instant,
        succeeded: bool,
    ) {
        let record = Record {
            timestamp: now(),
            operation,
            elapsed_ms: start.elapsed().as_millis() as u64,
            succeeded,
        };
        if let Err(error) = self.records(Some(record), requested) {
            crate::log_warn!("could not save transfer history: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_missing_unknown_and_damaged_settings_are_safe() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = Profile(temp.path().to_owned());
        let file = temp.path().join(SETTINGS);
        assert_eq!(profile.load(), Settings::default());
        fs::write(&file, r#"{"version":0,"language":"tr","old":1}"#)?;
        assert_eq!(
            profile.load(),
            Settings {
                language: Language::Tr,
                ..Settings::default()
            }
        );
        for content in
            ["{", r#"{"version":99,"history":true}"#, r#"{"limit":-1}"#]
        {
            fs::write(&file, content)?;
            assert_eq!(profile.load(), Settings::default());
        }
        Ok(())
    }

    #[test]
    fn history_opt_in_retention_and_clear_leave_work_untouched() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = Profile(temp.path().to_owned());
        let store =
            crate::clipboard::ClipboardStore::at(temp.path().to_owned());
        let active = store.try_lock_paste()?.unwrap();
        let mut waiting = store.enqueue()?;
        let source = temp.path().join("private-name");
        fs::write(&source, "keep")?;
        let saved = store.store(std::slice::from_ref(&source))?;
        let record =
            || profile.record(None, Operation::Paste, Instant::now(), true);
        record();
        assert!(!temp.path().join(HISTORY).exists());
        profile.update(|s| s.history = true)?;
        let expired = Record {
            timestamp: now() - MAX_AGE,
            operation: Operation::Copy,
            elapsed_ms: 0,
            succeeded: false,
        };
        profile.write(HISTORY, &[expired])?;
        record();
        profile.update(|s| s.history = false)?;
        record();
        assert_eq!(profile.history()?.len(), 1);
        assert!(
            !fs::read_to_string(temp.path().join(HISTORY))?
                .contains("private-name")
        );
        profile.clear_history()?;
        assert!(profile.history()?.is_empty());
        assert_eq!(store.load(), saved);
        assert_eq!(fs::read(source)?, b"keep");
        assert!(waiting.poll(None)?.is_err());
        drop(active);
        assert!(waiting.poll(None)?.is_ok());
        Ok(())
    }
}
