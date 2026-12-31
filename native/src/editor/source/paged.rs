//! Keep one native TextEdit and its full UTF-8 buffer while shaping source
//! lines only near the viewport and the current selection.
use super::*;
use crate::editing::location::{Position, RangeError};
use egui::{Color32, Galley, text::LayoutJob};

// Rich runs can dominate full-buffer layout well before plain text does.
const MIN_BYTES: usize = 16 * 1024;
const CONTEXT_BYTES: usize = 8 * 1024;
const CONTEXT_LINES: usize = 64;
const SPACER_CHARS: usize = 128;

#[derive(Default)]
pub(in crate::editor) struct SourceLayout {
    state: Option<State>,
    regular: Option<Regular>,
    references: Arc<markdown::ReferenceDefinitions>,
}

// The native text widget asks for layout every frame, including for caret
// blinks. Reuse the parsed sections until text or styling actually changes.
struct Regular {
    job: Arc<LayoutJob>,
    reflowed: Option<(Arc<Galley>, Arc<Galley>)>,
    dark: bool,
    plain: Color32,
}

struct State {
    job: Arc<LayoutJob>,
    scale: f32,
    lines: Vec<Line>,
    rendered: Option<Rendered>,
}

#[derive(Clone, Copy)]
struct Line {
    byte: usize,
    position: usize,
    chars: usize,
    height: f32,
    fence_candidate: bool,
    code: bool,
}

/// Neighboring nonblank lines share a parse. This includes table headers,
/// setext headings and emphasis that spans more than one line. Limit the
/// context on either side so one huge block cannot defeat paging.
#[derive(Default)]
struct HighlightWindow {
    range: std::ops::Range<usize>,
    colors: Vec<Color32>,
}

impl HighlightWindow {
    fn apply(
        &mut self,
        state: &State,
        i: usize,
        job: &mut LayoutJob,
        palette: AppPalette,
        references: &markdown::ReferenceDefinitions,
    ) {
        let line = state.lines[i];
        if line.code {
            job.sections[0].format.color = palette.code_string;
            return;
        }
        if job.text.is_empty() || job.text.len() > syntax::MAX_BYTES {
            return;
        }
        if !self.range.contains(&line.byte) {
            let mut start = line.byte;
            let mut end = start + job.text.len();
            let limit = end + CONTEXT_BYTES;
            for prev in state.lines[..i].iter().rev().take(CONTEXT_LINES) {
                if prev.code || prev.chars == 0 || line.byte - prev.byte > CONTEXT_BYTES {
                    break;
                }
                start = prev.byte;
            }
            for next in i + 1..(i + 1 + CONTEXT_LINES).min(state.lines.len()) {
                let candidate = state.lines[next];
                if candidate.code || candidate.chars == 0 {
                    break;
                }
                let tail = candidate.byte + state.text(next).len();
                if tail > limit {
                    break;
                }
                end = tail;
            }
            self.range = start..end;
            self.colors = syntax::colors(
                &state.job.text[self.range.clone()],
                palette,
                job.sections[0].format.color,
                references,
            );
        }
        if !self.colors.is_empty() {
            let offset = line.byte - self.range.start;
            syntax::apply(job, &self.colors[offset..offset + job.text.len()]);
        }
    }
}

struct Rendered {
    full: Arc<Galley>,
    live: Vec<Arc<Galley>>,
    top: f32,
    bottom: f32,
    selection: [usize; 2],
}

fn job(text: &str, font: &FontId, color: Color32, width: f32) -> LayoutJob {
    let mut job = LayoutJob::simple(text.to_owned(), font.clone(), color, width);
    job.keep_trailing_whitespace = true;
    job.sections[0].format.line_height = Some(line_height(font));
    job
}

fn line_height(font: &FontId) -> f32 {
    (font.size * 1.45).round()
}

fn source_style(ui: &Ui) -> (FontId, Color32) {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    (font, ui.visuals().text_color())
}

impl State {
    fn text(&self, i: usize) -> &str {
        let end = self
            .lines
            .get(i + 1)
            .map_or(self.job.text.len(), |line| line.byte - 1);
        &self.job.text[self.lines[i].byte..end]
    }

