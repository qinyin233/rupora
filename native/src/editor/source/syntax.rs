//! Color source ranges without changing the text, font metrics or cursors.
//! Regular buffers use one Markdown parse. Paged buffers only parse live
//! lines and carry the surrounding fence state from the line index.
use super::*;
use egui::{
    Color32,
    text::{ByteIndex, LayoutJob},
};
use pulldown_cmark::{Event, Tag};

const MAX_SECTIONS: usize = 8192;

pub(super) const MAX_BYTES: usize = 128 * 1024;

/// Parse the full text, or a bounded run of neighboring lines. Store colors
/// in byte coordinates, so slicing the result for a single line never needs
/// a second parse or a character-to-byte index.
pub(super) fn colors(
    source: &str,
    palette: AppPalette,
    plain: Color32,
    references: &markdown::ReferenceDefinitions,
) -> Vec<Color32> {
    let mut colors = Vec::new();
    if source.is_empty() || source.len() > MAX_BYTES {
        return colors;
    }
    // Nested Markdown may have a quadratic sum of range lengths.
    let mut budget = source.len() * 8;
    for (event, mut range) in markdown::events_with_references(source, references) {
        let color = match event {
            Event::Start(Tag::Heading { .. } | Tag::TableHead) => palette.accent,
            Event::Start(Tag::Link { .. } | Tag::Image { .. } | Tag::CodeBlock(_)) => {
                palette.code_string
            }
            Event::Start(Tag::Strong) => palette.code_keyword,
            Event::Start(Tag::Emphasis)
            | Event::Code(_)
            | Event::InlineMath(_)
            | Event::DisplayMath(_)
            | Event::FootnoteReference(_) => palette.code_number,
            Event::Start(Tag::Strikethrough | Tag::BlockQuote(_))
            | Event::Html(_)
            | Event::InlineHtml(_)
            | Event::Rule => palette.secondary,
            Event::TaskListMarker(true) => palette.code_string,
            Event::TaskListMarker(false) => palette.accent,
            Event::Start(Tag::Item) => {
                // Only the list marker, never the item's text or its children.
                let list = &source[range.clone()];
                let digits = list.bytes().take_while(u8::is_ascii_digit).count();
                if !matches!(
                    list.as_bytes().get(digits),
                    Some(b'-' | b'+' | b'*' | b'.' | b')')
                ) {
                    continue;
                }
                range.end = range.start + digits + 1;
                palette.accent
            }
            _ => continue,
        };
        if range.len() > budget {
            return Vec::new();
        }
        budget -= range.len();
        if colors.is_empty() {
            colors.resize(source.len(), plain);
        }
        // Outer ranges arrive first. A code span inside a heading keeps
        // its own color, even if its content happens to look like Markdown.
        colors[range].fill(color);
    }
    colors
}

pub(super) fn paint(job: &mut LayoutJob, palette: AppPalette) {
    let colors = colors(
        &job.text,
        palette,
        job.sections[0].format.color,
        &markdown::ReferenceDefinitions::default(),
    );
    apply(job, &colors);
}

