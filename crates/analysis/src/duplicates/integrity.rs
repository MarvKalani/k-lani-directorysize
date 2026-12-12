//! Manual integrity checks for a shared file. Only explicit observations are
//! recorded. Identical bytes today cannot rule out an edit followed by a revert.
use super::{
    hardlinks::{digest, hex},
    Progress,
};
use dirsize_core::{
    snapshot::{file_info, FileInfo},
    ActionKind, ActionLog, ActionLogEntry,
};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

fn nanos(time: SystemTime) -> u128 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

fn birth(path: &Path) -> u128 {
    std::fs::symlink_metadata(path)
        .and_then(|m| m.created())
        .map_or(0, nanos)
}

#[derive(Debug)]
pub(super) struct Record(ActionLogEntry);

impl Record {
    pub(super) fn new(source: &Path, copy: Option<&Path>, info: &FileInfo, hash: [u8; 64]) -> Self {
        let kind = if copy.is_some() {
            ActionKind::Hardlink
        } else {
            ActionKind::LinkReference
        };
        let mut entry = ActionLogEntry::now(
            kind,
            info.stamp.len,
            1,
            source.to_owned(),
            copy.map(Path::to_owned),
        );
        entry.link_proof = Some(format!(
            "hl1:{}:{}:{}:{}",
            info.stamp.link_key(),
            birth(source),
            nanos(info.stamp.modified),
            hex(&hash)
        ));
        Self(entry)
    }
    pub(super) fn save(&self) -> io::Result<()> {
        if ActionLog::is_persistent() && ActionLog::default_path().is_none() {
            return Err(io::Error::other("No action log location"));
        }
        ActionLog::append(&self.0).map_err(io::Error::other)
    }
}

struct Baseline {
    digest: String,
    modified: u128,
    birth: u128,
    date: String,
    at_link: bool,
    mismatch: Option<String>,
}

#[derive(Default)]
pub struct History {
    files: HashMap<String, Baseline>,
    names: HashMap<PathBuf, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Unknown,
    Unchecked,
    Equal,
    Changed,
    Restored,
    Replaced,
    Unreadable,
}

#[derive(Clone, Debug)]
pub struct Check {
    pub status: Status,
    pub reference: Option<String>,
    pub at_link: bool,
    pub first_difference: Option<String>,
    pub modified_time_differs: bool,
    pub warning: Option<String>,
}

impl Check {
    pub fn label(&self, de: bool) -> &'static str {
        if self.status == Status::Unchecked && self.first_difference.is_some() {
            return if de {
                "Frühere Abweichung · neu prüfen"
            } else {
                "Earlier mismatch · recheck"
            };
        }
        match (self.status, de) {
            (Status::Unknown, true) => "Keine Referenz",
            (Status::Unknown, false) => "No reference",
            (Status::Unchecked, true) => "Noch nicht geprüft",
            (Status::Unchecked, false) => "Not checked",
            (Status::Equal, true) => "Inhalt stimmt überein",
            (Status::Equal, false) => "Content matches",
            (Status::Changed, true) => "Inhalt verändert",
            (Status::Changed, false) => "Content changed",
            (Status::Restored, true) => "Jetzt gleich · früher verändert",
            (Status::Restored, false) => "Matches now · changed before",
            (Status::Replaced, true) => "Pfad oder Datei ausgetauscht",
            (Status::Replaced, false) => "Path or file replaced",
            (Status::Unreadable, true) => "Prüfung fehlgeschlagen",
            (Status::Unreadable, false) => "Check failed",
        }
    }
    pub fn alert(&self) -> bool {
        self.first_difference.is_some()
            || matches!(
                self.status,
                Status::Changed | Status::Replaced | Status::Unreadable | Status::Restored
            )
    }
    pub fn error(message: String) -> Self {
        Self {
            status: Status::Unreadable,
            reference: None,
            at_link: false,
            first_difference: None,
            modified_time_differs: false,
            warning: Some(message),
        }
    }
}

impl History {
    pub fn load() -> Self {
        let records = ActionLog::read_recent_matching(usize::MAX, |e| {
            matches!(
                e.kind,
                ActionKind::Hardlink | ActionKind::LinkReference | ActionKind::LinkChanged
            ) && e.link_proof.is_some()
        });
        let mut history = Self::default();
        for entry in records.into_iter().rev() {
            history.observe(&entry);
        }
        history
    }

