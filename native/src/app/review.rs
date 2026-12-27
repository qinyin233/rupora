//! Inspect external changes without giving a background task access to a
//! live tab. Cancelled work may finish, but can never answer a later request.
use super::*;
use crate::document::review::{Operation, Prepared, Review, Target};
use crate::merge::plan::Side;
use std::thread::{self, JoinHandle};
mod pane;
mod sheet;

fn step_button(ui: &mut Ui, forward: bool, enabled: bool, name: &str, palette: AppPalette) -> bool {
    let icon = if forward {
        AppIcon::Forward
    } else {
        AppIcon::Back
    };
    let mut button = icon_button_widget(icon, false, palette);
    button.size = 26.;
    let response = ui.add_enabled(enabled, button).on_hover_text(name);
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(name));
    response.command_clicked()
}

fn modal_id() -> egui::Id {
    egui::Id::new("external-review")
}
pub(super) fn modal_layer() -> egui::LayerId {
    egui::LayerId::new(egui::Order::Foreground, modal_id())
}

#[derive(Default)]
pub(super) struct Reviews {
    dialog: Option<Dialog>,
    job: Option<Job>,
}

struct Job {
    current: bool,
    thread: JoinHandle<Result<Reply, String>>,
}

enum Reply {
    Review(Box<Sheet>),
    Planned(Box<Sheet>),
    Preview(Box<Sheet>),
    Prepared(Box<Prepared>),
}

struct Dialog {
    target: Target,
    title: String,
    operation: Operation,
    page: Page,
    state: State,
}

#[derive(PartialEq, Debug, Clone, Copy)]
pub(super) enum Page {
    Compare,
    Merge,
    Preview,
}

enum State {
    Queued,
    Reading,
    Ready(Box<Sheet>),
    Planning,
    Previewing,
    Applying,
    Failed(String),
}

struct Sheet {
    review: Review,
    anchors: pane::Anchors,
    choices: Vec<Option<Side>>,
    hunk: usize,
    conflict: usize,
    preview: usize,
    base: bool,
    positions: [pane::Position; 2],
    last: Option<(Page, usize, bool)>,
}

#[derive(PartialEq, Clone, Copy)]
enum Action {
    Plan,
    Preview,
    Apply,
    Retry,
    Cancel,
}

impl Reviews {
    pub(super) fn active(&self) -> bool {
        self.dialog.is_some()
    }

    pub(super) fn cancel(&mut self) {
        self.dialog = None;
        if let Some(job) = &mut self.job {
            job.current = false;
        }
    }

    pub(super) fn reap_cancelled(&mut self) {
        if self
            .job
            .as_ref()
            .is_some_and(|job| !job.current && job.thread.is_finished())
        {
            self.job = None;
        }
    }

    fn spawn(
        &mut self,
        run: impl FnOnce() -> Result<Reply, String> + Send + 'static,
    ) -> Result<(), String> {
        debug_assert!(self.job.is_none());
        let thread = thread::Builder::new()
            .name("file-review".into())
            .spawn(run)
            .map_err(|e| format!("无法启动比较任务：{e}"))?;
        self.job = Some(Job {
            current: true,
            thread,
        });
        Ok(())
    }

    fn advance(
        &mut self,
        dialog: &mut Dialog,
        doc: &Document,
        action: Option<Action>,
    ) -> Result<Option<Box<Prepared>>, String> {
        self.reap_cancelled();
        if let Some(job) = &self.job {
            if !job.current || !job.thread.is_finished() {
                return Ok(None);
            }
            let job = self.job.take().unwrap();
            match job
                .thread
                .join()
                .map_err(|_| "比较任务意外中断，请重试")??
            {
                Reply::Review(sheet) => {
                    // A retry after a rejected preview starts with no decisions.
                    if dialog.page == Page::Preview {
                        dialog.page = Page::Merge;
                    }
                    dialog.state = State::Ready(sheet);
                }
                Reply::Planned(sheet) => {
                    dialog.page = Page::Merge;
                    dialog.state = State::Ready(sheet);
                }
                Reply::Preview(mut sheet) => {
                    sheet.preview = 0;
                    dialog.page = Page::Preview;
                    dialog.state = State::Ready(sheet);
                }
                Reply::Prepared(mut ready) if ready.needs_recheck() => {
                    self.spawn(move || {
                        ready.recheck()?;
                        Ok(Reply::Prepared(ready))
                    })?;
                }
                Reply::Prepared(ready) => return Ok(Some(ready)),
            }
        } else if matches!(dialog.state, State::Queued) || action == Some(Action::Retry) {
            let request = dialog.target.request(doc, &dialog.operation)?;
            let compare = dialog.page == Page::Compare;
            self.spawn(move || {
                let review = if compare {
                    request.compare()?
                } else {
                    request.read()?
                };
                Ok(Reply::Review(Box::new(Sheet {
                    anchors: pane::Anchors::new(&review),
                    choices: vec![None; review.conflicts()],
                    review,
                    hunk: 0,
                    conflict: 0,
                    preview: 0,
                    base: false,
                    positions: Default::default(),
                    last: None,
                })))
            })?;
            dialog.state = State::Reading;
        } else if action == Some(Action::Plan)
            && let State::Ready(mut sheet) = std::mem::replace(&mut dialog.state, State::Planning)
        {
            self.spawn(move || {
                sheet.review.plan()?;
                sheet.choices = vec![None; sheet.review.conflicts()];
                sheet.anchors.plan(&sheet.review);
                Ok(Reply::Planned(sheet))
            })?;
        } else if action == Some(Action::Preview)
            && let State::Ready(mut sheet) = std::mem::replace(&mut dialog.state, State::Previewing)
        {
            self.spawn(move || {
                sheet.review.propose(&sheet.choices)?;
                sheet.anchors.preview(&sheet.review);
                Ok(Reply::Preview(sheet))
            })?;
        } else if action == Some(Action::Apply)
            && let State::Ready(sheet) = std::mem::replace(&mut dialog.state, State::Applying)
        {
            self.spawn(move || {
                sheet
                    .review
                    .prepare(&sheet.choices)
                    .map(|result| Reply::Prepared(Box::new(result)))
            })?;
        }
        Ok(None)
    }
}

