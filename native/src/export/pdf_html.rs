//! PDF-only compatibility rules for the HTML produced by the Markdown renderer.
//! Browser exports keep their semantic tags, controls and original stylesheet.

use super::ensure_pdf_html_size;

// In printpdf's paged layout, font inheritance from body (or *) can drop
// entire text runs after a heading. Resolve fonts on text-bearing elements.
// Keep preformatted text in a normal block: a pre node can report zero
// content height even when it draws multiple lines over the next paragraph.
const STYLES: &str = r#"
p,div,span,li,ol,ul,table,tr,td,blockquote,em,i,a,s,del,ins,u,sub,sup,small,mark,abbr,dd,dt,pre,figcaption {
  font-family: "RUPORA CJK", "Segoe UI Emoji", sans-serif;
}
h1,h2,h3,h4,h5,h6,b,strong,th { font-family: sans-serif; font-weight: bold; }
code,kbd,samp { font-family: monospace; }
th,td { padding: 4px 12px 12px; }
.rupora-end { display: inline-block; white-space: nowrap; vertical-align: top; }
.rupora-code {
  color: #202124; background-color: #f4f5f6; border-radius: 5px; margin: 14px 0; padding: 6px 12px;
  white-space: pre-wrap; font-family: monospace; font-size: 15px;
}
"#;

