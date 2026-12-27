//! Render only the active hunk. A single selectable galley keeps line
//! numbers and +/- marks out of the clipboard, including on wrapped lines.
use super::*;
use crate::document::review::Passage;

const CHUNK: usize = 4096;

// Prefer a complete line near the paging boundary. For a long line, keep
// common combining sequences together without scanning unbounded context.
fn boundary(text: &str, offset: usize) -> usize {
    use unicode_segmentation::GraphemeCursor;
    if offset == 0 || offset >= text.len() {
        return offset.min(text.len());
    }
    let end = text.floor_char_boundary(offset);
    let start = text.ceil_char_boundary(end.saturating_sub(512));
    if let Some(idx) = text[start..end].rfind('\n') {
        return start + idx + 1;
    }
    let mut cursor = GraphemeCursor::new(end, text.len(), true);
    let window = &text[start..];
    if cursor.is_boundary(window, start) == Ok(false) {
        cursor
            .prev_boundary(window, start)
            .ok()
            .flatten()
            .unwrap_or(end)
    } else {
        end
    }
}

// Computed on the file worker, including for a single multi-megabyte line.
// Within each pair the first differing byte and preceding lines are shared.
#[derive(Clone, Copy, Default)]
struct Anchor {
    byte: usize,
    lines: usize,
}

impl Anchor {
    fn between(a: &str, b: &str) -> Self {
        if a.len().max(b.len()) < 512 {
            return Self::default();
        }
        let byte = crate::editing::shared_prefix_bytes(a, b);
        if byte == a.len() && byte == b.len() {
            return Self::default();
        }
        Self {
            byte,
            lines: a[..byte].bytes().filter(|&b| b == b'\n').count(),
        }
    }

    fn comparison(review: &Review, preview: bool) -> Vec<Self> {
        let local = review.local.as_str();
        let (other, changes) = review.comparison(preview);
        let Some(changes) = changes else {
            return vec![Self::between(local, other)];
        };
        changes
            .hunks
            .iter()
            .map(|h| Self::between(&local[h.local.bytes.clone()], &other[h.disk.bytes.clone()]))
            .collect()
    }
}

#[derive(Default)]
pub(super) struct Anchors {
    compare: Vec<Anchor>,
    conflicts: Vec<Anchor>,
    proposed: Vec<Anchor>,
}

impl Anchors {
    pub(super) fn new(review: &Review) -> Self {
        let mut anchors = Self {
            compare: Anchor::comparison(review, false),
            ..Self::default()
        };
        if !review.needs_plan() {
            anchors.plan(review);
        }
        anchors
    }

    pub(super) fn plan(&mut self, review: &Review) {
        if review.conflicts() == 0 {
            self.preview(review);
        } else {
            self.conflicts = (0..review.conflicts())
                .map(|i| {
                    let (a, _, b) = review.sides(i).expect("valid conflict");
                    Anchor::between(a, b)
                })
                .collect();
        }
    }

    pub(super) fn preview(&mut self, review: &Review) {
        self.proposed = if review.preview_dirty() {
            Anchor::comparison(review, true)
        } else {
            self.compare.clone()
        };
    }

