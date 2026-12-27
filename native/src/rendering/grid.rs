//! A grid shared by reading and writing. Keep source coordinates and
//! row measurements between frames, but only paint cells in the viewport.
use super::*;
use crate::{
    table::Alignment,
    wysiwyg::{ProjectedCell, ProjectedTable},
};
use egui::{Align, Pos2, Rect, ScrollArea, Sense, StrokeKind, pos2, vec2};
use std::ops::Range;

mod inline;
pub(crate) use inline::{ActiveCell, CellTarget};

const LINE: f32 = 23.0;
const PAD_X: f32 = 10.0;
const PAD_Y: f32 = 6.0;
const MIN_COLUMN: f32 = 56.0;

pub(super) struct Table {
    model: Rc<ProjectedTable>,
    metrics: RefCell<Option<Rc<Metrics>>>,
}

struct Metrics {
    width: f32,
    scale: f32,
    // Both include the trailing edge so the last cell needs no special case.
    x: Vec<f32>,
    y: Vec<f32>,
}

struct PaintedCell {
    index: usize,
    background: egui::layers::ShapeIdx,
    rect: Rect,
    position: Pos2,
    galley: Arc<egui::Galley>,
}

pub(crate) struct TablePreview {
    model: Rc<ProjectedTable>,
    metrics: Rc<Metrics>,
    cells: Vec<PaintedCell>,
    rect: Rect,
    clip: Rect,
    scroll: Option<egui::Id>,
}

impl Table {
    pub(super) fn parse(
        source: &str,
        references: &Arc<markdown::ReferenceDefinitions>,
    ) -> Option<Box<Self>> {
        let model = ProjectedTable::parse(source, references.clone())?;
        Some(Box::new(Self {
            model: Rc::new(model),
            metrics: RefCell::default(),
        }))
    }

    pub(super) fn first_cell_byte(&self) -> Option<usize> {
        let cell = self.model.cells.first()?;
        Some(self.model.source_byte(cell, 0))
    }

    pub(super) fn show(
        &self,
        ui: &mut Ui,
        owner: (u64, BlockId),
        palette: AppPalette,
    ) -> NativeBlockPreview {
        let (rect, table) = self.preview(ui, owner, palette, None);
        NativeBlockPreview {
            rect,
            mapping: NativePointerMapping::Table(table),
            atomic: false,
        }
    }

    fn preview(
        &self,
        ui: &mut Ui,
        owner: (u64, BlockId),
        palette: AppPalette,
        editing: Option<usize>,
    ) -> (Rect, Rc<TablePreview>) {
        let width = ui.available_width().max(1.0);
        let scale = ui.ctx().pixels_per_point();
        let metrics = {
            let mut last = self.metrics.borrow_mut();
            if last
                .as_ref()
                .is_none_or(|m| m.width != width || m.scale != scale)
            {
                *last = Some(Rc::new(Metrics::new(
                    ui,
                    &self.model,
                    width,
                    scale,
                    palette,
                )));
            }
            last.as_ref().unwrap().clone()
        };
        let size = metrics.size();
        let draw = |ui: &mut Ui| {
            let (_, rect) = ui.allocate_space(size);
            let mut preview = TablePreview {
                model: self.model.clone(),
                metrics,
                cells: vec![],
                rect,
                clip: ui.clip_rect().intersect(rect),
                scroll: None,
            };
            preview.paint(ui, palette, editing);
            preview
        };
        let (rect, preview) = if size.x > width + 0.5 {
            let result = ScrollArea::horizontal()
                .id_salt(("table-grid", owner))
                .max_width(width)
                .min_scrolled_width(width)
                .content_margin(Margin::ZERO)
                .animated(false)
                .show(ui, draw);
            let mut preview = result.inner;
            preview.scroll = Some(result.id);
            // ScrollArea's output reports its initial available height. Only
            // the x range is constrained here. The outer document scrolls y.
            let window = Rect::from_x_y_ranges(result.inner_rect.x_range(), preview.rect.y_range());
            preview.clip = preview.clip.intersect(window);
            (window.intersect(preview.rect), preview)
        } else {
            let preview = ui.push_id(("table-grid", owner), draw).inner;
            (preview.rect, preview)
        };
        (rect, Rc::new(preview))
    }
}

