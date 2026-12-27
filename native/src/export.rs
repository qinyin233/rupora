use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{ImageFormat, ImageReader};
use printpdf::{
    Base64OrRaw, GeneratePdfOptions, PdfDocument, PdfParseErrorSeverity, PdfParseOptions,
    PdfSaveOptions, PdfToSvgOptions, PdfWarnMsg,
};
#[cfg(test)]
use std::fs::File;
use tempfile::Builder as TempFileBuilder;

use crate::{
    document::{open_readonly_bounded, sync_parent_directory},
    markdown,
};

pub(crate) mod background;
mod pdf_html;
mod pdf_images;
mod target;

const MAX_LOCAL_IMAGES: usize = 32;
const MAX_LOCAL_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_LOCAL_IMAGE_TOTAL_BYTES: usize = 24 * 1024 * 1024;
const MAX_LOCAL_IMAGE_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_LOCAL_IMAGE_TOTAL_PIXELS: u64 = 32 * 1024 * 1024;
const MAX_LOCAL_IMAGE_EDGE: u32 = 8_192;
const MAX_HTML_EXPORT_BYTES: usize = 128 * 1024 * 1024;
const MAX_PDF_HTML_BYTES: usize = 16 * 1024 * 1024;
const MAX_PDF_PAGES: usize = 10_000;
const MAX_PDF_BYTES: usize = 256 * 1024 * 1024;
const MAX_PDF_SVG_TOTAL_BYTES: usize = 128 * 1024 * 1024;
const MAX_RETAINED_PRINT_JOBS: usize = 16;
const MAX_PRINT_JOB_AGE: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Debug)]
pub struct LocalImage {
    bytes: Vec<u8>,
    mime: &'static str,
    dimensions: (u32, u32),
}

pub type LocalImages = BTreeMap<String, LocalImage>;

pub fn render_pdf(html: &str) -> Result<Vec<u8>, String> {
    render_pdf_with_images(html, &LocalImages::new())
}

pub fn render_pdf_with_images(html: &str, images: &LocalImages) -> Result<Vec<u8>, String> {
    let document = create_pdf_document(html, images)?;
    let mut save_warnings = Vec::new();
    let bytes = document.save(&PdfSaveOptions::default(), &mut save_warnings);
    reject_pdf_errors("PDF 保存", &save_warnings)?;
    ensure_pdf_output_size(bytes.len())?;
    if bytes.len() < 5 || !bytes.starts_with(b"%PDF-") {
        return Err("PDF 生成器没有返回有效文档".to_owned());
    }
    Ok(bytes)
}

pub fn render_pdf_svg_pages(html: &str) -> Result<Vec<String>, String> {
    // Render the serialized PDF rather than the in-memory document. printpdf's
    // in-memory SVG path embeds each complete source font, which can turn a
    // small CJK page into hundreds of MiB when the platform font is a large TTC.
    // The PDF serializer subsets those fonts first, so parsing the bounded PDF
    // back also makes this visual-regression helper exercise the real artifact.
    let pdf = render_pdf(html)?;
    let mut parse_warnings = Vec::new();
    let mut document = PdfDocument::parse(
        &pdf,
        &PdfParseOptions {
            fail_on_error: true,
        },
        &mut parse_warnings,
    )
    .map_err(|error| format!("无法重新读取生成的 PDF：{error}"))?;
    reject_pdf_errors("PDF 重新读取", &parse_warnings)?;
    if document.pages.is_empty() {
        return Err("重新读取的 PDF 没有任何页面".to_owned());
    }
    ensure_pdf_page_count(document.pages.len())?;
    // Parsed PDF font programs are already subsets. printpdf currently marks
    // them as requiring another subset pass; that second pass fails for valid
    // PDF subsets that omit optional sfnt tables such as `post`. Treating the
    // parsed programs as final also keeps the SVG font payload bounded.
    for font in document.resources.fonts.map.values_mut() {
        font.meta.requires_subsetting = false;
    }

    let mut warnings = Vec::new();
    let mut pages = Vec::with_capacity(document.pages.len());
    let mut total_svg_bytes = 0usize;
    for page in 1..=document.pages.len() {
        let svg = document
            .page_to_svg(page, &PdfToSvgOptions::default(), &mut warnings)
            .ok_or_else(|| format!("无法渲染 PDF 第 {page} 页"))?;
        total_svg_bytes = add_pdf_svg_bytes(total_svg_bytes, svg.len())?;
        pages.push(svg);
    }
    reject_pdf_errors("PDF 页面渲染", &warnings)?;
    Ok(pages)
}

fn create_pdf_document(html: &str, images: &LocalImages) -> Result<PdfDocument, String> {
    ensure_pdf_html_size(html.len())?;
    let mut fonts = BTreeMap::new();
    if let Some(bytes) = system_cjk_font() {
        fonts.insert("RUPORA CJK".to_owned(), Base64OrRaw::Raw(bytes));
    }
    let options = GeneratePdfOptions {
        margin_top: Some(14.0),
        margin_right: Some(16.0),
        margin_bottom: Some(16.0),
        margin_left: Some(16.0),
        show_page_numbers: Some(true),
        ..GeneratePdfOptions::default()
    };
    let mut inputs = pdf_images::PdfImages::prepare(html, images)?;
    let dark = pdf_html::prepare(&mut inputs.html)?;
    let mut warnings = Vec::new();
    let mut document = PdfDocument::from_html(
        &inputs.html,
        &inputs.resources,
        &fonts,
        &options,
        &mut warnings,
    )
    .map_err(|error| format!("HTML 转 PDF 失败：{error}"))?;
    reject_pdf_errors("HTML 转 PDF", &warnings)?;
    if document.pages.is_empty() {
        return Err("HTML 转 PDF 没有生成任何页面".to_owned());
    }
    ensure_pdf_page_count(document.pages.len())?;
    inputs.finish(
        &mut document,
        printpdf::Mm(options.margin_top.unwrap_or_default()).into(),
    )?;
    if dark {
        pdf_html::dark_pages(&mut document, &options);
    }
    Ok(document)
}

fn reject_pdf_errors(stage: &str, warnings: &[PdfWarnMsg]) -> Result<(), String> {
    let messages = warnings
        .iter()
        .filter(|warning| warning.severity == PdfParseErrorSeverity::Error)
        .take(3)
        .map(|warning| {
            warning
                .msg
                .chars()
                .filter(|character| !character.is_control())
                .take(240)
                .collect::<String>()
        })
        .collect::<Vec<_>>();
    if messages.is_empty() {
        Ok(())
    } else {
        Err(format!("{stage} 失败：{}", messages.join("；")))
    }
}