impl RuporaApp {
    pub(super) fn open_review(&mut self, page: Page) {
        self.review_file(page, Operation::Merge);
    }

    pub(super) fn review_move(&mut self, path: PathBuf) {
        self.review_file(Page::Compare, Operation::Relink(path));
    }

    pub(super) fn review_reload(&mut self) {
        self.review_file(Page::Compare, Operation::Reload);
    }

    fn review_file(&mut self, page: Page, operation: Operation) {
        let Some(doc) = self.session.active() else {
            return;
        };
        if self.dialog_open()
            || self.saves.pending(doc.id())
            || !self.external_changes.has_conflict(doc.id())
        {
            return;
        }
        if self.editor_surface.composing() {
            self.status = "请先完成输入法选字，再比较文稿".into();
            return;
        }
        match Target::capture(doc) {
            Ok(target) => {
                self.editor_surface.cancel_focus_request();
                self.find_focus_requested = None;
                self.reviews.dialog = Some(Dialog {
                    target,
                    title: match &operation {
                        Operation::Relink(new) => format!(
                            "{} → {}",
                            doc.title(),
                            new.file_name().unwrap_or_default().to_string_lossy()
                        ),
                        _ => doc.title(),
                    },
                    operation,
                    page,
                    state: State::Queued,
                });
            }
            Err(message) => self.status = message.into(),
        }
    }

    pub(super) fn review_window(&mut self, root: &mut Ui) {
        let Some(mut dialog) = self.reviews.dialog.take() else {
            return;
        };
        let Some(index) = self.session.active_index().filter(|&i| {
            dialog.target.current(&self.session[i]) && !self.saves.pending(self.session[i].id())
        }) else {
            self.reviews.cancel();
            self.status = "文稿已切换或更改，已取消比较".into();
            return;
        };
        let doc = &self.session[index];
        let palette = app_palette(self.state.dark);
        let modal = egui::Modal::new(modal_id())
            .frame(
                egui::Frame::window(root.style())
                    .inner_margin(18.)
                    .corner_radius(12.)
                    .fill(palette.surface),
            )
            .show(root.ctx(), |ui| dialog.show(ui, palette, doc));
        if modal.should_close() || modal.inner == Some(Action::Cancel) {
            self.reviews.cancel();
            return;
        }
        if matches!(dialog.state, State::Applying) && self.modal_input_pending(root.ctx()) {
            self.reviews.dialog = Some(dialog);
            root.ctx().request_repaint_after(Duration::from_millis(20));
            return;
        }
        let pending = self.reviews.job.is_some() || matches!(dialog.state, State::Queued);
        match self.reviews.advance(&mut dialog, doc, modal.inner) {
            Ok(Some(prepared)) => {
                let selection = self.editor_surface.current_selection();
                match self
                    .external_changes
                    .resolve(&mut self.session, *prepared, selection)
                {
                    Ok(result) => {
                        if result.previous_path.as_ref() != Some(&result.path) {
                            self.remember_recent(result.path);
                        }
                        self.reconcile_reloaded_document(result.document_id, None);
                        if result.selection.range.is_some() {
                            self.editor_surface.restore_selection(result.selection);
                        }
                        self.status = match (&dialog.operation, self.session[index].dirty) {
                            (Operation::Reload, _) => "已载入磁盘版本",
                            (Operation::Relink(_), true) => "已重新关联，合并内容尚未保存",
                            (Operation::Relink(_), false) => "已重新关联并与磁盘版本同步",
                            (_, true) => "合并已应用，尚未保存",
                            (_, false) => "已与磁盘版本同步",
                        }
                        .into();
                        // Even keeping the current text adopts a new baseline.
                        self.schedule_recovery_snapshot();
                        return;
                    }
                    Err(reason) => dialog.state = State::Failed(reason),
                }
            }
            Ok(None) => {}
            Err(message) => dialog.state = State::Failed(message),
        }
        if self.reviews.job.is_some() {
            root.ctx().request_repaint_after(Duration::from_millis(20));
        } else if pending || modal.inner.is_some() {
            root.ctx().request_repaint();
        }
        self.reviews.dialog = Some(dialog);
    }
}
