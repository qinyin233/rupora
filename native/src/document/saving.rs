//! A manual save owns exactly the text submitted by the user. The document
//! and its lock stay in the session while the writer is running.
use super::*;
use std::thread::{self, JoinHandle};

// Hold the next real writer in tests without sleeps or process-global state.
#[cfg(test)]
thread_local! {
    static HOLD: std::cell::RefCell<Option<std::sync::mpsc::Receiver<()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn hold_next() -> std::sync::mpsc::Sender<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    HOLD.with(|cell| assert!(cell.replace(Some(rx)).is_none()));
    tx
}

#[derive(Debug)]
pub(crate) enum SaveError {
    Conflict { exists: bool },
    Failed(String),
}

impl SaveError {
    pub(super) fn describe(self, path: &Path) -> String {
        match self {
            Self::Conflict { .. } => format!(
                "文件在保存期间发生变化：{}。已保留磁盘版本，请重新检查后再保存。",
                path.display()
            ),
            Self::Failed(error) => error,
        }
    }
}

impl From<String> for SaveError {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

pub(crate) struct SaveJob {
    pub token: SnapshotToken,
    pub bytes: usize,
    handle: JoinHandle<Result<Receipt, SaveError>>,
}

struct Receipt {
    snapshot: DocumentSnapshot,
    previous: Option<Arc<FileFingerprint>>,
    written: Arc<FileFingerprint>,
}

impl SaveJob {
    /// Bind to the baseline at dispatch, after any earlier save of this
    /// document has completed. The text and path always come from the request.
    pub fn start(document: &Document, snapshot: DocumentSnapshot) -> Result<Self, String> {
        let token = snapshot.token();
        if token.document_id() != document.id()
            || snapshot.path.is_none()
            || snapshot.path != document.path
        {
            return Err("文稿或保存位置已改变，请重新保存".into());
        }
        let previous = document.file_fingerprint.clone();
        let awaiting_review = document.awaiting_review();
        let encoding = document.encoding.clone();
        let line_ending = document.line_ending;
        let bytes = snapshot.text.len();
        #[cfg(test)]
        let set_checkpoint = crate::interrupted_save_tests::worker_checkpoint();
        #[cfg(test)]
        let pause = HOLD.with(|cell| cell.take());
        let handle = thread::Builder::new()
            .name("rupora-save".into())
            .spawn(move || {
                #[cfg(test)]
                set_checkpoint();
                #[cfg(test)]
                if let Some(rx) = pause {
                    let _ = rx.recv_timeout(Duration::from_secs(30));
                }
                let path = snapshot.path().expect("checked path");
                if canonical_save_target(path)? != path {
                    return Err(SaveError::Failed(
                        "保存位置已改变，请检查原文件或另存为".into(),
                    ));
                }
                // Reject obvious conflicts cheaply. The authoritative full
                // fingerprint is read after syncing the replacement below.
                if let Some(change) =
                    watch::change_hint(path, previous.as_deref(), awaiting_review)?
                {
                    return Err(SaveError::Conflict {
                        exists: change == watch::Change::Modified,
                    });
                }
                let written = save_text(
                    path,
                    snapshot.text(),
                    line_ending,
                    &encoding,
                    previous.as_deref(),
                )?;
                Ok(Receipt {
                    snapshot,
                    previous,
                    written,
                })
            })
            .map_err(|error| format!("无法启动后台保存：{error}"))?;
        Ok(Self {
            token,
            bytes,
            handle,
        })
    }

    pub fn ready(&self) -> bool {
        self.handle.is_finished()
    }

    pub fn finish(self, document: &mut Document) -> Result<(), SaveError> {
        let Receipt {
            snapshot,
            previous,
            written,
        } = self
            .handle
            .join()
            .map_err(|_| SaveError::Failed("后台保存意外中断，请检查磁盘内容后再保存".into()))??;
        if document.id() != self.token.document_id()
            || document.path != snapshot.path
            || !document.has_baseline(&previous)
        {
            return Err(SaveError::Failed(
                "保存后文稿位置或磁盘版本已变化，请检查文件".into(),
            ));
        }
        // Intervening edits and undo/redo may leave the same bytes at a
        // different revision. Never replace the live buffer or its history.
        document.file_fingerprint = Some(written);
        document.saved_content = Arc::new(snapshot.text);
        document.dirty = document.content != *document.saved_content;
        Ok(())
    }

    pub fn wait(self) {
        let _ = self.handle.join();
    }
}

/// Share the encoding, size limit and verified atomic replacement with Save
/// As and confirmed overwrites. UTF-8 needs no second copy of the whole file.
pub(super) fn save_text(
    path: &Path,
    text: &str,
    line_ending: LineEnding,
    encoding: &TextEncoding,
    expected: Option<&FileFingerprint>,
) -> Result<Arc<FileFingerprint>, SaveError> {
    let content = line_ending.apply(text);
    let encoded;
    let bytes = if *encoding == TextEncoding::Utf8 {
        content.as_bytes()
    } else {
        encoded = encode_text(&content, encoding)?;
        encoded.as_slice()
    };
    ensure_document_size(bytes.len())?;
    write_verified(path, bytes, expected.is_some(), || {
        if path.is_absolute() && canonical_save_target(path)? != path {
            return Err(SaveError::Failed(
                "保存位置已改变，请检查原文件或另存为".into(),
            ));
        }
        let current = fingerprint(path)?;
        if current.as_ref() != expected {
            return Err(SaveError::Conflict {
                exists: current.is_some(),
            });
        }
        Ok(())
    })?;
    Ok(Arc::new(fingerprint_from_bytes(path, bytes)))
}