impl Metrics {
    fn size(&self) -> Vec2 {
        vec2(*self.x.last().unwrap(), *self.y.last().unwrap())
    }

    fn cell_rect(&self, origin: Pos2, index: usize) -> Rect {
        let columns = self.x.len() - 1;
        let (row, col) = (index / columns, index % columns);
        Rect::from_min_max(
            origin + vec2(self.x[col], self.y[row]),
            origin + vec2(self.x[col + 1], self.y[row + 1]),
        )
    }

    fn new(ui: &Ui, table: &ProjectedTable, width: f32, scale: f32, palette: AppPalette) -> Self {
        let columns = table.columns.len();
        let x = column_edges(ui, table, width, palette);
        let mut y = Vec::with_capacity(1 + table.cells.len() / columns);
        y.push(0.);
        let mut top = 0.;
        for row in table.cells.chunks_exact(columns) {
            let mut height = LINE;
            for (col, cell) in row.iter().enumerate() {
                let inner = x[col + 1] - x[col] - PAD_X * 2.;
                // Short values fit on one line without shaping every offscreen cell.
                if cell.visual.len() as f32 * 24. > inner || table.text(cell).contains('\n') {
                    let galley = layout_cell(ui, table, cell, col, inner, palette);
                    height = height.max(galley.size().y);
                }
            }
            top += height.ceil() + PAD_Y * 2.;
            y.push(top);
        }
        Self { width, scale, x, y }
    }
}

fn column_edges(ui: &Ui, table: &ProjectedTable, width: f32, palette: AppPalette) -> Vec<f32> {
    let count = table.columns.len();
    // Keep a readable minimum. Wide tables scroll inside the page instead of
    // forcing the document (and the opposite split pane) to grow.
    let min = if width < MIN_COLUMN * count as f32 {
        96.
    } else {
        MIN_COLUMN
    };
    let mut preferred = vec![min; count];
    for row in table.cells.chunks_exact(count).take(12) {
        for (col, cell) in row.iter().enumerate() {
            let natural = if cell.visual.len() > 48 {
                320.
            } else {
                layout_cell(ui, table, cell, col, f32::INFINITY, palette)
                    .size()
                    .x
            };
            preferred[col] = preferred[col].max((natural.ceil() + PAD_X * 2.).min(340.));
        }
    }
    let total = preferred.iter().sum::<f32>();
    let minimum = count as f32 * min;
    let width = if width < minimum { total } else { width };
    let mut x = Vec::with_capacity(count + 1);
    x.push(0.);
    let mut left = 0.;
    for preferred in preferred {
        left += if total <= width {
            preferred + (width - total) / count as f32
        } else {
            min + (preferred - min) * (width - minimum) / (total - minimum)
        };
        x.push(left.round());
    }
    x[count] = width;
    x
}

fn layout_cell(
    ui: &Ui,
    table: &ProjectedTable,
    cell: &ProjectedCell,
    col: usize,
    width: f32,
    palette: AppPalette,
) -> Arc<egui::Galley> {
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    job.first_row_min_height = LINE;
    job.halign = match table.columns[col] {
        Alignment::None | Alignment::Left => Align::Min,
        Alignment::Center => Align::Center,
        Alignment::Right => Align::Max,
    };
    let text = table.text(cell);
    let mut byte = 0;
    let mut character = 0;
    for run in table.runs(cell) {
        let end = byte + char_to_byte(&text[byte..], run.range.end - character);
        let mut format = visual_text_format(run.style, palette, None, false);
        format.font_id.size = if run.style.code { 14. } else { 15.5 };
        format.line_height = Some(LINE);
        format.background = if run.style.code {
            palette.code_bg
        } else {
            egui::Color32::TRANSPARENT
        };
        job.append(&text[byte..end], 0., format);
        byte = end;
        character = run.range.end;
    }
    ui.fonts_mut(|fonts| crate::typography::layout(fonts, job))
}

fn visible(edges: &[f32], min: f32, max: f32) -> Range<usize> {
    let first = edges.partition_point(|&edge| edge <= min).saturating_sub(1);
    let last = edges
        .partition_point(|&edge| edge < max)
        .min(edges.len() - 1);
    first..last
}

