//! Spreadsheet-style navigation for the draft. Only visible rows and columns
//! need a TextEdit. The header and row numbers stay in the viewport.
use super::*;
use egui::{Align2, FontId, Id, Rect, Stroke, StrokeKind, pos2, vec2};

const ROW: f32 = 35.;
const HEADER: f32 = 68.;
const GUTTER: f32 = 53.;
const COLUMN: f32 = 148.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cell {
    row: usize,
    col: usize,
}

pub(super) struct Sheet {
    id: Id,
    active: Cell,
    reveal: bool,
    offset: Vec2,
    composing: bool,
}

impl Sheet {
    pub(super) fn new((row, col): (usize, usize)) -> Self {
        Self {
            // A reopened draft must not inherit a previous cell's undo stack.
            id: Id::new(("table-draft", Instant::now())),
            active: Cell { row, col },
            reveal: true,
            offset: Vec2::ZERO,
            composing: false,
        }
    }

    pub(super) fn focused(&self, id: Id) -> bool {
        self.id(self.active) == id
    }

    fn id(&self, cell: Cell) -> Id {
        self.id.with((cell.row, cell.col))
    }

    pub(super) fn request(&mut self, row: usize, col: usize) {
        self.active = Cell { row, col };
        self.reveal = true;
    }

    pub(super) fn position(&self) -> (usize, usize) {
        (self.active.row, self.active.col)
    }

