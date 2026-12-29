//! Serialize explicit writes. Editing can proceed against a newer revision,
//! but saving again must capture the text at the second command, not the
//! text present when the worker eventually becomes available.
use super::*;
use crate::document::saving::{SaveError, SaveJob};
use std::collections::BTreeMap;

const LARGE_SAVE: usize = 256 * 1024;
const MAX_QUEUED_BYTES: usize = 128 * 1024 * 1024;
const MAX_WAITING: usize = 16;

#[derive(Default)]
pub(super) struct SaveQueue {
    writing: Option<SaveJob>,
    waiting: VecDeque<DocumentSnapshot>,
    failures: BTreeMap<u64, String>,
}

impl SaveQueue {
    pub(super) fn busy(&self) -> bool {
        self.writing.is_some() || !self.waiting.is_empty()
    }

    fn first(&self) -> Option<u64> {
        self.writing
            .as_ref()
            .map(|job| job.token.document_id())
            .or_else(|| self.waiting.front().map(|s| s.token().document_id()))
    }

    pub(super) fn pending(&self, id: u64) -> bool {
        self.writing
            .as_ref()
            .is_some_and(|job| job.token.document_id() == id)
            || self.waiting.iter().any(|s| s.token().document_id() == id)
    }

    pub(super) fn forget(&mut self, id: u64) {
        self.failures.remove(&id);
    }

    /// If the budget is full the caller drains writes in order and uses
    /// the ordinary save path. Never drop another tab's accepted command.
    fn enqueue(&mut self, document: &mut Document) -> bool {
        let token = document.snapshot_token();
        let id = document.id();
        if self.writing.as_ref().is_some_and(|job| job.token == token)
            || self.waiting.iter().any(|s| s.token() == token)
        {
            return true;
        }
        let bytes = self.writing.as_ref().map_or(0, |job| job.bytes);
        let mut count = 0;
        let total = self
            .waiting
            .iter()
            .filter(|s| s.token().document_id() != id)
            .fold(bytes.saturating_add(document.content.len()), |n, s| {
                count += 1;
                n.saturating_add(s.text().len())
            });
        if count >= MAX_WAITING || total > MAX_QUEUED_BYTES {
            return false;
        }
        self.waiting.retain(|s| s.token().document_id() != id);
        document.finish_typing_group();
        self.waiting.push_back(document.snapshot());
        true
    }
}

impl Drop for SaveQueue {
    fn drop(&mut self) {
        // Normal shutdown drains the queue and reconciles every receipt.
        // During unwinding never release a document lock under a writer.
        if let Some(job) = self.writing.take() {
            job.wait();
        }
    }
}