    fn new(
        job: LayoutJob,
        scale: f32,
        standard: f32,
        wide: f32,
        row: f32,
        old: Option<&Self>,
    ) -> Self {
        let width = job.wrap.max_width;
        let mut byte = 0;
        let mut position = 0;
        let mut lines = Vec::new();
        let mut end = job.text.len();
        let mut tail = &[][..];
        // Only reuse whole lines. Even a one-character edit can split or
        // merge lines at either end of the changed range.
        if let Some(old) = old {
            let before = &old.job.text;
            let after = &job.text;
            let prefix = editing::shared_prefix_bytes(before, after);
            let suffix = editing::shared_suffix_bytes(&before[prefix..], &after[prefix..]);
            let start = old.lines.partition_point(|l| l.byte <= prefix) - 1;
            let stop = old
                .lines
                .partition_point(|l| l.byte <= before.len() - suffix);
            lines.reserve(old.lines.len());
            lines.extend_from_slice(&old.lines[..start]);
            byte = old.lines[start].byte;
            position = old.lines[start].position;
            tail = &old.lines[stop..];
            if let Some(next) = tail.first() {
                end = after.len() - (before.len() - next.byte) - 1;
            }
        }
        for line in job.text[byte..end].split('\n') {
            let chars = line.chars().count();
            let other = ((line.len() - chars) / 2).min(chars);
            let px = (chars - other) as f32 * standard + other as f32 * wide;
            let height = (px / width).ceil().max(1.) * row;
            lines.push(Line {
                byte,
                position,
                chars,
                height,
                fence_candidate: matches!(
                    line.trim_start_matches(' ').as_bytes().first(),
                    Some(b'`' | b'~')
                ),
                code: false,
            });
            byte += line.len() + 1;
            position += chars + 1;
        }
        if let Some(first) = tail.first() {
            lines.extend(tail.iter().map(|line| Line {
                byte: byte + (line.byte - first.byte),
                position: position + (line.position - first.position),
                ..*line
            }));
        }
        // An edit can change the interpretation of the entire tail.
        // Revisit only possible fence markers, including reused lines.
        let mut fence = crate::wysiwyg::CodeFence::default();
        for i in 0..lines.len() {
            let mut code = fence.is_open();
            if lines[i].fence_candidate {
                let end = lines
                    .get(i + 1)
                    .map_or(job.text.len(), |line| line.byte - 1);
                fence.advance(&job.text[lines[i].byte..end]);
                code |= fence.is_open();
            }
            lines[i].code = code;
        }
        Self {
            job: Arc::new(job),
            scale,
            lines,
            rendered: None,
        }
    }
    // Shape enough context for vertical cursor movement and a subsequent
    // reveal without decoding hundreds of long paragraphs around a hit.
    fn around(&self, index: usize, reach: f32) -> std::ops::Range<usize> {
        let mut first = index;
        let mut last = index + 1;
        let mut above = reach;
        let mut below = reach;
        while first > 0 && above > 0. {
            first -= 1;
            above -= self.lines[first].height;
        }
        while last < self.lines.len() && below > 0. {
            below -= self.lines[last].height;
            last += 1;
        }
        first..last
    }

    fn position(&self, cursor: usize) -> Position {
        let i = self.at(cursor);
        let line = &self.lines[i];
        Position {
            line: i + 1,
            column: (cursor - line.position).min(line.chars) + 1,
        }
    }

    fn resolve(&self, target: Position) -> Result<(usize, &str), RangeError> {
        let i = target.line.checked_sub(1).ok_or(RangeError::Line)?;
        let line = self.lines.get(i).ok_or(RangeError::Line)?;
        Ok((
            line.position + target.offset_in_line(line.chars)?,
            self.text(i),
        ))
    }

    fn at(&self, character: usize) -> usize {
        self.lines
            .partition_point(|line| line.position <= character)
            .saturating_sub(1)
    }
}

impl EditorSurface {
    // A page can describe IME preedit text or a previous tab. Only the
    // position recorded on a completed source frame ties it to a revision.
    fn source_index(&self, doc: &Document) -> Option<&State> {
        let anchor = self.source_position.as_ref()?;
        if anchor.token != doc.snapshot_token() {
            return None;
        }
        self.source_layout.state.as_ref()
    }

    pub(crate) fn source_position_at(&self, doc: &Document, cursor: usize) -> Position {
        match self.source_index(doc) {
            Some(index) => index.position(cursor),
            None => Position::at(&doc.content, cursor),
        }
    }

