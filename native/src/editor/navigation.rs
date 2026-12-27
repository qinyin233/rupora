//! Move the document caret through the projected text of neighboring blocks.
use super::*;
use crate::document::DocumentRenderView;

fn layout(ui: &Ui, text: &str, projection: &VisualProjection, dark: bool) -> Arc<egui::Galley> {
    let palette = app_palette(dark);
    let width = (document_page_layout(ui.available_width(), ui.available_height()).content_width
        - hybrid::hybrid_editor_frame(text, palette)
            .total_margin()
            .sum()
            .x)
        .max(0.0);
    if is_fenced_code_block(text) {
        syntax_highlighted_code_layout(
            ui,
            projection.text(),
            width,
            palette,
            fenced_code_language(text),
        )
    } else {
        wysiwyg_layout(ui, projection.text(), projection, width, palette, true)
    }
}

/// A forward selection through a whole fence ends just after the closing
/// marker. Ordinary insertion at that byte belongs to the next paragraph.
pub(super) fn moving_block_index(
    source: &str,
    blocks: &[markdown::MarkdownBlock],
    cursor: CCursorRange,
) -> usize {
    let index = block_index_for_char(source, blocks, cursor.primary.index.0);
    if cursor.primary.index > cursor.secondary.index && index > 0 {
        let prev = &blocks[index - 1].range;
        if char_to_byte(source, cursor.primary.index.0) == prev.end
            && is_fenced_code_block(&source[prev.clone()])
        {
            return index - 1;
        }
    }
    index
}

fn neighboring_caret(
    ui: &Ui,
    view: &DocumentRenderView<'_>,
    index: usize,
    forward: bool,
    x: Option<f32>,
    dark: bool,
) -> CCursor {
    let range = hybrid_edit_range_at(view.source, view.blocks, index);
    let text = &view.source[range.clone()];
    let end = text.chars().count();
    let projection = VisualProjection::from_markdown_with_context(
        text,
        (!forward && !is_fenced_code_block(text)).then_some(end..end),
        view.references.clone(),
    );
    let mut caret = if let Some(x) = x {
        let galley = layout(ui, text, &projection, dark);
        let y = if forward { 0.0 } else { galley.size().y };
        galley.cursor_from_pos(egui::vec2(x, y))
    } else if forward {
        CCursor::new(0)
    } else {
        CCursor::new(projection.text().chars().count())
    };
    let at = caret.index.0;
    let source_char = view.source[..range.start].chars().count()
        + projection.source_char_range(text, at..at).start;
    caret.index.0 = source_char;
    caret
}

/// The active TextEdit can only see its own paragraph. Use its movement
/// rules in visual coordinates and keep the anchor in document coordinates.
pub(super) fn projected_cursor(
    ui: &Ui,
    view: &DocumentRenderView<'_>,
    index: usize,
    cursor: CCursorRange,
    key: Key,
    modifiers: egui::Modifiers,
    dark: bool,
) -> CCursorRange {
    let source = view.source;
    let blocks = view.blocks;
    let range = hybrid_edit_range_at(source, blocks, index);
    let text = &source[range.clone()];
    let start = source[..range.start].chars().count();
    let local = cursor_range_saturating_sub(cursor, start);
    let selected = cursor_range_to_char_range(local);
    let projection = VisualProjection::from_markdown_with_context(
        text,
        Some(selected.clone()),
        view.references.clone(),
    );
    let galley = layout(ui, text, &projection, dark);
    let visible = projection.visual_char_range(text, selected.clone());
    let mut visual = cursor_range_with_direction(visible.clone(), local);
    let before = visual.primary;
    let cross = cursor.secondary.index.0 < start || selected.end > text.chars().count();
    let atomic = cross && is_fenced_code_block(text);
    visual.on_key_press(ui.ctx().os(), &galley, &modifiers, key);

    // At the first/last wrapped row egui falls back to the beginning/end
    // of this widget. Continue on the adjacent row at the desired x instead.
    let vertical = matches!(key, Key::ArrowUp | Key::ArrowDown);
    let forward = matches!(key, Key::ArrowRight | Key::ArrowDown);
    let step_out = match key {
        Key::ArrowUp | Key::ArrowDown if !modifiers.command && !modifiers.alt => {
            let row = galley.layout_from_cursor(before).row;
            if forward {
                row + 1 >= galley.rows.len()
            } else {
                row == 0
            }
        }
        Key::ArrowLeft | Key::ArrowRight if modifiers.shift && !modifiers.mac_cmd => {
            before.index == visual.primary.index
        }
        _ => false,
    };
    let adjacent = if forward {
        (index + 1 < blocks.len()).then_some(index + 1)
    } else {
        index.checked_sub(1)
    };
    if (step_out
        || atomic
            && matches!(
                key,
                Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown
            ))
        && let Some(adjacent) = adjacent
    {
        let x = vertical.then(|| {
            cursor
                .h_pos
                .unwrap_or_else(|| galley.pos_from_cursor(before).center().x)
        });
        let caret = neighboring_caret(ui, view, adjacent, forward, x, dark);
        let mut next = CCursorRange::one(caret);
        if modifiers.shift {
            let anchor = cursor.secondary.index.0;
            let anchor_block = block_for_char_index(source, blocks, anchor);
            next = snap_atomic_cross_block_selection(
                source,
                blocks,
                anchor_block.id,
                anchor,
                blocks[adjacent].id,
                caret.index.0,
            );
            next.primary.prefer_next_row = caret.prefer_next_row;
            next.secondary.prefer_next_row = cursor.secondary.prefer_next_row;
        }
        next.h_pos = x;
        return next;
    }
    if atomic && modifiers.shift {
        return cursor;
    }

    let selection = modifiers
        .is_none()
        .then(|| {
            move_across_hidden_inline_code_boundary(
                text,
                selected.clone(),
                key == Key::ArrowLeft,
                key == Key::ArrowRight,
            )
        })
        .flatten()
        .unwrap_or_else(|| {
            source_selection_after_visual_input(
                &projection,
                text,
                Some(&selected),
                Some(&visible),
                cursor_range_to_char_range(visual),
            )
        });
    let mut next = cursor_range_add(cursor_range_with_direction(selection, visual), start);
    if cross && modifiers.shift {
        next.secondary = cursor.secondary;
    }
    next
}
