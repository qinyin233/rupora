//! Stateful editor surface. Owns input, selection, IME and per-document view state.
//! External effects are returned to the shell after document edits have committed.
use crate::{
    document::{Document, EditKind, EditSelection, watch::ReloadEdit},
    editing::{self, MarkdownCommand, char_to_byte, line_break_before},
    editor_buffer::{TrackingTextBuffer, set_accessible_label},
    markdown::{self, BlockId},
    presentation::*,
    rendering::*,
    wysiwyg::{
        VisualProjection, complete_bare_fenced_code_after_typing, complete_block_enter,
        consume_paired_fenced_code_closer, fenced_code_content, fenced_code_language,
        is_fenced_code_block, move_across_hidden_inline_code_boundary, paragraph_after_fenced_code,
    },
};
use eframe::egui::{
    self, Align, FontId, Key, Layout, ScrollArea, Stroke, TextEdit, Ui, Vec2,
    text::{CCursor, CCursorRange},
};
use std::{collections::HashMap, path::Path, sync::Arc};
mod hybrid;
mod image_resize;
mod input;
mod navigation;
mod preview;
mod source;
use input::*;
pub(crate) use input::{EditIntent, cursor_range_to_char_range};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum ViewMode {
    Edit,
    Split,
    #[default]
    Hybrid,
    Preview,
}

pub(crate) struct EditorOptions<'a> {
    pub mode: ViewMode,
    pub dark: bool,
    pub base_path: &'a Path,
    pub find: Option<&'a editing::find::FindIndex>,
    /// A find field owns keyboard input while the document reveals the match.
    pub keep_selection_visible: bool,
}

fn paint_inactive_selection(
    ui: &Ui,
    output: &egui::text_edit::TextEditOutput,
    background: EditorBackground,
) {
    let Some(cursor) = text_edit_cursor_after_input(output) else {
        return;
    };
    if output.response.has_focus() || cursor.is_empty() {
        return;
    }
    paint_selection_range(ui, output, cursor_range_to_char_range(cursor), background);
}

pub(crate) enum EditorCommand {
    PasteImage,
    EditTable,
    QuickLink,
    RevealMatch,
}
enum ContextCommand {
    Undo,
    Redo,
    Format(MarkdownCommand),
    PasteImage,
    EditTable,
}

#[derive(Default)]
pub(crate) struct EditorOutput {
    pub notice: String,
    pub destination: Option<String>,
    pub commands: Vec<EditorCommand>,
}

