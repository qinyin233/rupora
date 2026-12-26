//! The native chooser runs on the window thread. From that point on, work
//! belongs to one snapshot regardless of later edits, tab changes or closes.
use super::*;
use export::background::{Destination, Job, Outcome};

#[derive(Default)]
pub(super) struct Exports {
    pub(super) job: Option<Job>,
    exit_after: bool,
    notice: Option<Notice>,
}

struct Notice {
    label: String,
    detail: String,
    failed: bool,
    since: Instant,
}

impl Exports {
    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub(super) fn defer_exit(&mut self) -> bool {
        self.exit_after = self.busy();
        self.exit_after
    }

    pub(super) fn take_exit(&mut self) -> bool {
        !self.busy() && std::mem::take(&mut self.exit_after)
    }

    pub(super) fn check_save_path(&self, path: &Path) -> Result<(), String> {
        use crate::document::absolute_path_identity;
        if let Some(pending) = self.job.as_ref().and_then(|job| job.destination.path())
            && (path == pending || absolute_path_identity(path) == absolute_path_identity(pending))
        {
            return Err(format!(
                "正在向此路径导出，请选择其他文件名：{}",
                path.display()
            ));
        }
        Ok(())
    }

    pub(super) fn show(&mut self, ui: &mut Ui, palette: AppPalette, status: &mut String) -> bool {
        if let Some(job) = &self.job {
            let phase = job.phase();
            let name = job.destination.name();
            let stage = phase.label();
            let detail = format!(
                "{name} · {}\n{stage}。使用开始时的文稿，后续编辑不会写入本次输出。",
                job.title
            );
            let label = if self.exit_after {
                if ui
                    .add(Button::new("继续编辑").truncate())
                    .on_hover_text("取消退出，保留当前任务")
                    .command_clicked()
                {
                    self.exit_after = false;
                }
                "完成后退出".to_owned()
            } else {
                if phase.can_cancel() {
                    let cancel = ui
                        .add(Button::new("取消").truncate())
                        .on_hover_text(format!("取消{name}"));
                    ui.ctx().accesskit_node_builder(cancel.id, |node| {
                        node.set_label(format!("取消{name}"))
                    });
                    if cancel.command_clicked() {
                        job.cancel();
                        ui.ctx().request_repaint();
                    }
                }
                if ui.available_width() >= 270.0 {
                    format!("{name} · {stage} · {}", job.title)
                } else if ui.available_width() >= 145.0 {
                    format!("{name} · {stage}")
                } else {
                    stage.to_owned()
                }
            };
            ui.add_space(8.);
            let r = ui
                .add(
                    egui::Label::new(RichText::new(label).size(12.).color(palette.accent))
                        .truncate(),
                )
                .on_hover_text(&detail);
            ui.ctx()
                .accesskit_node_builder(r.id, |node| node.set_description(detail));
            return true;
        }
        let Some(notice) = &self.notice else {
            return false;
        };
        if !notice.failed && notice.since.elapsed() >= Duration::from_secs(6) {
            self.notice = None;
            return false;
        }
        let close = ui
            .add(Button::new("关闭").truncate().frame(false))
            .on_hover_text("关闭导出提示");
        ui.ctx()
            .accesskit_node_builder(close.id, |node| node.set_label("关闭导出提示"));
        if close.command_clicked() {
            if *status == notice.detail {
                status.clear();
            }
            self.notice = None;
            return false;
        }
        ui.add_space(6.);
        if notice.failed {
            let detail = ui
                .add(Button::new("详情").truncate())
                .on_hover_text("查看导出失败原因");
            ui.ctx().accesskit_node_builder(detail.id, |node| {
                node.set_label("查看导出失败原因");
                node.set_description(notice.detail.clone());
            });
            // Consume keyboard activation before the editor receives it.
            detail.command_clicked();
            let width = (ui.ctx().content_rect().width() - 64.).clamp(150., 380.);
            egui::Popup::from_toggle_button_response(&detail)
                .layout(Layout::top_down(Align::Min))
                .width(width)
                .show(|ui| {
                    ui.set_max_width(width);
                    ui.strong(&notice.label);
                    ui.add_space(6.);
                    ui.add(egui::Label::new(&notice.detail).wrap().selectable(true));
                    ui.add_space(6.);
                    if ui.button("复制失败原因").command_clicked() {
                        ui.ctx().copy_text(notice.detail.clone());
                        ui.close();
                    }
                });
            ui.add_space(6.);
        }
        let color = if notice.failed {
            ui.visuals().warn_fg_color
        } else {
            palette.secondary
        };
        let label = RichText::new(&notice.label).size(12.).color(color);
        let r = ui
            .add(egui::Label::new(label).truncate())
            .on_hover_text(&notice.detail);
        ui.ctx()
            .accesskit_node_builder(r.id, |node| node.set_description(notice.detail.clone()));
        true
    }
}

