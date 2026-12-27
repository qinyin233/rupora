//! File I/O, decoding and initial Markdown analysis run off the UI thread.
//! Only one result can own a file lock at a time, even across cancellation.
use super::*;
use std::{
    collections::VecDeque,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

#[derive(Clone)]
pub(crate) enum Origin {
    File,
    Search,
    Link(Option<String>),
}

pub(crate) struct OpenResult {
    pub origin: Origin,
    /// Valid only for the newly loaded document. A tab that already owns
    /// the path may have unsaved changes and must use its own headings.
    pub heading: Option<HeadingLocation>,
    pub path: PathBuf,
    /// A missing file can only be identified by the spelling the caller
    /// used. Once it exists, retain that spelling alongside its real path.
    pub alias: Option<PathBuf>,
    pub document: Result<Document, String>,
}

impl OpenResult {
    // Keep the canonical path even when another tab already holds the lock.
    pub fn read(requested: PathBuf) -> Self {
        Self::read_from(requested, Origin::File)
    }

    pub fn read_from(requested: PathBuf, origin: Origin) -> Self {
        // Search and links arrive with a verified canonical path. Never
        // follow a new alias created between validation and the worker.
        let path = match canonical_document_path(&requested) {
            Ok(path) if !matches!(origin, Origin::File) && requested != path => {
                return Self::failed(requested, origin, "文件位置已更改，请重新选择".into());
            }
            Ok(path) => path,
            Err(error) => return Self::failed(requested, origin, error),
        };
        let mut document = Document::open_canonical(&path);
        let heading = match (&origin, &mut document) {
            (Origin::Link(Some(id)), Ok(doc)) => doc.resolve_anchor(id),
            _ => None,
        };
        Self {
            origin,
            heading,
            alias: (requested != path).then_some(requested),
            document,
            path,
        }
    }

    fn failed(path: PathBuf, origin: Origin, error: String) -> Self {
        Self {
            path,
            origin,
            heading: None,
            alias: None,
            document: Err(error),
        }
    }
}

struct Worker {
    result: Receiver<OpenResult>,
    cancelled: bool,
}

impl Worker {
    fn start(
        path: PathBuf,
        origin: Origin,
        wake: impl FnOnce() + Send + 'static,
    ) -> Result<Self, String> {
        let (sender, result) = mpsc::channel();
        thread::Builder::new()
            .name("rupora-open".into())
            .spawn(move || {
                // Always hand off ownership before waking the UI, including
                // on cancellation. Draining the result releases its lock.
                let _ = sender.send(OpenResult::read_from(path, origin));
                wake();
            })
            .map_err(|error| format!("无法启动文件读取任务：{error}"))?;
        Ok(Self {
            result,
            cancelled: false,
        })
    }
}

struct QueuedPath {
    path: PathBuf,
    origin: Origin,
}

#[derive(Default)]
pub(crate) struct DocumentLoader {
    worker: Option<Worker>,
    paths: VecDeque<QueuedPath>,
    total: usize,
}

impl DocumentLoader {
    pub fn enqueue(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.enqueue_paths(paths, Origin::File);
    }

    pub fn enqueue_target(&mut self, path: PathBuf, origin: Origin) {
        self.enqueue_paths([path], origin);
    }

    fn enqueue_paths(&mut self, paths: impl IntoIterator<Item = PathBuf>, origin: Origin) {
        if self.paths.is_empty() {
            self.total = 0;
        }
        let old = self.paths.len();
        self.paths.extend(paths.into_iter().map(|path| QueuedPath {
            path,
            origin: origin.clone(),
        }));
        self.total += self.paths.len() - old;
    }

    pub fn progress(&self) -> Option<(&Path, usize, usize)> {
        Some((
            &self.paths.front()?.path,
            self.total - self.paths.len() + 1,
            self.total,
        ))
    }

    pub fn remaining_paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.paths.iter().map(|entry| &entry.path)
    }

    pub fn pending(&self) -> bool {
        self.worker.is_some() || !self.paths.is_empty()
    }

    pub fn cancel(&mut self) {
        self.paths.clear();
        if let Some(worker) = &mut self.worker {
            worker.cancelled = true;
        }
    }

    /// Always drain a cancelled operation before starting the next. Otherwise
    /// reopening the same file could race its lock or install an old result.
    pub fn poll(&mut self) -> Option<OpenResult> {
        let worker = self.worker.as_ref()?;
        let result = match worker.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => None,
        };
        let cancelled = worker.cancelled;
        self.worker = None;
        if cancelled {
            return None;
        }
        let entry = self.paths.pop_front()?;
        Some(result.unwrap_or_else(|| {
            OpenResult::failed(entry.path, entry.origin, "文件读取任务意外中断".into())
        }))
    }

    /// Launch after the triggering UI action, before the next native frame.
    pub fn start_next(&mut self, wake: impl FnOnce() + Send + 'static) -> Option<OpenResult> {
        if self.worker.is_some() {
            return None;
        }
        let entry = self.paths.front()?;
        let path = entry.path.clone();
        match Worker::start(path.clone(), entry.origin.clone(), wake) {
            Ok(worker) => self.worker = Some(worker),
            Err(error) => {
                let entry = self.paths.pop_front()?;
                return Some(OpenResult::failed(path, entry.origin, error));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn delayed(path: &Path) -> (DocumentLoader, mpsc::Sender<OpenResult>) {
        let (sender, result) = mpsc::channel();
        let mut loader = DocumentLoader {
            worker: Some(Worker {
                result,
                cancelled: false,
            }),
            ..Default::default()
        };
        loader.enqueue([path.to_owned()]);
        (loader, sender)
    }

    fn finish(loader: &mut DocumentLoader) -> OpenResult {
        let limit = Instant::now() + Duration::from_secs(5);
        loop {
            assert!(loader.start_next(|| {}).is_none());
            if let Some(opened) = loader.poll() {
                return opened;
            }
            assert!(Instant::now() < limit, "worker did not complete");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn document_loader_drains_stale_results_and_locks_before_retrying_the_same_path() {
        for send_first in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("别名.md");
            fs::write(&path, "before").unwrap();
            let old = Document::open(&path).unwrap();
            let (mut loader, send) = delayed(&path);
            loader.enqueue([dir.path().join("cancelled.md")]);
            let stale = OpenResult {
                alias: None,
                path: path.clone(),
                document: Ok(old),
                origin: Origin::File,
                heading: None,
            };
            fs::write(&path, "after").unwrap();
            if send_first {
                send.send(stale).unwrap();
                loader.cancel();
            } else {
                loader.cancel();
                assert!(loader.poll().is_none());
                send.send(stale).unwrap();
            }
            assert!(loader.progress().is_none());
            loader.enqueue([path.clone()]);
            assert_eq!(loader.progress(), Some((path.as_path(), 1, 1)));
            let new = finish(&mut loader).document.unwrap();
            assert_eq!(new.content, "after");
            assert!(!loader.pending());
            drop(new);
            assert!(Document::open(&path).is_ok());
        }
    }

    #[test]
    fn document_loader_reports_a_disconnected_worker_without_losing_the_next_request() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("试用.md");
        let (mut loader, send) = delayed(&path);
        fs::write(&path, "okay").unwrap();
        loader.enqueue([path.clone()]);
        drop(send);
        let failed = loader.poll().unwrap();
        assert_eq!(failed.path, path);
        assert!(failed.document.is_err());
        assert_eq!(loader.progress(), Some((path.as_path(), 2, 2)));
        assert_eq!(finish(&mut loader).document.unwrap().content, "okay");
        assert!(!loader.pending());
    }
}