/// Return whether the renderer requested a dark page background.
pub(super) fn prepare(html: &mut String) -> Result<bool, String> {
    let mut dark = false;
    if html.contains("<img width=") {
        lift_images(html)?;
    }
    if html.contains("<pre><code") {
        *html = code_blocks(html);
    }
    // Interactive HTML inputs have no printed appearance in printpdf.
    if html.contains("<input ") {
        *html = html
            .replace(r#"<input disabled="" type="checkbox" checked="">"#, "[x] ")
            .replace(r#"<input disabled="" type="checkbox">"#, "[ ] ");
    }
    if let Some(end) = html.find("</style>") {
        dark = html[..end]
            .split_once("<style>")
            .is_some_and(|(_, css)| css.contains("color-scheme: dark;"));
        if dark {
            html.insert_str(
                end,
                ".rupora-code { color: #e8eaf0; background-color: #20242c; }",
            );
        }
        html.insert_str(end, STYLES);
    } else if let Some(end) = html.find("</head>") {
        html.insert_str(end, &format!("<style>{STYLES}</style>"));
    } else if let Some(start) = html.find("<body") {
        html.insert_str(start, &format!("<head><style>{STYLES}</style></head>"));
    }
    ensure_pdf_html_size(html.len())?;
    keep_end_marks(html);
    Ok(dark)
}

/// The paged layout clips the body background to a different box than
/// the glyphs. A final baseline can sit below that box, and the first line
/// of the next page can start above it. Paint an underlay before any text,
/// preserving the side margins and leaving the footer on white paper.
pub(super) fn dark_pages(
    document: &mut printpdf::PdfDocument,
    options: &printpdf::GeneratePdfOptions,
) {
    use printpdf::{Color, Mm, Op, Pt, Rect, Rgb};
    let pt = |mm: Option<f32>| Pt::from(Mm(mm.unwrap_or_default()));
    let left = pt(options.margin_left);
    let right = pt(options.margin_right);
    let bottom = pt(options.margin_bottom);
    // Keep half the top margin as headroom for ascenders across page breaks.
    let top = Pt(pt(options.margin_top).0 / 2.0);
    for page in &mut document.pages {
        let bounds = &page.media_box;
        let paper = Rect::from_xywh(
            bounds.x + left,
            bounds.y + bottom,
            bounds.width - left - right,
            bounds.height - bottom - top,
        );
        // Match the HTML body's #111318.
        let col = Color::Rgb(Rgb::new(17.0 / 255.0, 19.0 / 255.0, 24.0 / 255.0, None));
        page.ops.splice(
            ..0,
            [
                Op::SaveGraphicsState,
                Op::SetFillColor { col },
                Op::DrawPolygon {
                    polygon: paper.to_polygon(),
                },
                Op::RestoreGraphicsState,
            ],
        );
    }
}

/// printpdf can strand the last full stop on its own line. Inline boxes
/// are drawn after their siblings, so only group the final characters of a
/// plain paragraph. Boxing mid-sentence text would reorder copied content.
fn keep_end_marks(html: &mut String) {
    use quick_xml::events::Event;
    const OPEN: &str = r#"<span class="rupora-end">"#;
    const CLOSE: &str = "</span>";
    // Skip short paragraphs that cannot approach the A4 line width.
    const MIN_BYTES: usize = 24 * '字'.len_utf8();
    if !html.contains(['。', '！', '？']) {
        return;
    }
    let (body, mut reader) = super::html_body_reader(html);
    let mut depth = 0usize;
    let mut paragraph = None;
    let mut copied = 0;
    let mut output = String::new();
    loop {
        let from = body + reader.buffer_position() as usize;
        let Ok(event) = reader.read_event() else {
            return;
        };
        let to = body + reader.buffer_position() as usize;
        match event {
            Event::Start(tag) => {
                match tag.name().as_ref() {
                    b"img" | b"br" | b"hr" | b"input" | b"wbr" => continue,
                    b"p" if depth == 1 => paragraph = Some(to),
                    _ => {}
                }
                depth += 1;
            }
            Event::End(tag) => {
                depth = depth.saturating_sub(1);
                if tag.name().as_ref() == b"p" {
                    paragraph = None;
                }
            }
            Event::Text(_)
                if depth == 2
                    && paragraph.is_some_and(|start| to - start >= MIN_BYTES)
                    && html[to..].starts_with("</p>") =>
            {
                let mut tail = html[from..to].char_indices().rev();
                let (Some((_, '。' | '！' | '？')), Some((offset, '\u{3400}'..='\u{9fff}'))) =
                    (tail.next(), tail.next())
                else {
                    continue;
                };
                // This is optional typography. Fall back to the original
                // content if extra markup would exceed the PDF input budget.
                if output.len() + html.len() - copied + OPEN.len() + CLOSE.len()
                    > super::MAX_PDF_HTML_BYTES
                {
                    return;
                }
                // Prefer two Han characters before the stop so the last
                // line is not a single isolated ideograph. Do not cross a
                // word separator, an inline element or a line break.
                let at = from
                    + match tail.next() {
                        Some((prev, '\u{3400}'..='\u{9fff}')) => prev,
                        _ => offset,
                    };
                output.push_str(&html[copied..at]);
                output.push_str(OPEN);
                output.push_str(&html[at..to]);
                output.push_str(CLOSE);
                copied = to;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if copied > 0 {
        output.push_str(&html[copied..]);
        *html = output;
    }
}

/// printpdf omits images nested in inline formatting. Split the formatting
/// around the image, leaving the text on either side and all its attributes
/// intact. Only the PDF copy of the sanitized HTML is changed.
fn lift_images(html: &mut String) -> Result<(), String> {
    use quick_xml::events::Event;
    use std::fmt::Write as _;

    let (start, mut reader) = super::html_body_reader(html);
    let mut stack: Vec<(&str, &str)> = Vec::new();
    let mut output = String::new();
    let mut copied = 0;
    loop {
        let from = start + reader.buffer_position() as usize;
        let event = reader
            .read_event()
            .map_err(|e| format!("无法解析 PDF 图片周围的格式：{e}"))?;
        let to = start + reader.buffer_position() as usize;
        match event {
            Event::Start(ref tag) | Event::Empty(ref tag) if tag.name().as_ref() == b"img" => {
                if stack.is_empty() || !html[from..to].starts_with("<img width=") {
                    continue;
                }
                let extra: usize = stack
                    .iter()
                    .map(|(name, open)| open.len() + name.len() + 3)
                    .sum();
                ensure_pdf_html_size(output.len() + (html.len() - copied) + extra)?;
                output.push_str(&html[copied..from]);
                for (name, _) in stack.iter().rev() {
                    write!(output, "</{name}>").unwrap();
                }
                output.push_str(&html[from..to]);
                for (_, open) in &stack {
                    output.push_str(open);
                }
                copied = to;
            }
            Event::Start(tag) => {
                let open = &html[from..to];
                let Some(name) = open.get(1..1 + tag.name().as_ref().len()) else {
                    continue;
                };
                if matches!(
                    name,
                    "a" | "span"
                        | "strong"
                        | "b"
                        | "i"
                        | "em"
                        | "s"
                        | "del"
                        | "ins"
                        | "small"
                        | "sup"
                        | "sub"
                        | "mark"
                        | "kbd"
                        | "u"
                        | "abbr"
                        | "code"
                ) {
                    stack.push((name, open));
                }
            }
            Event::End(tag)
                if stack
                    .last()
                    .is_some_and(|(name, _)| name.as_bytes() == tag.name().as_ref()) =>
            {
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if copied != 0 {
        output.push_str(&html[copied..]);
        *html = output;
    }
    Ok(())
}

fn code_blocks(html: &str) -> String {
    let mut output = String::with_capacity(html.len());
    let mut remaining = html;
    while let Some((before, body)) = remaining.split_once("<pre><code") {
        output.push_str(before);
        let code = body.strip_prefix('>').or_else(|| {
            let (_, after) = body.strip_prefix(" class=\"")?.split_once('"')?;
            after.strip_prefix('>')
        });
        let Some(code) = code else {
            output.push_str("<pre><code");
            remaining = body;
            continue;
        };
        let Some((text, tail)) = code.split_once("</code></pre>") else {
            output.push_str("<pre><code");
            remaining = body;
            break;
        };
        output.push_str(r#"<div class="rupora-code">"#);
        output.push_str(text);
        output.push_str("</div>");
        remaining = tail;
    }
    output.push_str(remaining);
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{export, markdown};
    use printpdf::{Op, PdfDocument, PdfParseOptions};

    #[test]
    fn dark_paper_protects_text_at_page_breaks_only_for_dark_exports() {
        let mut light =
            markdown::render_html_document("color-scheme: dark;", "color-scheme: dark;", false);
        assert!(!prepare(&mut light).unwrap());

        let source = "A paragraph with ascenders and descenders.\n\n".repeat(80);
        let html = markdown::render_html_document(&source, "Test", true);
        assert!(html.contains("background: #111318;"));
        let document = export::create_pdf_document(&html, &export::LocalImages::new()).unwrap();
        assert!(document.pages.len() > 1);
        for page in &document.pages {
            let [
                Op::SaveGraphicsState,
                Op::SetFillColor {
                    col: printpdf::Color::Rgb(rgb),
                },
                Op::DrawPolygon { polygon },
                Op::RestoreGraphicsState,
                ..,
            ] = page.ops.as_slice()
            else {
                panic!("expected a background before page contents");
            };
            let bytes = [rgb.r, rgb.g, rgb.b].map(|c| (c * 255.).round() as u8);
            assert_eq!(bytes, [17, 19, 24]);
            let points = &polygon.rings[0].points;
            let ys = points.iter().map(|point| point.p.y.0);
            let bottom = ys.clone().fold(f32::INFINITY, f32::min);
            let top = ys.fold(f32::NEG_INFINITY, f32::max);
            // Extend above and below the layout area but keep a white border.
            assert!(bottom > 0.0 && bottom < 50.0);
            assert!(top < page.media_box.height.0 && top > page.media_box.height.0 - 30.0);
        }
    }

    #[test]
    fn pdf_keeps_only_plain_paragraph_end_marks_without_reordering_text() {
        let run = "甲".repeat(42);
        let mut html = format!(
            r#"<body>
<p>{run}。不要移动中间的标点。后面还有文字</p>
<p>{run}<strong>十五</strong>只白鹭。</p>
<p>{run} 好！</p><p>{run}吗？</p>
<p>{run}。</p>
<p>{run}<br>。</p>
<p>{run}
。</p>
<p><code>{run}。</code></p>
<p><a href="https://example.org">{run}。</a></p>
<blockquote><p>{run}。</p></blockquote>
<table><tr><td>{run}。</td></tr></table>
<pre><code>{run}。</code></pre>
<p>结束。</p></body>"#
        );
        let original = html.clone();
        keep_end_marks(&mut html);
        let open = r#"<span class="rupora-end">"#;
        assert_eq!(html.matches(open).count(), 4);
        for pair in ["白鹭。", "好！", "甲吗？", "甲甲。"] {
            assert!(html.contains(&format!("{open}{pair}</span></p>")));
        }
        assert_eq!(html.replace(open, "").replace("</span>", ""), original);
    }

    #[test]
    fn pdf_end_marks_preserve_text_order_across_line_widths() {
        if !export::cjk_font_candidates()
            .iter()
            .any(|font| font.is_file())
        {
            return;
        }
        let mut source = String::new();
        let mut expected = String::new();
        for i in 32..=43 {
            let suffix = ['。', '！', '？'][i % 3];
            let line = format!("{}宽了一倍{suffix}", "春".repeat(i));
            source.push_str(&line);
            source.push_str("\n\n");
            expected.push_str(&line);
        }
        let html = markdown::render_html_document(&source, "段尾", false);
        let bytes = export::render_pdf(&html).unwrap();
        let doc = PdfDocument::parse(
            &bytes,
            &PdfParseOptions {
                fail_on_error: true,
            },
            &mut vec![],
        )
        .unwrap();
        let actual = doc
            .extract_text()
            .concat()
            .join("")
            .replace(char::is_whitespace, "");
        assert!(actual.contains(&expected), "{actual}");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_pdf_uses_distinct_glyphs_for_emoji_and_symbols() {
        if !std::path::Path::new(r"C:\Windows\Fonts\seguiemj.ttf").is_file() {
            return;
        }
        let source = "Mixed 🦀 text 🙂 with 🎉 and 📊. Next ✅.";
        let html = markdown::render_html_document(source, "Symbols", false);
        let bytes = export::render_pdf(&html).unwrap();
        let doc = PdfDocument::parse(
            &bytes,
            &PdfParseOptions {
                fail_on_error: true,
            },
            &mut Vec::new(),
        )
        .unwrap();
        // A single unsupported character may still round-trip as text via
        // .notdef. With multiple symbols it maps them all to the same glyph.
        let text = doc.extract_text().concat().join("");
        for symbol in ['🦀', '🙂', '🎉', '📊', '✅'] {
            assert!(text.contains(symbol), "missing {symbol} in {text:?}");
        }
    }

    #[test]
    fn pdf_preserves_body_text_checklists_and_figures_after_a_heading() {
        let source = r#"# Observations

First paragraph with **bold** followed by plain text.

- [x] Recorded
- [ ] Pending

> Quoted note

~~~rust
fn count() {
    first();

    second();
}
~~~

| Species | Count |
| --- | --- |
| Egret | 12 |

Inline $x^2$ in a sentence.

$$
\frac{1}{2}
$$

~~~mermaid
graph LR
    A[Observe] --> B[Count]
~~~

Last paragraph.
"#;
        let html = markdown::render_html_document(source, "Observations", false);
        assert_eq!(html.matches("<svg ").count(), 3);
        let pdf = export::render_pdf(&html).unwrap();
        // Reopen the artifact. A heading or a few bold glyphs alone can
        // make a page look non-empty while its ordinary paragraphs are gone.
        let doc = PdfDocument::parse(
            &pdf,
            &PdfParseOptions {
                fail_on_error: true,
            },
            &mut Vec::new(),
        )
        .unwrap();
        let text = doc.extract_text().concat().join("");
        let compact = text.split_whitespace().collect::<String>();
        for expected in [
            "Observations",
            "Firstparagraph",
            "bold",
            "followedbyplaintext.",
            "[x]Recorded",
            "[]Pending",
            "Quotednote",
            "first();",
            "second();",
            "Species",
            "Egret",
            "12",
            "Inline",
            "inasentence.",
            "Lastparagraph.",
        ] {
            assert!(compact.contains(expected), "missing {expected} in {text:?}");
        }
        assert_eq!(
            doc.pages
                .iter()
                .flat_map(|page| &page.ops)
                .filter(|op| matches!(op, Op::UseXobject { .. }))
                .count(),
            3
        );
    }

    #[test]
    fn lift_preserves_nested_attributes_and_limits_repeated_wrappers() {
        let open = r#"<a href="notes?x=1&amp;y=2" title="a > b"><strong>"#;
        let image = r#"<img width="18" height="18" src="x" alt="示例">"#;
        let mut html = format!("<body><p>{open}前<br>{image}后</strong></a></p></body>");
        lift_images(&mut html).unwrap();
        assert_eq!(
            html,
            format!("<body><p>{open}前<br></strong></a>{image}{open}后</strong></a></p></body>")
        );
        let mut oversized = format!(
            "<a title=\"{}\">{}</a>",
            "a".repeat(64 * 1024),
            image.repeat(256)
        );
        let bytes = oversized.len();
        assert!(lift_images(&mut oversized).is_err());
        assert_eq!(oversized.len(), bytes);
    }

    #[test]
    fn pdf_code_layout_preserves_indentation_and_escaped_text_only_in_blocks() {
        let mut html = markdown::render_html_document(
            "Inline \u{60}a < b\u{60}\n\n~~~rust\nfn main() {\n    if a < b {}\n}\n~~~\n\n    last();\n",
            "Code",
            false,
        );
        prepare(&mut html).unwrap();
        assert_eq!(html.matches(r#"<div class="rupora-code">"#).count(), 2);
        assert!(html.contains("<code>a &lt; b</code>"));
        assert!(html.contains("fn main() {\n    if a &lt; b {}\n}\n</div>"));
        let raw = r#"<pre><code data-user="plain">custom</code></pre>"#;
        assert_eq!(code_blocks(raw), raw);
    }
}
