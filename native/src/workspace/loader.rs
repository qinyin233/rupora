//! One worker and one replaceable request. A slow directory read must neither
//! block the event loop nor allow a queue of stale scans to build up.
use super::{FileIndex, Scan, Workspace};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
};

type ScanResult = Result<(Workspace, FileIndex), String>;

struct Worker {
    result: Receiver<ScanResult>,
    cancel: Arc<AtomicBool>,
}

impl Worker {
    fn start(root: PathBuf) -> Result<Self, String> {
        let (sender, result) = mpsc::channel();
        let scan = Scan::default();
        let cancel = scan.cancel.clone();
        thread::Builder::new()
            .name("rupora-workspace".to_owned())
            .spawn(move || {
                if !scan.cancelled() {
                    let result = Workspace::read(root, scan).map(|workspace| {
                        let index = FileIndex::new(&workspace);
                        (workspace, index)
                    });
                    let _ = sender.send(result);
                }
            })
            .map_err(|error| format!("无法启动工作区扫描：{error}"))?;
        Ok(Self { result, cancel })
    }
}

#[derive(Default)]
pub(crate) struct WorkspaceLoader {
    target: Option<PathBuf>,
    worker: Option<Worker>,
}

impl WorkspaceLoader {
    pub fn request(&mut self, root: PathBuf) {
        self.cancel();
        self.target = Some(root);
    }

    pub fn target(&self) -> Option<&Path> {
        self.target.as_deref()
    }

    pub fn cancel(&mut self) {
        self.target = None;
        if let Some(worker) = &self.worker {
            worker.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// A cancelled read may already have sent its result. Discard it even
    /// when the user has requested the very same directory again.
    pub fn poll(&mut self) -> Option<(PathBuf, ScanResult)> {
        if let Some(worker) = &self.worker {
            let result = match worker.result.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => Err("工作区扫描意外结束".to_owned()),
            };
            let cancelled = worker.cancel.load(Ordering::Relaxed);
            self.worker = None;
            if !cancelled {
                return Some((self.target.take()?, result));
            }
        }
        let target = self.target.as_ref()?;
        match Worker::start(target.clone()) {
            Ok(worker) => self.worker = Some(worker),
            Err(error) => return Some((self.target.take()?, Err(error))),
        }
        None
    }
}

impl Drop for WorkspaceLoader {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn blocked(root: &Path) -> (WorkspaceLoader, mpsc::Sender<ScanResult>, Arc<AtomicBool>) {
        let (sender, result) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let loader = WorkspaceLoader {
            target: Some(root.to_owned()),
            worker: Some(Worker {
                result,
                cancel: cancel.clone(),
            }),
        };
        (loader, sender, cancel)
    }

    fn finish(loader: &mut WorkspaceLoader) -> (PathBuf, ScanResult) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(result) = loader.poll() {
                return result;
            }
            assert!(Instant::now() < deadline, "scan did not finish");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn coalesces_queued_requests_and_rejects_stale_results_even_for_the_same_root() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let (mut loader, sender, cancel) = blocked(root);
        let empty = Workspace::open(root.to_owned()).unwrap();
        loader.request(root.join("discarded"));
        assert!(loader.poll().is_none());
        assert!(cancel.load(Ordering::Relaxed));
        sender.send(Ok((empty, FileIndex::default()))).unwrap();
        std::fs::write(root.join("最新.md"), "").unwrap();
        loader.request(root.to_owned());
        let (path, result) = finish(&mut loader);
        assert_eq!(path, root);
        assert_eq!(result.unwrap().0.entries[0].name, "最新.md");
        assert!(loader.poll().is_none());
        assert!(loader.target().is_none());
    }

    #[test]
    fn cancel_and_drop_revoke_the_worker_without_waiting() {
        let (mut loader, sender, cancel) = blocked(Path::new("old"));
        sender.send(Err("late error".into())).unwrap();
        loader.cancel();
        assert!(cancel.load(Ordering::Relaxed));
        assert!(loader.poll().is_none());
        assert!(loader.target().is_none());
        let (loader, _sender, cancel) = blocked(Path::new("pending"));
        drop(loader);
        assert!(cancel.load(Ordering::Relaxed));
    }

    #[test]
    fn disconnected_worker_reports_one_error_and_accepts_new_requests() {
        let (mut loader, sender, _) = blocked(Path::new("gone"));
        drop(sender);
        assert!(loader.poll().unwrap().1.is_err());
        assert!(loader.poll().is_none());
        let directory = tempfile::tempdir().unwrap();
        loader.request(directory.path().to_owned());
        assert!(finish(&mut loader).1.is_ok());
    }
}
