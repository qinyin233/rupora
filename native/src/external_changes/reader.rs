//! One reusable reader. At most one scan can be queued. Its bounded result
//! channel prevents a burst of external writes from staging an entire
//! second copy of every open document.
use super::{FileCheck, Observed, Review};
use std::{
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
};

type Batch = Vec<(FileCheck, bool)>;

pub(super) struct Reader {
    requests: Sender<Batch>,
    replies: Receiver<Option<Review>>,
    pub busy: bool,
}

impl Reader {
    pub fn start(wake: impl Fn() + Send + 'static) -> Result<Self, String> {
        let (requests, work) = mpsc::channel::<Batch>();
        let (out, replies) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("rupora-watch".into())
            .spawn(move || {
                while let Ok(batch) = work.recv() {
                    for (check, tracked) in batch {
                        let review = check.inspect();
                        if !tracked && matches!(review.observed, Observed::Unchanged) {
                            continue;
                        }
                        if out.send(Some(review)).is_err() {
                            return;
                        }
                        wake();
                    }
                    if out.send(None).is_err() {
                        return;
                    }
                    wake();
                }
            })
            .map_err(|err| format!("无法启动外部文件检查：{err}"))?;
        Ok(Self {
            requests,
            replies,
            busy: false,
        })
    }

    pub fn submit(&mut self, batch: Batch) -> Result<(), String> {
        debug_assert!(!self.busy);
        self.requests
            .send(batch)
            .map_err(|_| "外部文件检查线程已退出".to_owned())?;
        self.busy = true;
        Ok(())
    }

    pub fn poll(&mut self) -> Result<Option<Review>, String> {
        match self.replies.try_recv() {
            Ok(Some(review)) => Ok(Some(review)),
            Ok(None) => {
                self.busy = false;
                Ok(None)
            }
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err("外部文件检查意外中断".into()),
        }
    }
}
