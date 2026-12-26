//! Give the PDF layout engine a real image box instead of its 300 × 150
//! fallback. Only rewrite the shape of img tags emitted by Markdown.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use printpdf::{Base64OrRaw, Op, PdfDocument, Pt, XObject, XObjectId, XObjectTransform};

use super::{
    LocalImages, encoded_image_sources, ensure_pdf_html_size, image_source_key, image_source_ranges,
};

// CSS pixels within A4 after the PDF margins and the document's body padding.
const MAX_WIDTH: f32 = 600.0;
const MAX_HEIGHT: f32 = 800.0;
const PT_PER_PX: f32 = 72.0 / 96.0;

pub(super) struct PdfImages {
    pub(super) html: String,
    pub(super) resources: BTreeMap<String, Base64OrRaw>,
    boxes: BTreeSet<(XObjectId, u32, u32)>,
    expected: BTreeMap<XObjectId, usize>,
}

fn image_box((w, h): (u32, u32), width: Option<u16>) -> (u32, u32) {
    let w = w as f32;
    let h = h as f32;
    let scale = (width.map_or(w, f32::from).min(MAX_WIDTH) / w).min(MAX_HEIGHT / h);
    (
        (w * scale).round().max(1.0) as u32,
        (h * scale).round().max(1.0) as u32,
    )
}

fn markdown_tag<'a>(prefix: &'a str, suffix: &str) -> Option<(&'a str, Option<u16>)> {
    let (_, tail) = suffix.strip_prefix("\" alt=\"")?.split_once('"')?;
    let tail = if let Some(title) = tail.strip_prefix(" title=\"") {
        title.split_once('"')?.1
    } else {
        tail
    };
    if !tail.starts_with('>') {
        return None;
    }
    let before = prefix.strip_suffix("src=\"")?;
    if let Some(rest) = before.strip_suffix("<img ") {
        return Some((rest, None));
    }
    let (rest, digits) = before.strip_suffix("\" ")?.rsplit_once("<img width=\"")?;
    Some((rest, Some(digits.parse().ok()?)))
}

impl PdfImages {
    pub(super) fn prepare(html: &str, images: &LocalImages) -> Result<Self, String> {
        let mut replacements = BTreeMap::new();
        let mut resources = BTreeMap::new();
        for (index, (source, image)) in encoded_image_sources(images).into_iter().enumerate() {
            let key = format!("ruporaimage{index}");
            replacements.insert(source, (key.clone(), image.dimensions));
            resources.insert(key, Base64OrRaw::Raw(image.bytes.clone()));
        }
        let mut output = String::with_capacity(html.len());
        let mut boxes = BTreeSet::new();
        let mut expected = BTreeMap::new();
        let mut copied = 0;
        for range in image_source_ranges(html) {
            let Some((key, dimensions)) = replacements.get(&image_source_key(&html[range.clone()]))
            else {
                continue;
            };
            let prefix = &html[copied..range.start];
            if let Some((before, width)) = markdown_tag(prefix, &html[range.end..]) {
                let (w, h) = image_box(*dimensions, width);
                let id = printpdf::html::bridge::image_xobject_id(key);
                *expected.entry(id.clone()).or_default() += 1;
                boxes.insert((id, w, h));
                write!(output, "{before}<img width=\"{w}\" height=\"{h}\" src=\"").unwrap();
            } else {
                output.push_str(prefix);
            }
            output.push_str(key);
            ensure_pdf_html_size(output.len())?;
            copied = range.end;
        }
        output.push_str(&html[copied..]);
        ensure_pdf_html_size(output.len())?;
        let mut pdf = Self {
            html: output,
            resources,
            boxes,
            expected,
        };
        pdf.add_figures(images)?;
        Ok(pdf)
    }

