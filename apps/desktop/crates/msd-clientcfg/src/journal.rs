//! Journal of assistant entries this app added, so Undo and the uninstaller touch only those.
//! Stored as JSON in `DATA_ROOT\backups\clients\journal.json` next to the backups, so the
//! bridge (`--unregister-assistants`) can read it without the catalog database.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::CfgError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalEntry {
    /// `claude-code`, `codex`, `cursor`, `vscode`, `claude-desktop`.
    pub client: String,
    /// `file` (we edited a config file) or `cli` (the vendor CLI added the entry).
    pub method: String,
    /// Config file we edited, or the CLI we ran.
    pub path: String,
    /// sha256 of the file right after our write (`file` only).
    #[serde(default)]
    pub written_sha256: Option<String>,
    /// Backup of the file before our write, if it existed.
    #[serde(default)]
    pub backup: Option<String>,
    /// True when the file did not exist before our write.
    #[serde(default)]
    pub created: bool,
    /// Bridge path written into the entry (startup repair checks it still exists).
    #[serde(default)]
    pub bridge: String,
    pub at_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    pub entries: Vec<JournalEntry>,
}

pub fn clients_dir(data_root: &Path) -> PathBuf {
    msd_types::paths::backups_dir(data_root).join("clients")
}

pub fn journal_path(data_root: &Path) -> PathBuf {
    clients_dir(data_root).join("journal.json")
}

impl Journal {
    pub fn load(data_root: &Path) -> Journal {
        fs::read(journal_path(data_root))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, data_root: &Path) -> Result<(), CfgError> {
        let path = journal_path(data_root);
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| CfgError::Io(e.to_string()))?;
        let expected = fs::read(&path).ok().map(|b| crate::fileio::sha256_hex(&b));
        crate::fileio::replace_atomically(&path, &bytes, expected.as_deref(), Default::default())
    }

    /// Adds or replaces the entry for the same client and path.
    pub fn record(&mut self, entry: JournalEntry) {
        self.entries
            .retain(|e| !(e.client == entry.client && e.path == entry.path));
        self.entries.push(entry);
    }

    pub fn for_client(&self, client: &str) -> Vec<JournalEntry> {
        self.entries
            .iter()
            .filter(|e| e.client == client)
            .cloned()
            .collect()
    }

    pub fn remove(&mut self, client: &str, path: &str) {
        self.entries
            .retain(|e| !(e.client == client && e.path == path));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_replace_and_persist() {
        let root = crate::testutil::scratch("journal");
        let mut journal = Journal::load(&root);
        assert!(journal.entries.is_empty());
        let entry = |at| JournalEntry {
            client: "cursor".into(),
            method: "file".into(),
            path: "C:/x/mcp.json".into(),
            written_sha256: Some("ab".into()),
            backup: None,
            created: true,
            bridge: "C:/b.exe".into(),
            at_ms: at,
        };
        journal.record(entry(1));
        journal.record(entry(2));
        assert_eq!(journal.entries.len(), 1);
        journal.save(&root).unwrap();
        let loaded = Journal::load(&root);
        assert_eq!(loaded.for_client("cursor")[0].at_ms, 2);
        let mut loaded = loaded;
        loaded.remove("cursor", "C:/x/mcp.json");
        assert!(loaded.entries.is_empty());
        let _ = fs::remove_dir_all(root);
    }
}
