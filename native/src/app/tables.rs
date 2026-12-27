//! Draft table editing and guarded write-back to the originating document.
use super::*;
use crate::document::EditSelection;

mod sheet;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CloseRequest {
    Cancel,
    Exit,
}

pub(super) struct TableEditorState {
    pub(super) snapshot: DocumentSnapshot,
    pub(super) table: MarkdownTable,
    selection: EditSelection,
    extra_columns: usize,
    sheet: sheet::Sheet,
    changed: bool,
    closing: Option<CloseRequest>,
}

impl TableEditorState {
    pub(super) fn editing_cell(&self, id: egui::Id) -> bool {
        self.sheet.focused(id)
    }

    pub(super) fn confirm_exit(&mut self) -> bool {
        if self.changed && !self.unchanged() {
            self.closing = Some(CloseRequest::Exit);
            return true;
        }
        false
    }

    fn current(&self, session: &DocumentSession) -> bool {
        let token = self.snapshot.token();
        session
            .get(token.document_id())
            .is_some_and(|doc| doc.snapshot_token() == token)
    }

    fn unchanged(&self) -> bool {
        !self.table.range.is_empty()
            && table::editor_table(self.snapshot.text(), self.table.range.start)
                .is_ok_and(|(original, _)| original == self.table)
    }

    fn replacement(&self) -> (String, usize) {
        let range = &self.table.range;
        let text = self.snapshot.text();
        let mut output = self.table.to_markdown();
        // A single line break is still part of a GFM table. Supply only
        // the missing separators and keep the cursor inside the new table.
        if range.is_empty() {
            let left = &text[..range.start];
            if !left.is_empty() && !left.ends_with("\n\n") {
                output.insert_str(0, if left.ends_with('\n') { "\n" } else { "\n\n" });
            }
        }
        let cursor = text[..range.start].chars().count() + output.chars().count();
        if range.is_empty() {
            let right = &text[range.end..];
            if !right.is_empty() && !right.starts_with("\n\n") {
                output.push_str(if right.starts_with('\n') {
                    "\n"
                } else {
                    "\n\n"
                });
            }
        }
        (output, cursor)
    }
}

impl RuporaApp {
    pub(super) fn open_table_editor(&mut self) {
        if self.table_editor.is_some() {
            self.status = "已保留当前表格草稿，请先应用或取消".to_owned();
            return;
        }
        let Some(index) = self.session.active_index() else {
            return;
        };
        let selection = self.active_selection(index);
        let document = &self.session[index];
        let cursor = char_to_byte(&document.content, selection.start);
        match table::editor_table(&document.content, cursor) {
            Ok((table, extra_columns)) => {
                let mut cell = table::cell_at(&document.content, &table, cursor);
                if let Some(column) = self
                    .editor_surface
                    .omitted_column(document, selection.start)
                {
                    cell.1 = column;
                }
                self.editor_surface.cancel_focus_request();
                self.table_editor = Some(TableEditorState {
                    sheet: sheet::Sheet::new(cell),
                    changed: false,
                    closing: None,
                    snapshot: document.snapshot(),
                    table,
                    selection: self.editor_surface.history_selection(selection),
                    extra_columns,
                });
            }
            Err(reason) => self.status = reason.to_owned(),
        }
    }

