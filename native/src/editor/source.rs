//! Source text editing and context commands.
use super::*;
use crate::document::SnapshotToken;

mod guides;
pub(super) mod paged;
mod syntax;

/// A character and its on-screen position survive wrapping changes. Avoid
/// retaining an old galley or walking its rows on unchanged frames.
pub(super) struct SourcePosition {
    token: SnapshotToken,
    width: f32,
    scale: f32,
    paged: bool,
    origin: f32,
    caret: Option<CCursor>,
    pub(super) anchor: CCursor,
    y: f32,
}

impl EditorSurface {
    pub(crate) fn source_location(&self, document: &Document) -> editing::location::Position {
        let cursor = self.editor_cursor.map_or(0, |range| range.primary.index.0);
        if self
            .source_position
            .as_ref()
            .is_some_and(|p| p.token == document.snapshot_token())
            && let Some(position) = self.source_layout.position(cursor)
        {
            return position;
        }
        editing::location::Position::at(&document.content, cursor)
    }

    fn track_source_position(
        &mut self,
        ui: &Ui,
        output: &egui::text_edit::TextEditOutput,
        token: SnapshotToken,
        allow_restore: bool,
    ) {
        let width = output.galley.job.wrap.max_width;
        let scale = ui.ctx().pixels_per_point();
        let paged = self.source_layout.is_active();
        let clip = ui.clip_rect();
        let origin = output.galley_pos.y - clip.top();
        let caret = text_edit_cursor_after_input(output).map(|range| range.primary);
        let relative_y = |cursor| output.galley.pos_from_cursor(cursor).center().y + origin;
        if let Some(old) = &self.source_position
            && old.token == token
        {
            let resized = old.width != width || old.scale != scale || old.paged != paged;
            if !resized && old.origin == origin && old.caret == caret {
                return;
            }
            // ScrollArea also applies this frame's wheel delta. Skipping the
            // wrap correction during inertia can move the caret pages away.
            if resized && allow_restore && old.origin < 0.0 {
                let desired = old.y.min(clip.height() * 0.95);
                let delta = desired - relative_y(old.anchor);
                ui.scroll_with_delta(egui::vec2(0.0, delta));
                if self.split_scroll_driver == SplitScrollDriver::Caret && caret == Some(old.anchor)
                {
                    self.split_preview_cursor = self.editor_cursor;
                }
                // Resizing can continue on the next frame. Record the
                // requested offset, not the old, pre-scroll visible line.
                self.source_position = Some(SourcePosition {
                    token,
                    width,
                    scale,
                    paged,
                    origin: origin + delta,
                    caret,
                    anchor: old.anchor,
                    y: desired,
                });
                return;
            }
        }
        let anchor = caret
            .filter(|cursor| (0.0..clip.height()).contains(&relative_y(*cursor)))
            .unwrap_or_else(|| output.galley.cursor_from_pos(egui::vec2(0.0, -origin)));
        self.source_position = Some(SourcePosition {
            token,
            width,
            scale,
            paged,
            origin,
            caret,
            anchor,
            y: relative_y(anchor),
        });
    }

