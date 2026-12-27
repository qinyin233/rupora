//! Keep the image and its intended selection together. A delayed result
//! never targets a tab by index and never replaces a later selection.
mod bar;

use super::*;
use crate::{
    clipboard_image::{self, Prepared, Target},
    document::SnapshotToken,
};
use std::{
    ops::Range,
    thread::{self, JoinHandle},
};

#[derive(Default)]
pub(super) enum Paste {
    #[default]
    Idle,
    Writing {
        at: Place,
        worker: JoinHandle<Result<Prepared, String>>,
        started: Instant,
        discard: bool,
        manual: bool,
    },
    Ready {
        at: Place,
        image: Prepared,
        preview: Option<egui::TextureHandle>,
    },
    Notice {
        label: String,
        detail: String,
    },
}

pub(super) struct Place {
    token: SnapshotToken,
    selection: Range<usize>,
    base: PathBuf,
    mode: ViewMode,
}

impl Paste {
    pub(super) fn writing(&self) -> bool {
        matches!(self, Self::Writing { .. })
    }

    pub(super) fn needs_choice(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }

    pub(super) fn targets(&self, id: u64) -> bool {
        matches!(self,Self::Writing{at,..}|Self::Ready{at,..} if at.token.document_id()==id)
    }

    pub(super) fn finish(&mut self) {
        // Closing the native window can bypass the ordinary close request.
        if let Self::Writing { worker, .. } = std::mem::take(self) {
            let _ = worker.join();
        }
    }
}

impl RuporaApp {
    fn image_error(&mut self, detail: String) {
        self.waiting_to_exit = false;
        let reason = detail.split(['：', '。', '\n']).next().unwrap_or_default();
        self.paste = Paste::Notice {
            label: format!("图片未插入 · {reason}"),
            detail,
        };
    }

