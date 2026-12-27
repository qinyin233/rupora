//! An explicit decoder belongs to one tab. The only outstanding read may
//! finish after cancellation, but it can never target the next dialog.
use super::*;
use crate::document::{
    SnapshotToken,
    codec::{CHOICES, Preview},
    loader::{OpenResult, Origin},
};
use std::thread::{self, JoinHandle};

mod sheet;

pub(super) fn display_name(encoding: &TextEncoding) -> &'static str {
    match encoding.label() {
        "gb18030" => "GB18030",
        "windows-1252" => "Windows-1252",
        label => label,
    }
}

fn modal_id() -> egui::Id {
    egui::Id::new("document-encoding")
}
pub(super) fn modal_layer() -> egui::LayerId {
    egui::LayerId::new(egui::Order::Foreground, modal_id())
}

#[derive(Default)]
pub(super) struct Codecs {
    dialog: Option<Picker>,
    worker: Option<Worker>,
}

struct Worker {
    current: bool,
    handle: JoinHandle<Result<Payload, String>>,
}
enum Payload {
    Preview(Preview),
    Document(Box<Document>),
}

struct Picker {
    path: PathBuf,
    token: Option<SnapshotToken>,
    choice: usize,
    opening: bool,
    state: State,
}
enum State {
    Waiting,
    Preview(Preview),
    Applying,
    Failed(String),
}

#[derive(PartialEq)]
enum Action {
    Select(usize),
    Confirm,
    Cancel,
}

impl Codecs {
    pub(super) fn active(&self) -> bool {
        self.dialog.is_some()
    }

    pub(super) fn cancel(&mut self) {
        self.dialog = None;
        self.invalidate();
    }

    fn invalidate(&mut self) {
        if let Some(worker) = &mut self.worker {
            worker.current = false;
        }
    }

    pub(super) fn reap_cancelled(&mut self) {
        if self
            .worker
            .as_ref()
            .is_some_and(|job| !job.current && job.handle.is_finished())
        {
            self.worker = None;
        }
    }

    // Coalesce arrow-key navigation. Even closing and reopening the sheet
    // cannot spawn a second full-file read while the first is still running.
    fn advance(&mut self, picker: &mut Picker, confirm: bool) -> Option<Box<Document>> {
        self.reap_cancelled();
        if let Some(job) = &self.worker {
            if !job.handle.is_finished() || !job.current {
                return None;
            }
            let job = self.worker.take().unwrap();
            match job
                .handle
                .join()
                .unwrap_or_else(|_| Err("读取任务已中断，请重试".into()))
            {
                Ok(Payload::Preview(preview)) => picker.state = State::Preview(preview),
                Ok(Payload::Document(document)) => return Some(document),
                Err(message) => picker.state = State::Failed(message),
            }
            // Enter in this pass cannot accept a preview that hasn't rendered.
            return None;
        }
        let apply = confirm && matches!(picker.state, State::Preview(_));
        if !apply && !matches!(picker.state, State::Waiting) {
            return None;
        }
        let next = if apply {
            State::Applying
        } else {
            State::Waiting
        };
        let state = std::mem::replace(&mut picker.state, next);
        let path = picker.path.clone();
        let choice = CHOICES[picker.choice].clone();
        let reopen = picker.token.is_some();
        match thread::Builder::new()
            .name("rupora-encoding".into())
            .spawn(move || match state {
                State::Preview(preview) => preview.prepare(reopen).map(Payload::Document),
                _ => Preview::read(path, choice).map(Payload::Preview),
            }) {
            Ok(handle) => {
                self.worker = Some(Worker {
                    current: true,
                    handle,
                })
            }
            Err(error) => picker.state = State::Failed(format!("无法开始读取，{error}")),
        }
        None
    }
}

