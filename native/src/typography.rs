//! Keep common Chinese opening and closing punctuation with its text at soft wraps.
use eframe::egui::{
    Galley,
    epaint::text::FontsView,
    text::{ByteIndex, LayoutJob},
};
use std::sync::Arc;

const OPEN: &str = "（《〈「『【〔〖“‘";
const CLOSE: &str = "，。！？：；、）》〉」』】〕〗”’％‰";

fn prohibited(left: char, right: char) -> bool {
    CLOSE.contains(right) || OPEN.contains(left) || (left == right && matches!(left, '…' | '—'))
}

const MAX_BYTES: usize = 32 * 1024;
const MAX_PASSES: usize = 4;

pub(crate) fn layout(fonts: &mut FontsView<'_>, job: LayoutJob) -> Arc<Galley> {
    let original = fonts.layout_job(job);
    reflow(fonts, &original)
}

pub(crate) fn reflow(fonts: &mut FontsView<'_>, original: &Arc<Galley>) -> Arc<Galley> {
    let job = &original.job;
    if job.text.len() > MAX_BYTES
        || !job.break_on_newline
        || job.wrap.max_rows != usize::MAX
        || original.elided
        || original.rows.len() < 2
    {
        return original.clone();
    }
    let mut best = original.clone();
    let mut score = violations(original);
    if score == 0 {
        return best;
    }

    let bytes: Vec<_> = job
        .text
        .char_indices()
        .map(|(i, _)| i)
        .chain([job.text.len()])
        .collect();
    let mut breaks = Vec::new();
    let mut current = original.clone();
    for _ in 0..MAX_PASSES {
        let added = plan(&current, &bytes);
        if added.is_empty() {
            break;
        }
        breaks.extend(added);
        breaks.sort_unstable();
        breaks.dedup();
        let Some(next) = reshape(fonts, original, &bytes, &breaks) else {
            break;
        };
        let remaining = violations(&next);
        if remaining < score {
            best = next.clone();
            score = remaining;
            if score == 0 {
                break;
            }
        }
        current = next;
    }
    best
}

fn violations(galley: &Galley) -> usize {
    galley
        .rows
        .windows(2)
        .filter(|pair| {
            !pair[0].ends_with_newline
                && pair[0]
                    .glyphs
                    .last()
                    .zip(pair[1].glyphs.first())
                    .is_some_and(|(a, b)| prohibited(a.chr, b.chr))
        })
        .count()
}

fn boundary(text: &str, bytes: &[usize], index: usize) -> bool {
    bytes.get(index).is_some_and(|&at| {
        unicode_segmentation::GraphemeCursor::new(at, text.len(), true).is_boundary(text, 0)
            == Ok(true)
    })
}

// Reflow only the first problematic boundary in a paragraph on each pass.
// Changing it can move all later wrap points in that paragraph.
fn plan(galley: &Galley, bytes: &[usize]) -> Vec<usize> {
    let mut additions = Vec::new();
    let mut start = 0;
    let mut planned = false;
    let text = &galley.job.text;
    for pair in galley.rows.windows(2) {
        let row = &pair[0];
        let end = start + row.glyphs.len();
        if row.ends_with_newline {
            planned = false;
        } else if !planned
            && let Some((last, next)) = row.glyphs.last().zip(pair[1].glyphs.first())
            && prohibited(last.chr, next.chr)
        {
            // Latin words can leave enough room on the previous line for
            // punctuation. Keep the closing marks there if the run fits.
            let following = &pair[1].glyphs;
            let count = following
                .iter()
                .take_while(|g| CLOSE.contains(g.chr))
                .count();
            if count > 0
                && count < following.len()
                && last.max_x() + following[count - 1].max_x() - next.pos.x
                    <= galley.job.wrap.max_width
                && boundary(text, bytes, end + count)
            {
                additions.push(end + count);
                planned = true;
                start = end;
                continue;
            }
            for k in (1..row.glyphs.len()).rev().take(12) {
                let left = row.glyphs[k - 1].chr;
                let right = row.glyphs[k].chr;
                if last.max_x() - row.glyphs[k].pos.x + next.advance_width
                    > galley.job.wrap.max_width + 0.5
                {
                    break;
                }
                if prohibited(left, right) || right.is_whitespace() || !break_allowed(left, right) {
                    continue;
                }
                if boundary(text, bytes, start + k) {
                    additions.push(start + k);
                    planned = true;
                    break;
                }
            }
        }
        start = end + usize::from(row.ends_with_newline);
    }
    additions
}

