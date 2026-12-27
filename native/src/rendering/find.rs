//! Find geometry stays out of text layout, cached galleys and hit testing.
//! All matches are ranges in the original Markdown, including in a split view.
use super::*;
use crate::editing::find::FindIndex;
use egui::{Color32, Galley, Pos2, Rect, Shape, layers::ShapeIdx, text_edit::TextEditOutput};
use std::ops::Range;

#[derive(Clone, Copy)]
pub(crate) struct FindMarks<'a> {
    pub index: &'a FindIndex,
    pub source: &'a str,
    pub palette: AppPalette,
}

// Reserve the background before painting text, then position the marks
// using the actual laid-out glyphs. The text and syntax colors stay intact.
#[derive(Clone, Copy)]
pub(crate) struct EditorBackground {
    pub(crate) matches: ShapeIdx,
    selection: ShapeIdx,
}

impl EditorBackground {
    pub(crate) fn reserve(ui: &Ui) -> Self {
        Self {
            selection: ui.painter().add(Shape::Noop),
            matches: ui.painter().add(Shape::Noop),
        }
    }
}

pub(super) struct Run<'a> {
    pub background: ShapeIdx,
    pub galley: &'a Galley,
    pub origin: Pos2,
    pub clip: Rect,
}

impl<'a> Run<'a> {
    fn editor(output: &'a TextEditOutput, background: ShapeIdx) -> Self {
        Self {
            background,
            galley: &output.galley,
            // Match TextEdit's actual paint origin for centered and right-aligned cells.
            origin: output.galley_pos - egui::vec2(output.galley.rect.left(), 0.),
            clip: output.text_clip_rect,
        }
    }
}

pub(crate) fn paint_selection_range(
    ui: &Ui,
    output: &TextEditOutput,
    selection: Range<usize>,
    background: EditorBackground,
) {
    if let Some(rows) = Rows::visible(ui, Run::editor(output, background.selection)) {
        let fill = ui.visuals().selection.stroke.color.gamma_multiply(0.25);
        rows.paint(
            fill,
            Color32::TRANSPARENT,
            std::iter::once((selection, false)),
        );
    }
}

impl FindMarks<'_> {
    // Only an explicit search jump may reveal hidden Markdown. A normal
    // selection, view switch or history restore must keep the requested view.
    pub(crate) fn hidden(self, block: Range<usize>, projection: Option<&VisualProjection>) -> bool {
        let Some((hit, width)) = self.index.selected_bytes() else {
            return false;
        };
        let Some(projection) = projection else {
            return true;
        };
        if hit.start < block.start || hit.end > block.end {
            return true;
        }
        let local = hit.start - block.start..hit.end - block.start;
        let visual = projection.visual_char_for_source_byte(local.start)
            ..projection.visual_char_for_source_byte(local.end);
        visual.len() != width || projection.visual_source_bytes(visual) != local
    }

    pub(crate) fn source(self, ui: &Ui, output: &TextEditOutput, background: EditorBackground) {
        if let Some(rows) = Rows::visible(ui, Run::editor(output, background.matches)) {
            let selected = self.index.selected_char();
            let hits = self
                .index
                .in_chars(self.source, rows.chars.clone())
                .map(|r| {
                    let active = selected == Some(r.start);
                    (r, active)
                });
            rows.paint(self.palette.match_fill, self.palette.accent, hits);
        }
    }

    pub(crate) fn editor(
        self,
        ui: &Ui,
        base: usize,
        projection: &VisualProjection,
        offset: usize,
        output: &TextEditOutput,
        background: EditorBackground,
    ) {
        self.projected(
            ui,
            base,
            projection,
            offset,
            Run::editor(output, background.matches),
        );
    }

    pub(crate) fn preview(self, ui: &Ui, base: usize, preview: &NativeBlockPreview) {
        match &preview.mapping {
            NativePointerMapping::Text(text) => self.projected(
                ui,
                base,
                &text.projection,
                0,
                Run {
                    galley: &text.galley,
                    background: text.background,
                    origin: text.galley_pos,
                    clip: text.rect,
                },
            ),
            NativePointerMapping::Table(grid) => grid.paint_find(ui, base, self, None),
            _ => {}
        }
    }

    pub(super) fn projected(
        self,
        ui: &Ui,
        base: usize,
        projection: &VisualProjection,
        offset: usize,
        run: Run<'_>,
    ) {
        let Some(rows) = Rows::visible(ui, run) else {
            return;
        };
        let local =
            projection.visual_source_bytes(rows.chars.start + offset..rows.chars.end + offset);
        if local.is_empty() {
            return;
        }
        let selected = self.index.selected_byte();
        let visible = (base + local.start)..(base + local.end);
        let visual = |byte: usize| {
            projection
                .visual_char_for_source_byte(byte.saturating_sub(base))
                .saturating_sub(offset)
        };
        let hits = self.index.in_bytes(self.source, visible).filter_map(|hit| {
            let range = visual(hit.start)..visual(hit.end);
            // Delimiters and hidden destinations have no displayed glyph.
            (!range.is_empty()).then_some((range, selected == Some(hit.start)))
        });
        rows.paint(self.palette.match_fill, self.palette.accent, hits);
    }
}

