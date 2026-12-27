//! Version guards for polling an open file without borrowing its editor.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Modified,
    Missing,
}

mod content;

pub(super) use content::BLOCK_BYTES;
use content::Comparison;
pub(crate) use content::ContentChecks;

fn metadata(path: &Path) -> Result<Option<fs::Metadata>, String> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("无法检查 {}：{error}", path.display())),
    }
}

pub(super) fn change_hint(
    path: &Path,
    expected: Option<&FileFingerprint>,
    awaiting_review: bool,
) -> Result<Option<Change>, String> {
    Ok(classify(
        metadata(path)?.as_ref(),
        expected,
        awaiting_review,
    ))
}

fn classify(
    metadata: Option<&fs::Metadata>,
    expected: Option<&FileFingerprint>,
    awaiting_review: bool,
) -> Option<Change> {
    let Some(metadata) = metadata else {
        return (awaiting_review || expected.is_some()).then_some(Change::Missing);
    };
    let changed = awaiting_review
        || expected.is_none_or(|saved| {
            metadata.len() != saved.length || metadata.modified().ok() != saved.modified
        });
    changed.then_some(Change::Modified)
}

impl Document {
    // Undo can return to the saved bytes while a local edit still lives in
    // the redo stack. Installing a replacement would discard that edit.
    fn preserve_local_edits(&self) -> bool {
        self.dirty || self.can_redo()
    }

    pub(crate) fn refresh_file_time(&mut self, modified: Option<SystemTime>) {
        if let Some(saved) = self.file_fingerprint.as_mut() {
            Arc::make_mut(saved).modified = modified;
        }
    }
}

pub(crate) struct FileCheck {
    path: PathBuf,
    token: SnapshotToken,
    encoding: Option<TextEncoding>,
    fingerprint: Option<Arc<FileFingerprint>>,
    preserve_edits: bool,
    awaiting_review: bool,
}

pub(crate) enum Observed {
    Unchanged,
    Touched(Option<SystemTime>),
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
            preserve_edits: document.preserve_local_edits(),
            awaiting_review: document.awaiting_review(),
        })
    }

    pub fn id(&self) -> u64 {
        self.token.document_id()
    }

    #[cfg(test)]
    pub fn inspect(self) -> Review {
        let mut checks = ContentChecks::default();
        checks.begin_batch();
        self.inspect_with(&mut checks)
            .expect("test check fits one batch")
    }

    pub fn inspect_with(self, checks: &mut ContentChecks) -> Option<Review> {
        let observed = match self.observe(checks) {
            Ok(result) => result?,
            Err(error) => {
                checks.forget(self.id());
                Observed::Error(error)
            }
        };
        Some(Review {
            check: self,
            observed,
        })
    }

    fn observe(&self, checks: &mut ContentChecks) -> Result<Option<Observed>, String> {
        let metadata = metadata(&self.path)?;
        let mut change = classify(
            metadata.as_ref(),
            self.fingerprint.as_deref(),
            self.awaiting_review,
        );
        if !self.awaiting_review
            && let (Some(info), Some(saved)) = (metadata.as_ref(), self.fingerprint.as_ref())
            && info.len() == saved.length
        {
            let modified = info.modified().ok();
            match checks.compare(self, saved, modified) {
                Err(error) => return Ok(Some(Observed::Reload(Err(error)))),
                Ok(Comparison::Pending) => return Ok(None),
                Ok(Comparison::Different) => change = Some(Change::Modified),
                Ok(Comparison::Same) if modified != saved.modified => {
                    return Ok(Some(Observed::Touched(modified)));
                }
                Ok(Comparison::Same) => {}
            }
        } else {
            checks.forget(self.id());
        }
        Ok(Some(match change {
            None => Observed::Unchanged,
            Some(change)
                if self.preserve_edits || self.awaiting_review || change == Change::Missing =>
            {
                Observed::Conflict(change)
            }
            Some(_) => Observed::Reload(
                Document::read_replacement(&self.path, self.encoding.as_ref()).map(Box::new),
            ),
        }))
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
        let preserve_edits = document.preserve_local_edits();
        if check.token != document.snapshot_token() || check.preserve_edits != preserve_edits {
            return match self.observed {
                Observed::Conflict(change) if preserve_edits => Some(Observed::Conflict(change)),
                Observed::Reload(_) if preserve_edits => Some(Observed::Conflict(Change::Modified)),
                _ => None,
            };
        }
        Some(self.observed)
    }
}