impl TablePreview {
    pub(crate) fn projection(&self) -> &VisualProjection {
        &self.model.projection
    }

    pub(crate) fn paint_find(
        &self,
        ui: &Ui,
        base: usize,
        marks: FindMarks<'_>,
        skip: Option<usize>,
    ) {
        for item in &self.cells {
            let cell = &self.model.cells[item.index];
            if cell.visual.is_empty() || skip == Some(cell.visual.start) {
                continue;
            }
            marks.projected(
                ui,
                base,
                &self.model.projection,
                cell.visual.start,
                find::Run {
                    galley: &item.galley,
                    background: item.background,
                    origin: item.position,
                    clip: item.rect.intersect(self.clip),
                },
            );
        }
    }

    fn paint(&mut self, ui: &Ui, palette: AppPalette, editing: Option<usize>) {
        let rect = self.rect;
        let painter = ui.painter().with_clip_rect(self.clip);
        let columns = self.model.columns.len();
        let count = self.model.cells.len() / columns;
        let clip = if ui.ctx().options(|o| o.screen_reader) {
            rect
        } else {
            self.clip
        };
        let rows = visible(
            &self.metrics.y,
            clip.top() - rect.top(),
            clip.bottom() - rect.top(),
        );
        let cols = visible(
            &self.metrics.x,
            clip.left() - rect.left(),
            clip.right() - rect.left(),
        );
        ui.ctx().accesskit_node_builder(ui.id(), |node| {
            node.set_role(egui::accesskit::Role::Table);
            node.set_row_count(count);
            node.set_column_count(columns);
            node.set_label(format!("表格，{columns} 列，{} 行数据", count - 1));
        });

        let line = Stroke::new(1., palette.border);
        painter.rect_filled(rect, 7., palette.surface);
        for row in rows {
            let top = rect.top() + self.metrics.y[row];
            let bottom = rect.top() + self.metrics.y[row + 1];
            let strip = Rect::from_x_y_ranges(rect.x_range(), top..=bottom);
            let header = row == 0;
            let hover = ui.rect_contains_pointer(strip);
            if header || hover || row % 2 == 0 {
                let color = if header {
                    palette.code_bg
                } else if hover {
                    palette.hover
                } else {
                    palette.canvas
                };
                let round = egui::CornerRadius {
                    nw: if header { 7 } else { 0 },
                    ne: if header { 7 } else { 0 },
                    sw: if row + 1 == count { 7 } else { 0 },
                    se: if row + 1 == count { 7 } else { 0 },
                };
                painter.rect_filled(strip, round, color);
            }
            if !header {
                painter.hline(rect.x_range(), top, line);
            }
            for col in cols.clone() {
                let index = row * columns + col;
                let bounds = self.metrics.cell_rect(rect.min, index);
                let cell = &self.model.cells[index];
                let inner = bounds.shrink2(vec2(PAD_X, PAD_Y));
                let galley = layout_cell(ui, &self.model, cell, col, inner.width(), palette);
                let x = match galley.job.halign {
                    Align::Min => inner.left(),
                    Align::Center => inner.center().x,
                    Align::Max => inner.right(),
                };
                let position = pos2(x, inner.center().y - galley.size().y / 2.);
                let background = painter.add(egui::Shape::Noop);
                if editing != Some(index) {
                    painter
                        .with_clip_rect(bounds)
                        .galley(position, galley.clone(), palette.text);
                }
                let id = ui.make_persistent_id(("cell", row, col));
                ui.interact(bounds, id, Sense::hover());
                ui.ctx().accesskit_node_builder(id, |node| {
                    node.set_role(if header {
                        egui::accesskit::Role::ColumnHeader
                    } else {
                        egui::accesskit::Role::Cell
                    });
                    node.set_row_index(row);
                    node.set_column_index(col);
                    node.set_label(self.model.text(cell));
                });
                self.cells.push(PaintedCell {
                    index,
                    background,
                    rect: bounds,
                    position,
                    galley,
                });
            }
        }
        for col in cols {
            if col != 0 {
                painter.vline(rect.left() + self.metrics.x[col], rect.y_range(), line);
            }
        }
        painter.rect_stroke(rect, 7., line, StrokeKind::Inside);
    }

