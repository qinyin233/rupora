//! Edit one cell on the same measured grid used for reading. The editor widget
//! uses cell-local offsets, while history, IME and formatting use block offsets.
use super::*;
use egui::{TextBuffer, TextEdit, UiBuilder, text_edit::TextEditOutput};

pub(crate) struct ActiveCell<'a> {
    grid: &'a Table,
    index: usize,
    caret: Option<usize>,
    owner: (u64, BlockId),
    palette: AppPalette,
}

pub(crate) enum CellTarget {
    Byte(usize, Option<usize>),
    Before,
    After,
}

pub(crate) struct InlineOutput {
    pub(crate) editor: TextEditOutput,
    pub(crate) background: EditorBackground,
    pub(crate) area: egui::Response,
    pub(crate) table: Rc<TablePreview>,
}

impl<'a> ActiveCell<'a> {
    pub(in crate::rendering) fn at(
        grid: &'a Table,
        source: &str,
        bytes: Range<usize>,
        omitted_column: Option<usize>,
        owner: (u64, BlockId),
        palette: AppPalette,
    ) -> Option<Self> {
        let caret = bytes.is_empty().then_some(bytes.start);
        let index = grid
            .model
            .active_cell_index(source, bytes, omitted_column)?;
        Some(Self {
            grid,
            index,
            caret,
            owner,
            palette,
        })
    }

    fn cell(&self) -> &ProjectedCell {
        &self.grid.model.cells[self.index]
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.cell().visual.is_empty()
    }

    pub(crate) fn visual_range(&self, source: &str, selection: Range<usize>) -> Range<usize> {
        let span = &self.cell().visual;
        if span.is_empty() {
            return span.clone();
        }
        let visual = self.projection().visual_char_range(source, selection);
        visual.start.clamp(span.start, span.end)..visual.end.clamp(span.start, span.end)
    }

    pub(crate) fn apply_edit(
        &self,
        source: &str,
        edited: &str,
        selection: Range<usize>,
    ) -> Option<crate::wysiwyg::VisualSourceEdit> {
        self.grid
            .model
            .edit(self.index, source, self.caret, edited, selection)
    }

    pub(crate) fn reveal(
        &self,
        table: &TablePreview,
        ctx: &egui::Context,
        source: &str,
        local: usize,
    ) -> Rect {
        table.reveal_cell(ctx, char_to_byte(source, local), self.index)
    }

    pub(crate) fn projection(&self) -> &VisualProjection {
        &self.grid.model.projection
    }

    /// TextEdit owns just this cell, including any IME composition. Borrow
    /// the adjacent values from the existing projection, within the same
    /// character limit as the rest of the document.
    pub(in crate::rendering) fn accessible_parts(&self, remaining: usize) -> (&str, &str) {
        let text = self.projection().text();
        let span = &self.cell().bytes;
        let before = &text[..span.start];
        let after = &text[span.end..];
        if before.len() + after.len() <= remaining {
            return (before, after);
        }
        let count = before.chars().count();
        let start = char_to_byte(before, count.saturating_sub(remaining));
        let end = char_to_byte(after, remaining.saturating_sub(count));
        (&before[start..], &after[..end])
    }

    pub(crate) fn offset(&self) -> usize {
        self.cell().visual.start
    }

    /// Keep movement inside a wrapped value with TextEdit. Only a cell
    /// boundary or a deliberate Tab/Enter should switch editor widgets.
    pub(crate) fn navigate(
        &self,
        ui: &Ui,
        key: egui::Key,
        shift: bool,
        caret: usize,
        empty: bool,
    ) -> Option<CellTarget> {
        use egui::Key;
        let model = &self.grid.model;
        let columns = model.columns.len();
        let cell = self.cell();
        let character = model
            .projection
            .visual_char_for_source_byte(caret)
            .saturating_sub(cell.visual.start)
            .min(cell.visual.len());
        let (back, step, position) = match key {
            Key::Tab => (shift, 1, 0),
            Key::Enter => (shift, columns, 0),
            _ if !empty || shift => return None,
            Key::ArrowLeft if character == 0 => (true, 1, usize::MAX),
            Key::ArrowRight if character == cell.visual.len() => (false, 1, 0),
            Key::ArrowUp | Key::ArrowDown => {
                let previous = key == Key::ArrowUp;
                if let Some(metrics) = self.grid.metrics.borrow().as_ref() {
                    let rect = metrics.cell_rect(Pos2::ZERO, self.index);
                    if rect.height() > LINE + 2. * PAD_Y + 0.5 {
                        let layout = layout_cell(
                            ui,
                            model,
                            cell,
                            self.index % columns,
                            rect.width() - 2. * PAD_X,
                            self.palette,
                        );
                        let row = layout.layout_from_cursor(CCursor::new(character)).row;
                        if previous && row > 0 || !previous && row + 1 < layout.rows.len() {
                            return None;
                        }
                    }
                }
                (previous, columns, character)
            }
            // Never erase a table's required paragraph separator with
            // Backspace at the first cell, or Delete at the last one.
            Key::Backspace if character == 0 => (true, 1, usize::MAX),
            Key::Delete if character == cell.visual.len() => (false, 1, 0),
            _ => return None,
        };
        let Some(index) = (if back {
            self.index.checked_sub(step)
        } else {
            self.index.checked_add(step)
        }) else {
            return Some(CellTarget::Before);
        };
        let Some(next) = model.cells.get(index) else {
            return Some(CellTarget::After);
        };
        Some(CellTarget::Byte(
            model.source_byte(next, position),
            next.omitted.then_some(index % columns),
        ))
    }