fn edit_notice(document: &Document) -> &'static str {
    if document.dirty {
        "已修改"
    } else if document.path.is_none() {
        "空白文稿"
    } else {
        "与上次保存一致"
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct EditorBookmark {
    pub cursor: Option<CCursorRange>,
    pub scroll_ratio: f32,
    pub mode: Option<ViewMode>,
    pub reading: Option<(crate::document::SnapshotToken, ReadingPosition)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SplitScrollDriver {
    #[default]
    Caret,
    Editor,
    Preview,
}

#[derive(Clone, Copy, Debug, Default)]
struct PaneScroll {
    offset: f32,
    maximum: f32,
    hovered: bool,
}

// Use the painted text, excluding the space between blocks. A clipped
// sliver at the top should not keep the preceding section selected.
fn visible_for_outline(ui: &Ui, rect: egui::Rect) -> bool {
    let clip = ui.clip_rect();
    rect.bottom() > clip.top() + (rect.height() * 0.5).min(10.0) && rect.top() < clip.bottom()
}

fn reveal_caret(ui: &Ui, caret: egui::Rect) {
    // Keep local typing steady, but leave context on both sides of a distant
    // target reached through the outline, search or a view switch.
    let clip = ui.clip_rect();
    let nearby = clip.expand2(egui::vec2(0.0, clip.height() * 0.25));
    ui.scroll_to_rect(caret, (!nearby.intersects(caret)).then_some(Align::Center));
}

#[derive(Clone, Debug)]
struct HybridImeSession {
    document_id: u64,
    block_id: BlockId,
    base_source: String,
    visual_content: String,
}

struct SourceImeSession {
    document_id: u64,
    visual_content: String,
    cursor_before: Option<CCursorRange>,
}

#[derive(Clone, Copy, Debug)]
struct HybridPointerAnchor {
    document_id: u64,
    block_id: BlockId,
    source_char: usize,
    preview: bool,
    local: Option<CCursorRange>,
}

#[derive(Clone, Copy, Debug)]
struct HybridCrossSelection {
    document_id: u64,
    cursor: CCursorRange,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ImeFrameAction {
    #[default]
    None,
    Preedit,
    Commit,
    Cancel,
}

/// The source caret when editing, or the first visible block when reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OutlinePosition {
    Character(usize),
    Line(usize),
}

#[derive(Default)]
pub(crate) struct EditorSurface {
    last_edit: Option<EditIntent>,
    editor_cursor: Option<CCursorRange>,
    pending_editor_cursor: Option<CCursorRange>,
    focus_on_open: bool,
    reveal_find: bool,
    find_viewport: Option<(crate::document::SnapshotToken, usize, Vec2)>,
    suppress_wheel_tail: bool,
    editor_widget_id: Option<egui::Id>,
    inline_cell_id: Option<egui::Id>,
    // Several implicit GFM cells can share a single source caret at line end.
    omitted_cell: Option<(crate::document::SnapshotToken, usize, usize)>,
    deferred_command: Option<ContextCommand>,
    document_views: HashMap<u64, EditorBookmark>,
    hybrid_active: Option<(u64, BlockId)>,
    hybrid_ime_session: Option<HybridImeSession>,
    source_ime_session: Option<SourceImeSession>,
    source_position: Option<source::SourcePosition>,
    source_layout: source::paged::SourceLayout,
    visible_line: Option<usize>,
    preview_jump: Option<BlockId>,
    reading: Option<(crate::document::SnapshotToken, ReadingPosition)>,
    pending_reading: Option<(crate::document::SnapshotToken, ReadingPosition)>,
    ime_interrupted_frame: Option<u64>,
    hybrid_pointer_anchor: Option<HybridPointerAnchor>,
    image_drag: Option<image_resize::Drag>,
    hybrid_cross_selection: Option<HybridCrossSelection>,
    split_scroll_ratio: f32,
    split_scroll_driver: SplitScrollDriver,
    split_preview_cursor: Option<CCursorRange>,
    split_editor_maximum: f32,
    split_preview_maximum: f32,
    render_cache: RenderCache,
}

impl EditorSurface {
    pub(crate) fn refocus(&mut self) {
        // Opening a file or selecting a new tab can also request focus.
        // Let its first frame resolve the visual start before setting a caret.
        if !self.focus_on_open {
            self.select_cursor(
                self.editor_cursor
                    .unwrap_or_else(|| CCursorRange::one(CCursor::new(0))),
            );
        }
    }
    pub(crate) fn cancel_focus_request(&mut self) {
        self.focus_on_open = false;
        self.reveal_find = false;
        self.pending_reading = None;
        self.pending_editor_cursor = None;
        self.split_preview_cursor = None;
    }
    pub(crate) fn clear_selection(&mut self) {
        self.editor_cursor = None;
        self.cancel_focus_request();
    }
    pub(crate) fn composing(&self) -> bool {
        self.source_ime_session.is_some() || self.hybrid_ime_session.is_some()
    }

    pub(crate) fn cursor(&self) -> Option<CCursorRange> {
        self.editor_cursor
    }
    pub(crate) fn omitted_column(&self, document: &Document, cursor: usize) -> Option<usize> {
        self.omitted_cell
            .filter(|(token, at, _)| *token == document.snapshot_token() && *at == cursor)
            .map(|(_, _, col)| col)
    }
    pub(crate) fn editing_table_cell(&self, id: egui::Id) -> bool {
        self.inline_cell_id == Some(id)
    }
    pub(crate) fn widget_id(&self) -> Option<egui::Id> {
        self.editor_widget_id
    }
    pub(crate) fn selection(&self, document: &Document) -> std::ops::Range<usize> {
        self.editor_cursor
            .map(cursor_range_to_char_range)
            .map(|range| clamp_char_range(&document.content, range))
            .unwrap_or_else(|| {
                let end = document.content.chars().count();
                end..end
            })
    }
    pub(crate) fn current_selection(&self) -> EditSelection {
        edit_selection(
            self.editor_cursor.map(cursor_range_to_char_range),
            self.editor_cursor,
        )
    }
    pub(crate) fn history_selection(&self, range: std::ops::Range<usize>) -> EditSelection {
        edit_selection(Some(range), self.editor_cursor)
    }
    pub(crate) fn queue_editor_selection(&mut self, range: std::ops::Range<usize>) {
        self.select_cursor(directed_cursor(range, false));
    }
    pub(crate) fn select_match(&mut self, range: std::ops::Range<usize>) {
        self.queue_editor_selection(range);
        self.reveal_find = true;
    }
    pub(crate) fn select_cursor(&mut self, cursor: CCursorRange) {
        self.focus_on_open = false;
        self.reveal_find = false;
        self.pending_reading = None;
        self.editor_cursor = Some(cursor);
        self.pending_editor_cursor = Some(cursor);
    }
    pub(crate) fn reading_position(
        &self,
        token: crate::document::SnapshotToken,
    ) -> Option<ReadingPosition> {
        self.requested_or_visible_reading()
            .filter(|(snapshot, _)| *snapshot == token)
            .map(|(_, position)| position)
    }

    fn requested_or_visible_reading(
        &self,
    ) -> Option<(crate::document::SnapshotToken, ReadingPosition)> {
        self.pending_reading.or_else(|| {
            self.reading
                .filter(|_| self.pending_editor_cursor.is_none())
        })
    }

    /// The exact live snapshot also covers unnamed drafts. After a reload
    /// or restart, resolve the persisted location against the new blocks.
    pub(crate) fn restore_reading(
        &mut self,
        document: &mut Document,
        saved: Option<&ReadingBookmark>,
    ) {
        let token = document.snapshot_token();
        let live = self
            .document_views
            .get(&document.id())
            .and_then(|view| view.reading)
            .filter(|(snapshot, _)| *snapshot == token)
            .map(|(_, at)| at);
        if let Some(at) = live.or_else(|| saved?.resolve(document.render_view())) {
            self.cancel_focus_request();
            self.pending_reading = Some((token, at));
        }
    }

    pub(crate) fn restore_position(
        &mut self,
        cursor: CCursorRange,
        token: crate::document::SnapshotToken,
        column: Option<usize>,
        reading: Option<ReadingPosition>,
    ) {
        self.omitted_cell = column.map(|col| (token, cursor.primary.index.0, col));
        self.select_cursor(cursor);
        self.pending_reading = reading.map(|at| (token, at));
    }
    pub(crate) fn defer_history(&mut self, redo: bool) {
        self.deferred_command = Some(if redo {
            ContextCommand::Redo
        } else {
            ContextCommand::Undo
        });
    }
    pub(crate) fn defer_format(&mut self, command: MarkdownCommand) {
        self.deferred_command = Some(ContextCommand::Format(command));
    }
    pub(crate) fn outline_position(&self, mode: ViewMode) -> OutlinePosition {
        use OutlinePosition::{Character, Line};
        if let Some(cursor) = self.pending_editor_cursor {
            return Character(cursor.primary.index.0);
        }
        if mode == ViewMode::Edit
            || mode == ViewMode::Split && self.split_scroll_driver != SplitScrollDriver::Preview
        {
            if let Some(position) = &self.source_position {
                return Character(position.anchor.index.0);
            }
        } else if let Some(line) = self.visible_line {
            return Line(line);
        }
        Character(
            self.editor_cursor
                .map_or(0, |cursor| cursor.primary.index.0),
        )
    }
    pub(crate) fn change_mode(&mut self, mode: ViewMode) {
        self.reveal_find = false;
        self.image_drag = None;
        self.omitted_cell = None;
        self.inline_cell_id = None;
        self.visible_line = None;
        self.preview_jump = None;
        self.pending_reading = None;
        self.reading = None;
        self.pending_editor_cursor = self.editor_cursor;
        self.split_preview_cursor = None;
        self.source_position = None;
        self.source_layout = Default::default();
        self.source_ime_session = None;
        if mode != ViewMode::Hybrid {
            self.hybrid_ime_session = None;
        }
    }
    pub(crate) fn invalidate_content(&mut self) {
        self.image_drag = None;
        self.omitted_cell = None;
        self.inline_cell_id = None;
        self.visible_line = None;
        self.preview_jump = None;
        self.pending_reading = None;
        self.reading = None;
        self.split_preview_cursor = None;
        self.source_position = None;
        self.source_layout = Default::default();
        self.hybrid_active = None;
        self.hybrid_ime_session = None;
        self.source_ime_session = None;
        self.hybrid_pointer_anchor = None;
        self.hybrid_cross_selection = None;
    }
    /// Reconciles input state after a command or deferred result changes a document.
    pub(crate) fn document_edited(
        &mut self,
        document: &Document,
        selection: Option<std::ops::Range<usize>>,
    ) {
        self.invalidate_content();
        let selection = selection.unwrap_or_else(|| self.selection(document));
        let range = clamp_char_range(&document.content, selection);
        self.restore_selection(self.history_selection(range));
    }
    pub(crate) fn bookmark(&self) -> EditorBookmark {
        EditorBookmark {
            cursor: self.editor_cursor,
            scroll_ratio: self.split_scroll_ratio,
            mode: None,
            reading: self.requested_or_visible_reading(),
        }
    }
    pub(crate) fn remember(&mut self, document_id: u64, mode: ViewMode) -> EditorBookmark {
        let view = EditorBookmark {
            mode: Some(mode),
            ..self.bookmark()
        };
        self.document_views.insert(document_id, view);
        view
    }
    pub(crate) fn relocate_view(
        &mut self,
        document_id: u64,
        edit: ReloadEdit,
        active: Option<&mut Document>,
        mode: ViewMode,
    ) {
        if active.is_some() {
            self.remember(document_id, mode);
        }
        self.render_cache.forget_document(document_id);
        if let Some(view) = self.document_views.get_mut(&document_id)
            && let Some(cursor) = &mut view.cursor
        {
            (cursor.primary.index.0, cursor.secondary.index.0) =
                edit.relocate(cursor.primary.index.0, cursor.secondary.index.0);
        }
        let Some(document) = active else { return };
        let reading = self.requested_or_visible_reading();
        // A jump issued since the last paint already has a relocated
        // destination. Do not cancel it along with a hidden edit caret.
        let jumping = self.pending_editor_cursor.is_some() && reading.is_none();
        self.bind_document(Some(document), EditorBookmark::default());
        if mode == ViewMode::Preview && !jumping {
            // Scrolling through a preview does not move the hidden editing
            // caret. Restore the visible paragraph instead of seeking it.
            self.cancel_focus_request();
            if let Some((snapshot, at)) = reading
                && snapshot.document_id() == document_id
                && let Some(byte) = edit.block_start(at.source_byte)
                && let Some(position) = at.relocated(document.blocks(), byte)
            {
                self.pending_reading = Some((document.snapshot_token(), position));
            }
        }
    }
    pub(crate) fn forget(&mut self, document_id: u64) {
        self.document_views.remove(&document_id);
        self.render_cache.forget_document(document_id);
    }
    pub(crate) fn bind_document(
        &mut self,
        document: Option<&Document>,
        fallback: EditorBookmark,
    ) -> Option<ViewMode> {
        self.invalidate_content();
        self.editor_widget_id = None;
        self.focus_on_open = document.is_some_and(|d| d.path.is_some());
        self.deferred_command = None;
        self.editor_cursor = None;
        self.pending_editor_cursor = None;
        self.split_scroll_ratio = 0.0;
        self.split_editor_maximum = 0.0;
        self.split_preview_maximum = 0.0;
        self.split_scroll_driver = SplitScrollDriver::Caret;
        let document = document?;
        let saved = self
            .document_views
            .get(&document.id())
            .copied()
            .unwrap_or(fallback);
        if let Some(mut cursor) = saved.cursor {
            let len = document.content.chars().count();
            cursor.primary.index.0 = cursor.primary.index.0.min(len);
            cursor.secondary.index.0 = cursor.secondary.index.0.min(len);
            self.select_cursor(cursor);
        }
        self.split_scroll_ratio = saved.scroll_ratio.clamp(0.0, 1.0);
        saved.mode
    }
    pub(crate) fn apply_format(
        &mut self,
        document: &mut Document,
        command: MarkdownCommand,
    ) -> &'static str {
        let selection = self.selection(document);
        let mut next = selection.clone();
        let before = self.history_selection(selection.clone());
        let changed = document.edit_with_selection(EditKind::Format, before, |text| {
            next = editing::apply_markdown_command(text, selection, command);
            Some(next.clone())
        });
        if !changed {
            return "当前位置未应用格式";
        }
        self.document_edited(document, Some(next));
        "已应用 Markdown 格式"
    }
    fn apply_context_command(
        &mut self,
        document: &mut Document,
        command: ContextCommand,
        effects: &mut EditorOutput,
    ) {
        match command {
            ContextCommand::Undo => effects.notice = self.apply_history(document, false).to_owned(),
            ContextCommand::Redo => effects.notice = self.apply_history(document, true).to_owned(),
            ContextCommand::Format(MarkdownCommand::Link) => {
                effects.commands.push(EditorCommand::QuickLink)
            }
            ContextCommand::Format(command) => {
                effects.notice = self.apply_format(document, command).to_owned()
            }
            ContextCommand::PasteImage => effects.commands.push(EditorCommand::PasteImage),
            ContextCommand::EditTable => effects.commands.push(EditorCommand::EditTable),
        }
    }
    pub(crate) fn apply_history(&mut self, document: &mut Document, redo: bool) -> &'static str {
        let outcome = if redo {
            document.redo_selection()
        } else {
            let selection =
                (self.last_edit == Some(EditIntent::Extend)).then(|| self.current_selection());
            document.undo_with_selection(selection)
        };
        let Some(outcome) = outcome else {
            return if redo {
                "没有可重做的操作"
            } else {
                "没有可撤销的操作"
            };
        };
        self.invalidate_content();
        self.restore_selection(outcome);
        if redo { "已重做" } else { "已撤销" }
    }
    pub(crate) fn restore_selection(&mut self, selection: EditSelection) {
        if let Some(range) = selection.range {
            self.select_cursor(directed_cursor(range, selection.reversed));
        } else {
            self.clear_selection();
        }
    }
    fn finish_deferred_command(&mut self, document: &mut Document, output: &mut EditorOutput) {
        if let Some(command) = self.deferred_command.take() {
            self.apply_context_command(document, command, output);
        }
    }
    // Follow an explicit Find jump across reflow only. Scrolling away,
    // dismissing Find, or switching documents ends the follow.
    fn follow_find_after_resize(
        &mut self,
        ui: &Ui,
        document: &Document,
        options: &EditorOptions<'_>,
    ) {
        let previous = self.find_viewport.take();
        let Some(hit) = options.find.and_then(|index| index.selected_char()) else {
            return;
        };
        if !options.keep_selection_visible
            || !ui.is_enabled()
            || self.composing()
            || self.pending_reading.is_some()
        {
            return;
        }
        let token = document.snapshot_token();
        let size = ui.available_size();
        if !self.reveal_find {
            let Some((prior, at, old_size)) = previous else {
                return;
            };
            if prior != token
                || at != hit
                || ui.input(|i| {
                    i.pointer.is_decidedly_dragging() || i.smooth_scroll_delta().y != 0.0
                })
            {
                return;
            }
            if old_size != size && self.pending_editor_cursor.is_none() {
                self.pending_editor_cursor = self.editor_cursor;
                self.reveal_find = true;
            }
        }
        self.find_viewport = Some((token, hit, size));
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        document: &mut Document,
        options: EditorOptions<'_>,
    ) -> EditorOutput {
        self.follow_find_after_resize(ui, document, &options);
        // Start the caret on the first editable frame, never while loading:
        // programmatic edits with no selection still append before first paint.
        let opening = options.mode != ViewMode::Preview
            && std::mem::take(&mut self.focus_on_open)
            && self.editor_cursor.is_none()
            && !options.keep_selection_visible
            && ui.is_enabled()
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.memory(|m| m.top_modal_layer().is_none());
        if opening && matches!(options.mode, ViewMode::Edit | ViewMode::Split) {
            self.queue_editor_selection(0..0);
        }
        // A wheel notch decays over several frames. An explicit jump takes
        // priority over its remainder, including in the other split pane.
        // A fresh gesture must take control again immediately.
        if self.pending_editor_cursor.is_some() || self.suppress_wheel_tail {
            let hovered = ui.rect_contains_pointer(ui.available_rect_before_wrap());
            self.suppress_wheel_tail = ui.input_mut(|input| {
                if !input.is_scrolling() || input.time_since_last_scroll() == 0.0 {
                    return false;
                }
                if hovered {
                    input.smooth_scroll_delta.y = 0.0;
                }
                true
            });
        }
        // An outside click makes egui surrender TextEdit focus at allocation.
        // After toolbar/shelf actions, preserve the current editing target or
        // honour an explicit cursor request unless a different control took it.
        let handoff = options.mode != ViewMode::Preview
            && !options.keep_selection_visible
            && ui.is_enabled()
            && ui.input(|i| i.focused && i.pointer.any_click() && i.pointer.interact_pos().is_some())
            // A popup command may be over the editor on a different layer.
            && !ui.rect_contains_pointer(ui.max_rect())
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.memory(|m| {
                m.top_modal_layer().is_none()
                    && (opening
                        || self.pending_editor_cursor.is_some()
                        || self.editor_widget_id.is_some_and(|id| m.has_focus(id)))
            });
        let intent = ui.input(|i| i.events.iter().find_map(EditIntent::of));
        if let Some(intent) = intent {
            if intent != EditIntent::Extend
                && self.last_edit.is_none_or(|last| !intent.continues(last))
            {
                document.finish_typing_group();
            }
            self.last_edit = Some(intent);
        }
        let mut output = EditorOutput::default();
        match options.mode {
            ViewMode::Edit => {
                self.edit_pane(ui, document, &options, &mut output, None);
            }
            ViewMode::Preview => {
                self.preview_pane(ui, document, &options, &mut output, None);
            }
            ViewMode::Hybrid => self.hybrid_pane(ui, document, &options, &mut output, opening),
            ViewMode::Split => {
                let requested = self.pending_editor_cursor.is_some();
                let before = self.editor_cursor;
                let user_scroll = ui.input(|input| {
                    input.smooth_scroll_delta().y != 0.0 || input.pointer.is_decidedly_dragging()
                });
                if requested {
                    self.split_scroll_driver = SplitScrollDriver::Caret;
                }
                let editor_target = (self.split_scroll_driver == SplitScrollDriver::Preview)
                    .then_some(self.split_scroll_ratio * self.split_editor_maximum);
                let mut editor_scroll = PaneScroll::default();
                let mut preview_scroll = PaneScroll::default();
                let pane_bounds = ui.available_rect_before_wrap();
                let mut divider_x = pane_bounds.center().x;
                ui.columns(2, |columns| {
                    divider_x =
                        (columns[0].max_rect().right() + columns[1].max_rect().left()) * 0.5;
                    columns[0].push_id("source-pane", |ui| {
                        editor_scroll =
                            self.edit_pane(ui, document, &options, &mut output, editor_target);
                    });
                    // A keyboard jump identifies an exact source block. A scroll
                    // ratio can point to another section when wrapping differs.
                    if requested || self.editor_cursor != before {
                        self.split_scroll_driver = SplitScrollDriver::Caret;
                        self.split_preview_cursor = self.editor_cursor;
                    }
                    let preview_target = (self.split_scroll_driver == SplitScrollDriver::Editor)
                        .then_some(self.split_scroll_ratio * self.split_preview_maximum);
                    columns[1].push_id("preview-pane", |ui| {
                        preview_scroll =
                            self.preview_pane(ui, document, &options, &mut output, preview_target);
                    });
                });
                ui.painter().vline(
                    divider_x,
                    pane_bounds.y_range(),
                    Stroke::new(1.0, app_palette(options.dark).border),
                );
                self.split_editor_maximum = editor_scroll.maximum;
                self.split_preview_maximum = preview_scroll.maximum;
                if user_scroll && editor_scroll.hovered {
                    self.split_scroll_driver = SplitScrollDriver::Editor;
                    self.split_preview_cursor = None;
                } else if user_scroll && preview_scroll.hovered {
                    self.split_scroll_driver = SplitScrollDriver::Preview;
                    self.split_preview_cursor = None;
                }
                self.split_scroll_ratio = scroll_ratio(match self.split_scroll_driver {
                    SplitScrollDriver::Preview => preview_scroll,
                    _ => editor_scroll,
                });
            }
        }
        if handoff
            && let Some(id) = self.editor_widget_id
            && ui.memory(|m| m.focused().is_none())
        {
            ui.memory_mut(|m| m.request_focus(id));
            ui.ctx().request_repaint();
        }
        if self
            .editor_widget_id
            .is_some_and(|id| ui.memory(|memory| memory.has_focus(id)))
        {
            // egui-winit 0.35 passes `rect`, not `cursor_rect`, to the OS.
            // A multiline TextEdit's full rectangle puts Windows candidates
            // below the entire page instead of beside the current caret.
            ui.output_mut(|platform| {
                if let Some(ime) = platform.ime.as_mut() {
                    ime.rect = ime.cursor_rect;
                }
            });
        }
        // PlatformOutput replaces its IME field on later passes. Repeat this
        // frame's interruption so the final output still reaches the backend.
        if self.ime_interrupted_frame == Some(ui.ctx().cumulative_frame_nr()) {
            ui.memory_mut(|memory| memory.interrupt_ime());
        }
        // Virtualized reading jumps can require a second measurement.
        self.reveal_find &=
            options.mode == ViewMode::Preview && self.pending_editor_cursor.is_some();
        output
    }
}

#[cfg(test)]
#[path = "../paragraph_layout_tests.rs"]
mod paragraph_layout_tests;

#[cfg(test)]
mod input_tests;

#[cfg(test)]
mod session_tests;
