//! Keep filenames and picker labels readable without altering the source text.
use super::{AppPalette, Arc, Color32, FontId, Ui, Vec2, egui};
use unicode_segmentation::UnicodeSegmentation;

pub(crate) struct DocumentTabLabel {
    pub(crate) title: String,
    pub(crate) folder: Option<String>,
    // UTF-8 byte offsets on grapheme boundaries. Zero keeps ordinary end elision.
    pub(crate) title_prefix: usize,
    pub(crate) folder_prefix: usize,
}

impl DocumentTabLabel {
    pub(crate) fn full_name(&self) -> String {
        match &self.folder {
            Some(folder) => format!("{} · {folder}", self.title),
            None => self.title.clone(),
        }
    }
}

pub(crate) fn common_prefix(left: &str, right: &str) -> usize {
    left.graphemes(true)
        .zip(right.graphemes(true))
        .take_while(|(x, y)| x == y)
        .map(|(g, _)| g.len())
        .sum()
}

pub(crate) fn break_before_difference(text: &str, shared: usize) -> usize {
    if shared == text.len() {
        text.grapheme_indices(true)
            .next_back()
            .map_or(0, |(byte, _)| byte)
    } else {
        shared
    }
}

// In sorted order one of the neighboring distinct strings has the longest
// shared prefix. Give every identical label the same break, in display order.
pub(crate) fn mark_label_prefixes<'a>(labels: impl Iterator<Item = (&'a str, &'a mut usize)>) {
    let mut sorted: Vec<_> = labels.collect();
    sorted.sort_unstable_by_key(|pair| pair.0);
    let mut groups = sorted.chunk_by_mut(|a, b| a.0 == b.0).peekable();
    let mut previous = 0;
    while let Some(group) = groups.next() {
        let text = group[0].0;
        let next = groups.peek().map_or(0, |g| common_prefix(text, g[0].0));
        let at = break_before_difference(text, previous.max(next));
        for (_, prefix) in group {
            **prefix = at;
        }
        previous = next;
    }
}

