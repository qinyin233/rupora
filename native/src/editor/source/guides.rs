//! Source-only presentation. Line numbers are paint, never part of the buffer.
use super::*;

/// Highlight the current visual row beneath the text. Keep the gutter inside
/// the existing page margin, leaving all available width for narrow panes.
pub(super) fn paint(
    ui: &Ui,
    output: &egui::text_edit::TextEditOutput,
    palette: AppPalette,
    background: egui::layers::ShapeIdx,
) {
    let rows = &output.galley.rows;
    let clip = ui.clip_rect().intersect(output.text_clip_rect);
    if !clip.is_positive() || rows.is_empty() {
        return;
    }
    let origin = output.galley_pos;
    let start = rows.partition_point(|row| row.rect().bottom() + origin.y < clip.top());
    let end = rows.partition_point(|row| row.pos.y + origin.y <= clip.bottom());
    if start >= end {
        return;
    }
    let focused = output.response.has_focus();
    let active = text_edit_cursor_after_input(output)
        .filter(|cursor| focused && cursor.is_empty())
        .map(|cursor| output.galley.layout_from_cursor(cursor.primary).row);
    let left = origin.x - 8.;
    let font = FontId::monospace(11.5);
    let mut line = 1 + rows[..start].iter().filter(|r| r.ends_with_newline).count();
    let available = left - 7. - ui.clip_rect().left() - 3.;
    let digits = (line + end - start).ilog10() + 1;
    let numbers =
        available >= digits.max(3) as f32 * ui.fonts_mut(|fonts| fonts.glyph_width(&font, '0'));
    let painter = ui.painter();
    if numbers {
        painter.vline(
            left,
            clip.y_range(),
            Stroke::new(1., palette.border.gamma_multiply(0.7)),
        );
    }
    for i in start..end {
        let row = &rows[i];
        let rect = row.rect().translate(origin.to_vec2());
        let here = active == Some(i);
        if here {
            let row_rect = egui::Rect::from_x_y_ranges(left..=clip.right(), rect.y_range());
            painter.set(
                background,
                egui::Shape::rect_filled(row_rect, 2., palette.accent.gamma_multiply(0.065)),
            );
            painter.vline(left, rect.y_range(), Stroke::new(2., palette.accent));
        }
        if numbers && (i == 0 || rows[i - 1].ends_with_newline) {
            let color = if here {
                palette.accent
            } else {
                palette.secondary.gamma_multiply(0.85)
            };
            painter.text(
                egui::pos2(left - 7., rect.center().y),
                egui::Align2::RIGHT_CENTER,
                line.to_string(),
                font.clone(),
                color,
            );
        }
        if row.ends_with_newline {
            line += 1;
        }
    }
}