fn ensure_pdf_html_size(bytes: usize) -> Result<(), String> {
    if bytes > MAX_PDF_HTML_BYTES {
        Err(format!(
            "PDF 的 HTML 输入超过 {} MiB 安全上限",
            MAX_PDF_HTML_BYTES / 1024 / 1024
        ))
    } else {
        Ok(())
    }
}

fn ensure_pdf_page_count(pages: usize) -> Result<(), String> {
    if pages > MAX_PDF_PAGES {
        Err(format!("PDF 超过 {MAX_PDF_PAGES} 页安全上限"))
    } else {
        Ok(())
    }
}

fn ensure_pdf_output_size(bytes: usize) -> Result<(), String> {
    if bytes > MAX_PDF_BYTES {
        Err(format!(
            "PDF 输出超过 {} MiB 安全上限",
            MAX_PDF_BYTES / 1024 / 1024
        ))
    } else {
        Ok(())
    }
}

fn add_pdf_svg_bytes(total: usize, page_bytes: usize) -> Result<usize, String> {
    total
        .checked_add(page_bytes)
        .filter(|bytes| *bytes <= MAX_PDF_SVG_TOTAL_BYTES)
        .ok_or_else(|| {
            format!(
                "PDF 页面 SVG 总输出超过 {} MiB 安全上限",
                MAX_PDF_SVG_TOTAL_BYTES / 1024 / 1024
            )
        })
}

pub fn load_local_images(
    source: &str,
    base_directory: Option<&Path>,
) -> Result<LocalImages, String> {
    let Some(base_directory) = base_directory else {
        return Ok(LocalImages::new());
    };
    let canonical_base = base_directory
        .canonicalize()
        .map_err(|error| format!("无法解析文档资源目录 {}：{error}", base_directory.display()))?;
    let destinations = markdown::local_image_destinations(source);
    if destinations.len() > MAX_LOCAL_IMAGES {
        return Err(format!("本地图片超过 {MAX_LOCAL_IMAGES} 个导出上限"));
    }

    let mut images = LocalImages::new();
    let mut total_bytes = 0usize;
    let mut total_pixels = 0u64;
    for destination in destinations {
        let resource_path = local_resource_path(&canonical_base, &destination)?;
        let source_bytes = read_local_image(&resource_path)?;
        let resource_root = if resource_path.starts_with(&canonical_base) {
            canonical_base.as_path()
        } else {
            resource_path.parent().unwrap_or(&canonical_base)
        };
        let (bytes, mime, width, height) =
            normalize_local_image(&source_bytes, &resource_path, resource_root)?;
        total_bytes = total_bytes
            .checked_add(bytes.len())
            .filter(|total| *total <= MAX_LOCAL_IMAGE_TOTAL_BYTES)
            .ok_or_else(|| {
                format!(
                    "本地图片总大小超过 {} MiB 导出上限",
                    MAX_LOCAL_IMAGE_TOTAL_BYTES / 1024 / 1024
                )
            })?;
        let pixels = u64::from(width).saturating_mul(u64::from(height));
        total_pixels = total_pixels
            .checked_add(pixels)
            .filter(|pixels| *pixels <= MAX_LOCAL_IMAGE_TOTAL_PIXELS)
            .ok_or_else(|| {
                format!(
                    "本地图片总像素超过 {} 百万像素导出上限",
                    MAX_LOCAL_IMAGE_TOTAL_PIXELS / 1_000_000
                )
            })?;
        images.insert(
            destination,
            LocalImage {
                bytes,
                mime,
                dimensions: (width, height),
            },
        );
    }
    Ok(images)
}

fn normalize_local_image(
    bytes: &[u8],
    path: &Path,
    resource_root: &Path,
) -> Result<(Vec<u8>, &'static str, u32, u32), String> {
    if path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"))
    {
        return rasterize_svg(bytes, path, resource_root);
    }

    normalize_raster_image(bytes, path)
}

fn normalize_raster_image(
    bytes: &[u8],
    path: &Path,
) -> Result<(Vec<u8>, &'static str, u32, u32), String> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| format!("无法识别图片 {}：{error}", path.display()))?;
    let format = reader
        .format()
        .ok_or_else(|| format!("无法识别图片格式：{}", path.display()))?;
    if !matches!(
        format,
        ImageFormat::Png
            | ImageFormat::Jpeg
            | ImageFormat::Gif
            | ImageFormat::WebP
            | ImageFormat::Bmp
            | ImageFormat::Ico
    ) {
        return Err(format!("图片 {} 的格式不受支持", path.display()));
    }
    let (width, height) = reader
        .into_dimensions()
        .map_err(|error| format!("无法读取图片尺寸 {}：{error}", path.display()))?;
    validate_image_dimensions(path, width, height)?;
    let decoded = image::load_from_memory_with_format(bytes, format)
        .map_err(|error| format!("图片数据不完整 {}：{error}", path.display()))?;
    match format {
        ImageFormat::Png => Ok((bytes.to_vec(), "image/png", width, height)),
        ImageFormat::Jpeg => Ok((bytes.to_vec(), "image/jpeg", width, height)),
        _ => {
            let mut encoded = Cursor::new(Vec::new());
            decoded
                .write_to(&mut encoded, ImageFormat::Png)
                .map_err(|error| format!("无法规范化图片 {}：{error}", path.display()))?;
            Ok((encoded.into_inner(), "image/png", width, height))
        }
    }
}