impl RuporaApp {
    pub(super) fn request_save(&mut self) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        let document = &self.session[index];
        let Some(path) = document.path.as_deref() else {
            self.save_active(false);
            return;
        };
        // A short replacement can still require reading a large old file
        // or rebuilding the recovery checkpoint for other large drafts.
        let background = self.saves.busy()
            || self.recovery_store.writing()
            || matches!(document.encoding, TextEncoding::Legacy(_))
            || self
                .session
                .documents()
                .iter()
                .filter(|doc| doc.id() == document.id() || doc.dirty)
                .any(|doc| doc.content.len().max(doc.recovery_base_content().len()) >= LARGE_SAVE);
        if self.external_changes.has_conflict(document.id()) || !background {
            self.save_active(false);
            return;
        }
        if let Err(error) = self.exporting.check_save_path(path) {
            self.save_failed(document.id(), SaveError::Failed(error));
            return;
        }
        if !self.saves.enqueue(&mut self.session[index]) {
            self.save_active(false);
            return;
        }
        self.advance_saves(false);
    }

    pub(super) fn poll_saves(&mut self, ctx: &Context) {
        if self.saves.busy() {
            self.advance_saves(false);
            if self.saves.busy() {
                ctx.request_repaint_after(Duration::from_millis(25));
            }
        }
    }

    /// Save As, close and explicit Save All must observe every preceding
    /// commit before inspecting paths, dirty flags or recovery records.
    pub(super) fn finish_saves(&mut self) {
        if self.saves.busy() {
            self.advance_saves(true);
        }
    }

    fn advance_saves(&mut self, wait: bool) {
        // Never let a checkpoint using the previous baseline land after
        // this write. A normal Save just waits in the queue, off the UI path.
        if self.recovery_store.writing() {
            let result = if wait {
                self.recovery_store.finish_write()
            } else {
                self.recovery_store.poll_write()
            };
            let Some(result) = result else { return };
            self.note_recovery_result(result);
        }
        loop {
            if let Some(job) = self.saves.writing.take() {
                if !wait && !job.ready() {
                    self.saves.writing = Some(job);
                    return;
                }
                let id = job.token.document_id();
                if let Some(index) = self.session.index_of(id) {
                    match job.finish(&mut self.session[index]) {
                        Ok(()) => self.note_saved(index),
                        Err(error) => self.save_failed(id, error),
                    }
                } else {
                    job.wait();
                }
            }
            let Some(snapshot) = self.saves.waiting.pop_front() else {
                break;
            };
            let id = snapshot.token().document_id();
            let Some(document) = self.session.get(id) else {
                continue;
            };
            match SaveJob::start(document, snapshot) {
                Ok(job) => {
                    self.saves.writing = Some(job);
                    if !wait {
                        return;
                    }
                }
                Err(error) => self.save_failed(id, SaveError::Failed(error)),
            }
        }
        // Capture newer edits and other tabs against the new baseline.
        // Blocking callers are about to make their own closing decision.
        if wait {
            self.save_recovery_snapshot();
        } else {
            self.schedule_recovery_snapshot();
        }
    }

    fn save_failed(&mut self, id: u64, error: SaveError) {
        self.waiting_to_exit = false;
        let message = match error {
            SaveError::Conflict { exists } => {
                self.external_changes.mark_save_conflict(id, exists);
                // A queued write never implies approval to overwrite a new
                // disk version. Resume only through the confirmation flow.
                self.saves.waiting.retain(|s| s.token().document_id() != id);
                if exists {
                    "文件已被其他程序修改。请比较两个版本，或再次保存以确认是否覆盖。"
                } else {
                    "文件已被移动或删除。请重新关联、另存为，或再次保存以确认是否重建。"
                }
                .to_owned()
            }
            SaveError::Failed(message) => message,
        };
        self.status = format!("保存失败。{message}");
        self.saves.failures.insert(id, message);
    }

    pub(super) fn save_status(&mut self, ui: &mut Ui, palette: AppPalette) -> bool {
        if let Some(id) = self.saves.first()
            && let Some(document) = self.session.get(id)
        {
            ui.ctx().request_repaint_after(Duration::from_millis(25));
            let waiting = self.saves.waiting.len();
            let title = document.title();
            if self.exporting.busy() && !self.waiting_to_exit {
                // Keep the export cancellation button reachable.
                if ui.available_width() >= 340. {
                    ui.label(RichText::new("保存中").size(12.).color(palette.accent))
                        .on_hover_text(format!("正在保存 {title}"));
                    ui.add_space(10.);
                }
                return false;
            }
            let stage = if self.waiting_to_exit {
                if ui
                    .add(Button::new("继续编辑").truncate())
                    .on_hover_text("取消退出，保留已提交的保存任务")
                    .command_clicked()
                {
                    self.waiting_to_exit = false;
                }
                ui.add_space(6.);
                if self.exporting.busy() {
                    "全部完成后退出"
                } else {
                    "保存后退出"
                }
            } else if self.saves.writing.is_none() {
                "等待草稿备份"
            } else {
                "正在保存"
            };
            let label = if ui.available_width() < 115. {
                stage.into()
            } else if waiting > 0 && self.saves.writing.is_some() {
                format!("{stage} · 排队中 {waiting}")
            } else {
                format!("{stage} · {title}")
            };
            let path = document.path.as_deref().expect("queued path");
            let detail = format!(
                "{}\n正在写入点击保存时的内容。可以继续编辑，新修改需要再次保存。",
                path.display()
            );
            let label = ui
                .add(
                    egui::Label::new(RichText::new(label).size(12.).color(palette.accent))
                        .truncate(),
                )
                .on_hover_text(&detail);
            ui.ctx()
                .accesskit_node_builder(label.id, |node| node.set_description(detail));
            return true;
        }
        if self.exporting.busy() || self.saves.failures.is_empty() {
            return false;
        }
        let Some((&id, message)) = self
            .session
            .active_id()
            .and_then(|id| self.saves.failures.get_key_value(&id))
            .or_else(|| self.saves.failures.first_key_value())
        else {
            return false;
        };
        let Some(index) = self.session.index_of(id) else {
            self.saves.forget(id);
            return false;
        };
        let document = &self.session[index];
        let title = document.title();
        let path = document.path.as_deref().expect("failed path");
        let location = path.display().to_string();
        let reason = message.clone();
        let legacy = matches!(document.encoding, TextEncoding::Legacy(_));
        let detail = format!("{message}\n{location}");
        let label = format!("保存失败 · {title}");
        let button = ui
            .push_id(("save-error", id), |ui| {
                ui.add(
                    Button::new(
                        RichText::new(&label)
                            .size(12.)
                            .color(ui.visuals().warn_fg_color),
                    )
                    .truncate(),
                )
            })
            .inner
            .on_hover_text(&detail);
        ui.ctx().accesskit_node_builder(button.id, |node| {
            node.set_label(label);
            node.set_description(detail.clone());
        });
        button.command_clicked();
        let width = (ui.ctx().content_rect().width() - 64.).clamp(170., 380.);
        // Docking the shelf changes auto-generated widget IDs. Keep the
        // retry and conversion actions attached to this failed document.
        egui::Popup::from_toggle_button_response(&button)
            .id(egui::Id::new(("save-failure-menu", id)))
            .layout(Layout::top_down(Align::Min))
            .width(width)
            .show(|ui| {
                ui.set_max_width(width);
                ui.add_space(5.);
                ui.strong("保存失败，编辑内容已保留");
                ui.add_space(4.);
                ScrollArea::vertical()
                    .id_salt(("save-failure", id))
                    .max_height((ui.ctx().content_rect().height() - 180.).clamp(90., 220.))
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(&reason).wrap().selectable(true));
                        ui.add_space(6.);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&location).color(palette.secondary).size(12.),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    });
                ui.add_space(8.);
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if self.session.active_id() != Some(id)
                        && ui.button("查看文稿").command_clicked()
                    {
                        ui.close();
                        self.visit_document(index);
                    }
                    if ui.button("重试保存").command_clicked() {
                        ui.close();
                        self.visit_document(index);
                        self.request_save();
                    }
                    if legacy && ui.button("另存为 UTF-8…").command_clicked() {
                        ui.close();
                        self.visit_document(index);
                        self.save_active_with_encoding(true, Some(TextEncoding::Utf8));
                    }
                    if ui.button("另存为…").command_clicked() {
                        ui.close();
                        self.visit_document(index);
                        self.save_active(true);
                    }
                });
            });
        true
    }
}
