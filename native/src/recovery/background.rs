//! The editor keeps at most one immutable recovery checkpoint in flight.
//! Explicit save, discard, load and exit wait for it before touching the file.
use super::{MAX_RECOVERY_BYTES, RecoveryStore, WrittenSnapshot};
use crate::document::{Document, SnapshotToken};
use std::{
    borrow::Cow,
    path::Path,
    thread::{self, JoinHandle},
};

pub(super) struct Draft<'a> {
    pub token: SnapshotToken,
    pub path: Option<Cow<'a, Path>>,
    pub content: Cow<'a, str>,
    pub base_content: Cow<'a, str>,
    pub encoding: Cow<'static, str>,
    pub line_ending: &'static str,
}

impl<'a> Draft<'a> {
    pub fn collect(documents: &'a [Document]) -> Vec<Self> {
        documents
            .iter()
            .filter(|doc| doc.dirty)
            .map(|doc| Self {
                token: doc.snapshot_token(),
                path: doc.path.as_deref().map(Cow::Borrowed),
                content: Cow::Borrowed(&doc.content),
                base_content: Cow::Borrowed(doc.recovery_base_content()),
                encoding: doc.recovery_label(),
                line_ending: doc.line_ending.label(),
            })
            .collect()
    }

    pub fn id(&self) -> u64 {
        self.token.document_id()
    }

    fn into_owned(self) -> Draft<'static> {
        Draft {
            token: self.token,
            path: self.path.map(|path| Cow::Owned(path.into_owned())),
            content: Cow::Owned(self.content.into_owned()),
            base_content: Cow::Owned(self.base_content.into_owned()),
            encoding: self.encoding,
            line_ending: self.line_ending,
        }
    }
}

pub(super) type PendingWrite = JoinHandle<(Option<WrittenSnapshot>, Result<(), String>)>;

impl RecoveryStore {
    pub(crate) fn writing(&self) -> bool {
        self.pending.borrow().is_some()
    }

    // The footer describes the last completed write. No filesystem access
    // is needed to paint it, even while a slow replacement is in progress.
    pub(crate) fn last_write_included(&self, version: SnapshotToken) -> bool {
        self.written_snapshot
            .borrow()
            .as_ref()
            .and_then(|snapshot| snapshot.complete.as_ref())
            .is_some_and(|checkpoint| checkpoint.versions.contains(&version))
    }

    pub(crate) fn poll_write(&self) -> Option<Result<(), String>> {
        if self
            .pending
            .borrow()
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
        {
            self.finish_write()
        } else {
            None
        }
    }

    pub(crate) fn finish_write(&self) -> Option<Result<(), String>> {
        let handle = self.pending.take()?;
        Some(match handle.join() {
            Ok((written, result)) => {
                // A partial save may update the ID map even when it reports
                // that some documents do not fit. Preserve that distinction.
                self.written_snapshot.replace(written);
                result
            }
            Err(_) => {
                self.written_snapshot.take();
                Err("后台草稿备份意外中断，请重试或手动保存".into())
            }
        })
    }

    /// A returned result is final. Otherwise poll the outstanding job.
    pub(crate) fn schedule(&self, documents: &[Document]) -> Option<Result<(), String>> {
        if self.writing() {
            return None;
        }
        if self.is_current(documents) {
            return Some(Ok(()));
        }
        let drafts = Draft::collect(documents);
        // The disk limit on document count applies when selecting entries.
        // Even a session with more than 100 small drafts can fit in memory.
        let bytes = drafts
            .iter()
            .fold(std::mem::size_of_val(drafts.as_slice()), |n, draft| {
                n.saturating_add(draft.content.len())
                    .saturating_add(draft.base_content.len())
                    .saturating_add(draft.path.as_ref().map_or(0, |p| p.as_os_str().len()))
            });
        // Do not copy an arbitrarily large session into another thread.
        // Over-budget sessions use the exact bounded writer on borrowed text.
        if drafts.is_empty()
            || self.preserve_blocked.get()
            || self.path.is_none()
            || bytes as u64 > MAX_RECOVERY_BYTES
        {
            return Some(self.save_drafts(&drafts));
        }

        let owned: Vec<_> = drafts.into_iter().map(Draft::into_owned).collect();
        let worker = Self::new(self.path.clone());
        worker
            .written_snapshot
            .replace(self.written_snapshot.borrow().clone());
        #[cfg(test)]
        let set_checkpoint = crate::interrupted_save_tests::worker_checkpoint();
        let job = thread::Builder::new()
            .name("rupora-recovery".into())
            .spawn(move || {
                #[cfg(test)]
                set_checkpoint();
                let result = worker.save_drafts(&owned);
                (worker.written_snapshot.take(), result)
            });
        match job {
            Ok(handle) => {
                self.pending.replace(Some(handle));
                None
            }
            Err(error) => Some(Err(format!("无法启动草稿备份：{error}"))),
        }
    }
}

impl Drop for RecoveryStore {
    fn drop(&mut self) {
        let _ = self.finish_write();
    }
}
