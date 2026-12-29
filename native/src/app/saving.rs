//! Native save prompts and document-level and session-level save operations.
use super::*;

fn choose_path(title: &str, as_utf8: bool) -> Option<PathBuf> {
    FileDialog::new()
        .set_title(if as_utf8 {
            "另存为 UTF-8"
        } else {
            "另存为"
        })
        .add_filter("Markdown", &["md", "markdown"])
        .set_file_name(title)
        .save_file()
}

// The generic Windows Yes/No dialog defaults to overwriting and ignores
// Escape. Give Cancel keyboard focus and require an explicit affirmative.
#[cfg(windows)]
fn confirm_overwrite(path: &Path, exists: bool) -> bool {
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::GetActiveWindow,
        WindowsAndMessaging::{IDOK, MB_DEFBUTTON2, MB_ICONWARNING, MB_OKCANCEL, MessageBoxW},
    };

    let question = if exists {
        "文件已被其他程序修改。选择“确定”将用当前文稿覆盖磁盘上的修改。\n选择“取消”可返回文稿，比较两个版本。"
    } else {
        "原文件已被移走或删除。选择“确定”将在原位置重新创建文件。\n选择“取消”可返回文稿，重新定位或另存为。"
    };
    let text: Vec<u16> = format!("{question}\n\n{}", path.display())
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: Both UTF-16 strings are NUL-terminated and live throughout
    // the synchronous call. The owner is this UI thread's active window
    // (or null, also accepted by MessageBoxW).
    unsafe {
        MessageBoxW(
            GetActiveWindow(),
            text.as_ptr(),
            windows_sys::w!("检测到外部修改"),
            MB_OKCANCEL | MB_DEFBUTTON2 | MB_ICONWARNING,
        ) == IDOK
    }
}

#[cfg(not(windows))]
fn confirm_overwrite(path: &Path, exists: bool) -> bool {
    let question = if exists {
        "文件已被其他程序修改。确定用 RUPORA 中的内容覆盖吗？"
    } else {
        "原文件已被移走或删除。确定在原位置重新创建吗？"
    };
    MessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title("检测到外部修改")
        .set_description(format!("{}\n\n{question}", path.display()))
        .set_buttons(MessageButtons::YesNo)
        .show()
        == MessageDialogResult::Yes
}

impl RuporaApp {
    pub(super) fn save_active(&mut self, force_dialog: bool) {
        self.save_active_with_encoding(force_dialog, None);
    }