    pub(crate) fn label(&self) -> String {
        let cols = self.grid.model.columns.len();
        let row = self.index / cols;
        let col = self.index % cols + 1;
        if row == 0 {
            format!("表头，第 {col} 列")
        } else {
            format!("表格第 {row} 行，第 {col} 列")
        }
    }

    pub(crate) fn editor_id(&self, block: egui::Id) -> egui::Id {
        block.with(("inline-cell", self.index))
    }

    // Preedit may have replaced an arbitrarily long selection. The bytes on
    // both sides are unchanged, even if the candidate has a different length.
    pub(crate) fn span(&self, visual: &str) -> Option<Range<usize>> {
        let start = self.cell().bytes.start;
        let value = self.grid.model.cell_value(self.cell(), visual)?;
        Some(start..start + value.len())
    }

    pub(crate) fn show(
        &self,
        ui: &mut Ui,
        id: egui::Id,
        visual: &mut std::borrow::Cow<'_, str>,
    ) -> InlineOutput {
        let palette = self.palette;
        let (rect, table) = self.grid.preview(ui, self.owner, palette, Some(self.index));
        let area = ui
            .interact(
                rect,
                ui.make_persistent_id(("inline-table", self.owner)),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::Text);
        let model = &table.model;
        let columns = model.columns.len();
        let col = self.index % columns;
        let cell = self.cell();
        let bounds = table.metrics.cell_rect(table.rect.min, self.index);
        let inner = bounds.shrink2(vec2(PAD_X, PAD_Y));
        let clip = table.clip.intersect(bounds);
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
        child.set_clip_rect(clip);
        let original = table
            .cells
            .iter()
            .find(|item| item.index == self.index)
            .map(|item| item.galley.clone())
            .unwrap_or_else(|| layout_cell(ui, model, cell, col, inner.width(), palette));
        let align = original.job.halign;
        let mut layout = |ui: &Ui, buffer: &dyn TextBuffer, _width: f32| {
            if buffer.as_str() == model.text(cell) {
                return original.clone();
            }
            let mut job = LayoutJob::default();
            job.wrap.max_width = inner.width();
            job.first_row_min_height = LINE;
            job.halign = align;
            let mut format = original
                .job
                .sections
                .first()
                .map(|s| s.format.clone())
                .unwrap_or_default();
            format.line_height = Some(LINE);
            if original.job.sections.is_empty() {
                format.color = palette.text;
                format.font_id = FontId::proportional(15.5);
            }
            job.append(buffer.as_str(), 0., format);
            ui.fonts_mut(|fonts| crate::typography::layout(fonts, job))
        };
        let span = match visual {
            std::borrow::Cow::Borrowed(_) => cell.bytes.clone(),
            std::borrow::Cow::Owned(text) => self
                .span(text)
                .expect("the active cell owns the provisional text"),
        };
        let mut buffer = visual[span.clone()].to_owned();
        let background = EditorBackground::reserve(&child);
        let editor = TextEdit::multiline(&mut buffer)
            .id(id)
            .frame(egui::Frame::NONE)
            .desired_width(inner.width())
            .min_size(inner.size())
            .desired_rows(1)
            .horizontal_align(align)
            .vertical_align(Align::Center)
            .layouter(&mut layout)
            .lock_focus(true)
            .show(&mut child);
        if editor.response.changed() {
            visual.to_mut().replace_range(span, &buffer);
        }
        if editor.response.has_focus() {
            ui.painter().with_clip_rect(clip).rect_stroke(
                bounds.shrink(1.),
                4.,
                Stroke::new(1.5, palette.accent),
                StrokeKind::Inside,
            );
        }
        InlineOutput {
            editor,
            background,
            area,
            table,
        }
    }
}