    pub(super) fn paste_clipboard_image(&mut self) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        if self.paste.writing() || self.paste.needs_choice() {
            self.status = "请先处理上一张图片".into();
            return;
        }
        if self.allow_close || self.waiting_to_exit {
            return;
        }
        if self.editor_surface.composing() {
            self.status = "请先完成输入法选字，再粘贴图片".into();
            return;
        }
        // A menu click takes keyboard focus. Keep typing available while
        // the worker prepares the image, including on clipboard errors.
        if !self.dialog_open() && !self.find_open {
            self.refocus_editor();
        }
        // Tests must never access the user's clipboard.
        #[cfg(test)]
        let image = arboard::ImageData {
            width: 1,
            height: 1,
            bytes: vec![18, 47, 95, 255].into(),
        };
        #[cfg(not(test))]
        let image = match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get_image())
        {
            Ok(image) => image,
            Err(error) => {
                self.image_error(format!("剪贴板中没有可用图片：{error}"));
                return;
            }
        };
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let target = if self.session[index].path.is_some() || self.workspace.is_some() {
            Target::Assets(self.preview_base_path(index), stamp)
        } else {
            let Some(path) = FileDialog::new()
                .set_title("保存剪贴板图片")
                .add_filter("PNG", &["png"])
                .set_file_name(format!("image-{stamp}.png"))
                .save_file()
            else {
                return;
            };
            match Target::selected(path) {
                Ok(target) => target,
                Err(error) => {
                    self.image_error(error);
                    return;
                }
            }
        };
        self.start_image(image, target);
    }

    pub(super) fn start_image(&mut self, image: arboard::ImageData<'static>, target: Target) {
        let manual = matches!(target, Target::Selected { .. });
        self.start_image_job(manual, move || clipboard_image::prepare(image, target));
    }

    fn start_image_job(
        &mut self,
        manual: bool,
        work: impl FnOnce() -> Result<Prepared, String> + Send + 'static,
    ) {
        if self.paste.writing() || self.paste.needs_choice() || self.allow_close {
            return;
        }
        let Some(index) = self.session.active_index() else {
            return;
        };
        let at = Place {
            token: self.session[index].snapshot_token(),
            selection: self.active_selection(index),
            base: self.preview_base_path(index),
            mode: self.state.view_mode,
        };
        #[cfg(test)]
        let gate = TEST_GATE.take();
        let worker = thread::Builder::new()
            .name("rupora-png".into())
            .spawn(move || {
                #[cfg(test)]
                if let Some(gate) = gate {
                    gate.recv_timeout(Duration::from_secs(30)).unwrap();
                }
                work()
            });
        match worker {
            Ok(worker) => {
                self.paste = Paste::Writing {
                    at,
                    worker,
                    manual,
                    discard: false,
                    started: Instant::now(),
                };
                self.status.clear();
            }
            Err(error) => self.image_error(format!("无法启动图片处理：{error}")),
        }
    }

    pub(super) fn poll_image(&mut self, ctx: &Context) {
        let Paste::Writing { worker, .. } = &self.paste else {
            return;
        };
        // Do not change the meaning of a button between pointer-down and
        // release, or before a queued keyboard/accessibility activation.
        if !worker.is_finished()
            || ctx.input(|i| {
                i.pointer.any_down()
                    || i.events.iter().any(|e| {
                        matches!(
                            e,
                            egui::Event::PointerButton { .. }
                                | egui::Event::AccessKitActionRequest(_)
                                | egui::Event::Key {
                                    key: Key::Enter | Key::Space,
                                    pressed: true,
                                    ..
                                }
                        )
                    })
            })
        {
            ctx.request_repaint_after(Duration::from_millis(16));
            return;
        }
        let Paste::Writing {
            at,
            worker,
            discard,
            ..
        } = std::mem::take(&mut self.paste)
        else {
            unreachable!()
        };
        let result = worker
            .join()
            .unwrap_or_else(|_| Err("图片处理异常中止，请重新粘贴".into()));
        if discard {
            self.status = "已取消粘贴图片".into();
            return;
        }
        let image = match result {
            Ok(image) => image,
            Err(error) => {
                self.image_error(error);
                return;
            }
        };
        let Some(index) = self.session.index_of(at.token.document_id()) else {
            self.image_error(if let Some(path) = image.saved() {
                format!("原文稿已关闭，图片已保存到 {}", path.display())
            } else {
                "原文稿已关闭，已取消粘贴图片".into()
            });
            return;
        };
        let unchanged = self.session.active_index() == Some(index)
            && self.session[index].snapshot_token() == at.token
            && self.state.view_mode == at.mode
            && self.preview_base_path(index) == at.base
            && self.active_selection(index) == at.selection;
        let quiet = !self.modal_input_pending(ctx)
            && ctx.memory(|m| {
                m.focused()
                    .is_none_or(|focused| Some(focused) == self.editor_surface.widget_id())
            })
            && !egui::Popup::is_any_open(ctx)
            && !self.find_open
            && !self.replaying_input
            && ctx.input(|i| {
                i.raw.dropped_files.is_empty()
                    && i.focused
                    && !i.events.iter().any(|e| {
                        matches!(e, egui::Event::PointerButton { .. } | egui::Event::Ime(_))
                    })
            });
        // An unanchored draft needs explicit consent before inserting a path
        // that includes local directories, even after the PNG itself is saved.
        let anchored = self.session[index].path.is_some() || self.workspace.is_some();
        let automatic = anchored && unchanged && quiet && self.can_place_image();
        let preview = (!automatic).then(|| {
            let pixels = &image.preview;
            ctx.load_texture(
                "paste preview",
                egui::ColorImage::from_rgba_unmultiplied(
                    [pixels.width() as usize, pixels.height() as usize],
                    pixels.as_raw(),
                ),
                egui::TextureOptions::LINEAR,
            )
        });
        self.paste = Paste::Ready { at, image, preview };
        if automatic {
            self.place_image();
        } else {
            self.waiting_to_exit = false;
        }
        ctx.request_repaint();
    }

    fn can_place_image(&self) -> bool {
        !self.allow_close
            && !self.dialog_open()
            && self.ordered_input_pass.is_none()
            && self.ordered_raw_input.is_empty()
            && !self.ordered_shell_pending
            && !self.editor_surface.composing()
    }

    pub(super) fn place_image(&mut self) {
        let Paste::Ready { at, .. } = &self.paste else {
            return;
        };
        let Some(index) = self.session.active_index() else {
            return;
        };
        if self.session[index].id() != at.token.document_id() || !self.can_place_image() {
            return;
        }
        let Paste::Ready { at, image, .. } = std::mem::take(&mut self.paste) else {
            unreachable!()
        };
        if image.saved().is_none()
            && (self.session[index].path.is_some() || self.workspace.is_some())
        {
            let root = self.preview_base_path(index);
            if root != at.base {
                self.start_image_job(false, move || image.restage(&root));
                return;
            }
        }
        let (width, height, bytes) = (image.width, image.height, image.bytes);
        let path = match image.publish() {
            Ok(path) => path,
            Err(error) => {
                self.image_error(error);
                return;
            }
        };
        if let Err(reason) = self.insert_resource(&path, None) {
            self.image_error(format!("{reason}。图片仍在 {}", path.display()));
            return;
        }
        self.status = format!("已插入图片 · {width} × {height}");
        if self.state.view_mode == ViewMode::Preview {
            self.execute(AppCommand::SetView(ViewMode::Edit));
        }
        if let Some(reason) = export::image_export_warning(&path, width, height, bytes) {
            self.paste = Paste::Notice {
                label: "原图已插入 · 超过导出限制".into(),
                detail: format!("{reason}。请换用较小的图片后再导出或打印。"),
            };
        }
    }

    pub(super) fn cancel_image(&mut self) {
        self.waiting_to_exit = false;
        match &mut self.paste {
            Paste::Writing {
                discard,
                manual: false,
                ..
            } => *discard = true,
            Paste::Ready { image, .. } => {
                self.status = if let Some(path) = image.saved() {
                    format!("未插入链接，图片已保存到 {}", path.display())
                } else {
                    "已取消粘贴图片".into()
                };
                self.paste = Paste::Idle;
            }
            Paste::Notice { .. } => self.paste = Paste::Idle,
            _ => {}
        }
    }
}

#[cfg(test)]
thread_local! {
    static TEST_GATE: std::cell::Cell<Option<std::sync::mpsc::Receiver<()>>> = const { std::cell::Cell::new(None) };
}
#[cfg(test)]
pub(super) fn hold_next_image() -> std::sync::mpsc::Sender<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    TEST_GATE.set(Some(rx));
    tx
}
