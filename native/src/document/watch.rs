//! Version guards for polling an open file without borrowing its editor.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Modified,
    Missing,
}

pub(super) fn change_hint(
    path: &Path,
    expected: Option<&FileFingerprint>,
    awaiting_review: bool,
) -> Result<Option<Change>, String> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((awaiting_review || expected.is_some()).then_some(Change::Missing));
        }
        Err(error) => return Err(format!("无法检查 {}：{error}", path.display())),
    };
    let changed = awaiting_review
        || expected.is_none_or(|saved| {
            metadata.len() != saved.length || metadata.modified().ok() != saved.modified
        });
    Ok(changed.then_some(Change::Modified))
}

pub(crate) struct FileCheck {
    path: PathBuf,
    token: SnapshotToken,
    encoding: Option<TextEncoding>,
    fingerprint: Option<Arc<FileFingerprint>>,
    dirty: bool,
    awaiting_review: bool,
}

pub(crate) enum Observed {
    Unchanged,
    Conflict(Change),
    Reload(Result<Box<Document>, String>),
    Error(String),
}

/// Results can outlive a tab, a Save As, or edits in the same document.
pub(crate) struct Review {
    pub check: FileCheck,
    pub observed: Observed,
}

impl FileCheck {
    pub fn capture(document: &Document) -> Option<Self> {
        Some(Self {
            path: document.path.clone()?,
            token: document.snapshot_token(),
            encoding: document.encoding_override().cloned(),
            fingerprint: document.file_fingerprint.clone(),
            dirty: document.dirty,
            awaiting_review: document.awaiting_review(),
        })
    }

    pub fn id(&self) -> u64 {
        self.token.document_id()
    }

    pub fn inspect(self) -> Review {
        let observed = match change_hint(
            &self.path,
            self.fingerprint.as_deref(),
            self.awaiting_review,
        ) {
            Ok(None) => Observed::Unchanged,
            Ok(Some(change)) if self.dirty || self.awaiting_review || change == Change::Missing => {
                Observed::Conflict(change)
            }
            Ok(Some(_)) => Observed::Reload(
                Document::read_replacement(&self.path, self.encoding.as_ref()).map(Box::new),
            ),
            Err(e) => Observed::Error(e),
        };
        Review {
            check: self,
            observed,
        }
    }
}

impl Review {
    /// A save to the same path can replace the baseline without changing
    /// the revision. A concurrent edit, in contrast, keeps the baseline but
    /// must turn a pending clean reload into a conflict.
    pub fn reconcile(self, document: &Document) -> Option<Observed> {
        let check = &self.check;
        if check.id() != document.id()
            || document.path.as_ref() != Some(&check.path)
            || !document.has_baseline(&check.fingerprint)
        {
            return None;
        }
        if check.token != document.snapshot_token() || check.dirty != document.dirty {
            return match self.observed {
                Observed::Conflict(change) if document.dirty => Some(Observed::Conflict(change)),
                Observed::Reload(_) if document.dirty => Some(Observed::Conflict(Change::Modified)),
                _ => None,
            };
        }
        Some(self.observed)
    }
}