/// If the styling is too dense, leave the original single section alone.
pub(super) fn apply(job: &mut LayoutJob, colors: &[Color32]) {
    let source = &job.text;
    if colors.is_empty() {
        return;
    }
    debug_assert_eq!(source.len(), colors.len());
    let base = &job.sections[0];
    let mut sections = Vec::new();
    let mut start = 0;
    for end in source
        .char_indices()
        .skip(1)
        .map(|(i, _)| i)
        .chain(std::iter::once(source.len()))
    {
        if colors.get(end) == Some(&colors[start]) {
            continue;
        }
        if sections.len() == MAX_SECTIONS {
            return;
        }
        let mut section = base.clone();
        section.byte_range = ByteIndex(start)..ByteIndex(end);
        section.format.color = colors[start];
        sections.push(section);
        start = end;
    }
    job.sections = sections;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(text: &str, palette: AppPalette, width: f32) -> LayoutJob {
        let mut job =
            LayoutJob::simple(text.to_owned(), FontId::monospace(15.), palette.text, width);
        job.keep_trailing_whitespace = true;
        job.sections[0].format.line_height = Some(22.);
        job
    }

    fn at(job: &LayoutJob, word: &str) -> Color32 {
        let start = ByteIndex(job.text.find(word).unwrap());
        job.sections
            .iter()
            .find(|section| section.byte_range.contains(&start))
            .unwrap()
            .format
            .color
    }

    #[test]
    fn source_colors_follow_markdown_ranges_without_hiding_any_delimiters() {
        let text = "# 节 🐦 **重点** 和 `*字*`\n\n- [x] 已完成\n- [ ] 稍后\n\n1. 字面 \\*星\\*，[读书](./笔记.md) 和 ~~过去~~。\n\n~~~md\n# 代码里的标题\n~~~\n\n> 结束\n";
        for dark in [false, true] {
            let palette = app_palette(dark);
            let mut job = sample(text, palette, 265.);
            paint(&mut job, palette);
            for (needle, color) in [
                ("# 节", palette.accent),
                ("🐦", palette.accent),
                ("**重点", palette.code_keyword),
                ("`*字", palette.code_number),
                ("- [x]", palette.accent),
                ("[x]", palette.code_string),
                ("[ ]", palette.accent),
                ("稍后", palette.text),
                ("1. ", palette.accent),
                ("\\*星", palette.text),
                ("读书", palette.code_string),
                ("./笔记", palette.code_string),
                ("过去", palette.secondary),
                ("# 代码", palette.code_string),
                ("结束", palette.secondary),
            ] {
                assert_eq!(at(&job, needle), color, "{needle} dark={dark}");
            }
            assert_eq!(job.text, text);
            let rebuilt = job
                .sections
                .iter()
                .map(|s| &text[s.byte_range.start.0..s.byte_range.end.0])
                .collect::<String>();
            assert_eq!(rebuilt, text);
        }
    }

    #[test]
    fn source_coloring_is_bounded_on_dense_or_single_line_inputs() {
        let palette = app_palette(false);
        for text in [
            "**甲** ".repeat(MAX_SECTIONS),
            "*".repeat(80_000) + "a" + &"*".repeat(80_000),
            "[x](y)".repeat(25_000),
        ] {
            let mut job = sample(&text, palette, 240.);
            paint(&mut job, palette);
            assert_eq!(job.sections.len(), 1);
            assert_eq!(job.sections[0].format.color, palette.text);
            assert!(job.text == text);
        }
    }

    #[test]
    fn source_colors_preserve_wrap_positions_and_every_unicode_caret() {
        let source = "# 记录 e\u{301} 🙂  \n\n**山**与**海**的*早晨*，在[街角](笔记.md)等你。`code` a_b \n\n- [ ] 蓝鹊\n- [x] 远处 🦜\n\n> ~~去年~~ 今天\n\n~~~\n# 名字\n~~~\n";
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        for dark in [false, true] {
            apply_theme(&ctx, dark);
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                for width in [41., 128., 274., 670.] {
                    let palette = app_palette(dark);
                    let mut job = sample(source, palette, width);
                    let plain = ui.fonts_mut(|f| f.layout_job(job.clone()));
                    paint(&mut job, palette);
                    assert!(job.sections.len() > 8);
                    let styled = ui.fonts_mut(|f| f.layout_job(job));
                    assert_eq!(plain.size(), styled.size(), "{width}");
                    assert_eq!(plain.rows.len(), styled.rows.len());
                    for i in 0..=source.chars().count() {
                        let cursor = CCursor::new(i);
                        assert_eq!(
                            plain.pos_from_cursor(cursor),
                            styled.pos_from_cursor(cursor),
                            "{i} at {width}"
                        );
                    }
                }
            });
        }
    }
}
