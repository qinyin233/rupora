//! Read-only document preview with explicit edit and navigation outcomes.
use super::*;

impl EditorSurface {
    pub(super) fn preview_pane(
        &mut self,
        ui: &mut Ui,
        document: &mut Document,
        options: &EditorOptions<'_>,
        effects: &mut EditorOutput,
        scroll_offset: Option<f32>,
    ) -> PaneScroll {
        self.render_cache.begin_frame();
        let viewport_height = ui.available_height();
        let document_id = document.id();
        let token = document.snapshot_token();
        let view = document.render_view();
        let source = view.source;
        let references = view.references;
        let blocks = view.blocks;
        let split = options.mode == ViewMode::Split;
        let requested = if split {
            self.split_preview_cursor.take()
        } else {
            self.pending_editor_cursor.take()
        };
        let restore = self
            .pending_reading
            .take()
            .filter(|(snapshot, _)| !split && *snapshot == token && requested.is_some())
            .map(|(_, at)| at);
        let target_index =
            requested.map(|cursor| block_index_for_char(source, blocks, cursor.primary.index.0));
        let scroll_to_block = target_index.map(|index| blocks[index].id);
        let base_path = options.base_path;
        let prepared_document =
            self.render_cache
                .prepare_document(document_id, source, blocks, references.clone());
        let dark = options.dark;
        let palette = app_palette(options.dark);
        let marks = options
            .find
            .filter(|index| index.current(token))
            .map(|index| FindMarks {
                index,
                source,
                palette,
            });
        // Near the end of a document a heading may never reach the top.
        // Keep an explicit jump selected while its block is still visible.
        let jump = if split {
            None
        } else {
            scroll_to_block.or(self.preview_jump)
        };
        let mut visible_jump = None;
        let mut first_line = None;
        let mut task_toggle = None;
        let mut clicked_destination = None;
        let mut scroll_area = ScrollArea::vertical()
            .id_salt(("preview-scroll", document_id))
            // A resize correction must use the same frame's measured offset.
            // Smooth wheel deltas continue to come from egui input.
            .animated(false);
        if let Some(offset) = scroll_offset {
            scroll_area = scroll_area.vertical_scroll_offset(offset);
        }
        let output = scroll_area.show(ui, |ui| {
            let page_layout = document_page_layout(ui.available_width(), viewport_height);
            ui.add_space(page_layout.top_margin);
            ui.horizontal(|ui| {
                ui.add_space(page_layout.side_margin);
                document_page_frame(palette, &page_layout).show(ui, |ui| {
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.set_width(page_layout.content_width);
                        ui.set_min_height(page_layout.min_content_height);
                        let mut viewport = prepared_document.viewport(
                            ui,
                            viewport_height,
                            BlockPane::Preview,
                            scroll_to_block,
                            dark,
                            base_path,
                        );
                        if let Some(at) = restore {
                            viewport.restore_position(at);
                        } else if let Some(index) = target_index {
                            viewport.reveal(index);
                        } else if scroll_offset.is_some() {
                            viewport.cancel_restore();
                        }
                        while let Some((_, block, prepared)) = viewport.next(ui) {
                            let start = ui.next_widget_position().y;
                            let source_block = &source[block.range.clone()];
                            let preview_source = prepared.preview_source();
                            let code = fenced_code_content(source_block);
                            let preview = prepared.show(ui);
                            if let Some(marks) = marks
                                && !prepared.is_generated()
                            {
                                marks.preview(ui, block.range.start, &preview);
                            }
                            if visible_for_outline(ui, preview.rect) {
                                first_line.get_or_insert(block.line);
                                if jump == Some(block.id) {
                                    visible_jump = Some((block.id, block.line));
                                }
                            }
                            let response = ui.interact(
                                preview.rect,
                                ui.make_persistent_id((
                                    "native-preview-block",
                                    document_id,
                                    block.id,
                                )),
                                egui::Sense::click(),
                            );
                            let response = if let NativePointerMapping::Table(table) =
                                &preview.mapping
                                && !prepared.is_generated()
                            {
                                response.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::WidgetType::Button,
                                        true,
                                        "编辑表格",
                                    )
                                });
                                if response
                                    .hover_pos()
                                    .is_some_and(|position| table.link_at(position))
                                {
                                    response.on_hover_cursor(egui::CursorIcon::PointingHand)
                                } else {
                                    response.on_hover_text("双击单元格编辑表格")
                                }
                            } else {
                                response
                            };
                            if matches!(&preview.mapping, NativePointerMapping::Text(_)) {
                                set_markdown_preview_accessibility(
                                    &response,
                                    preview_source,
                                    &references,
                                );
                            }
                            if let Some(cursor) = requested
                                && restore.is_none()
                                && scroll_to_block == Some(block.id)
                            {
                                if !split
                                    && self.reveal_find
                                    && let Some(marks) = marks
                                {
                                    let projection = match &preview.mapping {
                                        NativePointerMapping::Text(text) => Some(&text.projection),
                                        NativePointerMapping::Table(table) => {
                                            Some(table.projection())
                                        }
                                        _ => None,
                                    };
                                    if prepared.is_generated()
                                        || marks.hidden(block.range.clone(), projection)
                                    {
                                        effects.commands.push(EditorCommand::RevealMatch);
                                    }
                                }
                                // A tall code block or paragraph can span many screens.
                                // Follow the projected row containing the source cursor.
                                let clip = ui.clip_rect();
                                let local = || {
                                    let start = source[..block.range.start].chars().count();
                                    cursor.primary.index.0.saturating_sub(start)
                                };
                                let target = match &preview.mapping {
                                    NativePointerMapping::Text(text)
                                        if !prepared.is_generated()
                                            && (self.reveal_find
                                                || preview.rect.height() >= clip.height()) =>
                                    {
                                        text.caret_rect(source_block, local())
                                    }
                                    NativePointerMapping::Table(table)
                                        if !prepared.is_generated() =>
                                    {
                                        table.reveal(ui.ctx(), source_block, local())
                                    }
                                    _ => preview.rect,
                                };
                                let visible = target.top() >= clip.top() - 1.0
                                    && (target.bottom() <= clip.bottom() + 1.0
                                        || target.height() >= clip.height()
                                            && target.top() < clip.bottom());
                                // Keep visible search hits in their context (including
                                // table headers) instead of aligning each one at the top.
                                let center = split || self.reveal_find;
                                if !center || !visible {
                                    let align = if center && target.height() < clip.height() {
                                        Align::Center
                                    } else {
                                        Align::Min
                                    };
                                    ui.scroll_to_rect(target, Some(align));
                                }
                                // Measuring nearby paragraphs may shift a distant jump.
                                // Retry against the new positions until the target is visible.
                                if !visible && clip.height() > 0.0 {
                                    if split {
                                        self.split_preview_cursor = requested;
                                    } else {
                                        self.pending_editor_cursor = requested;
                                    }
                                }
                            }
                            if !prepared.is_generated()
                                && let NativePointerMapping::Table(table) = &preview.mapping
                                && response.command_clicked()
                                && response
                                    .interact_pointer_pos()
                                    .is_none_or(|position| !table.link_at(position))
                            {
                                let position = response.interact_pointer_pos();
                                let local = position.map_or(0, |point| {
                                    preview.mapping.source_byte_at_position(
                                        preview_source,
                                        preview.rect,
                                        point,
                                    )
                                });
                                let at = source[..block.range.start + local].chars().count();
                                self.editor_cursor = Some(CCursorRange::one(CCursor::new(at)));
                                self.omitted_cell = position
                                    .and_then(|p| table.omitted_column(p))
                                    .map(|col| (token, at, col));
                                if response.double_clicked() || position.is_none() {
                                    effects.commands.push(EditorCommand::EditTable);
                                }
                            } else if response.clicked()
                                && let Some(position) = response.interact_pointer_pos()
                            {
                                let local_source_byte = preview.mapping.source_byte_at_position(
                                    preview_source,
                                    preview.rect,
                                    position,
                                );
                                if !prepared.is_generated()
                                    && let Some(updated) = markdown::toggle_task_marker_at(
                                        source_block,
                                        local_source_byte,
                                    )
                                {
                                    task_toggle = Some((block.range.clone(), updated));
                                } else if let Some(destination) =
                                    markdown::link_destination_with_references(
                                        preview_source,
                                        local_source_byte,
                                        &references,
                                    )
                                {
                                    clicked_destination = Some(destination);
                                }
                            }
                            if let Some(code) = code {
                                let _ = show_code_copy_button(
                                    ui,
                                    (document_id, block.id),
                                    preview.rect,
                                    code,
                                    palette,
                                );
                            }
                            ui.add_space(12.0);
                            viewport.finish_block(ui, start, Some(&prepared));
                        }
                        if !split {
                            self.reading = viewport.reading_position().map(|at| (token, at));
                        }
                        // During a history restore, this frame still clips
                        // against the page we're leaving. Keep its explicit
                        // destination until the new offset takes effect.
                        self.preview_jump = visible_jump
                            .map(|(id, _)| id)
                            .or(restore.and(scroll_to_block));
                        self.visible_line = visible_jump.map(|(_, line)| line).or(first_line);
                        ui.add_space(60.0);
                    });
                });
            });
            ui.add_space(40.0);
        });
        if let Some((range, updated)) = task_toggle {
            document.edit(EditKind::TaskList, None, |content| {
                content.replace_range(range, &updated);
                None
            });
            effects.notice = "已更新任务列表".to_owned();
        }
        if let Some(destination) = clicked_destination {
            effects.destination = Some(destination);
        }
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
