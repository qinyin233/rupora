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

/// One conservative replacement for text cursors and block offsets. Keep the
/// extent of the edit, never a second copy of the old or new document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReloadEdit {
    start: usize,
    old_end: usize,
    new_end: usize,
    prefix_bytes: usize,
    old_suffix: usize,
    new_suffix: usize,
}

impl ReloadEdit {
    pub(crate) fn between(before: &str, after: &str) -> Option<Self> {
        let prefix = crate::editing::shared_prefix_bytes(before, after);
        let suffix = crate::editing::shared_suffix_bytes(&before[prefix..], &after[prefix..]);
        // A whole-document rewrite has no safe anchor. A shared final
        // newline or indentation does not identify the previous text.
        if before[..prefix].trim().is_empty() && before[before.len() - suffix..].trim().is_empty() {
            return None;
        }
        let start = before[..prefix].chars().count();
        Some(Self {
            start,
            old_end: start + before[prefix..before.len() - suffix].chars().count(),
            new_end: start + after[prefix..after.len() - suffix].chars().count(),
            prefix_bytes: prefix,
            old_suffix: before.len() - suffix,
            new_suffix: after.len() - suffix,
        })
    }

    /// Only a block start in the unchanged prefix or suffix is reliable.
    pub(crate) fn block_start(self, byte: usize) -> Option<usize> {
        if byte >= self.old_suffix {
            self.new_suffix.checked_add(byte - self.old_suffix)
        } else {
            (byte < self.prefix_bytes).then_some(byte)
        }
    }

    /// Follow intact text at either side of the edit. When the selection
    /// touches a replacement, typing must not overwrite the new content.
    pub(crate) fn relocate(self, head: usize, anchor: usize) -> (usize, usize) {
        if self.old_end <= head.min(anchor) {
            let shift = |at: usize| (at - self.old_end).saturating_add(self.new_end);
            (shift(head), shift(anchor))
        } else if head.max(anchor) <= self.start {
            (head, anchor)
        } else {
            let caret = head.clamp(self.start, self.new_end);
            (caret, caret)
        }
    }
}

pub(crate) struct FileCheck {
    path: PathBuf,
    token: SnapshotToken,
    encoding: Option<TextEncoding>,
    fingerprint: Option<Arc<FileFingerprint>>,
    baseline: std::sync::Weak<String>,
    preserve_edits: bool,
    awaiting_review: bool,
}

pub(crate) enum Observed {
    Unchanged,
    Touched(Option<SystemTime>),
    Conflict(Change),
    Reload(Result<(Box<Document>, Option<ReloadEdit>), String>),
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
            baseline: Arc::downgrade(&document.saved_content),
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
        if self.baseline.strong_count() == 0 {
            checks.forget(self.id());
            return None;
        }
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
            Some(_) => {
                // Avoid holding the old document through file I/O. It may
                // have been closed or saved again while the read was pending.
                let replacement = Document::read_replacement(&self.path, self.encoding.as_ref());
                let Some(baseline) = self.baseline.upgrade() else {
                    return Ok(None);
                };
                Observed::Reload(replacement.map(|doc| {
                    let edit = ReloadEdit::between(&baseline, &doc.content);
                    (Box::new(doc), edit)
                }))
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queued_file_check_does_not_retain_a_closed_document() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("短文.md");
        fs::write(&path, "初稿").unwrap();
        let doc = Document::open(&path).unwrap();
        let check = FileCheck::capture(&doc).unwrap();
        assert!(check.baseline.ptr_eq(&Arc::downgrade(&doc.saved_content)));
        drop(doc);
        assert!(check.baseline.upgrade().is_none());
        fs::write(&path, "外部改动").unwrap();
        let mut checks = ContentChecks::default();
        checks.begin_batch();
        assert!(check.inspect_with(&mut checks).is_none());
    }

    #[test]
    fn reloading_moves_each_end_in_characters_and_preserves_direction() {
        let old = "甲🙂\n乙";
        let edit = ReloadEdit::between(old, "甲🙂\n新🌳乙").unwrap();
        assert_eq!(edit.relocate(1, 3), (1, 3));
        assert_eq!(edit.relocate(3, 4), (5, 6));
        assert_eq!(edit.relocate(4, 3), (6, 5));
        assert_eq!(edit.relocate(3, 3), (5, 5));
        assert_eq!(edit.relocate(2, 4), (3, 3));
        let shortened = ReloadEdit::between(old, "甲乙").unwrap();
        assert_eq!(shortened.relocate(4, 3), (2, 1));
        assert_eq!(shortened.relocate(1, 4), (1, 1));
        assert_eq!(
            ReloadEdit::between(old, old).unwrap().relocate(3, 1),
            (3, 1)
        );
        assert_eq!(edit.block_start("甲🙂\n".len()), Some("甲🙂\n新🌳".len()));
        assert_eq!(shortened.block_start("甲".len()), None);
    }

    #[test]
    fn whole_rewrites_and_shared_whitespace_cannot_anchor_a_cursor() {
        for (before, after) in [
            ("原文", ""),
            ("", "新稿"),
            ("旧版本", "完全替换"),
            ("  初稿\n", "  重写\n"),
        ] {
            assert_eq!(ReloadEdit::between(before, after), None);
        }
    }
}