struct Rows<'a> {
    run: Run<'a>,
    lines: Range<usize>,
    chars: Range<usize>,
    painter: egui::Painter,
}

impl<'a> Rows<'a> {
    fn visible(ui: &Ui, run: Run<'a>) -> Option<Self> {
        let clip = ui.clip_rect().intersect(run.clip);
        if !clip.is_positive() {
            return None;
        }
        let rows = &run.galley.rows;
        let start = rows.partition_point(|r| r.rect().bottom() + run.origin.y < clip.top());
        let end = rows.partition_point(|r| r.pos.y + run.origin.y <= clip.bottom());
        if start >= end {
            return None;
        }
        // Paged source galleys keep the glyph count of unpainted rows.
        let count = |range: Range<usize>| {
            rows[range]
                .iter()
                .map(|r| r.glyphs.len() + usize::from(r.ends_with_newline))
                .sum::<usize>()
        };
        let first = count(0..start);
        let chars = first..first + count(start..end);
        Some(Self {
            run,
            lines: start..end,
            chars,
            painter: ui.painter().with_clip_rect(clip),
        })
    }

    // Advance once through both sorted streams. Per-match layout_from_cursor
    // would repeatedly walk the full text before the visible rows.
    fn paint(
        self,
        fill: Color32,
        accent: Color32,
        hits: impl Iterator<Item = (Range<usize>, bool)>,
    ) {
        let mut shapes = Vec::new();
        let mut hits = hits.peekable();
        let mut first = self.chars.start;
        for row in &self.run.galley.rows[self.lines] {
            let end = first + row.glyphs.len();
            while let Some((hit, active)) = hits.peek() {
                if hit.start >= end {
                    break;
                }
                let a = hit.start.saturating_sub(first);
                let b = hit.end.min(end).saturating_sub(first);
                if a < b {
                    let mut rect = row.rect().translate(self.run.origin.to_vec2());
                    rect.max.x = rect.left() + row.x_offset(egui::text::CharIndex(b));
                    rect.min.x += row.x_offset(egui::text::CharIndex(a));
                    if rect.is_positive() {
                        shapes.push(Shape::rect_filled(rect, 2., fill));
                        if *active {
                            shapes.push(Shape::hline(
                                rect.x_range(),
                                rect.bottom() - 1.,
                                Stroke::new(2., accent),
                            ));
                        }
                    }
                }
                if hit.end > end {
                    break;
                }
                hits.next();
            }
            if hits.peek().is_none() {
                break;
            }
            first = end + usize::from(row.ends_with_newline);
        }
        if !shapes.is_empty() {
            self.painter.set(self.run.background, Shape::Vec(shapes));
        }
    }
}