fn break_allowed(left: char, right: char) -> bool {
    let cjk = |c| matches!(c, '\u{4e00}'..='\u{9fff}' | '\u{3400}'..='\u{4dbf}' | '\u{3040}'..='\u{30ff}' | '\u{20000}'..='\u{323af}');
    cjk(left) || cjk(right) || left.is_whitespace() || OPEN.contains(right) || CLOSE.contains(left)
}

// Feed the font engine a private layout with the requested wrap points.
// Keep its measured rows, with the original job and only its real newlines.
// TextEdit, selection, hit testing and accessibility never see synthetic text.
fn reshape(
    fonts: &mut FontsView<'_>,
    original: &Galley,
    bytes: &[usize],
    breaks: &[usize],
) -> Option<Arc<Galley>> {
    let mut job = (*original.job).clone();
    let mut text = String::with_capacity(job.text.len() + breaks.len());
    let mut from = 0;
    for &i in breaks {
        let to = bytes[i];
        text.push_str(&job.text[from..to]);
        text.push('\n');
        from = to;
    }
    text.push_str(&job.text[from..]);
    job.text = text;
    let shift =
        |byte: ByteIndex| ByteIndex(byte.0 + breaks.partition_point(|&i| bytes[i] <= byte.0));
    for section in &mut job.sections {
        section.byte_range = shift(section.byte_range.start)..shift(section.byte_range.end);
    }
    let shaped = fonts.layout_job(job);
    if shaped.elided || shaped.rows.len() > original.rows.len() + breaks.len() {
        return None;
    }
    let mut result = original.clone();
    result.rows.clone_from(&shaped.rows);
    result.rect = shaped.rect;
    result.mesh_bounds = shaped.mesh_bounds;
    result.num_vertices = shaped.num_vertices;
    result.num_indices = shaped.num_indices;
    let mut inserted = breaks.iter().copied().peekable();
    let mut chars = 0;
    for row in &mut result.rows {
        chars += row.glyphs.len();
        if row.ends_with_newline {
            if inserted.next_if_eq(&chars).is_some() {
                row.ends_with_newline = false;
            } else if original.job.text.as_bytes().get(*bytes.get(chars)?) == Some(&b'\n') {
                chars += 1;
            } else {
                return None;
            }
        }
        // A changed prefix may move a later natural wrap into an emoji
        // sequence even if all explicitly requested points were safe.
        if !row.ends_with_newline && !boundary(&original.job.text, bytes, chars) {
            return None;
        }
    }
    (chars + 1 == bytes.len() && inserted.next().is_none()).then(|| Arc::new(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{self, Color32, FontId, TextFormat, text::CCursor};

    fn with_fonts(test: impl Fn(&mut FontsView<'_>)) {
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(Default::default(), |ui| ui.fonts_mut(|fonts| test(fonts)));
    }

    fn paragraph(text: &str, width: f32) -> LayoutJob {
        LayoutJob::simple(
            text.to_owned(),
            FontId::proportional(18.),
            Color32::WHITE,
            width,
        )
    }

    #[test]
    fn keeps_closing_marks_and_opening_quotes_with_their_neighbors() {
        with_fonts(|fonts| {
            for text in [
                "春天到来，河边又开满了花。",
                "平静的湖面上，一只小船。",
                "请翻开《春天》这本书。",
                "今天记录了这些鸟：白鹭和夜鹭。",
            ] {
                let mut wrapped = false;
                for width in (72..240).step_by(4) {
                    let result = layout(fonts, paragraph(text, width as f32));
                    wrapped |= result.rows.len() > 1;
                    assert_eq!(violations(&result), 0, "{text:?} at {width}");
                    assert_eq!(result.job.text, text);
                    assert!(result.rows.iter().all(|row| !row.ends_with_newline));
                    assert_eq!(result.end().index.0, text.chars().count());
                }
                assert!(wrapped);
            }
        });
    }

    #[test]
    fn soft_breaks_preserve_styled_source_and_real_newlines() {
        with_fonts(|fonts| {
            let mut job = LayoutJob::default();
            job.wrap.max_width = 130.;
            job.keep_trailing_whitespace = true;
            let mut format = TextFormat {
                font_id: FontId::proportional(17.),
                line_height: Some(25.),
                ..Default::default()
            };
            job.append("开头🙂\n\n沿着河道往东，走过一座", 0., format.clone());
            format.color = Color32::BLUE;
            job.append("小桥，\n，保留手动换行！\n", 0., format);
            let text = &job.text;
            let to_index = |s: &str| text[..text.find(s).unwrap()].chars().count();
            let breaks = [to_index("往东"), to_index("小桥")];
            let bytes: Vec<_> = text
                .char_indices()
                .map(|(i, _)| i)
                .chain([text.len()])
                .collect();
            let base = fonts.layout_job(job.clone());
            let new = reshape(fonts, &base, &bytes, &breaks).unwrap();
            assert_eq!(*new.job, job);
            assert_eq!(new.end().index.0, text.chars().count());
            let mut i = 0;
            let mut hard = Vec::new();
            let mut soft = Vec::new();
            for row in &new.rows {
                i += row.glyphs.len();
                if row.ends_with_newline {
                    hard.push(i);
                    i += 1;
                } else {
                    soft.push(i);
                }
            }
            assert_eq!(
                hard,
                text.chars()
                    .enumerate()
                    .filter_map(|(i, c)| (c == '\n').then_some(i))
                    .collect::<Vec<_>>()
            );
            for at in breaks {
                assert!(soft.contains(&at));
                let mut cursor = CCursor::new(at);
                cursor.prefer_next_row = true;
                let point = new.pos_from_cursor(cursor).center();
                assert_eq!(new.cursor_from_pos(point.to_vec2()).index.0, at);
            }
        });
    }

    #[test]
    fn rejects_reflow_that_separates_a_grapheme() {
        with_fonts(|fonts| {
            for group in ["e\u{301}", "👩‍💻", "🇨🇳", "👍🏽"] {
                let text = format!("甲{group}乙");
                let base = fonts.layout_job(paragraph(&text, 600.));
                let bytes: Vec<_> = text
                    .char_indices()
                    .map(|(i, _)| i)
                    .chain([text.len()])
                    .collect();
                assert!(reshape(fonts, &base, &bytes, &[1]).is_some());
                for i in 2..=group.chars().count() {
                    assert!(reshape(fonts, &base, &bytes, &[i]).is_none(), "{group} {i}");
                }
            }
        });
    }

    #[test]
    fn leaves_unwrapped_truncated_and_oversized_text_in_the_native_cache() {
        with_fonts(|fonts| {
            let mut short = paragraph("保留，省略号。", 17.);
            short.wrap.max_rows = 1;
            for job in [
                paragraph("原文\n，手动换行", 600.),
                paragraph("English wording, line two!", 75.),
                short,
                paragraph(&"你好，明天见。".repeat(MAX_BYTES / 20 + 1), 125.),
            ] {
                let base = fonts.layout_job(job.clone());
                assert!(Arc::ptr_eq(&base, &reflow(fonts, &base)));
            }
        });
    }
}