fn rasterize_svg(
    bytes: &[u8],
    path: &Path,
    resource_root: &Path,
) -> Result<(Vec<u8>, &'static str, u32, u32), String> {
    let resources = SvgResources::default();
    let directory = path.parent().unwrap_or(resource_root);
    let options = usvg::Options {
        resources_dir: Some(directory.to_path_buf()),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|mime, data, options| {
                resources.resolve(|| normalize_svg_resource(mime, data, options, path))
            }),
            resolve_string: Box::new(|href, options| {
                resources.resolve(|| {
                    let resource_path = resolve_local_resource(directory, resource_root, href)?;
                    let data = Arc::new(read_local_image(&resource_path)?);
                    let mime = if resource_path
                        .extension()
                        .and_then(|extension| extension.to_str())
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"))
                    {
                        "image/svg+xml"
                    } else {
                        "text/plain"
                    };
                    normalize_svg_resource(mime, data, options, &resource_path)
                })
            }),
        },
        ..crate::svg_fonts::options()
    };
    let tree = usvg::Tree::from_data(bytes, &options)
        .map_err(|error| format!("无法解析 SVG {}：{error}", path.display()))?;
    if let Some(error) = &resources.0.lock().unwrap().error {
        return Err(format!(
            "无法导出 SVG {} 的图片资源：{error}",
            path.display()
        ));
    }
    let size = tree.size();
    if !size.width().is_finite() || !size.height().is_finite() {
        return Err(format!("SVG {} 的尺寸无效", path.display()));
    }
    let width = size.width().ceil() as u32;
    let height = size.height().ceil() as u32;
    validate_image_dimensions(path, width, height)?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| format!("无法为 SVG {} 分配画布", path.display()))?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    let png = pixmap
        .encode_png()
        .map_err(|error| format!("无法规范化 SVG {}：{error}", path.display()))?;
    Ok((png, "image/png", width, height))
}

// The SVG parser's default resolver bypasses our file and decoding limits and
// silently skips failed images. Keep its image references bounded and surface
// failures before an incomplete SVG can replace an existing export.
#[derive(Default)]
struct SvgResources(Mutex<SvgResourceBudget>);

#[derive(Default)]
struct SvgResourceBudget {
    count: usize,
    bytes: usize,
    pixels: u64,
    error: Option<String>,
}

impl SvgResources {
    fn resolve(
        &self,
        load: impl FnOnce() -> Result<(usvg::ImageKind, usize, u64), String>,
    ) -> Option<usvg::ImageKind> {
        let mut budget = self.0.lock().unwrap();
        if budget.error.is_some() {
            return None;
        }
        let result = (|| {
            if budget.count >= MAX_LOCAL_IMAGES {
                return Err(format!("SVG 图片资源超过 {MAX_LOCAL_IMAGES} 个导出上限"));
            }
            budget.count += 1;
            let (image, bytes, pixels) = load()?;
            budget.bytes = budget
                .bytes
                .checked_add(bytes)
                .filter(|total| *total <= MAX_LOCAL_IMAGE_TOTAL_BYTES)
                .ok_or_else(|| "SVG 图片资源总大小超过导出上限".to_owned())?;
            budget.pixels = budget
                .pixels
                .checked_add(pixels)
                .filter(|total| *total <= MAX_LOCAL_IMAGE_TOTAL_PIXELS)
                .ok_or_else(|| "SVG 图片资源总像素超过导出上限".to_owned())?;
            Ok(image)
        })();
        match result {
            Ok(image) => Some(image),
            Err(error) => {
                budget.error = Some(error);
                None
            }
        }
    }
}

fn normalize_svg_resource(
    mime: &str,
    data: Arc<Vec<u8>>,
    options: &usvg::Options<'_>,
    path: &Path,
) -> Result<(usvg::ImageKind, usize, u64), String> {
    if data.len() as u64 > MAX_LOCAL_IMAGE_BYTES {
        return Err(format!("SVG 图片资源 {} 超过大小上限", path.display()));
    }
    let source_bytes = data.len();
    let image = (usvg::ImageHrefResolver::default_data_resolver())(mime, data, options)
        .ok_or_else(|| format!("无法识别 SVG 图片资源：{}", path.display()))?;
    let (image, bytes, width, height) = match image {
        usvg::ImageKind::SVG(tree) => {
            let size = tree.size();
            let width = size.width().ceil() as u32;
            let height = size.height().ceil() as u32;
            validate_image_dimensions(path, width, height)?;
            // usvg disables image references inside an SVG image, so sub-SVGs
            // cannot recursively reopen files or evade this resource budget.
            (usvg::ImageKind::SVG(tree), source_bytes, width, height)
        }
        usvg::ImageKind::JPEG(data)
        | usvg::ImageKind::PNG(data)
        | usvg::ImageKind::GIF(data)
        | usvg::ImageKind::WEBP(data) => {
            let (data, mime, width, height) = normalize_raster_image(&data, path)?;
            let bytes = data.len();
            let image = if mime == "image/jpeg" {
                usvg::ImageKind::JPEG(Arc::new(data))
            } else {
                usvg::ImageKind::PNG(Arc::new(data))
            };
            (image, bytes, width, height)
        }
    };
    Ok((image, bytes, u64::from(width) * u64::from(height)))
}

fn validate_image_dimensions(path: &Path, width: u32, height: u32) -> Result<(), String> {
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if width == 0
        || height == 0
        || width > MAX_LOCAL_IMAGE_EDGE
        || height > MAX_LOCAL_IMAGE_EDGE
        || pixels > MAX_LOCAL_IMAGE_PIXELS
    {
        Err(format!(
            "图片 {} 的 {}×{} 像素超过导出上限",
            path.display(),
            width,
            height
        ))
    } else {
        Ok(())
    }
}