// Keep the familiar beginning when space allows. Only switch to an
// excerpt if egui actually clipped the distinguishing grapheme.
pub(crate) fn document_line(
    ui: &Ui,
    text: &str,
    prefix: usize,
    width: f32,
    size: f32,
    color: Color32,
) -> Arc<egui::Galley> {
    let layout = |value: String| {
        let mut job =
            egui::text::LayoutJob::simple_singleline(value, FontId::proportional(size), color);
        job.wrap.max_width = width.max(1.);
        job.wrap.max_rows = 1;
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    if prefix == 0 {
        return layout(text.to_owned());
    }

    // Keep the chosen excerpt for the next frame only. Re-run layout for the
    // current font atlas and color even on a hit. Scrolled-out rows expire.
    type Excerpts = egui::cache::FramePublisher<egui::Id, Arc<str>>;
    let key = egui::Id::new((
        "document-excerpt",
        text,
        prefix,
        width.to_bits(),
        size.to_bits(),
        ui.ctx().pixels_per_point().to_bits(),
    ));
    if let Some(excerpt) = ui.memory_mut(|m| {
        let cache = m.caches.cache::<Excerpts>();
        let excerpt = cache.get(&key)?.clone();
        cache.set(key, excerpt.clone());
        Some(excerpt)
    }) {
        return layout(excerpt.to_string());
    }
    let line = fit_document_line(text, prefix, width, size, layout);
    ui.memory_mut(|m| {
        m.caches
            .cache::<Excerpts>()
            .set(key, Arc::from(line.job.text.as_str()))
    });
    line
}

fn fit_document_line(
    text: &str,
    prefix: usize,
    width: f32,
    size: f32,
    layout: impl Fn(String) -> Arc<egui::Galley>,
) -> Arc<egui::Galley> {
    let shows = |line: &egui::Galley, end| {
        !line.elided
            || line.rows.first().is_some_and(|row| {
                // The last glyph is the overflow marker, not part of the filename.
                row.glyphs
                    .iter()
                    .rev()
                    .skip(1)
                    .map(|g| g.chr.len_utf8())
                    .sum::<usize>()
                    >= end
            })
    };
    let full = layout(text.to_owned());
    if !full.elided {
        return full;
    }
    let tail = &text[prefix..];
    let distinct = tail.graphemes(true).next().map_or(0, str::len);
    if shows(&full, prefix + distinct) {
        return full;
    }
    // Try to retain the group as well as the sequence number in names
    // such as “…南岸01” and “…北岸01”. Never cut inside a grapheme cluster.
    let before = &text[..prefix];
    // Budget for both ellipses and a short distinguishing word. Verify
    // the result with the actual glyph layout below (including fallback fonts).
    let keep = ((width / size) as usize).saturating_sub(4).min(4);
    let head = before
        .grapheme_indices(true)
        .nth(keep)
        .map_or("", |(end, _)| &before[..end]);
    let start = before
        .grapheme_indices(true)
        .rev()
        .take(4)
        .take_while(|(_, g)| !matches!(*g, "·" | "/" | "\\" | "_" | "-" | "."))
        .last()
        .map_or(prefix, |(byte, _)| byte);
    if start < prefix && start > head.len() {
        let nearby = layout(format!("{head}…{}", &text[start..]));
        if shows(
            &nearby,
            head.len() + "…".len() + (prefix - start) + distinct,
        ) {
            return nearby;
        }
    }
    if !head.is_empty() {
        let excerpt = layout(format!("{head}…{tail}"));
        if shows(&excerpt, head.len() + "…".len() + distinct) {
            return excerpt;
        }
    }
    layout(format!("…{tail}"))
}

/// Elide each line separately. Keep the full title and path in the
/// widget's accessible name, description and hover text.
pub(crate) fn paint_document_label(
    ui: &Ui,
    rect: egui::Rect,
    title: &str,
    name: &DocumentTabLabel,
    selected: bool,
    palette: AppPalette,
) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let rect = rect.shrink2(Vec2::new(3.0, 0.0));
    let paint = |text: &str, size, y, color, prefix| {
        let galley = document_line(ui, text, prefix, rect.width(), size, color);
        ui.painter().galley(
            egui::pos2(rect.left(), rect.center().y + y - galley.size().y * 0.5),
            galley,
            color,
        );
    };
    let offset = if name.folder.is_some() { -7.5 } else { 0. };
    // Changing tabs must not move the distinguishing part of a title.
    paint(title, 13., offset, palette.text, name.title_prefix);
    if let Some(folder) = &name.folder {
        let color = if selected {
            palette.accent
        } else {
            palette.secondary
        };
        paint(folder, 11.5, 7.5, color, name.folder_prefix);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reusing_an_excerpt_preserves_color_and_reacts_to_width_and_neighbours() {
        let ctx = egui::Context::default();
        super::super::install_fonts(&ctx);
        let text = "观察记录·春季候鸟栖息地调查与周边环境变化·南岸·每日记录·一月·01.md";
        let shore = text.find("南岸").unwrap();
        let month = text.find("一月").unwrap();
        for (width, offset, color, expected) in [
            (106., shore, Color32::BLACK, "南岸"),
            (106., shore, Color32::WHITE, "南岸"),
            (106., month, Color32::WHITE, "一月"),
            (900., month, Color32::BLACK, text),
        ] {
            let _ = ctx.run_ui(Default::default(), |ui| {
                let galley = document_line(ui, text, offset, width, 13., color);
                let painted: String = galley
                    .rows
                    .iter()
                    .flat_map(|row| row.glyphs.iter().map(|glyph| glyph.chr))
                    .collect();
                assert!(painted.contains(expected), "{width} {painted}");
                assert_eq!(galley.job.sections[0].format.color, color);
            });
        }
    }
}