impl RuporaApp {
    fn check_reopen(&self, token: SnapshotToken) -> Result<(), &'static str> {
        let id = token.document_id();
        if self.session.active().map(Document::snapshot_token) != Some(token) {
            Err("文稿已更改，请取消后重新选择")
        } else if self.saves.pending(id) {
            Err("文稿正在保存，请稍后重试")
        } else if self.external_changes.has_conflict(id) {
            Err("请先处理外部修改")
        } else if self.session.active().is_some_and(|doc| doc.dirty)
            || self.editor_surface.composing()
        {
            Err("请先保存当前修改，再按编码重新打开")
        } else {
            Ok(())
        }
    }

    pub(super) fn reopen_encoding(&mut self) {
        let Some(doc) = self.session.active() else {
            self.status = "请先打开文稿".into();
            return;
        };
        let Some(path) = doc.path.clone() else {
            self.status = "请先将文稿保存到文件".into();
            return;
        };
        let token = doc.snapshot_token();
        if let Err(reason) = self.check_reopen(token) {
            self.status = reason.into();
            return;
        }
        self.pick_encoding(path, Some(token), doc.encoding_choice());
    }

    pub(super) fn pick_encoding(
        &mut self,
        path: PathBuf,
        token: Option<SnapshotToken>,
        choice: usize,
    ) {
        if self.dialog_open() {
            return;
        }
        self.editor_surface.cancel_focus_request();
        self.find_focus_requested = None;
        self.codecs.dialog = Some(Picker {
            path,
            token,
            choice,
            opening: true,
            state: State::Waiting,
        });
    }

    fn install_decoded(&mut self, picker: &Picker, doc: Document) -> Result<(), String> {
        if let Some(token) = picker.token {
            self.check_reopen(token)?;
            let label = display_name(&doc.encoding);
            let current = self.session.active_mut().ok_or("文稿已关闭")?;
            if current.accept_encoding(token, doc)? {
                self.reconcile_reloaded_document(token.document_id(), None);
            }
            let mode = if picker.choice == 0 {
                "自动识别"
            } else {
                "手动指定"
            };
            self.status = format!("已按 {label} 打开 · {mode}");
        } else {
            let path = doc.path.clone().ok_or("文件没有有效路径")?;
            self.navigate(|app| {
                app.install_open(
                    OpenResult {
                        path,
                        alias: Some(picker.path.clone()),
                        origin: Origin::File,
                        heading: None,
                        document: Ok(doc),
                    },
                    true,
                )
            });
        }
        Ok(())
    }

    pub(super) fn codec_window(&mut self, root: &mut Ui) {
        let Some(mut picker) = self.codecs.dialog.take() else {
            return;
        };
        let problem = picker.token.and_then(|token| {
            self.check_reopen(token).err().or_else(|| {
                if let State::Preview(preview) = &picker.state
                    && self
                        .session
                        .active()
                        .is_none_or(|doc| !preview.matches(doc))
                {
                    return Some("文件已在外部更改，请关闭预览后检查");
                }
                None
            })
        });
        let palette = app_palette(self.state.dark);
        let modal = egui::Modal::new(modal_id())
            .frame(
                egui::Frame::window(root.style())
                    .inner_margin(18.)
                    .corner_radius(12.)
                    .fill(palette.surface),
            )
            .show(root.ctx(), |ui| {
                picker.show(ui, palette, self.session.active(), problem)
            });
        if modal.should_close() || modal.inner == Some(Action::Cancel) {
            self.codecs.cancel();
            return;
        }
        if let Some(Action::Select(choice)) = modal.inner {
            self.codecs.invalidate();
            picker.choice = choice;
            picker.state = State::Waiting;
        }
        if matches!(picker.state, State::Applying) && self.modal_input_pending(root.ctx()) {
            self.codecs.dialog = Some(picker);
            root.ctx().request_repaint_after(Duration::from_millis(20));
            return;
        }
        let confirm = problem.is_none() && modal.inner == Some(Action::Confirm);
        let pending = self.codecs.worker.is_some() || matches!(picker.state, State::Waiting);
        if let Some(document) = self.codecs.advance(&mut picker, confirm) {
            match self.install_decoded(&picker, *document) {
                Ok(()) => return,
                Err(error) => picker.state = State::Failed(error),
            }
        }
        if self.codecs.worker.is_some() {
            root.ctx().request_repaint_after(Duration::from_millis(20));
        } else if pending || confirm {
            root.ctx().request_repaint();
        }
        self.codecs.dialog = Some(picker);
    }
}