fn read_local_image(path: &Path) -> Result<Vec<u8>, String> {
    let mut file = open_readonly_bounded(path)
        .map_err(|error| format!("无法打开图片 {}：{error}", path.display()))?;
    let metadata = file
        .metadata()
        .map_err(|error| format!("无法检查图片 {}：{error}", path.display()))?;
    if !metadata.is_file() || metadata.len() > MAX_LOCAL_IMAGE_BYTES {
        return Err(format!(
            "图片 {} 超过 {} MiB 导出上限或不是普通文件",
            path.display(),
            MAX_LOCAL_IMAGE_BYTES / 1024 / 1024
        ));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    Read::by_ref(&mut file)
        .take(MAX_LOCAL_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("无法读取图片 {}：{error}", path.display()))?;
    if bytes.len() as u64 > MAX_LOCAL_IMAGE_BYTES {
        return Err(format!(
            "图片 {} 在读取期间超过 {} MiB 导出上限",
            path.display(),
            MAX_LOCAL_IMAGE_BYTES / 1024 / 1024
        ));
    }
    Ok(bytes)
}

pub fn embed_local_images(html: &str, images: &LocalImages) -> Result<String, String> {
    if html.len() > MAX_HTML_EXPORT_BYTES {
        return Err(format!(
            "HTML 导出超过 {} MiB 安全上限",
            MAX_HTML_EXPORT_BYTES / 1024 / 1024
        ));
    }

    let images = encoded_image_sources(images);
    let mut projected_bytes = html.len();
    for range in image_source_ranges(html) {
        let Some(image) = images.get(&image_source_key(&html[range.clone()])) else {
            continue;
        };
        let encoded_bytes = image
            .bytes
            .len()
            .checked_add(2)
            .and_then(|bytes| bytes.checked_div(3))
            .and_then(|groups| groups.checked_mul(4))
            .ok_or_else(|| "无法计算嵌入图片的 HTML 大小".to_owned())?;
        let replacement_bytes = "data:".len() + image.mime.len() + ";base64,".len() + encoded_bytes;
        projected_bytes = projected_bytes
            .checked_sub(range.len())
            .and_then(|bytes| bytes.checked_add(replacement_bytes))
            .filter(|bytes| *bytes <= MAX_HTML_EXPORT_BYTES)
            .ok_or_else(|| {
                format!(
                    "嵌入本地图片后的 HTML 超过 {} MiB 安全上限",
                    MAX_HTML_EXPORT_BYTES / 1024 / 1024
                )
            })?;
    }

    let mut replacements = BTreeMap::new();
    for (source, image) in images {
        let encoded = STANDARD.encode(&image.bytes);
        replacements.insert(source, format!("data:{};base64,{encoded}", image.mime));
    }
    let output = rewrite_image_sources(html, &replacements);
    debug_assert_eq!(output.len(), projected_bytes);
    Ok(output)
}

fn local_resource_path(base_directory: &Path, destination: &str) -> Result<PathBuf, String> {
    resolve_local_resource(base_directory, base_directory, destination)
}

fn resolve_local_resource(
    base_directory: &Path,
    resource_root: &Path,
    destination: &str,
) -> Result<PathBuf, String> {
    let path_part = destination.split(['?', '#']).next().unwrap_or_default();
    let decoded = percent_decode_path(path_part)?;
    let path = Path::new(&decoded);
    let absolute_destination = path.is_absolute();
    let candidate = if absolute_destination {
        path.to_path_buf()
    } else {
        base_directory.join(path)
    };
    let canonical = candidate
        .canonicalize()
        .map_err(|error| format!("无法解析图片 {destination}：{error}"))?;
    if !absolute_destination && !canonical.starts_with(resource_root) {
        return Err(format!("图片路径越过文档目录：{destination}"));
    }
    Ok(canonical)
}

fn percent_decode_path(value: &str) -> Result<String, String> {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return Err(format!("图片路径包含无效转义：{value}"));
            }
            let high = hex_value(bytes[index + 1]);
            let low = hex_value(bytes[index + 2]);
            let Some(decoded) = high.zip(low).map(|(high, low)| (high << 4) | low) else {
                return Err(format!("图片路径包含无效转义：{value}"));
            };
            output.push(decoded);
            index += 3;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(output).map_err(|_| format!("图片路径不是有效 UTF-8：{value}"))
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn encoded_image_sources(images: &LocalImages) -> BTreeMap<String, &LocalImage> {
    images
        .iter()
        .map(|(source, image)| {
            let mut encoded = String::new();
            pulldown_cmark_escape::escape_href(&mut encoded, source).unwrap();
            (image_source_key(&encoded), image)
        })
        .collect()
}

fn image_source_key(source: &str) -> String {
    // Ammonia serializes an apostrophe literally inside a double-quoted
    // attribute; pulldown-cmark emits its entity. Both denote the same URL.
    source.replace("&#x27;", "'")
}

fn html_body_reader(html: &str) -> (usize, quick_xml::Reader<&[u8]>) {
    let start = html.find("<body").unwrap_or_default();
    let mut reader = quick_xml::Reader::from_str(&html[start..]);
    // The sanitized HTML has void elements (img, br, hr) without end tags.
    reader.config_mut().check_end_names = false;
    reader.config_mut().allow_unmatched_ends = true;
    (start, reader)
}

/// Only real image attributes may be replaced. A Markdown example can
/// contain the exact same src="..." string in prose, code or another tag.
fn image_source_ranges(html: &str) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
    use quick_xml::events::Event;
    let (_, mut reader) = html_body_reader(html);
    let has_images = html.contains("<img");
    std::iter::from_fn(move || {
        if !has_images {
            return None;
        }
        loop {
            let tag = match reader.read_event().ok()? {
                Event::Start(tag) | Event::Empty(tag) if tag.name().as_ref() == b"img" => tag,
                Event::Eof => break,
                _ => continue,
            };
            let Some(src) = tag
                .html_attributes()
                .flatten()
                .find(|a| a.key.as_ref() == b"src")
            else {
                continue;
            };
            // Reader::from_str borrows the raw attribute from the original
            // buffer. Keep the escaped spelling and the exact byte range.
            let value = src.value.as_ref();
            if value.is_empty() {
                continue;
            }
            let start = value.as_ptr().addr().checked_sub(html.as_ptr().addr())?;
            let end = start.checked_add(value.len())?;
            if html.get(start..end)?.as_bytes() == value {
                return Some(start..end);
            }
        }
        None
    })
}

fn rewrite_image_sources(html: &str, replacements: &BTreeMap<String, String>) -> String {
    let mut output = String::with_capacity(html.len());
    let mut copied = 0;
    // Always read URLs from the original HTML. A source named "ruporaimage0"
    // must never match the resource key assigned to a preceding image.
    for range in image_source_ranges(html) {
        if let Some(replacement) = replacements.get(&image_source_key(&html[range.clone()])) {
            output.push_str(&html[copied..range.start]);
            output.push_str(replacement);
            copied = range.end;
        }
    }
    output.push_str(&html[copied..]);
    output
}

pub fn write_pdf(path: &Path, html: &str, images: &LocalImages) -> Result<(), String> {
    let file = target::OutputFile::capture(path)?;
    let bytes = render_pdf_with_images(html, images)?;
    file.write(&bytes)
}

pub fn write_html(path: &Path, html: &str) -> Result<(), String> {
    if html.len() > MAX_HTML_EXPORT_BYTES {
        return Err(format!(
            "HTML 导出超过 {} MiB 安全上限",
            MAX_HTML_EXPORT_BYTES / 1024 / 1024
        ));
    }
    target::OutputFile::capture(path)?.write(html.as_bytes())
}