    pub(super) fn save_active_with_encoding(
        &mut self,
        force_dialog: bool,
        encoding: Option<TextEncoding>,
    ) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        self.finish_saves();
        match self.try_save_document(
            index,
            force_dialog,
            encoding,
            choose_path,
            confirm_overwrite,
        ) {
            Ok(true) => self.save_recovery_snapshot(),
            Ok(false) => self.status = "已取消保存".to_owned(),
            Err(error) => self.show_error("保存失败", &error),
        }
    }

    /// Saving another tab does not change the active editor or its selection.
    /// False means the user cancelled a path or overwrite prompt.
    fn try_save_document(
        &mut self,
        index: usize,
        force_dialog: bool,
        encoding: Option<TextEncoding>,
        choose: impl FnOnce(&str, bool) -> Option<PathBuf>,
        confirm: impl FnOnce(&Path, bool) -> bool,
    ) -> Result<bool, String> {
        // A checkpoint of the old version must not commit after the new
        // file. Finish it before checking the save target and prompting.
        if let Some(result) = self.recovery_store.finish_write() {
            self.note_recovery_result(result);
        }
        if self.session[index].path.is_none() || force_dialog || encoding.is_some() {
            let Some(path) = choose(&self.session[index].title(), encoding.is_some()) else {
                return Ok(false);
            };
            self.save_to_selected_path(index, path, encoding)?;
        } else if !self.save_current_path(index, confirm)? {
            return Ok(false);
        }
        self.note_saved(index);
        Ok(true)
    }

    pub(super) fn note_saved(&mut self, index: usize) {
        let document = &self.session[index];
        let path = document
            .path
            .as_ref()
            .expect("successful save has a target");
        self.status = if document.dirty {
            format!(
                "仍有新修改未保存 · 已保存 {} 的此前版本 · {}",
                document.title(),
                path.display()
            )
        } else {
            format!(
                "已保存 {} · {} · {} · {}",
                document.title(),
                document.encoding.label(),
                document.line_ending.label(),
                path.display()
            )
        };
        self.file_notice =
            (!document.dirty).then(|| shell::FileNotice::new(document, "已保存", &self.status));
        self.saves.forget(document.id());
        self.recovered_copies.remove(&document.id());
        self.external_changes.forget(document.id());
        self.remember_recent(path.clone());
    }

    pub(super) fn save_current_path(
        &mut self,
        index: usize,
        confirm: impl FnOnce(&Path, bool) -> bool,
    ) -> Result<bool, String> {
        if let Some(path) = &self.session[index].path {
            self.exporting.check_save_path(path)?;
        }
        let document = &mut self.session[index];
        let id = document.id();
        document.save_with_conflict_check(document.encoding.clone(), |path, exists| {
            self.external_changes.mark_save_conflict(id, exists);
            Ok(confirm(path, exists))
        })
    }

    pub(super) fn save_to_selected_path(
        &mut self,
        index: usize,
        path: PathBuf,
        encoding: Option<TextEncoding>,
    ) -> Result<(), String> {
        // The native save dialog confirms replacement of an existing file.
        // An absent target must still reject a creator racing the actual write.
        self.exporting.check_save_path(&path)?;
        let overwrite_existing = path
            .try_exists()
            .map_err(|error| format!("无法检查保存目标 {}：{error}", path.display()))?;
        if self
            .session
            .document_id_for_path(&path)
            .is_some_and(|id| id != self.session[index].id())
        {
            return Err(format!(
                "另一篇已打开的文稿正在使用此路径，请选择其他文件名。\n\n{}",
                path.display()
            ));
        }
        if let Some(encoding) = encoding {
            self.session[index].save_as_with_encoding(path, overwrite_existing, encoding)
        } else {
            self.session[index].save_as(path, overwrite_existing)
        }
    }

    pub(super) fn save_all(&mut self) -> bool {
        match self.try_save_all(choose_path, confirm_overwrite) {
            Ok(saved) => saved,
            Err(error) => {
                self.show_error("全部保存未完成", &error);
                false
            }
        }
    }

    /// Each file has its own atomic commit. Stop at the first cancelled or
    /// failed save and keep all remaining drafts, including untitled ones.
    pub(super) fn try_save_all(
        &mut self,
        mut choose: impl FnMut(&str, bool) -> Option<PathBuf>,
        mut confirm: impl FnMut(&Path, bool) -> bool,
    ) -> Result<bool, String> {
        self.finish_saves();
        let pending = self.session.dirty_ids();
        if pending.is_empty() {
            self.status = "所有文稿均已保存".to_owned();
            return Ok(true);
        }

        // Protect the batch before opening any native dialogs. Refresh the
        // checkpoint once on every exit path, not once per file.
        self.save_recovery_snapshot();
        for (saved, id) in pending.iter().enumerate() {
            let index = self
                .session
                .index_of(*id)
                .expect("save does not close tabs");
            let result = self.try_save_document(index, false, None, &mut choose, &mut confirm);
            if !matches!(result, Ok(true)) {
                self.activate_document(index);
                let remaining = pending.len() - saved;
                self.status = format!("已保存 {saved} 篇，仍有 {remaining} 篇未保存");
                self.save_recovery_snapshot();
                return result.map_err(|error| {
                    format!(
                        "“{}”保存失败，仍有 {remaining} 篇未保存。\n\n{error}",
                        self.session[index].title()
                    )
                });
            }
        }
        self.status = format!("已保存全部 {} 篇文稿", pending.len());
        self.save_recovery_snapshot();
        Ok(true)
    }

    pub(super) fn resolve_exit(&mut self, decision: MessageDialogResult) -> bool {
        match decision {
            MessageDialogResult::Yes if self.save_all() => {}
            MessageDialogResult::No => self.discard_recovery_on_exit = true,
            _ => return false,
        }
        self.allow_close = true;
        true
    }

    pub(super) fn exit_draft_list(&self) -> String {
        let drafts = self.session.documents().iter().filter(|doc| doc.dirty);
        drafts
            .clone()
            .take(5)
            .map(|doc| {
                let title = doc.title();
                if let Some(path) = &doc.path
                    && drafts
                        .clone()
                        .any(|other| other.id() != doc.id() && other.title() == title)
                {
                    format!("• {}", path.display())
                } else {
                    format!("• {title}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    // One exit intent for all output jobs. A failure in either writer or
    // "continue editing" must cancel it even while another job is running.
    pub(super) fn defer_exit_for_writes(&mut self) -> bool {
        if self.paste.needs_choice() {
            self.waiting_to_exit = false;
            self.status = "请先插入或取消待处理的图片，再退出".into();
            return true;
        }
        self.waiting_to_exit = self.saves.busy() || self.exporting.busy() || self.paste.writing();
        self.waiting_to_exit
    }

    /// Returns whether this call already sent an explicit Close command.
    pub(super) fn confirm_application_close(&mut self, ctx: &Context) -> bool {
        let deferred = !self.saves.busy()
            && !self.exporting.busy()
            && !self.paste.writing()
            && std::mem::take(&mut self.waiting_to_exit);
        // A completed writer can coincide with incoming text or an IME
        // commit in this frame. The editor has not consumed it yet.
        if deferred
            && (Self::interacting(ctx)
                || self.editor_surface.composing()
                || self.replaying_input
                || !self.ordered_raw_input.is_empty())
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.status = "已取消退出，继续编辑".into();
            return false;
        }
        if self.allow_close || !(deferred || ctx.input(|input| input.viewport().close_requested()))
        {
            return false;
        }
        // The preview owns no edits. Never install it after the close decision.
        self.codecs.cancel();
        self.reviews.cancel();
        if self.defer_exit_for_writes() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.request_repaint();
            return false;
        }
        if let Some(editor) = self.link_editor.as_mut() {
            editor.defer_exit();
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.request_repaint();
            return false;
        }
        // The document can still be clean while the table window contains
        // unapplied changes. Resume the normal exit flow after that decision.
        if self
            .table_editor
            .as_mut()
            .is_some_and(TableEditorState::confirm_exit)
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.request_repaint();
            return false;
        }
        if !self.session.documents().iter().any(|doc| doc.dirty) {
            self.allow_close = true;
            if deferred {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            return deferred;
        }
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        self.resume_application_close(ctx)
    }

    pub(super) fn resume_application_close(&mut self, ctx: &Context) -> bool {
        if self.defer_exit_for_writes() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            return false;
        }
        let pending = self.session.dirty_ids();
        if pending.is_empty() {
            self.allow_close = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return true;
        }
        let names = self.exit_draft_list();
        let more = if pending.len() > 5 { "\n…" } else { "" };
        let decision = MessageDialog::new()
            .set_level(MessageLevel::Warning)
            .set_title("退出 RUPORA")
            .set_description(format!(
                "有 {} 篇文稿尚未保存。\n\n{names}{more}\n\n是：全部保存后退出\n否：放弃所有未保存的修改并退出\n取消：继续编辑",
                pending.len()
            ))
            .set_buttons(MessageButtons::YesNoCancel)
            .show();
        if self.resolve_exit(decision) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return true;
        }
        false
    }
}