    /// printpdf skips inline SVG nodes. Convert only the self-contained
    /// static SVG markup emitted after HTML sanitization. Local images have
    /// already been assigned separate resource keys at this point.
    fn add_figures(&mut self, images: &LocalImages) -> Result<(), String> {
        const OPEN: &str = "<svg width=\"";
        const END: &str = "</svg>";
        if !self.html.contains(OPEN) {
            return Ok(());
        }
        let mut output = String::with_capacity(self.html.len());
        let mut tail = self.html.as_str();
        let mut bytes: usize = images.values().map(|image| image.bytes.len()).sum();
        let mut pixels: u64 = images
            .values()
            .map(|image| {
                let (w, h) = image.dimensions;
                u64::from(w) * u64::from(h)
            })
            .sum();
        let mut count = 0;
        while let Some(start) = tail.find(OPEN) {
            let (before, body) = tail.split_at(start);
            let end = body.find(END).ok_or("PDF 图形缺少 SVG 结束标记")? + END.len();
            if count >= crate::markdown::MAX_GENERATED_BLOCKS {
                return Err("PDF 公式和图表数量超过上限".into());
            }
            let tree = crate::markdown::generated_svg_tree(&body[..end], "PDF")?;
            let size = tree.size();
            // Nested spans hide inline images in printpdf. A div inside a
            // paragraph can also collapse, drawing the next diagram on top.
            // Unwrap only the exact math wrappers emitted by our renderer.
            let after = &body[end..];
            let (before, after, block, scale) = if let Some(head) =
                before.strip_suffix(r#"<span class="math-inline">"#)
                && let Some(rest) = after.trim_start().strip_prefix("</span>")
            {
                (head, rest, false, 22.0 / size.height())
            } else if let Some(head) = before.strip_suffix(r#"<div class="math-display">"#)
                && let Some(rest) = after.trim_start().strip_prefix("</div>")
            {
                if let (Some(start), Some(end)) =
                    (head.strip_suffix("<p>"), rest.strip_prefix("</p>"))
                {
                    (start, end, true, 0.75)
                } else {
                    (head, rest, false, 0.75)
                }
            } else {
                (before, after, true, 1.0)
            };
            let scale = scale
                .min(MAX_WIDTH / size.width())
                .min(MAX_HEIGHT / size.height());
            let width = (size.width() * scale).round().max(1.) as u32;
            let height = (size.height() * scale).round().max(1.) as u32;
            // Render at twice the CSS resolution, within the same aggregate
            // pixel and encoded byte budgets as the document's local images.
            pixels += u64::from(width) * u64::from(height) * 4;
            if pixels > super::MAX_LOCAL_IMAGE_TOTAL_PIXELS {
                return Err("PDF 图片、公式和图表的总像素超过上限".into());
            }
            let mut surface = resvg::tiny_skia::Pixmap::new(width * 2, height * 2)
                .ok_or("无法为 PDF 图形分配画布")?;
            resvg::render(
                &tree,
                resvg::tiny_skia::Transform::from_scale(
                    width as f32 * 2.0 / size.width(),
                    height as f32 * 2.0 / size.height(),
                ),
                &mut surface.as_mut(),
            );
            let png = surface
                .encode_png()
                .map_err(|e| format!("无法生成 PDF 图形：{e}"))?;
            bytes += png.len();
            if bytes > super::MAX_LOCAL_IMAGE_TOTAL_BYTES {
                return Err("PDF 图片、公式和图表的总大小超过上限".into());
            }
            let key = format!("ruporafigure{count}");
            let id = printpdf::html::bridge::image_xobject_id(&key);
            self.expected.insert(id.clone(), 1);
            self.boxes.insert((id, width, height));
            output.push_str(before);
            if block {
                output.push_str(r#"<p style="text-align:center;">"#);
            }
            write!(
                output,
                "<img width=\"{width}\" height=\"{height}\" src=\"{key}\">"
            )
            .unwrap();
            if block {
                output.push_str("</p>");
            }
            self.resources.insert(key, Base64OrRaw::Raw(png));
            tail = after;
            count += 1;
        }
        output.push_str(tail);
        ensure_pdf_html_size(output.len())?;
        self.html = output;
        Ok(())
    }

    fn contains(&self, id: &XObjectId, width: f32, height: f32) -> bool {
        (width.round() - width).abs() < 0.01
            && (height.round() - height).abs() < 0.01
            && self
                .boxes
                .contains(&(id.clone(), width.round() as u32, height.round() as u32))
    }

    pub(super) fn finish(&self, document: &mut PdfDocument, top_margin: Pt) -> Result<(), String> {
        if self.boxes.is_empty() {
            return Ok(());
        }
        let resources = &document.resources.xobjects.map;
        let bounds = |op: &Op| {
            let Op::UseXobject { id, transform } = op else {
                return None;
            };
            let XObject::Image(image) = resources.get(id)? else {
                return None;
            };
            let unit = 96.0 / transform.dpi?;
            Some((
                image.width as f32 * unit * transform.scale_x?,
                image.height as f32 * unit * transform.scale_y?,
            ))
        };

        // printpdf can draw the *entire* bitmap twice, compressed into two
        // consecutive page fragments. Merge only matching draws whose union
        // is an exact box we requested. Keep the larger slot and leave the
        // rest of the page layout, including surrounding text, untouched.
        for index in 1..document.pages.len() {
            let (previous, next) = document.pages.split_at_mut(index);
            let a = &mut previous[index - 1].ops;
            let b = &mut next[0];
            let Some(i) = a.iter().rposition(|op| matches!(op, Op::UseXobject { .. })) else {
                continue;
            };
            let Some(j) = b
                .ops
                .iter()
                .position(|op| matches!(op, Op::UseXobject { .. }))
            else {
                continue;
            };
            let (Some((w, first)), Some((width, second))) = (bounds(&a[i]), bounds(&b.ops[j]))
            else {
                continue;
            };
            let (
                Op::UseXobject {
                    id,
                    transform: upper,
                },
                Op::UseXobject {
                    id: other,
                    transform: lower,
                },
            ) = (&mut a[i], &mut b.ops[j])
            else {
                continue;
            };
            let Some(y) = lower.translate_y else { continue };
            if id != other
                || (w - width).abs() > 0.01
                || upper.translate_x != lower.translate_x
                || (b.media_box.height.0 - top_margin.0 - y.0 - second * PT_PER_PX).abs() > 0.1
                || !self.contains(id, w, first + second)
            {
                continue;
            }
            if first >= second {
                fit(upper, w);
                b.ops.remove(j);
            } else {
                fit(lower, w);
                a.remove(i);
            }
        }

        // HTML dimensions are integral CSS pixels. Restore the exact
        // aspect ratio inside the rounded box even for very thin images.
        let mut draws = BTreeMap::<XObjectId, usize>::new();
        for op in document.pages.iter_mut().flat_map(|p| &mut p.ops) {
            if let Some((w, h)) = bounds(op)
                && let Op::UseXobject { id, transform } = op
            {
                *draws.entry(id.clone()).or_default() += 1;
                if self.contains(id, w, h) {
                    fit(transform, w);
                }
            }
        }

        // A missing draw and a duplicate of another image must not cancel
        // each other out. Check every resource before writing any file.
        for (id, expected) in &self.expected {
            let drawn = draws.get(id).copied().unwrap_or_default();
            if drawn != *expected {
                return Err(format!(
                    "PDF 中有图片、公式或图表排版异常（应绘制 {expected} 次，实际 {drawn} 次）。请尝试将其放在独立段落中。"
                ));
            }
        }
        Ok(())
    }
}

fn fit(transform: &mut XObjectTransform, width: f32) {
    let (Some(x), Some(y)) = (transform.scale_x, transform.scale_y) else {
        return;
    };
    if x > y
        && let Some(left) = &mut transform.translate_x
    {
        left.0 += (1.0 - y / x) * width * PT_PER_PX * 0.5;
    }
    transform.scale_x = Some(x.min(y));
    transform.scale_y = transform.scale_x;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        export::{create_pdf_document, load_local_images},
        markdown,
    };

    #[test]
    fn pdf_draws_images_in_links_formatting_tables_and_lists() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..12 {
            image::RgbaImage::from_pixel(80, 32, image::Rgba([15 * i, 75, 120, 255]))
                .save(d.path().join(format!("p{i}.png")))
                .unwrap();
        }
        let src = "# Image forms\n\none ![a](p0.png) two\n\n[![b](p1.png)](notes.md)\n\n**![c](p2.png)**\n\n- ![d](p3.png)\n- x\n\n> ![e](p4.png)\n\n| A | B |\n| --- | --- |\n| ![f](p5.png) | ![g](p6.png) |\n\n![h](p7.png)\n![i](p8.png)\n\n# ![j](p9.png)\n\n![normal](p10.png)\n\nLast text **word ![k](p11.png) more**.";
        let images = load_local_images(src, Some(d.path())).unwrap();
        let html = markdown::render_html_document(src, "图片", false);
        let mut doc = create_pdf_document(&html, &images).unwrap();
        let ids = doc
            .pages
            .iter()
            .flat_map(|p| p.get_xobject_ids())
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), 12);
        assert_eq!(ids.into_iter().collect::<BTreeSet<_>>().len(), 12);
        let text = doc.extract_text().concat().join("");
        let compact = text.split_whitespace().collect::<String>();
        assert!(
            compact.contains("onetwo") && compact.contains("Lasttextwordmore."),
            "{text:?}"
        );

