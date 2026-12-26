//! Optional display width for a standalone Markdown image. The adjacent
//! comment leaves the original link, alt text, title and references intact.
use pulldown_cmark::{CowStr, Event, LinkType, Tag, TagEnd, html};
use std::ops::Range;

const PREFIX: &str = "<!-- rupora-width=";
const SUFFIX: &str = " -->";
pub(crate) const MIN_WIDTH: u16 = 16;
pub(crate) const MAX_WIDTH: u16 = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ImageSize {
    pub(crate) marker: Range<usize>,
    pub(crate) width: Option<u16>,
}

impl ImageSize {
    /// Accept just one canonical comment, immediately after the image.
    /// Anything else is ordinary Markdown and must stay editable as such.
    pub(crate) fn after(source: &str, mut image_end: usize, link: LinkType) -> Option<Self> {
        // pulldown-cmark omits the final empty brackets from the range
        // of a collapsed reference. Include them in the preserved source.
        if matches!(link, LinkType::Collapsed | LinkType::CollapsedUnknown)
            && source.get(image_end..)?.starts_with("[]")
        {
            image_end += 2;
        }
        let tail = source.get(image_end..)?.trim_end();
        let width = if tail.is_empty() {
            None
        } else {
            let digits = tail.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
            if digits.len() > 4
                || digits.starts_with('0')
                || !digits.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let value = digits.parse().ok()?;
            Some((MIN_WIDTH..=MAX_WIDTH).contains(&value).then_some(value)?)
        };
        Some(Self {
            marker: image_end..image_end + tail.len(),
            width,
        })
    }

    pub(crate) fn replacement(&self, width: Option<u16>) -> Option<String> {
        if self.width == width {
            return None;
        }
        match width {
            None => Some(String::new()),
            Some(pixels) if (MIN_WIDTH..=MAX_WIDTH).contains(&pixels) => {
                Some(format!("{PREFIX}{pixels}{SUFFIX}"))
            }
            _ => None,
        }
    }
}

/// Reuse pulldown-cmark's escaping for the URL, title and formatted alt text.
/// The resulting element still passes through the ordinary HTML sanitizer.
pub(super) fn sized_image<'a>(
    start: Event<'a>,
    parser: &mut impl Iterator<Item = (Event<'a>, Range<usize>)>,
    width: u16,
) -> Event<'static> {
    let mut depth = 1;
    let rest = std::iter::from_fn(|| {
        if depth == 0 {
            return None;
        }
        let (event, _) = parser.next()?;
        match &event {
            Event::Start(Tag::Image { .. }) => depth += 1,
            Event::End(TagEnd::Image) => depth -= 1,
            _ => {}
        }
        Some(event)
    });
    let mut element = String::new();
    html::push_html(&mut element, std::iter::once(start).chain(rest));
    if element.starts_with("<img ") {
        element.insert_str(4, &format!(" width=\"{width}\""));
    }
    Event::InlineHtml(CowStr::Boxed(element.into_boxed_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{markdown, native_preview};

    #[test]
    fn image_width_round_trips_source_including_spaces_titles_and_references() {
        let refs = markdown::reference_definitions("[ref]: <资料/水边 鸟.png> \"原始标题\"\n");
        for source in [
            "![白鹭🙂](<资料/水边 鸟.png> \"图题\")  \r\n",
            "  ![**远处**的鸟][ref]\n",
            "![ref][]",
            "![ref]",
            "![方\\]括号](assets/a_(1).jpg)\n",
        ] {
            let read = |s: &str| {
                native_preview::standalone_image_with_references(s, &refs)
                    .unwrap_or_else(|| panic!("not a standalone image: {s:?}"))
            };
            let image = read(source);
            let mut changed = source.to_owned();
            for width in [Some(320), Some(496), None] {
                let size = read(&changed).size;
                let marker = size.replacement(width).unwrap();
                changed.replace_range(size.marker, &marker);
                let loaded = read(&changed);
                assert_eq!(loaded.size.width, width);
                if let Some(pixels) = width {
                    let full = format!("{changed}\n\n[ref]: <资料/水边 鸟.png> \"原始标题\"\n");
                    let html = markdown::render_html_fragment(&full);
                    assert!(
                        html.contains(&format!("width=\"{pixels}\"")),
                        "{full:?} {html}"
                    );
                }
                assert_eq!(loaded.destination, image.destination);
                assert_eq!(loaded.alt, image.alt);
                assert_eq!(loaded.range.end, loaded.size.marker.end);
                assert!(loaded.size.replacement(width).is_none());
            }
            assert_eq!(changed, source);
        }
    }

    #[test]
    fn image_width_is_bounded_and_requires_an_adjacent_canonical_comment() {
        for invalid in [
            " <!-- rupora-width=300 -->",
            "<!-- rupora-width=015 -->",
            "<!-- rupora-width=+24 -->",
            "<!-- rupora-width=0 -->",
            "<!-- rupora-width=4097 -->",
            "<!-- rupora-width=300px -->",
            "<!-- rupora-width=320 -->other",
            "<!-- rupora-width=320 --><!-- more -->",
            "<!-- rupora-width=360\" title=\"x -->",
            "<!-- user note -->",
        ] {
            let source = format!("![图](photo.png){invalid}");
            assert!(
                native_preview::standalone_image(&source).is_none(),
                "{source}"
            );
            assert!(
                !markdown::render_html_fragment(&source).contains(" width=\""),
                "{source}"
            );
        }
        let empty = ImageSize::after("文", 3, LinkType::Inline).unwrap();
        assert!(ImageSize::after("文", 1, LinkType::Inline).is_none());
        assert!(empty.replacement(Some(15)).is_none());
        assert!(empty.replacement(Some(4097)).is_none());
        for width in [MIN_WIDTH, MAX_WIDTH] {
            let update = empty.replacement(Some(width)).unwrap();
            assert_eq!(
                ImageSize::after(&update, 0, LinkType::Inline)
                    .unwrap()
                    .width,
                Some(width)
            );
        }
    }

    #[test]
    fn image_width_export_keeps_escaped_alt_title_source_and_ordinary_markdown() {
        let source = "![**白鹭** & 鸟][r]<!-- rupora-width=260 -->\n\n另一段 ![鱼](fish.jpg)<!-- rupora-width=440 -->\n\n[r]: <水边 鸟.png> \"早晨 & 傍晚\"\n";
        let html = markdown::render_html_fragment(source);
        assert_eq!(html.matches("<img ").count(), 2, "{html}");
        assert_eq!(html.matches("width=\"260\"").count(), 1, "{html}");
        assert!(html.contains("alt=\"白鹭 &amp; 鸟\""), "{html}");
        assert!(html.contains("title=\"早晨 &amp; 傍晚\""), "{html}");
        assert!(!html.contains("width=\"440\""), "{html}");
        assert!(!html.contains("rupora-width"), "{html}");
        let ordinary = markdown::render_html_fragment("![图](photo.png)");
        assert!(!ordinary.contains(" width="));
        let code =
            markdown::render_html_fragment("~~~md\n![图](photo.png)<!-- rupora-width=300 -->\n~~~");
        assert!(!code.contains("<img "));
        assert!(code.contains("rupora-width=300"));
        let escaped = markdown::render_html_fragment(
            "![\\\" & <span>](photo.png \"说明\")<!-- rupora-width=240 -->",
        );
        assert!(escaped.contains("width=\"240\""));
        assert!(!escaped.contains("<span>"));
    }
}