impl RuporaApp {
    pub(super) fn request_export(&mut self, command: AppCommand) {
        if self.exporting.busy() || self.allow_close {
            return;
        }
        let Some(document) = self.session.active() else {
            return;
        };
        let (format, extensions): (&str, &[&str]) = match command {
            AppCommand::ExportHtml => ("HTML", &["html", "htm"]),
            AppCommand::ExportPdf => ("PDF", &["pdf"]),
            AppCommand::Print => {
                self.start_export(Destination::Print);
                return;
            }
            _ => return,
        };
        let mut file = PathBuf::from(document.title());
        file.set_extension(extensions[0]);
        let Some(path) = FileDialog::new()
            .add_filter(format, extensions)
            .set_file_name(file.to_string_lossy())
            .save_file()
        else {
            return;
        };
        self.start_export(if matches!(command, AppCommand::ExportHtml) {
            Destination::Html(path)
        } else {
            Destination::Pdf(path)
        });
    }

    pub(super) fn start_export(&mut self, destination: Destination) {
        if self.exporting.busy() || self.allow_close {
            return;
        }
        let Some(index) = self.session.active_index() else {
            return;
        };
        let name = destination.name();
        if let Some(path) = destination.path()
            && self.session.document_id_for_path(path).is_some()
        {
            self.export_notice(
                format!("{name}失败"),
                format!("目标是已打开的文稿，请选择其他文件名：{}", path.display()),
                true,
            );
            return;
        }
        let document = &self.session[index];
        match Job::start(
            document.snapshot(),
            document.title(),
            self.preview_base_path(index),
            self.state.dark,
            destination,
        ) {
            Ok(job) => {
                self.exporting.notice = None;
                self.exporting.job = Some(job);
            }
            Err(error) => self.export_notice(format!("{name}失败"), error, true),
        }
    }

    pub(super) fn poll_export(&mut self, ctx: &Context) {
        if let Some(job) = &self.exporting.job {
            if job.ready() {
                self.finish_export();
            } else {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
    }

    pub(super) fn finish_export(&mut self) {
        let Some(job) = self.exporting.job.take() else {
            return;
        };
        let name = job.destination.name();
        let initial = self
            .session
            .get(job.token.document_id())
            .is_none_or(|doc| doc.snapshot_token() != job.token);
        let title = job.title.clone();
        let print = matches!(job.destination, Destination::Print);
        match job.finish() {
            Ok(Outcome::Finished(path)) => {
                let action = if print {
                    "已提交打印".to_owned()
                } else {
                    format!("已{name}")
                };
                let which = if initial {
                    "（开始时的版本）"
                } else {
                    ""
                };
                self.export_notice(
                    format!("{action}{which} · {title}"),
                    format!("{action}{which}：{}", path.display()),
                    false,
                );
            }
            Ok(Outcome::Cancelled) => {
                let label = format!("已取消{name} · {title}");
                self.export_notice(label.clone(), label, false);
            }
            Err(error) => {
                let label = if print {
                    format!("打印异常 · {title}")
                } else {
                    format!("{name} 失败 · {title}")
                };
                self.export_notice(label, error, true);
            }
        }
    }

    fn export_notice(&mut self, label: String, detail: String, failed: bool) {
        if failed {
            self.exporting.exit_after = false;
            diagnostics::append_event("ERROR", &format!("{label} {detail}")).ok();
        }
        self.status = detail.clone();
        self.exporting.notice = Some(Notice {
            label,
            detail,
            failed,
            since: Instant::now(),
        });
    }
}