    // Keep the current cell focused through this TextEdit pass. In a batch
    // containing text followed by Tab the text belongs to the original cell.
    fn navigate(
        &mut self,
        ui: &Ui,
        rows: usize,
        cols: usize,
        page: usize,
        apply: &mut bool,
    ) -> Option<Cell> {
        if !ui.memory(|m| m.has_focus(self.id(self.active))) {
            self.composing = false;
            return None;
        }
        let Cell { row, col } = self.active;
        let mut next = None;
        ui.input_mut(|input| {
            let mut ime = self.composing;
            for event in &input.events {
                if let egui::Event::Ime(action) = event {
                    ime = true;
                    self.composing =
                        matches!(action,egui::ImeEvent::Preedit{text,..} if !text.is_empty());
                }
            }
            input.events.retain(|event| {
                let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                else {
                    return true;
                };
                if ime {
                    return !matches!(key, Key::Enter | Key::Tab);
                }
                if modifiers.alt || next.is_some() {
                    return true;
                }
                let command = modifiers.command || modifiers.ctrl;
                let shift = modifiers.shift;
                next = match *key {
                    Key::Enter if command => {
                        *apply = true;
                        return false;
                    }
                    Key::Home if command => Some(Cell { row: 0, col: 0 }),
                    Key::End if command => Some(Cell {
                        row: rows,
                        col: cols - 1,
                    }),
                    _ if command => return true,
                    Key::Enter => Some(Cell {
                        row: if shift {
                            row.saturating_sub(1)
                        } else {
                            (row + 1).min(rows)
                        },
                        col,
                    }),
                    Key::PageDown => Some(Cell {
                        row: (row + page).min(rows),
                        col,
                    }),
                    Key::PageUp => Some(Cell {
                        row: row.saturating_sub(page),
                        col,
                    }),
                    Key::Tab if shift && col > 0 => Some(Cell { row, col: col - 1 }),
                    Key::Tab if shift && row > 0 => Some(Cell {
                        row: row - 1,
                        col: cols - 1,
                    }),
                    Key::Tab if !shift && col + 1 < cols => Some(Cell { row, col: col + 1 }),
                    Key::Tab if !shift && row < rows => Some(Cell {
                        row: row + 1,
                        col: 0,
                    }),
                    _ => return true,
                };
                false
            });
        });
        if next.is_some() {
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
        next
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        table: &mut MarkdownTable,
        height: f32,
        palette: AppPalette,
        apply: &mut bool,
    ) -> bool {
        let rows = table.rows.len();
        let cols = table.headers.len();
        let width = ui.available_width();
        let visible = ((width - GUTTER) / COLUMN).floor().clamp(1., cols as f32);
        let column = (width - GUTTER) / visible;
        let page = ((height - HEADER) / ROW).floor().max(1.) as usize;
        let next = self.navigate(ui, rows, cols, page, apply);
        let mut area = ScrollArea::both()
            .id_salt(self.id)
            .animated(false)
            .content_margin(Margin::ZERO)
            .max_height(height)
            .auto_shrink([false, false]);
        if self.reveal {
            let cell = self.active;
            let x = scroll_for(self.offset.x, cell.col, column, width - GUTTER, cols);
            let y = scroll_for(
                self.offset.y,
                cell.row.saturating_sub(1),
                ROW,
                height - HEADER,
                rows,
            );
            area = area.scroll_offset(vec2(x, y));
            // On the first sizing pass the window is not interactive yet.
            if ui.is_enabled() && ui.is_visible() && !ui.is_sizing_pass() {
                ui.memory_mut(|m| m.request_focus(self.id(cell)));
            }
            ui.ctx().request_repaint();
        }
        let mut changed = false;
        let output = area.show_viewport(ui, |ui, viewport| {
            let size = vec2(GUTTER + cols as f32 * column, HEADER + rows as f32 * ROW);
            let (_, bounds) = ui.allocate_space(size);
            let origin = bounds.min + viewport.min.to_vec2();
            let clip = ui
                .clip_rect()
                .intersect(Rect::from_min_size(origin, viewport.size()));
            let top = origin.y + HEADER;
            let left = origin.x + GUTTER;
            let first_row = (viewport.min.y / ROW).floor() as usize;
            let end_row = ((viewport.max.y - HEADER) / ROW).ceil() as usize;
            let first_col = (viewport.min.x / column).floor() as usize;
            let end_col = ((viewport.max.x - GUTTER) / column).ceil() as usize;
            let columns = first_col..end_col.min(cols);
            let mut body = ui.new_child(egui::UiBuilder::new().id_salt("values").max_rect(bounds));
            body.shrink_clip_rect(clip.with_min_x(left).with_min_y(top));
            let line = Stroke::new(1., palette.border);
            for i in first_row..end_row.min(rows) {
                let y = bounds.top() + HEADER + i as f32 * ROW;
                let row = Rect::from_min_size(pos2(origin.x, y), vec2(viewport.width(), ROW));
                let stripe = if self.active.row == i + 1 {
                    palette.accent_soft
                } else if i % 2 == 0 {
                    palette.surface
                } else {
                    palette.canvas
                };
                body.painter().rect_filled(row, 0., stripe);
                for col in columns.clone() {
                    let rect = Rect::from_min_size(
                        pos2(bounds.left() + GUTTER + col as f32 * column, y),
                        vec2(column, ROW),
                    );
                    changed |= self.edit(
                        &mut body,
                        Cell { row: i + 1, col },
                        rect,
                        &mut table.rows[i][col],
                        palette,
                    );
                    body.painter().vline(rect.right(), rect.y_range(), line);
                }
                body.painter().hline(row.x_range(), row.bottom(), line);
                let gutter = Rect::from_min_size(pos2(origin.x, y), vec2(GUTTER, ROW));
                let selected = self.active.row == i + 1;
                let painter = ui.painter().with_clip_rect(clip.with_min_y(top));
                painter.rect_filled(
                    gutter,
                    0.,
                    if selected {
                        palette.accent_soft
                    } else {
                        palette.code_bg
                    },
                );
                painter.text(
                    gutter.center(),
                    Align2::CENTER_CENTER,
                    (i + 1).to_string(),
                    FontId::proportional(12.),
                    if selected {
                        palette.accent
                    } else {
                        palette.secondary
                    },
                );
                painter.hline(gutter.x_range(), gutter.bottom(), line);
            }
            let header = Rect::from_min_size(origin, vec2(viewport.width(), HEADER));
            ui.painter().rect_filled(header, 0., palette.code_bg);
            ui.painter().text(
                pos2(origin.x + GUTTER / 2., origin.y + HEADER / 2.),
                Align2::CENTER_CENTER,
                "表头",
                FontId::proportional(12.),
                palette.secondary,
            );
            let mut head = ui.new_child(egui::UiBuilder::new().id_salt("header").max_rect(header));
            head.shrink_clip_rect(clip.with_min_x(left).with_max_y(top));
            for col in columns {
                let x = bounds.left() + GUTTER + col as f32 * column;
                let rect = Rect::from_min_size(pos2(x, origin.y), vec2(column, ROW));
                changed |= self.edit(
                    &mut head,
                    Cell { row: 0, col },
                    rect,
                    &mut table.headers[col],
                    palette,
                );
                let combo =
                    Rect::from_min_size(pos2(x + 6., rect.bottom() + 1.), vec2(column - 12., 26.));
                changed |= alignment(&mut head, combo, col, &mut table.alignments[col]);
                head.painter().vline(rect.right(), header.y_range(), line);
            }
            ui.painter().vline(left, clip.y_range(), line);
            ui.painter().hline(clip.x_range(), top, line);
            ui.painter().rect_stroke(clip, 3., line, StrokeKind::Inside);
        });
        self.offset = output.state.offset;
        if let Some(cell) = next {
            ui.memory_mut(|m| m.request_focus(self.id(cell)));
            self.request(cell.row, cell.col);
            ui.ctx().request_repaint();
        }
        changed
    }

    fn edit(
        &mut self,
        ui: &mut Ui,
        cell: Cell,
        rect: Rect,
        text: &mut String,
        palette: AppPalette,
    ) -> bool {
        let id = self.id(cell);
        if ui.memory(|m| m.has_focus(id)) {
            ui.painter()
                .rect_filled(rect.shrink(1.5), 4., palette.surface);
        }
        let field = TextEdit::singleline(text)
            .id(id)
            .font(egui::FontId::proportional(14.5))
            .return_key(None)
            .desired_width(rect.width() - 12.)
            .vertical_align(Align::Center)
            .frame(egui::Frame::new().inner_margin(Margin::symmetric(8, 6)));
        let response = ui.place(rect.shrink(2.), field);
        if self.reveal
            && self.active == cell
            && response.enabled()
            && ui.is_visible()
            && !ui.is_sizing_pass()
        {
            response.request_focus();
            self.reveal = false;
        }
        ui.ctx().accesskit_node_builder(id, |n| {
            n.set_label(if cell.row == 0 {
                format!("表头，第 {} 列", cell.col + 1)
            } else {
                format!("第 {} 行，第 {} 列", cell.row, cell.col + 1)
            });
        });
        if response.has_focus() {
            self.active = cell;
            ui.painter().rect_stroke(
                rect.shrink(1.5),
                4.,
                Stroke::new(1.5, palette.accent),
                StrokeKind::Inside,
            );
        } else if response.hovered() {
            ui.painter().rect_stroke(
                rect.shrink(1.5),
                4.,
                Stroke::new(1., palette.secondary),
                StrokeKind::Inside,
            );
        }
        response.changed()
    }
}

fn scroll_for(offset: f32, index: usize, stride: f32, viewport: f32, count: usize) -> f32 {
    let start = index as f32 * stride;
    let inner = (viewport - 10.).max(stride);
    let target = if start < offset || start + stride > offset + inner {
        start - (inner - stride) * 0.5
    } else {
        offset
    };
    target.clamp(0., (count as f32 * stride - viewport).max(0.))
}

fn alignment(ui: &mut Ui, rect: Rect, col: usize, value: &mut table::Alignment) -> bool {
    use table::Alignment::*;
    let mut combo = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("alignment", col))
            .max_rect(rect),
    );
    let before = *value;
    let label = |value| match value {
        None => "默认对齐",
        Left => "左对齐",
        Center => "居中",
        Right => "右对齐",
    };
    let output = egui::ComboBox::from_id_salt(("align", col))
        .selected_text(label(*value))
        .width(rect.width())
        .show_ui(&mut combo, |ui| {
            for align in [None, Left, Center, Right] {
                ui.selectable_value(value, align, label(align));
            }
        });
    ui.ctx().accesskit_node_builder(output.response.id, |n| {
        n.set_label(format!("第 {} 列对齐方式", col + 1));
        n.set_value(label(*value));
    });
    *value != before
}