pub fn print_html(html: &str, images: &LocalImages) -> Result<PathBuf, String> {
    submit_print(&render_pdf_with_images(html, images)?)
}

fn submit_print(bytes: &[u8]) -> Result<PathBuf, String> {
    let directory = eframe::storage_dir("RUPORA")
        .unwrap_or_else(std::env::temp_dir)
        .join("print-jobs");
    fs::create_dir_all(&directory)
        .map_err(|error| format!("无法创建打印目录 {}：{error}", directory.display()))?;
    let _ = cleanup_print_jobs(&directory, SystemTime::now());
    let mut temporary = TempFileBuilder::new()
        .prefix("rupora-print-")
        .suffix(".pdf")
        .tempfile_in(&directory)
        .map_err(|error| format!("无法创建唯一打印文件：{error}"))?;
    temporary
        .write_all(bytes)
        .and_then(|()| temporary.as_file_mut().sync_all())
        .map_err(|error| format!("无法写入打印文件：{error}"))?;
    let (_, path) = temporary
        .keep()
        .map_err(|error| format!("无法保留打印文件：{}", error.error))?;
    sync_parent_directory(&directory)?;
    match send_pdf_to_printer(&path) {
        Ok(()) => {}
        Err(PrintFailure::Rejected(error)) => {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        Err(PrintFailure::Unconfirmed(error)) => return Err(error),
    }
    let _ = cleanup_print_jobs(&directory, SystemTime::now());
    Ok(path)
}

fn cleanup_print_jobs(directory: &Path, now: SystemTime) -> Result<usize, String> {
    let entries = fs::read_dir(directory)
        .map_err(|error| format!("无法清理打印目录 {}：{error}", directory.display()))?;
    let mut jobs = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("rupora-print-") || !name.ends_with(".pdf") {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !metadata.file_type().is_file() {
            continue;
        }
        jobs.push((
            entry.path(),
            metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        ));
    }
    jobs.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));

    let mut removed = 0usize;
    for (index, (path, modified)) in jobs.into_iter().enumerate() {
        let expired = now
            .duration_since(modified)
            .is_ok_and(|age| age > MAX_PRINT_JOB_AGE);
        if (expired || index >= MAX_RETAINED_PRINT_JOBS) && fs::remove_file(path).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

#[cfg(target_os = "windows")]
fn windows_print_command(path: &Path) -> Command {
    use std::os::windows::process::CommandExt as _;
    let mut command = Command::new("powershell.exe");
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            "Start-Process -FilePath $env:RUPORA_PRINT_PATH -Verb Print -WindowStyle Hidden -ErrorAction Stop",
        ])
        .env("RUPORA_PRINT_PATH", path)
        .creation_flags(0x0800_0000);
    command
}

enum PrintFailure {
    Rejected(String),
    Unconfirmed(String),
}

fn send_pdf_to_printer(path: &Path) -> Result<(), PrintFailure> {
    #[cfg(target_os = "windows")]
    let command = windows_print_command(path);
    #[cfg(not(target_os = "windows"))]
    let command = {
        let mut command = Command::new("lp");
        command.arg(path);
        command
    };
    run_print_command(command, Duration::from_secs(120))
}

fn run_print_command(mut command: Command, timeout: Duration) -> Result<(), PrintFailure> {
    use std::{process::Stdio, time::Instant};
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| PrintFailure::Rejected(format!("无法调用系统打印服务：{error}")))?;
    let started = Instant::now();
    let reason = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                return Err(PrintFailure::Rejected(format!(
                    "系统打印命令失败，退出码：{status}"
                )));
            }
            Ok(None) if started.elapsed() >= timeout => break "提交打印超时".to_owned(),
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(error) => break format!("无法确定打印结果：{error}"),
        }
    };
    // End only the helper we started. A downstream spooler may already
    // have accepted the document. Keep its PDF and never submit again.
    if child.kill().is_ok() {
        let _ = child.wait();
    }
    Err(PrintFailure::Unconfirmed(format!(
        "{reason}。任务可能已提交，请先检查系统打印队列，避免重复打印。"
    )))
}

fn system_cjk_font() -> Option<Vec<u8>> {
    cjk_font_candidates()
        .into_iter()
        .find_map(|path| fs::read(path).ok())
}