    pub(crate) fn resolve_source_position<'a>(
        &'a self,
        doc: &'a Document,
        target: Position,
    ) -> Result<(usize, &'a str), RangeError> {
        match self.source_index(doc) {
            Some(index) => index.resolve(target),
            None => target.resolve(&doc.content),
        }
    }

    pub(crate) fn source_line_start(&self, doc: &Document, line: usize) -> usize {
        self.source_index(doc)
            .and_then(|index| index.lines.get(line.saturating_sub(1)))
            .map_or_else(
                || editing::char_index_for_line(&doc.content, line),
                |l| l.position,
            )
    }
}

impl SourceLayout {
    pub(super) fn set_references(&mut self, references: Arc<markdown::ReferenceDefinitions>) {
        if !Arc::ptr_eq(&self.references, &references) {
            self.references = references;
            if let Some(state) = &mut self.state {
                state.rendered = None;
            }
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        buffer: &mut dyn egui::TextBuffer,
        id: egui::Id,
        rows: usize,
        selection: Option<CCursorRange>,
        anchor: Option<&SourcePosition>,
    ) -> egui::text_edit::TextEditOutput {
        // Both the native widget and assistive technologies need a complete
        // glyph stream for accessibility. Check every frame as it can be
        // enabled while this document is already open.
        let can_page = !ui.ctx().options(|o| o.screen_reader)
            && ui.ctx().accesskit_node_builder(id, |_| {}).is_none();
        let paged = can_page && buffer.as_str().len() >= MIN_BYTES;
        if !paged {
            self.state = None;
        }
        let margin = egui::Margin::symmetric(4, 2);
        let top = ui.clip_rect().top() - ui.next_widget_position().y;
        let height = ui.clip_rect().height().max(100.);
        let wrap_width = (ui.available_width() - margin.sum().x).round().max(1.);
        // When scrolling up, previously unseen lines above the viewport
        // acquire measured heights. Align the same character before painting
        // and carry just the change in layout into the next scroll offset.
        let mut prepared = if paged
            && let Some(old) = anchor
            && old.width == wrap_width
            && old.scale == ui.ctx().pixels_per_point()
            && (top + old.origin).abs() < height
            && self.needs_measurement(top, height)
        {
            let galley = self.layout(ui, buffer.as_str(), wrap_width, top, height, selection);
            let delta = old.y - old.origin - galley.pos_from_cursor(old.anchor).center().y;
            if delta.abs() > 0.5 {
                ui.add_space(delta);
                ui.scroll_with_delta(egui::vec2(0., delta));
            }
            Some(galley)
        } else {
            None
        };
        let mut layout = |ui: &Ui, text: &dyn egui::TextBuffer, width: f32| {
            // TextEdit calls the layouter again after editing the buffer.
            if let Some(galley) = prepared.take()
                && width.round() == wrap_width
            {
                return galley;
            }
            // A paste or replacement can cross the threshold mid-frame.
            if can_page && text.as_str().len() >= MIN_BYTES {
                self.layout(ui, text.as_str(), width, top, height, selection)
            } else {
                self.state = None;
                self.regular_layout(ui, text.as_str(), width)
            }
        };
        let editor = TextEdit::multiline(buffer)
            .id(id)
            .frame(egui::Frame::new().inner_margin(margin))
            .margin(margin)
            .code_editor()
            .hint_text("写下第一行…")
            .desired_width(f32::INFINITY)
            .desired_rows(rows)
            .layouter(&mut layout);
        let output = editor.show(ui);
        // A large deletion can leave the old scroll offset entirely beyond
        // the new buffer until ScrollArea clamps it at the end of the pass.
        if output.response.changed() && output.response.rect.bottom() < ui.clip_rect().top() {
            ui.ctx()
                .request_discard("show the shorter document at its clamped scroll offset");
        }
        output
    }

    fn needs_measurement(&self, top: f32, height: f32) -> bool {
        self.state
            .as_ref()
            .and_then(|s| s.rendered.as_ref())
            .is_some_and(|r| top < r.top || top + height > r.bottom)
    }

    pub(in crate::editor) fn is_active(&self) -> bool {
        self.state.is_some()
    }

    fn regular_layout(&mut self, ui: &Ui, text: &str, width: f32) -> Arc<Galley> {
        let (font, color) = source_style(ui);
        let dark = ui.visuals().dark_mode;
        let job = if let Some(regular) = &self.regular
            && regular.dark == dark
            && regular.plain == color
            && regular.job.sections[0].format.font_id == font
            && regular.job.text == text
        {
            let mut job = (*regular.job).clone();
            job.wrap.max_width = width;
            job
        } else {
            let mut job = job(text, &font, color, width);
            syntax::paint(&mut job, app_palette(dark));
            job
        };
        ui.fonts_mut(|fonts| {
            let original = fonts.layout_job(job);
            if let Some((previous, visible)) =
                self.regular.as_ref().and_then(|r| r.reflowed.as_ref())
                && Arc::ptr_eq(previous, &original)
            {
                return visible.clone();
            }
            let visible = crate::typography::reflow(fonts, &original);
            self.regular = Some(Regular {
                job: original.job.clone(),
                // Retain the font cache key only for corrected, bounded jobs.
                reflowed: (!Arc::ptr_eq(&original, &visible)).then(|| (original, visible.clone())),
                dark,
                plain: color,
            });
            visible
        })
    }

    fn layout(
        &mut self,
        ui: &Ui,
        text: &str,
        width: f32,
        top: f32,
        height: f32,
        selection: Option<CCursorRange>,
    ) -> Arc<Galley> {
        self.regular = None;
        let (font, color) = source_style(ui);
        let palette = app_palette(ui.visuals().dark_mode);
        let scale = ui.ctx().pixels_per_point();
        let width = width.round().max(1.);
        let top = top.max(0.);
        let height = height.max(100.);
        let same_metrics = self.state.as_ref().is_some_and(|s| {
            let f = &s.job.sections[0].format;
            s.scale == scale && s.job.wrap.max_width == width && f.font_id == font
        });
        // Theme changes need new vertices, but measured heights still apply.
        if !same_metrics
            || self
                .state
                .as_ref()
                .is_none_or(|s| s.job.text != text || s.job.sections[0].format.color != color)
        {
            let (regular, wide, row) = ui.fonts_mut(|fonts| {
                (
                    fonts.glyph_width(&font, 'M'),
                    fonts.glyph_width(&font, '中'),
                    line_height(&font),
                )
            });
            self.state = Some(State::new(
                job(text, &font, color, width),
                scale,
                regular,
                wide,
                row,
                self.state.as_ref().filter(|_| same_metrics),
            ));
        }
        let state = self.state.as_mut().unwrap();
        let selection = selection.map_or([0, 0], |sel| {
            [
                state.at(sel.primary.index.0),
                state.at(sel.secondary.index.0),
            ]
        });
        let bottom = top + height;
        ui.fonts_mut(|fonts| {
            if let Some(last) = &state.rendered
                && last.selection == selection
                && last.top <= top
                && last.bottom >= bottom
                && last
                    .live
                    .iter()
                    .all(|galley| Arc::ptr_eq(&fonts.layout_job((*galley.job).clone()), galley))
            {
                return last.full.clone();
            }
            let space = fonts.layout_job(job(" ", &font, color, width));
            if space.rows.len() != 1 || space.rows[0].glyphs.len() != 1 {
                return fonts.layout_job(job(text, &font, color, width));
            }
            let chunk = spacer(&space, SPACER_CHARS, 0.);
            let mut spacers = HashMap::new();
            let mut live = Vec::new();
            let mut highlight = HighlightWindow::default();
            let mut parts = Vec::with_capacity(state.lines.len());
            let mut y = 0f32;
            let count = state.lines.len();
            let low = top - height * 1.5;
            let high = bottom + height * 1.5;
            let near = selection.map(|index| state.around(index, height * 2.5));
            for i in 0..count {
                let line = &state.lines[i];
                let chars = line.chars;
                let h = line.height;
                let render = i < 2
                    || i + 2 >= count
                    || (y + h >= low && y <= high)
                    || near.iter().any(|range| range.contains(&i));
                let galley = if render {
                    let mut styled = job(state.text(i), &font, color, width);
                    highlight.apply(state, i, &mut styled, palette, &self.references);
                    let original = fonts.layout_job(styled);
                    let actual = crate::typography::reflow(fonts, &original);
                    state.lines[i].height = actual.size().y;
                    // Keep the font cache entry for atlas invalidation.
                    live.push(original);
                    actual
                } else {
                    spacers
                        .entry((chars, h.to_bits()))
                        .or_insert_with(|| {
                            // Share full chunks even when every logical line has a
                            // different length. Only the last row carries height.
                            let mut part = spacer(&space, chars % SPACER_CHARS, h);
                            if chars >= SPACER_CHARS {
                                let last = part.rows.pop().unwrap();
                                part.rows
                                    .resize(chars / SPACER_CHARS, chunk.rows[0].clone());
                                part.rows.push(last);
                            }
                            Arc::new(part)
                        })
                        .clone()
                };
                y = (y * scale).round() / scale + galley.size().y;
                parts.push(galley);
            }
            let full = Arc::new(Galley::concat(state.job.clone(), &parts, scale));
            debug_assert_eq!(full.end().index.0, text.chars().count());
            state.rendered = Some(Rendered {
                full: full.clone(),
                live,
                top: low + height * 0.5,
                bottom: high - height * 0.5,
                selection,
            });
            full
        })
    }
}

// The native widget counts the glyph slots of each row to obtain a global
// cursor. An offscreen line needs that count and a height, but no vertices.
fn spacer(blank: &Galley, chars: usize, height: f32) -> Galley {
    let mut part = blank.clone();
    let row = Arc::make_mut(&mut part.rows[0].row);
    let mut glyph = row.glyphs[0];
    glyph.first_vertex = 0;
    row.glyphs.resize(chars, glyph);
    row.size = egui::vec2(0., height);
    row.visuals = Default::default();
    part.rect = egui::Rect::from_min_size(egui::Pos2::ZERO, row.size);
    part.num_vertices = 0;
    part.num_indices = 0;
    part.mesh_bounds = egui::Rect::NOTHING;
    part
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(text: &str, old: Option<&State>) -> State {
        State::new(
            job(text, &FontId::monospace(14.), Color32::WHITE, 145.),
            1.,
            8.,
            14.,
            18.,
            old,
        )
    }
    #[test]
    fn source_cached_rows_refresh_on_theme_and_reference_changes() {
        let mut layout = SourceLayout::default();
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        let text = "[阅读][link]\n\n".repeat(1500);
        let mut regular = SourceLayout::default();
        let linked = markdown::reference_definitions("[link]: /file");
        let missing = markdown::reference_definitions("");
        for (dark, defined) in [(false, false), (false, true), (true, true), (true, false)] {
            apply_theme(&ctx, dark);
            layout.set_references(if defined {
                linked.clone()
            } else {
                missing.clone()
            });
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                let palette = app_palette(dark);
                let expected = if defined {
                    palette.code_string
                } else {
                    palette.text
                };
                for _ in 0..2 {
                    let _ = layout.layout(ui, &text, 400., 0., 540., None);
                    let live = &layout
                        .state
                        .as_ref()
                        .unwrap()
                        .rendered
                        .as_ref()
                        .unwrap()
                        .live;
                    assert_eq!(live[0].job.sections[0].format.color, expected);
                    let small = regular.regular_layout(ui, "## 标题", 400.);
                    assert_eq!(small.job.sections[0].format.color, palette.accent);
                }
            });
        }
    }

    #[test]
    fn regular_source_reuses_corrected_rows_until_the_layout_changes() {
        let ctx = egui::Context::default();
        let mut layout = SourceLayout::default();
        let _ = ctx.run_ui(Default::default(), |ui| {
            let text = "## 小桥流水，春光正好。";
            for width in 60..260 {
                let visible = layout.regular_layout(ui, text, width as f32);
                if layout.regular.as_ref().unwrap().reflowed.is_none() {
                    continue;
                }
                let same = layout.regular_layout(ui, text, width as f32);
                assert!(Arc::ptr_eq(&visible, &same));
                let changed = layout.regular_layout(ui, "## 重新编辑", width as f32);
                assert_eq!(changed.job.text, "## 重新编辑");
                let wide = layout.regular_layout(ui, text, 600.);
                assert_eq!(wide.rows.len(), 1);
                assert!(layout.regular.as_ref().unwrap().reflowed.is_none());
                return;
            }
            panic!("test never exercised corrected rows");
        });
    }

    #[test]
    fn source_page_colors_use_neighboring_lines_and_document_references() {
        let text = "| 日期 | 数量 |\n| --- | --- |\n| 一月 | 3 |\n\n**跨行\n强调** 和 [说明][ref]。\n\n~~~md\n# heading\n~~~\n\n[ref]: /notes";
        let state = build(text, None);
        let refs = markdown::reference_definitions(text);
        let palette = app_palette(false);
        let mut full = job(text, &FontId::monospace(14.), palette.text, 350.);
        syntax::paint(&mut full, palette);
        let mut window = HighlightWindow::default();
        for i in [1, 2, 0, 5, 4, 8, 7, 9] {
            let mut line = job(state.text(i), &FontId::monospace(14.), palette.text, 350.);
            window.apply(&state, i, &mut line, palette, &refs);
            let ink = |job: &LayoutJob, byte: usize| {
                job.sections
                    .iter()
                    .find(|s| s.byte_range.contains(&egui::text::ByteIndex(byte)))
                    .unwrap()
                    .format
                    .color
            };
            for (p, _) in line.text.char_indices() {
                assert_eq!(
                    ink(&line, p),
                    ink(&full, state.lines[i].byte + p),
                    "line {i} byte {p}"
                );
            }
        }
    }

    #[test]
    fn source_fences_reclassify_reused_lines_up_to_the_actual_closer() {
        let rest = "\n# title\n    ~~~~\n~~~\n~~~~ nope\n~~~~\n# end";
        let old = build(&format!("~~~~md{rest}"), None);
        let lines = |s: &State| s.lines.iter().map(|l| l.code).collect::<Vec<_>>();
        assert_eq!(lines(&old), [true, true, true, true, true, true, false]);
        let edited = build(&format!("text{rest}"), Some(&old));
        assert_eq!(
            lines(&edited),
            [false, false, false, true, true, true, false]
        );
        let closed = build(&format!("~~~md{rest}"), Some(&edited));
        assert_eq!(lines(&closed), [true, true, true, true, true, true, false]);
        let unclosed = build(&format!("```md{rest}"), Some(&closed));
        assert_eq!(lines(&unclosed), [true; 7]);
    }

    #[test]
    fn indexed_positions_match_source_at_empty_lines_and_invalid_columns() {
        for text in ["", "\n", "甲🙂\t乙\n\nA\u{301}𠮷\n", "无末尾换行"] {
            let index = build(text, None);
            for at in (0..=text.chars().count()).chain([usize::MAX]) {
                let target = Position::at(text, at);
                assert_eq!(index.position(at), target);
                assert_eq!(index.resolve(target), target.resolve(text));
            }
            for line in (0..=index.lines.len() + 1).chain([usize::MAX]) {
                for column in (0..=7).chain([usize::MAX]) {
                    let target = Position { line, column };
                    assert_eq!(index.resolve(target), target.resolve(text));
                }
            }
        }
    }

    #[test]
    fn line_coordinates_match_a_fresh_index_for_unicode_edits() {
        let source = "一\n\nb🙂\n𠮷a\u{301}\nA very long line of Chinese 字 and Latin.\n";
        let old = build(source, None);
        for (a, _) in source
            .char_indices()
            .chain(std::iter::once((source.len(), '\n')))
        {
            for b in (a..=source.len()).filter(|&i| source.is_char_boundary(i)) {
                for insertion in ["", "\n", "\n\n", "一", "🐦\n", "\t中\n末"] {
                    let after = format!("{}{insertion}{}", &source[..a], &source[b..]);
                    let incremental = build(&after, Some(&old));
                    let expected = build(&after, None);
                    assert_eq!(incremental.lines.len(), expected.lines.len());
                    for (i, line) in expected.lines.iter().enumerate() {
                        let actual = &incremental.lines[i];
                        assert_eq!(
                            (actual.byte, actual.position, actual.chars, actual.height),
                            (line.byte, line.position, line.chars, line.height)
                        );
                        assert_eq!(incremental.text(i), expected.text(i));
                    }
                    for at in [after[..a].chars().count(), after.chars().count()] {
                        let target = Position::at(&after, at);
                        assert_eq!(incremental.position(at), target);
                        assert_eq!(incremental.resolve(target), target.resolve(&after));
                    }
                }
            }
        }
    }
}