    /// Clicking the padding of a link-only cell should edit the cell, not follow the link.
    pub(crate) fn link_at(&self, position: Pos2) -> bool {
        let Some(item) = self.cells.iter().find(|item| item.rect.contains(position)) else {
            return false;
        };
        let galley = &item.galley;
        if !galley
            .rect
            .translate(item.position.to_vec2())
            .contains(position)
        {
            return false;
        }
        let local = position - item.position;
        let cursor = galley.cursor_from_pos(local);
        let character = if local.x < galley.pos_from_cursor(cursor).center().x {
            cursor.index.0.saturating_sub(1)
        } else {
            cursor.index.0
        };
        self.model
            .runs(&self.model.cells[item.index])
            .any(|run| run.style.link && run.range.contains(&character))
    }

    fn nearest(&self, position: Pos2) -> Option<&PaintedCell> {
        self.cells.iter().min_by(|a, b| {
            pointer_rect_distance(a.rect, position)
                .total_cmp(&pointer_rect_distance(b.rect, position))
        })
    }

    pub(crate) fn omitted_column(&self, position: Pos2) -> Option<usize> {
        let item = self.nearest(position)?;
        self.model.cells[item.index]
            .omitted
            .then_some(item.index % self.model.columns.len())
    }

    pub(super) fn cell_projection(
        &self,
        source: &str,
        selection: &Range<usize>,
    ) -> Option<&VisualProjection> {
        let bytes = char_to_byte(source, selection.start)..char_to_byte(source, selection.end);
        self.model.active_cell_index(source, bytes, None)?;
        Some(&self.model.projection)
    }

    pub(super) fn source_byte(&self, position: Pos2) -> usize {
        let Some(item) = self.nearest(position) else {
            return 0;
        };
        let cursor = item.galley.cursor_from_pos(position - item.position);
        self.model
            .source_byte(&self.model.cells[item.index], cursor.index.0)
    }

    pub(crate) fn reveal(&self, ctx: &egui::Context, source: &str, local: usize) -> Rect {
        let byte = char_to_byte(source, local);
        let index = self
            .model
            .cells
            .partition_point(|cell| cell.source.end < byte)
            .min(self.model.cells.len() - 1);
        self.reveal_cell(ctx, byte, index)
    }

    fn reveal_cell(&self, ctx: &egui::Context, byte: usize, index: usize) -> Rect {
        let cell = &self.model.cells[index];
        let bounds = self.metrics.cell_rect(self.rect.min, index);
        if let Some(id) = self.scroll
            && let Some(mut state) = egui::scroll_area::State::load(ctx, id)
        {
            let delta = if bounds.left() < self.clip.left() {
                bounds.left() - self.clip.left()
            } else if bounds.right() > self.clip.right() {
                bounds.right() - self.clip.right()
            } else {
                0.
            };
            if delta.abs() > 1. {
                state.offset.x = (state.offset.x + delta).max(0.);
                state.store(ctx, id);
                ctx.request_repaint();
            }
        }
        if let Some(item) = self.cells.iter().find(|item| item.index == index) {
            let visual = self.model.projection.visual_char_for_source_byte(byte);
            let at = visual
                .saturating_sub(cell.visual.start)
                .min(cell.visual.len());
            item.galley
                .pos_from_cursor(CCursor::new(at))
                .translate(item.position.to_vec2())
        } else {
            bounds
        }
    }

    pub(super) fn paint_selection(&self, ui: &Ui, source: &str, selection: Range<usize>) {
        let selected = self.model.projection.visual_char_range(source, selection);
        for item in &self.cells {
            let range = &self.model.cells[item.index].visual;
            let start = selected.start.max(range.start);
            let end = selected.end.min(range.end);
            if start >= end {
                continue;
            }
            let mut galley = item.galley.clone();
            egui::text_selection::visuals::paint_text_selection(
                &mut galley,
                ui.visuals(),
                &CCursorRange::two(
                    CCursor::new(start - range.start),
                    CCursor::new(end - range.start),
                ),
                None,
            );
            ui.painter()
                .with_clip_rect(item.rect.intersect(self.clip))
                .galley(item.position, galley, ui.visuals().text_color());
        }
    }
}

#[cfg(test)]
mod tests;