pub fn cjk_font_candidates() -> Vec<PathBuf> {
    if cfg!(target_os = "windows") {
        vec![
            PathBuf::from(r"C:\Windows\Fonts\msyh.ttc"),
            PathBuf::from(r"C:\Windows\Fonts\msyh.ttf"),
            PathBuf::from(r"C:\Windows\Fonts\simhei.ttf"),
        ]
    } else if cfg!(target_os = "macos") {
        vec![
            PathBuf::from("/System/Library/Fonts/PingFang.ttc"),
            PathBuf::from("/System/Library/Fonts/STHeiti Light.ttc"),
        ]
    } else {
        vec![
            PathBuf::from("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"),
            PathBuf::from("/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc"),
            PathBuf::from("/usr/share/fonts/truetype/wqy/wqy-microhei.ttc"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn print_handoff_timeout_never_claims_the_job_was_rejected() {
        const MARKER: &str = "RUPORA_TEST_PRINT_HELPER";
        if std::env::var_os(MARKER).is_some() {
            std::thread::sleep(Duration::from_secs(5));
            return;
        }
        // Exercise the real process boundary with this test binary only.
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "export::tests::print_handoff_timeout_never_claims_the_job_was_rejected",
            ])
            .env(MARKER, "1");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            command.creation_flags(0x0800_0000);
        }
        let result = run_print_command(command, Duration::from_millis(80));
        assert!(
            matches!(result,Err(PrintFailure::Unconfirmed(message)) if message.contains("检查系统打印队列"))
        );
    }

    #[test]
    fn audit_embeds_unicode_and_unescaped_space_image_paths_in_html() {
        let directory = tempfile::tempdir().unwrap();
        for filename in ["中文.png", "small icon.png", "single'quote.png"] {
            fs::write(
                directory.path().join(filename),
                include_bytes!("../../assets/icons/32x32.png"),
            )
            .unwrap();
            let source = format!("![image](<{filename}>)");
            let images = load_local_images(&source, Some(directory.path())).unwrap();
            let html = markdown::render_html_document(&source, "image paths", false);

            let embedded = embed_local_images(&html, &images).unwrap();

            assert!(
                embedded.contains("src=\"data:image/png;base64,"),
                "image was not embedded for {filename}"
            );
        }
    }

    #[test]
    fn audit_embeds_unicode_and_unescaped_space_image_paths_in_pdf() {
        let directory = tempfile::tempdir().unwrap();
        for filename in ["中文.png", "small icon.png", "single'quote.png"] {
            fs::write(
                directory.path().join(filename),
                include_bytes!("../../assets/icons/32x32.png"),
            )
            .unwrap();
            let source = format!("![image](<{filename}>)");
            let images = load_local_images(&source, Some(directory.path())).unwrap();
            let html = markdown::render_html_document(&source, "image paths", false);

            let document = create_pdf_document(&html, &images).unwrap();

            assert!(
                document
                    .pages
                    .iter()
                    .any(|page| !page.get_xobject_ids().is_empty()),
                "PDF did not draw the image for {filename}"
            );
        }
    }

    #[test]
    fn audit_local_svg_text_is_visible_after_normalization() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("label.svg"),
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="40"><text x="2" y="28" font-family="sans-serif" font-size="24" fill="black">RUPORA</text></svg>"#,
        )
        .unwrap();

        let images = load_local_images("![label](label.svg)", Some(directory.path())).unwrap();
        let rendered = image::load_from_memory(&images["label.svg"].bytes)
            .unwrap()
            .to_rgba8();

        assert!(
            rendered.pixels().any(|pixel| pixel[3] > 0),
            "SVG text disappeared into a fully transparent image"
        );
    }

    #[test]
    fn embeds_only_image_sources_and_leaves_markdown_examples_literal() {
        let dir = tempfile::tempdir().unwrap();
        image::RgbaImage::from_pixel(12, 6, image::Rgba([5, 100, 210, 255]))
            .save(dir.path().join("a.png"))
            .unwrap();
        let source = "![a](a.png)\n\n普通文字 src=\"a.png\"。\n\n~~~html\n<img src=\"a.png\" alt=\"demo\">\n~~~\n";
        let images = load_local_images(source, Some(dir.path())).unwrap();
        let html = markdown::render_html_document(source, "文本", false);
        let embedded = embed_local_images(&html, &images).unwrap();
        assert_eq!(
            embedded.matches("data:image/png;base64,").count(),
            1,
            "{}",
            embedded.split_once("<body>").unwrap().1
        );
        let pdf = pdf_images::PdfImages::prepare(&html, &images).unwrap();
        assert_eq!(pdf.html.matches("ruporaimage0").count(), 1);
        let after = html.split_once("</p>").unwrap().1;
        assert!(embedded.ends_with(after) && pdf.html.ends_with(after));
    }

    #[test]
    fn image_replacement_skips_comments_labels_and_other_attributes() {
        let src = r#"<!-- <img src="a.png"> --><img alt=">" data-src="a.png" src="a.png"><p title='src="a.png"'>src="a.png"</p>"#;
        let replacements = BTreeMap::from([("a.png".to_owned(), "x".to_owned())]);
        assert_eq!(
            rewrite_image_sources(src, &replacements),
            src.replace(" src=\"a.png\"><p", " src=\"x\"><p")
        );
    }

    #[test]
    fn audit_local_svg_resolves_images_relative_to_its_own_directory() {
        let directory = tempfile::tempdir().unwrap();
        let svg_directory = directory.path().join("artwork");
        fs::create_dir(&svg_directory).unwrap();
        image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]))
            .save(svg_directory.join("svg-sibling-tile.png"))
            .unwrap();
        fs::write(
            svg_directory.join("diagram.svg"),
            br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="2" height="2"><image xlink:href="svg-sibling-tile.png" width="2" height="2"/></svg>"#,
        )
        .unwrap();

        let images =
            load_local_images("![diagram](artwork/diagram.svg)", Some(directory.path())).unwrap();
        let rendered = image::load_from_memory(&images["artwork/diagram.svg"].bytes)
            .unwrap()
            .to_rgba8();

        assert_eq!(rendered.get_pixel(0, 0).0, [255, 0, 0, 255]);
    }

    #[test]
    fn audit_local_svg_can_reference_a_parent_asset_inside_the_document_directory() {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir(directory.path().join("artwork")).unwrap();
        image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 255, 0, 255]))
            .save(directory.path().join("shared tile.png"))
            .unwrap();
        fs::write(
            directory.path().join("artwork/diagram.svg"),
            br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="2" height="2"><image xlink:href="../shared%20tile.png" width="2" height="2"/></svg>"#,
        )
        .unwrap();

        let images =
            load_local_images("![diagram](artwork/diagram.svg)", Some(directory.path())).unwrap();
        let rendered = image::load_from_memory(&images["artwork/diagram.svg"].bytes)
            .unwrap()
            .to_rgba8();

        assert_eq!(rendered.get_pixel(0, 0).0, [0, 255, 0, 255]);
    }

    #[test]
    fn audit_local_svg_reports_missing_and_oversized_resources() {
        let directory = tempfile::tempdir().unwrap();
        File::create(directory.path().join("oversized.png"))
            .unwrap()
            .set_len(MAX_LOCAL_IMAGE_BYTES + 1)
            .unwrap();
        image::RgbaImage::new(MAX_LOCAL_IMAGE_EDGE + 1, 1)
            .save(directory.path().join("too-wide.png"))
            .unwrap();
        for (href, expected) in [
            ("missing.png", "无法解析图片"),
            ("oversized.png", "超过"),
            ("too-wide.png", "像素超过"),
        ] {
            fs::write(
                directory.path().join("diagram.svg"),
                format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="2" height="2"><image xlink:href="{href}" width="2" height="2"/></svg>"#,
                ),
            )
            .unwrap();

            let error =
                load_local_images("![diagram](diagram.svg)", Some(directory.path())).unwrap_err();

            assert!(error.contains("SVG"), "{error}");
            assert!(error.contains(expected), "{href}: {error}");
        }
    }

    #[test]
    fn audit_local_svg_references_obey_the_image_count_limit() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("tile.png"),
            include_bytes!("../../assets/icons/32x32.png"),
        )
        .unwrap();
        let references =
            r#"<image xlink:href="tile.png" width="2" height="2"/>"#.repeat(MAX_LOCAL_IMAGES + 1);
        fs::write(
            directory.path().join("diagram.svg"),
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="2" height="2">{references}</svg>"#
            ),
        )
        .unwrap();

        let error =
            load_local_images("![diagram](diagram.svg)", Some(directory.path())).unwrap_err();

        assert!(error.contains("SVG 图片资源超过"), "{error}");
    }

    #[test]
    fn audit_html_image_aliases_share_the_same_embedding_size_calculation() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("中文.png"),
            include_bytes!("../../assets/icons/32x32.png"),
        )
        .unwrap();
        let source = "![raw](中文.png)\n![encoded](%E4%B8%AD%E6%96%87.png)";
        let images = load_local_images(source, Some(directory.path())).unwrap();
        let html = markdown::render_html_document(source, "image aliases", false);

        let embedded = embed_local_images(&html, &images).unwrap();

        assert_eq!(embedded.matches("src=\"data:image/png;base64,").count(), 2);
    }

    #[test]
    fn audit_pdf_does_not_rewrite_an_already_assigned_image_resource() {
        let directory = tempfile::tempdir().unwrap();
        for (filename, color) in [
            ("a.png", [255, 0, 0, 255]),
            ("ruporaimage0", [0, 0, 255, 255]),
        ] {
            image::RgbaImage::from_pixel(2, 2, image::Rgba(color))
                .save_with_format(directory.path().join(filename), ImageFormat::Png)
                .unwrap();
        }
        let source = "![red](a.png)\n\n![blue](ruporaimage0)";
        let images = load_local_images(source, Some(directory.path())).unwrap();
        let html = markdown::render_html_document(source, "distinct images", false);

        let document = create_pdf_document(&html, &images).unwrap();
        let mut drawn_images = document
            .pages
            .iter()
            .flat_map(|page| page.get_xobject_ids())
            .collect::<Vec<_>>();
        drawn_images.sort();
        drawn_images.dedup();

        assert_eq!(drawn_images.len(), 2, "PDF drew the same image twice");
    }

    #[cfg(windows)]
    #[test]
    fn audit_windows_print_passes_the_literal_path_to_the_print_verb() {
        use std::os::windows::process::CommandExt as _;
        let path = Path::new(r"C:\print jobs\quote' & dollar$.pdf");
        let command = windows_print_command(path);
        let args = command.get_args().collect::<Vec<_>>();
        let script_index = args.iter().position(|arg| *arg == "-Command").unwrap() + 1;
        // Exercise the exact PowerShell invocation, replacing only the external
        // print action with a recorder so this test never starts a print job.
        let script = format!(
            "function Start-Process {{ param($FilePath, $Verb, $WindowStyle, $ErrorAction); [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes([string]$FilePath)) }}; {}",
            args[script_index].to_string_lossy(),
        );
        let output = Command::new(command.get_program())
            .args(&args[..script_index])
            .arg(script)
            .args(&args[script_index + 1..])
            .envs(
                command
                    .get_envs()
                    .filter_map(|(key, value)| value.map(|value| (key, value))),
            )
            .creation_flags(0x0800_0000)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            STANDARD.encode(path.to_str().unwrap())
        );
    }

    #[test]
    fn emits_a_valid_pdf_header() {
        let bytes =
            render_pdf("<!doctype html><html><body><h1>RUPORA</h1><p>Native PDF</p></body></html>")
                .unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(bytes.len() > 500);
    }

    #[test]
    fn renders_pdf_pages_back_to_svg_for_visual_regression() {
        let pages = render_pdf_svg_pages(
            "<!doctype html><html><body><h1>RUPORA</h1><p>Visual page</p></body></html>",
        )
        .unwrap();
        assert_eq!(pages.len(), 1);
        assert!(pages[0].starts_with("<svg"));
        assert!(pages[0].contains("<path") || pages[0].contains("<text"));
        assert!(pages[0].len() > 1_000);

        // Do not search the raw SVG for strings such as `NaN`: printpdf embeds
        // complete font files as base64 data URLs, where any such character
        // sequence is valid opaque payload. Parsing the SVG verifies the actual
        // markup and numeric geometry without misclassifying embedded bytes.
        let tree = usvg::Tree::from_str(&pages[0], &usvg::Options::default()).unwrap();
        assert!(tree.size().width().is_finite());
        assert!(tree.size().height().is_finite());
        assert!(tree.size().width() > 0.0);
        assert!(tree.size().height() > 0.0);
    }

    #[test]
    fn embeds_bounded_local_images_in_html_and_pdf() {
        let directory = tempfile::tempdir().unwrap();
        let document_path = directory.path().join("document.md");
        let image_path = directory.path().join("small icon.png");
        fs::write(&document_path, "![icon](small%20icon.png)").unwrap();
        fs::write(&image_path, include_bytes!("../../assets/icons/32x32.png")).unwrap();
        let source = fs::read_to_string(&document_path).unwrap();
        let images = load_local_images(&source, Some(directory.path())).unwrap();
        assert_eq!(images.len(), 1);

        let html = markdown::render_html_document(&source, "images", false);
        let embedded = embed_local_images(&html, &images).unwrap();
        assert!(embedded.contains("src=\"data:image/png;base64,"));
        assert!(!embedded.contains("src=\"small%20icon.png\""));

        let pdf = render_pdf_with_images(&html, &images).unwrap();
        assert!(
            pdf.windows(14).any(|bytes| bytes == b"/Subtype/Image")
                || pdf.windows(15).any(|bytes| bytes == b"/Subtype /Image")
        );
    }

    #[test]
    fn normalizes_every_insertable_image_format_for_html_and_pdf() {
        let directory = tempfile::tempdir().unwrap();
        let image = image::DynamicImage::new_rgba8(2, 2);
        let mut source = String::new();
        for (extension, format) in [
            ("bmp", ImageFormat::Bmp),
            ("gif", ImageFormat::Gif),
            ("ico", ImageFormat::Ico),
            ("webp", ImageFormat::WebP),
        ] {
            let mut encoded = Cursor::new(Vec::new());
            image.write_to(&mut encoded, format).unwrap();
            fs::write(
                directory.path().join(format!("image.{extension}")),
                encoded.into_inner(),
            )
            .unwrap();
            source.push_str(&format!("![{extension}](image.{extension})\n"));
        }
        fs::write(
            directory.path().join("image.svg"),
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><rect width="2" height="2" fill="red"/></svg>"#,
        )
        .unwrap();
        source.push_str("![svg](image.svg)\n");

        let images = load_local_images(&source, Some(directory.path())).unwrap();
        assert_eq!(images.len(), 5);
        assert!(images.values().all(|image| image.mime == "image/png"));
        assert!(
            images
                .values()
                .all(|image| image.bytes.starts_with(b"\x89PNG\r\n\x1a\n"))
        );

        let html = markdown::render_html_document(&source, "formats", false);
        let embedded = embed_local_images(&html, &images).unwrap();
        assert_eq!(embedded.matches("data:image/png;base64,").count(), 5);
        assert!(render_pdf_with_images(&html, &images).is_ok());
    }

    #[test]
    fn unsaved_documents_and_absolute_images_use_the_preview_resource_base() {
        let directory = tempfile::tempdir().unwrap();
        let image_path = directory.path().join("absolute image.png");
        fs::write(&image_path, include_bytes!("../../assets/icons/32x32.png")).unwrap();
        let destination = image_path.to_string_lossy().replace('\\', "/");
        let source = format!("![absolute](<{destination}>)");

        let images = load_local_images(&source, Some(directory.path())).unwrap();
        assert_eq!(images.len(), 1);
        assert!(images.contains_key(&destination));
    }

    #[test]
    fn refuses_images_outside_the_document_directory() {
        let directory = tempfile::tempdir().unwrap();
        let document_directory = directory.path().join("docs");
        fs::create_dir(&document_directory).unwrap();
        let document_path = document_directory.join("document.md");
        fs::write(&document_path, "![outside](../outside.png)").unwrap();
        fs::write(
            directory.path().join("outside.png"),
            include_bytes!("../../assets/icons/32x32.png"),
        )
        .unwrap();

        let error = load_local_images(
            &fs::read_to_string(&document_path).unwrap(),
            Some(&document_directory),
        )
        .unwrap_err();
        assert!(error.contains("越过文档目录"));
    }

    #[test]
    fn rejects_pdf_parser_errors_without_overwriting_an_existing_export() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("existing.pdf");
        fs::write(&target, b"previous export").unwrap();

        let error = write_pdf(&target, "<", &LocalImages::new()).unwrap_err();
        assert!(error.contains("PDF") || error.contains("HTML"));
        assert_eq!(fs::read(target).unwrap(), b"previous export");
    }

    #[test]
    fn rejects_repeated_embedded_image_amplification_before_encoding() {
        let mut images = LocalImages::new();
        images.insert(
            "large.png".to_owned(),
            LocalImage {
                bytes: vec![0; 1024 * 1024],
                mime: "image/png",
                dimensions: (32, 32),
            },
        );
        let html = r#"<img src="large.png">"#.repeat(96);

        let error = embed_local_images(&html, &images).unwrap_err();

        assert!(error.contains("HTML"));
        assert!(error.contains("安全上限"));
    }

    #[test]
    fn rejects_oversized_pdf_html_without_overwriting_an_existing_export() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("existing.pdf");
        fs::write(&target, b"previous export").unwrap();
        let oversized = "x".repeat(MAX_PDF_HTML_BYTES + 1);

        let error = write_pdf(&target, &oversized, &LocalImages::new()).unwrap_err();

        assert!(error.contains("HTML"));
        assert_eq!(fs::read(target).unwrap(), b"previous export");
    }

    #[test]
    fn enforces_pdf_page_output_and_svg_budgets_at_the_boundary() {
        assert!(ensure_pdf_page_count(MAX_PDF_PAGES).is_ok());
        assert!(ensure_pdf_page_count(MAX_PDF_PAGES + 1).is_err());
        assert!(ensure_pdf_output_size(MAX_PDF_BYTES).is_ok());
        assert!(ensure_pdf_output_size(MAX_PDF_BYTES + 1).is_err());
        assert_eq!(
            add_pdf_svg_bytes(MAX_PDF_SVG_TOTAL_BYTES - 1, 1).unwrap(),
            MAX_PDF_SVG_TOTAL_BYTES
        );
        assert!(add_pdf_svg_bytes(MAX_PDF_SVG_TOTAL_BYTES, 1).is_err());
    }

    #[test]
    fn rejects_truncated_local_image_data() {
        let directory = tempfile::tempdir().unwrap();
        let document_path = directory.path().join("document.md");
        fs::write(&document_path, "![broken](broken.png)").unwrap();
        let png = include_bytes!("../../assets/icons/32x32.png");
        fs::write(directory.path().join("broken.png"), &png[..32]).unwrap();

        assert!(
            load_local_images(
                &fs::read_to_string(&document_path).unwrap(),
                Some(directory.path())
            )
            .is_err()
        );
    }

    #[test]
    fn print_job_cleanup_removes_expired_and_excess_pdfs_only() {
        let directory = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        for index in 0..MAX_RETAINED_PRINT_JOBS + 3 {
            fs::write(
                directory
                    .path()
                    .join(format!("rupora-print-{index:02}.pdf")),
                b"pdf",
            )
            .unwrap();
        }
        let old = directory.path().join("rupora-print-expired.pdf");
        fs::write(&old, b"old").unwrap();
        File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_times(
                fs::FileTimes::new().set_modified(now - MAX_PRINT_JOB_AGE - Duration::from_secs(1)),
            )
            .unwrap();
        let unrelated = directory.path().join("keep.pdf");
        fs::write(&unrelated, b"keep").unwrap();

        cleanup_print_jobs(directory.path(), now).unwrap();
        let retained_jobs = fs::read_dir(directory.path())
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("rupora-print-")
            })
            .count();
        assert_eq!(retained_jobs, MAX_RETAINED_PRINT_JOBS);
        assert!(!old.exists());
        assert!(unrelated.exists());
    }

    #[test]
    fn assigns_unique_pdf_resource_ids_to_colliding_source_names() {
        let bytes = include_bytes!("../../assets/icons/32x32.png").to_vec();
        let mut images = LocalImages::new();
        images.insert(
            "a-b.png".to_owned(),
            LocalImage {
                bytes: bytes.clone(),
                mime: "image/png",
                dimensions: (32, 32),
            },
        );
        images.insert(
            "a_b.png".to_owned(),
            LocalImage {
                bytes,
                mime: "image/png",
                dimensions: (32, 32),
            },
        );

        let document = create_pdf_document(
            r#"<html><body><img src="a-b.png"><img src="a_b.png"></body></html>"#,
            &images,
        )
        .unwrap();
        assert_eq!(document.resources.xobjects.map.len(), 2);
    }
}