        // Corrupt one draw while keeping the overall count identical.
        let inputs = PdfImages::prepare(&html, &images).unwrap();
        let mut ops = doc
            .pages
            .iter_mut()
            .flat_map(|page| &mut page.ops)
            .filter(|op| matches!(op, Op::UseXobject { .. }));
        let first = ops.next().unwrap().clone();
        *ops.next().unwrap() = first;
        assert!(
            inputs
                .finish(&mut doc, Pt(0.))
                .unwrap_err()
                .contains("绘制")
        );
        assert!(
            inputs
                .finish(&mut PdfDocument::new("blank"), Pt(0.))
                .unwrap_err()
                .contains("实际 0 次")
        );
    }

    #[test]
    fn pdf_images_use_native_sizes_and_draw_repeated_portraits_once_each() {
        let dir = tempfile::tempdir().unwrap();
        for (name, w, h) in [("square", 150, 150), ("tall", 90, 360), ("wide", 1200, 107)] {
            image::RgbaImage::from_pixel(w, h, image::Rgba([12, 110, 67, 255]))
                .save(dir.path().join(format!("{name}.png")))
                .unwrap();
        }
        let source = format!(
            "![one](square.png \"title\")<!-- rupora-width=100 -->\n\n{}![原图](square.png)\n\n![宽](wide.png)\n\n后文\n",
            "![two](tall.png)<!-- rupora-width=320 -->\n\n".repeat(4)
        );
        let images = load_local_images(&source, Some(dir.path())).unwrap();
        let html = markdown::render_html_document(&source, "宽度", false);
        let doc = create_pdf_document(&html, &images).unwrap();
        let mut sizes = Vec::new();
        for op in doc.pages.iter().flat_map(|p| &p.ops) {
            let Op::UseXobject { id, transform } = op else {
                continue;
            };
            let XObject::Image(image) = &doc.resources.xobjects.map[id] else {
                panic!()
            };
            assert_eq!(transform.scale_x, transform.scale_y, "{id:?} {transform:?}");
            let width =
                image.width as f32 * transform.scale_x.unwrap() * 96.0 / transform.dpi.unwrap();
            sizes.push(width.round() as u32);
        }
        assert_eq!(sizes.len(), 7, "{sizes:?}");
        assert_eq!(sizes[0], 100);
        assert!(
            sizes[1..5].iter().all(|w| (100..=200).contains(w)),
            "{sizes:?}"
        );
        assert_eq!(sizes[5..], [150, 600]);
    }
}