    pub(super) fn edit_pane(
        &mut self,
        ui: &mut Ui,
        document: &mut Document,
        options: &EditorOptions<'_>,
        effects: &mut EditorOutput,
        scroll_offset: Option<f32>,
    ) -> PaneScroll {
        normalize_editor_input_line_endings(ui);
        self.finish_leading_ime_cancel(ui, document);
        if self.source_ime_session.is_some()
            && ui.input(|input| {
                input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Text(_)
                            | egui::Event::Paste(_)
                            | egui::Event::Cut
                            | egui::Event::Key { pressed: true, .. }
                            | egui::Event::PointerButton { pressed: true, .. }
                    )
                })
            })
        {
            // egui-winit filters keys consumed by the system IME. Ordinary
            // input that reaches the editor interrupts composition: restore
            // its durable selection before TextEdit executes the new action.
            self.source_ime_session = None;
            if let Some(editor_id) = self.editor_widget_id {
                let mut state = egui::text_edit::TextEditState::default();
                state.cursor.set_char_range(self.editor_cursor);
                state.store(ui.ctx(), editor_id);
            }
            self.ime_interrupted_frame = Some(ui.ctx().cumulative_frame_nr());
        }
        if take_leading_select_all(ui, self.editor_widget_id) {
            self.queue_editor_selection(0..document.content.chars().count());
        }
        if self.apply_leading_tab_input(ui, document) {
            effects.notice = "已修改缩进".to_owned();
        }
        let mut cursor_before = self.editor_cursor;
        let mut selection_before = cursor_before.map(cursor_range_to_char_range);
        let mut scroll_area = ScrollArea::vertical()
            .id_salt(("editor-scroll", document.id()))
            .animated(false);
        if let Some(offset) = scroll_offset {
            scroll_area = scroll_area.vertical_scroll_offset(offset);
        }
        let mut context_command = None;
        let palette = app_palette(options.dark);
        let viewport_height = ui.available_height();
        let output = scroll_area.show(ui, |ui| {
            let page_layout = document_page_layout(ui.available_width(), viewport_height);
            ui.add_space(page_layout.top_margin);
            ui.horizontal(|ui| {
                ui.add_space(page_layout.side_margin);
                document_page_frame(palette, &page_layout).show(ui, |ui| {
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.set_width(page_layout.content_width);
                        ui.set_min_height(page_layout.min_content_height);
                        let available =
                            Vec2::new(ui.available_width(), page_layout.min_content_height);
                        let row_height = ui.text_style_height(&egui::TextStyle::Monospace).max(1.0);
                        let desired_rows = (available.y / row_height).max(1.0) as usize;
                        let editor_id = ui.make_persistent_id(("editor", document.id()));
                        self.editor_widget_id = Some(editor_id);
                        let requested_cursor = self.pending_editor_cursor;
                        if let Some(cursor_range) = self.pending_editor_cursor.take() {
                            // A new source selection also ends any previous
                            // TextEdit composition after view/document changes.
                            let mut state = if self.source_ime_session.is_some() {
                                TextEdit::load_state(ui.ctx(), editor_id).unwrap_or_default()
                            } else {
                                egui::text_edit::TextEditState::default()
                            };
                            state.cursor.set_char_range(Some(cursor_range));
                            state.store(ui.ctx(), editor_id);
                            if !options.keep_selection_visible {
                                ui.memory_mut(|memory| memory.request_focus(editor_id));
                            }
                            self.editor_cursor = Some(cursor_range);
                        }
                        let input_action = editor_input_action(ui);
                        let (ime_action, ime_has_commit, starts_preedit) = ui.input(|input| {
                            (
                                ime_frame_action(&input.events),
                                input.events.iter().any(|event| matches!(event,
                                    egui::Event::Ime(egui::ImeEvent::Commit(text)) if !text.is_empty())),
                                input.events.iter().any(|event| matches!(event,
                                    egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) if !text.is_empty())),
                            )
                        });
                        let mut composition = self.source_ime_session.take()
                            .filter(|session| session.document_id == document.id());
                        if composition.is_none() && starts_preedit
                            && ui.memory(|memory| memory.has_focus(editor_id))
                        {
                            // A later accepted composition supersedes an
                            // earlier interruption within this native frame.
                            if ui.input(|input| input.focused) {
                                self.ime_interrupted_frame = None;
                            }
                            // TextEdit's internal focus survives window focus
                            // loss and can consume a late preedit. Keep that
                            // spelling out of the document even while unfocused.
                            composition = Some(SourceImeSession {
                                document_id: document.id(),
                                visual_content: document.content.clone(),
                                cursor_before,
                            });
                        }
                        let anchor = self.source_position.as_ref().filter(|old|
                            composition.is_none() && requested_cursor.is_none()
                                && scroll_offset.is_none() && old.token==document.snapshot_token());
                        self.source_layout.set_references(document.cached_references());
                        let mut editor_buffer = TrackingTextBuffer::new(
                            if let Some(session) = composition.as_mut() {
                                &mut session.visual_content
                            } else {
                                &mut document.content
                            },
                        );
                        let background = ui.painter().add(egui::Shape::Noop);
                        let highlights = EditorBackground::reserve(ui);
                        let output = self.source_layout.show(
                            ui, &mut editor_buffer, editor_id, desired_rows,
                            self.editor_cursor, anchor,
                        );
                        guides::paint(ui, &output, palette, background);
                        if let Some(cursor) = requested_cursor {
                            let cursor = text_edit_cursor_after_input(&output).unwrap_or(cursor);
                            let caret = output
                                .galley
                                .pos_from_cursor(cursor.primary)
                                .translate(output.galley_pos.to_vec2());
                            reveal_caret(ui, caret);
                        }
                        set_accessible_label(ui.ctx(), editor_id, "Markdown 源码编辑区");
                        if options.keep_selection_visible {
                            paint_inactive_selection(ui, &output, highlights);
                        }
                        let mut before_content = editor_buffer.take_before();
                        drop(editor_buffer);
                        if before_content.is_none() && composition.is_none() {
                            if let Some(index) = options.find.filter(|index| index.current(document.snapshot_token())) {
                                FindMarks { index, source: &document.content, palette }
                                    .source(ui, &output, highlights);
                            }
                            self.track_source_position(
                                ui,
                                &output,
                                document.snapshot_token(),
                                requested_cursor.is_none() && scroll_offset.is_none(),
                            );
                        } else {
                            self.source_position = None;
                        }
                        output.response.context_menu(|ui| {
                            if ui.button("撤销").clicked() {
                                context_command = Some(ContextCommand::Undo);
                                ui.close();
                            }
                            if ui.button("重做").clicked() {
                                context_command = Some(ContextCommand::Redo);
                                ui.close();
                            }
                            ui.separator();
                            if ui.button("粗体").clicked() {
                                context_command =
                                    Some(ContextCommand::Format(MarkdownCommand::Bold));
                                ui.close();
                            }
                            if ui.button("斜体").clicked() {
                                context_command =
                                    Some(ContextCommand::Format(MarkdownCommand::Italic));
                                ui.close();
                            }
                            if ui.button("链接").clicked() {
                                context_command =
                                    Some(ContextCommand::Format(MarkdownCommand::Link));
                                ui.close();
                            }
                            if ui.button("行内代码").clicked() {
                                context_command =
                                    Some(ContextCommand::Format(MarkdownCommand::InlineCode));
                                ui.close();
                            }
                            ui.separator();
                            if ui.button("粘贴剪贴板图片").clicked() {
                                context_command = Some(ContextCommand::PasteImage);
                                ui.close();
                            }
                            if ui.button("可视化编辑表格").clicked() {
                                context_command = Some(ContextCommand::EditTable);
                                ui.close();
                            }
                        });
                        let cursor_after = text_edit_cursor_after_input(&output);
                        let mut selection_after = cursor_after.map(cursor_range_to_char_range);
                        if let Some(session) = composition {
                            let defer = output.response.has_focus() && ui.input(|input| input.focused)
                                && matches!(ime_action, ImeFrameAction::Preedit | ImeFrameAction::None);
                            if defer {
                                self.source_ime_session = Some(session);
                                return;
                            }
                            if !ime_has_commit {
                                // Cancellation or loss of focus must not turn
                                // the displayed spelling into durable content.
                                let mut state = egui::text_edit::TextEditState::default();
                                state.cursor.set_char_range(self.editor_cursor);
                                state.store(ui.ctx(), editor_id);
                                return;
                            }
                            cursor_before = session.cursor_before;
                            selection_before = cursor_before.map(cursor_range_to_char_range);
                            before_content = Some(std::mem::replace(
                                &mut document.content, session.visual_content,
                            ));
                        }
                        if let Some(cursor_range) = cursor_after {
                            self.editor_cursor = Some(cursor_range);
                        }
                        // egui can surrender focus after accepting Tab. Finish
                        // the smart edit for input this widget already consumed.
                        let accepted_input =
                            output.response.has_focus() || output.response.changed();
                        let mut changed = output.response.changed();
                        // A composition is a single history transaction,
                        // independent of typing pauses or earlier plain input.
                        let mut kind = if ime_has_commit { EditKind::Other } else { EditKind::Typing };
                        let mut cursor_adjusted = false;
                        if accepted_input
                            && let (Some(url), Some(selection)) = (
                                input_action.pasted_text.as_deref(),
                                selection_before.clone(),
                            )
                            && !selection.is_empty()
                            && let Some(before_content) = before_content.as_ref()
                            && !selection_intersects_code(before_content, &selection)
                        {
                            let mut linked = before_content.clone();
                            if let Some(next) =
                                editing::paste_url_as_markdown_link(&mut linked, selection, url)
                            {
                                document.content = linked;
                                selection_after = Some(next);
                                kind = EditKind::Other;
                                changed = true;
                                cursor_adjusted = true;
                            }
                        } else if accepted_input
                            && input_action.tab
                            && let Some(before_content) = before_content.as_ref()
                        {
                            document.content.clone_from(before_content);
                            let selection = selection_before.clone().unwrap_or_else(|| {
                                let end = before_content.chars().count();
                                end..end
                            });
                            selection_after = Some(editing::indent_selected_lines(
                                &mut document.content,
                                selection,
                                input_action.shift,
                            ));
                            kind = EditKind::Other;
                            changed = true;
                            cursor_adjusted = true;
                        } else if accepted_input
                            && let (Some(typed), Some(selection)) =
                                (input_action.typed_text.as_deref(), selection_before.clone())
                            && let Some(before_content) = before_content.as_ref()
                        {
                            let mut paired = before_content.clone();
                            if let Some(next) =
                                editing::apply_smart_pair(&mut paired, selection, typed)
                            {
                                changed = paired != *before_content;
                                document.content = paired;
                                selection_after = Some(next);
                                kind = EditKind::Other;
                                cursor_adjusted = true;
                            }
                        } else if accepted_input
                            && changed
                            && input_action.enter
                            && let Some(cursor) = selection_after.as_ref().map(|range| range.end)
                            && let Some(next) =
                                editing::continue_markdown_line(&mut document.content, cursor)
                        {
                            selection_after = Some(next);
                            cursor_adjusted = true;
                        }

                        let direction = if cursor_adjusted { cursor_before } else { cursor_after };
                        let after = edit_selection(selection_after, direction);
                        if changed
                            && let Some(before_content) = before_content.take()
                            && document.record_with_selection(
                                before_content,
                                edit_selection(selection_before, cursor_before),
                                after.clone(),
                                kind,
                            )
                        {
                            effects.notice = edit_notice(document).to_owned();
                        }
                        if cursor_adjusted && after.range.is_some() {
                            self.restore_selection(after);
                        }
                    });
                });
            });
            ui.add_space(32.0);
        });
        if let Some(command) = context_command {
            self.apply_context_command(document, command, effects);
        }
        self.finish_deferred_command(document, effects);
        PaneScroll {
            offset: output.state.offset.y,
            maximum: (output.content_size.y - output.inner_rect.height()).max(0.0),
            hovered: ui
                .ctx()
                .pointer_hover_pos()
                .is_some_and(|position| output.inner_rect.contains(position)),
        }
    }
}