    fn observe(&mut self, entry: &ActionLogEntry) {
        let Some(text) = entry.link_proof.as_deref() else {
            return;
        };
        let fields: Vec<_> = text.split(':').collect();
        let ["hl1", key, created, modified, hash] = fields.as_slice() else {
            return;
        };
        let (Ok(created), Ok(modified)) = (created.parse::<u128>(), modified.parse::<u128>())
        else {
            return;
        };
        if key.len() != 32
            || hash.len() != 128
            || !key
                .bytes()
                .chain(hash.bytes())
                .all(|b| b.is_ascii_hexdigit())
        {
            return;
        }
        let key = key.to_string();
        if entry.kind != ActionKind::LinkChanged {
            self.names.insert(entry.source.clone(), key.clone());
            if let Some(path) = &entry.destination {
                self.names.insert(path.clone(), key.clone());
            }
        }
        // Never silently rebase a reference when another name is linked later.
        if let Some(old) = self.files.get_mut(&key) {
            if old.birth == created {
                if old.digest != *hash && old.mismatch.is_none() {
                    old.mismatch = Some(entry.timestamp.clone());
                }
                return;
            }
        }
        if entry.kind != ActionKind::LinkChanged {
            self.files.insert(
                key,
                Baseline {
                    digest: hash.to_string(),
                    modified,
                    birth: created,
                    date: entry.timestamp.clone(),
                    at_link: entry.kind == ActionKind::Hardlink,
                    mismatch: None,
                },
            );
        }
    }

    pub fn status(&self, path: &Path, info: &FileInfo) -> Check {
        let key = info.stamp.link_key();
        let baseline = self.files.get(&key);
        let status = if let Some(b) = baseline {
            let time = birth(path);
            if (b.birth != 0 && b.birth != time)
                || (time == 0 && self.names.get(path) != Some(&key))
            {
                if self.names.contains_key(path) {
                    Status::Replaced
                } else {
                    Status::Unknown
                }
            } else {
                Status::Unchecked
            }
        } else if self.names.contains_key(path) {
            Status::Replaced
        } else {
            Status::Unknown
        };
        let known = baseline.filter(|_| status == Status::Unchecked);
        Check {
            status,
            reference: known.map(|b| b.date.clone()),
            at_link: known.is_some_and(|b| b.at_link),
            first_difference: known.and_then(|b| b.mismatch.clone()),
            modified_time_differs: known.is_some_and(|b| b.modified != nanos(info.stamp.modified)),
            warning: None,
        }
    }

    pub(super) fn reference_digest(&self, path: &Path, info: &FileInfo) -> io::Result<String> {
        if self.status(path, info).status != Status::Unchecked {
            return Err(io::Error::other(
                "Keine passende Referenz / No matching reference",
            ));
        }
        Ok(self.files[&info.stamp.link_key()].digest.clone())
    }

    pub fn check(
        &mut self,
        path: &Path,
        expected: &FileInfo,
        progress: &Progress,
    ) -> io::Result<Check> {
        let path = std::path::absolute(path)?;
        let before = file_info(&path)?;
        let mut check = self.status(&path, &before);
        if !before.stamp.same_object(&expected.stamp) || before.stamp.link || before.stamp.dir {
            check.status = Status::Replaced;
            return Ok(check);
        }
        if check.status != Status::Unchecked {
            return Ok(check);
        }
        let hash = digest(&path, progress)?;
        if file_info(&path)? != before {
            return Err(super::hardlinks::changed());
        }
        let reference = &self.files[&before.stamp.link_key()];
        check.status = if reference.digest != hex(&hash) {
            if check.first_difference.is_none() {
                let mut record = Record::new(&path, None, &before, hash);
                record.0.kind = ActionKind::LinkChanged;
                match record.save() {
                    Ok(()) => {
                        check.first_difference = Some(record.0.timestamp.clone());
                        self.observe(&record.0);
                    }
                    Err(e) => check.warning = Some(format!("Protokoll / Log: {e}")),
                }
            }
            Status::Changed
        } else if check.first_difference.is_some() {
            Status::Restored
        } else {
            Status::Equal
        };
        Ok(check)
    }

    /// Explicit opt-in for files that already had links before the first record.
    pub fn remember(
        &mut self,
        path: &Path,
        expected: &FileInfo,
        progress: &Progress,
    ) -> io::Result<Check> {
        let path = std::path::absolute(path)?;
        let before = file_info(&path)?;
        if before.links < 2 || before.stamp.link || before.stamp.dir || &before != expected {
            return Err(super::hardlinks::changed());
        }
        if self.status(&path, &before).status == Status::Unchecked {
            return Err(io::Error::other(
                "Referenz vorhanden / Reference already exists",
            ));
        }
        let hash = digest(&path, progress)?;
        if file_info(&path)? != before {
            return Err(super::hardlinks::changed());
        }
        let record = Record::new(&path, None, &before, hash);
        record.save()?;
        self.observe(&record.0);
        Ok(self.status(&path, &before))
    }
}