    pub(super) fn reveal(
        &self,
        page: Page,
        index: usize,
        panes: &[Pane<'_>; 2],
        positions: &mut [Position; 2],
    ) {
        let targets = match page {
            Page::Compare => &self.compare,
            Page::Merge if !self.conflicts.is_empty() => &self.conflicts,
            _ => &self.proposed,
        };
        if let Some(&anchor) = targets.get(index) {
            for (pane, pos) in panes.iter().zip(positions) {
                pos.reveal(pane.text, anchor);
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Position {
    reveal: Option<usize>,
    page: usize,
    lines: usize,
    scroll: f32,
    copied: Option<Instant>,
    marks: Vec<std::ops::Range<usize>>,
}

impl Position {
    fn slice<'a>(&self, text: &'a str) -> (usize, &'a str) {
        let start = boundary(text, self.page * CHUNK);
        let end = boundary(text, (self.page + 1) * CHUNK);
        (start, &text[start..end])
    }

    fn reveal(&mut self, text: &str, anchor: Anchor) {
        use unicode_segmentation::UnicodeSegmentation;
        if anchor.byte == 0 {
            return;
        }
        let pages = text.len().div_ceil(CHUNK);
        self.page = (anchor.byte / CHUNK).min(pages - 1);
        // A page break can move backwards to start a line or grapheme.
        if self.page + 1 < pages && boundary(text, (self.page + 1) * CHUNK) <= anchor.byte {
            self.page += 1;
        }
        let (start, chunk) = self.slice(text);
        let before = &text[start..anchor.byte];
        self.lines = anchor.lines - before.bytes().filter(|&b| b == b'\n').count();
        self.reveal = Some(before.chars().count());
        if self.marks.is_empty()
            && let Some((i, g)) = chunk
                .grapheme_indices(true)
                .find(|(i, g)| i + g.len() > before.len())
            && g != "\n"
        {
            self.marks.push(start + i..start + i + g.len());
        }
    }

    fn step(&mut self, text: &str, forward: bool) {
        self.reveal = None;
        self.scroll = 0.;
        self.copied = None;
        if forward && self.page + 1 < text.len().div_ceil(CHUNK) {
            self.lines += self.slice(text).1.bytes().filter(|&b| b == b'\n').count();
            self.page += 1;
        } else if !forward && self.page > 0 {
            self.page -= 1;
            self.lines -= self.slice(text).1.bytes().filter(|&b| b == b'\n').count();
        }
    }
}

pub(super) struct Pane<'a> {
    pub title: &'static str,
    pub text: &'a str,
    pub passage: Option<&'a Passage>,
    pub side: Option<Side>,
    pub selected: bool,
    pub snippet: bool,
}

// Emphasize the changed portion of a paired line. Only compare small,
// equally aligned groups. Unpaired inserts/deletes keep their line tint.
pub(super) fn emphasize(pair: &[Pane<'_>; 2], positions: &mut [Position; 2]) {
    let [a, b] = pair;
    if a.text.len() + b.text.len() > 32 * 1024 {
        return;
    }
    let [left, right] = positions;
    match (a.passage, b.passage) {
        (Some(x), Some(y)) if x.changed.len() == y.changed.len() => {
            let mut prev = (0, 0);
            for (p, q) in x.changed.iter().zip(&y.changed) {
                let p = (p.start - x.bytes.start)..(p.end - x.bytes.start);
                let q = (q.start - y.bytes.start)..(q.end - y.bytes.start);
                if a.text[prev.0..p.start] != b.text[prev.1..q.start] {
                    return;
                }
                prev = (p.end, q.end);
                mark_lines(
                    (&a.text[p.clone()], p.start),
                    (&b.text[q.clone()], q.start),
                    left,
                    right,
                );
            }
        }
        (None, None) if a.snippet => mark_lines((a.text, 0), (b.text, 0), left, right),
        _ => {}
    }
}

fn mark_lines(
    (a, mut x): (&str, usize),
    (b, mut y): (&str, usize),
    left: &mut Position,
    right: &mut Position,
) {
    use unicode_segmentation::UnicodeSegmentation;
    let lines = |text: &str| text.split_inclusive('\n').count();
    if lines(a) != lines(b) {
        return;
    }
    for (p, q) in a.split_inclusive('\n').zip(b.split_inclusive('\n')) {
        let u = p.trim_end_matches('\n');
        let v = q.trim_end_matches('\n');
        if u != v && u.len() + v.len() <= 4096 {
            let prefix = u
                .graphemes(true)
                .zip(v.graphemes(true))
                .take_while(|(a, b)| a == b)
                .map(|(s, _)| s.len())
                .sum::<usize>();
            let suffix = u[prefix..]
                .graphemes(true)
                .rev()
                .zip(v[prefix..].graphemes(true).rev())
                .take_while(|(a, b)| a == b)
                .map(|(s, _)| s.len())
                .sum::<usize>();
            if prefix + suffix > 0 {
                if prefix + suffix < u.len() {
                    left.marks.push(x + prefix..x + u.len() - suffix);
                }
                if prefix + suffix < v.len() {
                    right.marks.push(y + prefix..y + v.len() - suffix);
                }
            }
        }
        x += p.len();
        y += q.len();
    }
}

impl Position {
    fn layout(
        &self,
        chunk: &str,
        start: usize,
        width: f32,
        palette: AppPalette,
        ink: egui::Color32,
    ) -> egui::text::LayoutJob {
        use egui::text::{LayoutJob, TextFormat};
        let mut job = LayoutJob::default();
        job.wrap.max_width = width;
        job.keep_trailing_whitespace = true;
        let mut format = TextFormat::simple(egui::FontId::monospace(15.), palette.text);
        format.line_height = Some(21.);
        let mut focus = format.clone();
        focus.background = ink.gamma_multiply(0.22);
        let mut offset = 0;
        for mark in &self.marks {
            if mark.start >= start + chunk.len() {
                break;
            }
            if mark.end <= start {
                continue;
            }
            let begin = mark.start.saturating_sub(start);
            let end = (mark.end - start).min(chunk.len());
            if begin > offset {
                job.append(&chunk[offset..begin], 0., format.clone());
            }
            job.append(&chunk[begin..end], 0., focus.clone());
            offset = end;
        }
        if offset < chunk.len() {
            job.append(&chunk[offset..], 0., format);
        }
        job
    }
}

impl Pane<'_> {
    fn changed(&self, offset: usize) -> bool {
        let Some(passage) = self.passage else {
            return self.side.is_some();
        };
        let spans = &passage.changed;
        let i = spans.partition_point(|span| span.end <= offset);
        spans.get(i).is_some_and(|span| span.start <= offset)
    }

    fn paint(&self, ui: &mut Ui, palette: AppPalette, position: &Position) {
        if self.text.is_empty() {
            ui.weak(if self.passage.is_some() || self.snippet {
                "此处没有内容"
            } else {
                "（空）"
            });
            return;
        }
        let (start, chunk) = position.slice(self.text);
        let mut byte = self.passage.map_or(0, |part| part.bytes.start) + start;
        let first = self.passage.map_or(1, |part| part.first) + position.lines;
        let changed: Vec<_> = chunk
            .split_inclusive('\n')
            .map(|line| {
                let highlight = self.changed(byte);
                byte += line.len();
                highlight
            })
            .collect();
        let (sign, ink) = match self.side {
            Some(Side::Local) => ("−", palette.accent),
            Some(Side::Disk) => ("+", palette.code_string),
            _ => ("", palette.secondary),
        };
        let font = egui::FontId::monospace(12.);
        let digits = (first + changed.len()).ilog10() + 1;
        let gutter = if self.snippet {
            if self.side.is_some() { 24. } else { 4. }
        } else {
            24. + digits.max(2) as f32 * ui.fonts_mut(|f| f.glyph_width(&font, '0'))
        };
        let width = (ui.available_width() - gutter).max(50.);
        let job = position.layout(chunk, start, width, palette, ink);
        let galley = ui.fonts_mut(|f| crate::typography::layout(f, job));
        let background = ui.painter().add(egui::Shape::Noop);
        let mut fills = Vec::new();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.add_space(gutter);
            let label = ui.add(egui::Label::new(galley.clone()).selectable(true).wrap());
            let origin = label.rect.min;
            if let Some(index) = position.reveal {
                let focus = galley
                    .pos_from_cursor(egui::text::CCursor::new(index))
                    .translate(origin.to_vec2());
                if !ui.clip_rect().contains_rect(focus) {
                    ui.scroll_to_rect_animation(
                        focus,
                        Some(Align::Center),
                        egui::style::ScrollAnimation::none(),
                    );
                }
            }
            let left = origin.x - gutter;
            let clip = ui.clip_rect();
            let mut line = 0;
            // Repeat the line number and change sign on the first fully
            // visible row when the start of a wrapped line is offscreen.
            let mut head = true;
            for row in &galley.rows {
                let rect = row.rect().translate(origin.to_vec2());
                if rect.top() > clip.bottom() {
                    break;
                }
                if rect.bottom() >= clip.top()
                    && let Some(&marked) = changed.get(line)
                {
                    let y = rect.center().y;
                    let show_label = head && rect.top() >= clip.top() - 0.5;
                    if marked {
                        let band =
                            egui::Rect::from_x_y_ranges(left..=origin.x + width, rect.y_range());
                        fills.push(egui::Shape::rect_filled(band, 0., ink.gamma_multiply(0.10)));
                        if show_label && !sign.is_empty() {
                            ui.painter().text(
                                egui::pos2(origin.x - 11., y),
                                egui::Align2::CENTER_CENTER,
                                sign,
                                font.clone(),
                                ink,
                            );
                        }
                    }
                    if show_label && !self.snippet {
                        ui.painter().text(
                            egui::pos2(origin.x - 21., y),
                            egui::Align2::RIGHT_CENTER,
                            (first + line).to_string(),
                            font.clone(),
                            if marked { ink } else { palette.secondary },
                        );
                    }
                    head &= !show_label;
                }
                if row.ends_with_newline {
                    head = true;
                    line += 1;
                }
            }
        });
        ui.painter().set(background, egui::Shape::Vec(fills));
        if start + chunk.len() == self.text.len() && !chunk.ends_with('\n') {
            ui.weak("末行无换行符");
        }
    }

    pub(super) fn show(
        &self,
        ui: &mut Ui,
        palette: AppPalette,
        height: f32,
        position: &mut Position,
    ) {
        let border = if self.selected {
            palette.accent
        } else {
            palette.border
        };
        let frame = egui::Frame::new()
            .fill(palette.code_bg)
            .stroke(egui::Stroke::new(1., border))
            .corner_radius(8.)
            .inner_margin(10.);
        frame.show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let pages = self.text.len().div_ceil(CHUNK);
            ui.horizontal(|ui| {
                ui.set_height(26.);
                ui.spacing_mut().item_spacing.x = 4.;
                if self.selected {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.), egui::Sense::hover());
                    paint_app_icon(ui.painter(), rect, AppIcon::Check, palette.accent);
                }
                ui.label(
                    RichText::new(self.title)
                        .strong()
                        .size(14.)
                        .color(palette.text),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !self.text.is_empty() {
                        let just_copied = position
                            .copied
                            .is_some_and(|t| t.elapsed() < Duration::from_millis(1200));
                        let name = if pages > 1 {
                            format!("复制{}本页", self.title)
                        } else {
                            format!("复制{}片段", self.title)
                        };
                        let mut button = icon_button_widget(
                            if just_copied {
                                AppIcon::Check
                            } else {
                                AppIcon::Copy
                            },
                            just_copied,
                            palette,
                        );
                        button.size = 24.;
                        let response = ui.add(button).on_hover_text(if just_copied {
                            "已复制"
                        } else {
                            &name
                        });
                        ui.ctx()
                            .accesskit_node_builder(response.id, |n| n.set_label(name));
                        if response.command_clicked() {
                            ui.ctx().copy_text(position.slice(self.text).1.to_owned());
                            position.copied = Some(Instant::now());
                            ui.ctx().request_repaint();
                            ui.ctx().request_repaint_after(Duration::from_millis(1200));
                        }
                    }
                    if pages > 1 {
                        if step_button(
                            ui,
                            true,
                            position.page + 1 < pages,
                            &format!("{}下一页", self.title),
                            palette,
                        ) {
                            position.step(self.text, true);
                        }
                        ui.weak(format!("{} / {pages}", position.page + 1));
                        if step_button(
                            ui,
                            false,
                            position.page > 0,
                            &format!("{}上一页", self.title),
                            palette,
                        ) {
                            position.step(self.text, false);
                        }
                    }
                });
            });
            ui.separator();
            position.scroll = dialog_scroll(ui, (height - 66.).max(40.))
                .id_salt(("review-text", self.title))
                .vertical_scroll_offset(position.scroll)
                .auto_shrink([false, false])
                .show(ui, |ui| self.paint(ui, palette, position))
                .state
                .offset
                .y;
            position.reveal = None;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_line_emphasis_keeps_graphemes_and_clipboard_text() {
        let a = "观察者👩🏽‍💻到了\n一只白鹭\ncafé";
        let b = "观察者👩🏼‍💻到了\n一只小白鹭\ncafe\u{301}";
        let mut left = Position::default();
        let mut right = Position::default();
        mark_lines((a, 0), (b, 0), &mut left, &mut right);
        assert_eq!(
            left.marks.iter().map(|r| &a[r.clone()]).collect::<Vec<_>>(),
            ["👩🏽‍💻", "é"]
        );
        assert_eq!(
            right
                .marks
                .iter()
                .map(|r| &b[r.clone()])
                .collect::<Vec<_>>(),
            ["👩🏼‍💻", "小", "e\u{301}"]
        );
        let palette = app_palette(false);
        for (start, _) in b.char_indices() {
            let suffix = &b[start..];
            assert_eq!(
                right
                    .layout(suffix, start, 64., palette, palette.code_string)
                    .text,
                suffix
            );
        }
    }

    #[test]
    fn reveal_finds_a_long_line_edit_without_losing_page_or_line_boundaries() {
        for common in [
            "天\n".repeat(CHUNK - 1),
            format!("{}\n前文\n{}", "岸".repeat(2600), "海".repeat(790)),
            format!("{}\n{}", "羽".repeat(1331), "a".repeat(97)),
            "a".repeat(CHUNK),
        ] {
            for (a, b) in [
                ("👩🏽‍💻走来", "👩🏼‍💻走来"),
                ("e\u{301}", "e\u{302}"),
                ("", "新内容"),
                ("", ""),
                ("一\n", "今\n"),
            ] {
                let left = format!("{common}{a}");
                let right = format!("{common}{b}");
                let anchor = Anchor::between(&left, &right);
                assert_eq!(anchor.byte == 0, a == b);
                for side in [&left, &right] {
                    let mut position = Position::default();
                    position.reveal(side, anchor);
                    let (start, slice) = position.slice(side);
                    assert!((start..=start + slice.len()).contains(&anchor.byte));
                    assert_eq!(
                        position.lines,
                        side[..start].bytes().filter(|&b| b == b'\n').count()
                    );
                    if a.starts_with('👩') {
                        assert_eq!(position.marks.len(), 1);
                        let glyph = &side[position.marks[0].clone()];
                        assert!(matches!(glyph, "👩🏽‍💻" | "👩🏼‍💻"));
                    }
                    while position.page > 0 {
                        position.step(side, false);
                    }
                    assert_eq!(position.lines, 0);
                }
            }
        }
    }

    #[test]
    fn reveal_scrolls_a_wrapped_edit_into_view_only_once() {
        let prefix = "白鹭".repeat(1910);
        let local = format!("{prefix}五只正在飞行。");
        let disk = format!("{prefix}三只正在飞行。");
        let ctx = Context::default();
        install_fonts(&ctx);
        apply_theme(&ctx, false);
        let mut position = Position::default();
        position.reveal(&local, Anchor::between(&local, &disk));
        let pane = Pane {
            title: "当前文稿",
            text: &local,
            passage: None,
            snippet: true,
            side: Some(Side::Local),
            selected: false,
        };
        let draw = |position: &mut Position| {
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(345., 305.),
                    )),
                    ..Default::default()
                },
                |ui| pane.show(ui, app_palette(false), 270., position),
            );
        };
        for _ in 0..3 {
            draw(&mut position);
        }
        assert_eq!(position.page, 2);
        assert!(position.scroll > 300.);
        position.scroll = 0.;
        draw(&mut position);
        assert_eq!(position.scroll, 0.);
    }

    #[test]
    fn paging_prefers_a_complete_line_or_grapheme() {
        for suffix in ["🥳", "e\u{301}", "👩🏽‍💻", "🇨🇳", "👍🏾"] {
            for i in 1..suffix.len() {
                let text = format!("{}{suffix}!", "a".repeat(CHUNK - i));
                assert_eq!(boundary(&text, CHUNK), CHUNK - i);
            }
        }
        let text = format!("{}\n{}", "b".repeat(CHUNK - 21), "c".repeat(120));
        assert_eq!(boundary(&text, CHUNK), CHUNK - 20);
    }

    #[test]
    fn paged_text_round_trips_across_multibyte_boundaries_and_newlines() {
        let text = format!(
            "{}🪶{}{}",
            "a".repeat(CHUNK - 1),
            "\n中文".repeat(4096),
            "\n".repeat(CHUNK)
        );
        let mut cursor = Position::default();
        let mut full = String::new();
        for i in 0..text.len().div_ceil(CHUNK) {
            assert_eq!(cursor.page, i);
            assert_eq!(cursor.lines, full.bytes().filter(|&b| b == b'\n').count());
            full.push_str(cursor.slice(&text).1);
            cursor.step(&text, true);
        }
        assert_eq!(full, text);
        for _ in 0..text.len().div_ceil(CHUNK) {
            cursor.step(&text, false);
        }
        assert_eq!((cursor.page, cursor.lines), (0, 0));
    }
}