    pub(super) fn table_editor_window(&mut self, root: &mut Ui) {
        let Some(state) = self.table_editor.as_mut() else {
            return;
        };
        let stale = !state.current(&self.session);
        let palette = app_palette(self.state.dark);
        let screen = root.ctx().content_rect();
        let max = Vec2::new(
            (screen.width() - 66.).max(370.),
            (screen.height() - 54.).max(300.),
        );
        let rows = state.table.rows.len();
        let cols = state.table.headers.len();
        let width = (cols as f32 * 158. + 55.).clamp(530., 830.).min(max.x);
        let height = (rows as f32 * 35. + 245.).clamp(320., 575.).min(max.y);
        let mut open = true;
        let mut apply = false;
        let mut cancel = false;
        let mut discard = false;
        let mut resume_exit = false;
        let mut copied = false;
        let title = self
            .session
            .get(state.snapshot.token().document_id())
            .map(|doc| doc.title())
            .unwrap_or_else(|| "文稿已关闭".to_owned());
        let name = if title.chars().count() > 24 {
            format!("{}…", title.chars().take(23).collect::<String>())
        } else {
            title
        };
        egui::Window::new(format!("编辑表格  ·  {name}"))
            .id(egui::Id::new("table-editor"))
            .default_pos(screen.center() - Vec2::new(width, height) * 0.5)
            .default_size([width, height])
            .min_size([max.x.min(470.), 300.])
            .max_size(max)
            .collapsible(false)
            .open(&mut open)
            .show(root.ctx(), |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6., 8.);
                ui.spacing_mut().interact_size.y = 28.;
                let (row, col) = state.sheet.position();
                ui.horizontal_wrapped(|ui| {
                    if app_action_button(ui, AppIcon::New, "增加行", false, palette, 99.)
                        .command_clicked()
                    {
                        state.table.add_row();
                        state.sheet.request(rows + 1, col);
                        state.changed = true;
                    }
                    if app_action_button(ui, AppIcon::New, "增加列", false, palette, 99.)
                        .command_clicked()
                    {
                        state.table.add_column();
                        state.sheet.request(0, cols);
                        state.changed = true;
                    }
                    ui.separator();
                    if ui
                        .add_enabled(rows > 0, Button::new("删除末行"))
                        .command_clicked()
                    {
                        state.table.remove_row();
                        state.sheet.request(row.min(rows.saturating_sub(1)), col);
                        state.changed = true;
                    }
                    if ui
                        .add_enabled(cols > 1, Button::new("删除末列"))
                        .command_clicked()
                    {
                        state.table.remove_column();
                        state.sheet.request(row, col.min(cols.saturating_sub(2)));
                        state.changed = true;
                    }
                    if ui.available_width() > 100. {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{} 行 × {} 列",
                                    state.table.rows.len(),
                                    state.table.headers.len()
                                ))
                                .color(palette.secondary)
                                .size(13.),
                            );
                        });
                    }
                });
                if stale {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        "目标文稿已更改或关闭。表格草稿已保留，可复制后再打开。",
                    );
                } else if state.extra_columns > 0 {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        format!(
                            "原表头少了 {} 列。草稿保留了这些列的数据。",
                            state.extra_columns
                        ),
                    );
                }
                let available = (ui.available_height().min(max.y) - 45.).max(124.);
                let grid_height = available.min(70. + 35. * state.table.rows.len().max(2) as f32);
                state.changed |=
                    state
                        .sheet
                        .show(ui, &mut state.table, grid_height, palette, &mut apply);
                let can_apply = !stale && !fields::busy(ui.ctx());
                ui.add_space(1.);
                ui.horizontal(|ui| {
                    if let Some(request) = state.closing {
                        let exit = request == CloseRequest::Exit;
                        ui.label(if exit {
                            "退出前处理表格草稿"
                        } else {
                            "放弃未应用的表格修改？"
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if exit
                                && ui
                                    .add_enabled(can_apply, Button::new("应用后退出"))
                                    .command_clicked()
                            {
                                apply = true;
                                resume_exit = true;
                            }
                            if ui
                                .button(if exit {
                                    "放弃草稿后退出"
                                } else {
                                    "放弃草稿"
                                })
                                .command_clicked()
                            {
                                discard = true;
                                resume_exit = exit;
                            }
                            if ui.button("继续编辑").command_clicked() {
                                state.closing = None;
                                state.sheet.request(row, col);
                            }
                        });
                        return;
                    }
                    if app_action_button(ui, AppIcon::Copy, "复制 Markdown", false, palette, 138.)
                        .command_clicked()
                    {
                        ui.ctx().copy_text(state.table.to_markdown());
                        copied = true;
                    }
                    if ui.available_width() > 410. {
                        ui.label(
                            RichText::new("Tab 切换单元格  ·  Enter 换行")
                                .size(12.)
                                .color(palette.secondary),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let apply_button =
                            Button::new(RichText::new("应用到正文").color(palette.surface))
                                .fill(palette.accent)
                                .min_size(Vec2::new(104., 32.));
                        if ui
                            .add_enabled(can_apply, apply_button)
                            .on_hover_text("Ctrl / ⌘ + Enter")
                            .command_clicked()
                        {
                            apply = true;
                        }
                        if ui
                            .add_sized([62., 32.], Button::new("取消"))
                            .command_clicked()
                        {
                            cancel = true;
                        }
                    });
                });
            });
        if copied {
            self.status = "已复制表格 Markdown".to_owned();
        }
        if apply && !stale && !fields::busy(root.ctx()) {
            self.apply_table_editor();
        } else if discard {
            self.table_editor = None;
            self.refocus_editor();
        } else if !open || cancel {
            if state.closing.is_some() {
                state.closing = None;
            } else if state.changed && !state.unchanged() {
                state.closing = Some(CloseRequest::Cancel);
                root.ctx().request_repaint();
            } else {
                self.table_editor = None;
                self.refocus_editor();
            }
        }
        if resume_exit && self.table_editor.is_none() {
            self.resume_application_close(root.ctx());
        }
    }

    pub(super) fn apply_table_editor(&mut self) {
        let Some(state) = self.table_editor.take() else {
            return;
        };
        let before = state.snapshot.text();
        let range = state.table.range.clone();
        if range.start > range.end
            || range.end > before.len()
            || !before.is_char_boundary(range.start)
            || !before.is_char_boundary(range.end)
        {
            self.status = "表格范围已失效，请重新打开表格编辑器。".to_owned();
            self.table_editor = Some(state);
            return;
        }
        if state.current(&self.session) && state.unchanged() {
            self.status = "表格内容未变".to_owned();
            return;
        }
        let (replacement, cursor) = state.replacement();
        let token = state.snapshot.token();
        match self.session.edit_if_current(
            token,
            EditKind::Format,
            state.selection.clone(),
            |text| {
                text.replace_range(range, &replacement);
                Some(cursor..cursor)
            },
        ) {
            Ok(_) => {
                self.finish_document_edit(token.document_id(), Some(cursor..cursor));
                self.status = "已应用可视化表格修改".to_owned();
            }
            Err(SnapshotApplyError::Closed) => {
                self.status = "目标文档已关闭，请重新打开表格编辑器。".to_owned();
                self.table_editor = Some(state);
            }
            Err(SnapshotApplyError::Changed) => {
                self.status = "文档或路径已发生变化，请重新打开表格编辑器。".to_owned();
                self.table_editor = Some(state);
            }
        }
    }
}
