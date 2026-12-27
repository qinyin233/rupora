//! Edit one inline Markdown link in the same source block and revision that
//! opened the dialog. Keep the user's spelling of untouched fields.
mod insertion;

pub(super) use insertion::insert;

use std::ops::Range;

use pulldown_cmark::{Event, LinkType, Tag, TagEnd};

use super::{byte_range_to_char_range, char_to_byte, escape_selected_link_label};
use crate::{
    document::{Document, EditKind, EditSelection, SnapshotToken},
    markdown::{self, ReferenceDefinitions},
};

const SINGLE_LINE: &str = "请在同一段落的单行文字内编辑链接";
const UNSUPPORTED: &str = "此处无法插入行内链接，请在源码中编辑";
const STALE: &str = "文稿已更改，请重新选择要编辑的链接";
const TOO_LONG: &str = "链接过长，请在源码中编辑";
const MAX_BYTES: usize = 32 * 1024;

#[derive(Debug)]
struct Inline {
    label: Range<usize>,
    destination: Range<usize>,
    url: String,
    title: String,
}

#[derive(Debug)]
pub(crate) struct LinkDraft {
    pub token: SnapshotToken,
    pub selection: EditSelection,
    pub label: String,
    pub destination: String,
    pub title: String,
    block: Range<usize>,
    target: Range<usize>,
    original: Option<Inline>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Apply,
    Remove,
    InsertPlaceholder,
}

impl LinkDraft {
    pub fn open(
        document: &mut Document,
        selection: impl Into<EditSelection>,
    ) -> Result<Self, &'static str> {
        let selection = selection.into();
        let range = selection.range.as_ref().ok_or(SINGLE_LINE)?;
        let token = document.snapshot_token();
        let view = document.render_view();
        let start = char_to_byte(view.source, range.start);
        let end = char_to_byte(view.source, range.end);
        let selected = view.source.get(start..end).ok_or(SINGLE_LINE)?;
        if selected.contains(['\r', '\n']) {
            return Err(SINGLE_LINE);
        }
        if selected.len() > MAX_BYTES {
            return Err(TOO_LONG);
        }
        let index = view.blocks.partition_point(|b| b.range.start <= start);
        let previous = index.checked_sub(1).and_then(|i| view.blocks.get(i));
        let block = if let Some(b) = previous.filter(|b| end <= b.range.end) {
            b.range.clone()
        } else {
            // A lone terminal newline or the separator between paragraphs
            // has no block of its own. Include its neighbours so the final
            // parse can detect list, fence and indentation context.
            let next = view.blocks.get(index);
            let gap = previous.map_or(0, |b| b.range.end)
                ..next.map_or(view.source.len(), |b| b.range.start);
            if start != end || !view.source[gap].trim().is_empty() {
                return Err(UNSUPPORTED);
            }
            previous.map_or(0, |b| b.range.start)..next.map_or(view.source.len(), |b| b.range.end)
        };
        if block.start == 0 && markdown::parse_front_matter(view.source).is_some() {
            return Err("请在正文中编辑链接");
        }
        let source = &view.source[block.clone()];
        let mut target = (start - block.start)..(end - block.start);
        let original = locate(source, &view.references, &mut target)?;
        let (label, destination, title) = if let Some(old) = &original {
            let raw = &source[target.clone()];
            (
                raw[old.label.clone()].to_owned(),
                old.url.clone(),
                old.title.clone(),
            )
        } else {
            (selected.to_owned(), String::new(), String::new())
        };
        Ok(Self {
            token,
            selection,
            label,
            destination,
            title,
            block,
            target,
            original,
        })
    }

    pub fn existing(&self) -> bool {
        self.original.is_some()
    }

    // Keep one extra character so even an oversized all-ASCII paste
    // remains invalid instead of being accepted as a truncated address.
    pub const FIELD_LIMIT: usize = MAX_BYTES + 1;

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.label.len() + self.destination.len() + self.title.len() > MAX_BYTES {
            return Err(TOO_LONG);
        }
        if self.label.contains(['\r', '\n']) || self.title.contains(['\r', '\n']) {
            return Err(SINGLE_LINE);
        }
        destination(&self.destination).map(|_| ())
    }

    pub fn apply(
        &self,
        document: &mut Document,
        remove: bool,
    ) -> Result<Range<usize>, &'static str> {
        self.change(
            document,
            if remove {
                Change::Remove
            } else {
                Change::Apply
            },
        )
    }

    // Reuse the parsed block and the dialog's validation of the resulting
    // Markdown. Only a new shortcut placeholder may have an incomplete URL.
    pub fn insert_placeholder(
        &self,
        document: &mut Document,
    ) -> Result<Range<usize>, &'static str> {
        if self.existing() {
            return Err(UNSUPPORTED);
        }
        self.change(document, Change::InsertPlaceholder)
    }

    fn change(
        &self,
        document: &mut Document,
        change: Change,
    ) -> Result<Range<usize>, &'static str> {
        if document.snapshot_token() != self.token {
            return Err(STALE);
        }
        let block = document.content.get(self.block.clone()).ok_or(STALE)?;
        let raw = block.get(self.target.clone()).ok_or(STALE)?;
        let remove = change == Change::Remove;
        let quick = change == Change::InsertPlaceholder;
        let destination = if quick {
            "https://"
        } else {
            self.destination.trim()
        };
        if change == Change::Apply {
            self.validate()?;
        }
        let mut placeholder = None;
        let mut updated = block.to_owned();
        let inserted = if let Some(old) = &self.original {
            let replacement = if remove {
                raw[old.label.clone()].to_owned()
            } else {
                self.updated_markdown(old, raw, destination)
            };
            if raw == replacement {
                return self.selection.range.clone().ok_or(STALE);
            }
            updated.replace_range(self.target.clone(), &replacement);
            self.target.start..self.target.start + replacement.len()
        } else if remove {
            return Err(UNSUPPORTED);
        } else {
            let label = if quick {
                escape_selected_link_label(&self.label)
            } else {
                self.label_source(destination)
            };
            let suffix = format!("{}{}", url_source(destination), self.title_source());
            let placed = insert(&mut updated, self.target.clone(), &label, &suffix);
            if quick {
                placeholder = Some(placed.label);
            }
            placed.link
        };
        if inserted.len() > MAX_BYTES {
            return Err(TOO_LONG);
        }
        if !remove {
            let refs = document.cached_references();
            let exact = markdown::events_with_references(&updated, &refs).any(|(event, bounds)| {
                let Event::Start(Tag::Link {
                    link_type: LinkType::Inline,
                    dest_url,
                    title,
                    ..
                }) = event
                else {
                    return false;
                };
                bounds == inserted
                    && dest_url.as_ref() == destination
                    && title.as_ref() == self.title
            });
            if !exact {
                return Err("链接与周围的 Markdown 格式冲突，请检查括号或调整选区");
            }
        }
        let mut output = document.content.clone();
        output.replace_range(self.block.clone(), &updated);
        let selected = placeholder.unwrap_or_else(|| {
            if remove {
                inserted.clone()
            } else {
                inserted.end..inserted.end
            }
        });
        let after = byte_range_to_char_range(
            &output,
            self.block.start + selected.start..self.block.start + selected.end,
        );
        document.commit_edit(
            EditKind::Format,
            self.selection.clone(),
            Some(after.clone()),
            output,
        );
        Ok(after)
    }

    fn title_source(&self) -> String {
        if self.title.is_empty() {
            String::new()
        } else {
            format!(" \"{}\"", escape_value(&self.title).replace('"', "\\\""))
        }
    }

    fn label_source(&self, destination: &str) -> String {
        if self.label.trim().is_empty() {
            super::escape_link_label(destination)
        } else {
            escape_selected_link_label(&self.label)
        }
    }

    fn updated_markdown(&self, old: &Inline, raw: &str, destination: &str) -> String {
        // Work right to left. The offsets are for the untouched source.
        let mut result = raw.to_owned();
        if old.title != self.title {
            result.replace_range(old.destination.end..raw.len() - 1, &self.title_source());
        }
        if old.url != destination {
            result.replace_range(old.destination.clone(), &url_source(destination));
        }
        if raw[old.label.clone()] != self.label || (old.label.is_empty() && old.url != destination)
        {
            result.replace_range(old.label.clone(), &self.label_source(destination));
        }
        result
    }
}

fn escape_value(value: &str) -> String {
    // Preserve literal entity-like sequences, e.g. a query containing "&copy;".
    let value = value.replace('\\', "\\\\").replace('|', "\\|");
    if value.contains(';') {
        value.replace('&', "&amp;")
    } else {
        value
    }
}

fn url_source(url: &str) -> String {
    let value = escape_value(url);
    if url.contains([' ', '(', ')']) {
        format!("<{value}>")
    } else {
        value
    }
}

pub(crate) enum Destination<'a> {
    Heading(&'a str),
    Relative(&'a str),
    External(url::Url),
}

/// Links may come from an existing file or a reference definition, not
/// only the editor dialog. Only a validated URL can go to a URL handler.
pub(crate) fn destination(value: &str) -> Result<Destination<'_>, &'static str> {
    let url = value.trim();
    if url.is_empty() {
        return Err("请输入链接地址");
    }
    if value.len() > MAX_BYTES {
        return Err(TOO_LONG);
    }
    if value.contains(char::is_control) || url.contains(['<', '>']) {
        return Err("地址不能包含控制字符或尖括号");
    }
    if let Some(anchor) = url.strip_prefix('#') {
        return if anchor.is_empty() {
            Err("请填写标题锚点")
        } else {
            Ok(Destination::Heading(anchor))
        };
    }
    if markdown::is_local_link_destination(url) {
        return if url.starts_with('?') {
            Err("请填写相对路径")
        } else {
            Ok(Destination::Relative(value))
        };
    }
    let Some((scheme, rest)) = url.split_once(':') else {
        return Err("请选择相对路径或填写完整网址");
    };
    if scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http") {
        const INVALID: &str = "请填写完整网址，例如 https://example.com";
        if rest
            .strip_prefix("//")
            .is_none_or(|s| s.starts_with(['/', '\\']))
            || url.contains('\\')
        {
            return Err(INVALID);
        }
        let address = url::Url::parse(url).map_err(|_| INVALID)?;
        if !address.has_host() {
            return Err(INVALID);
        }
        Ok(Destination::External(address))
    } else if scheme.eq_ignore_ascii_case("mailto") {
        const INVALID: &str = "请填写邮件地址，例如 mailto:me@example.com";
        let email = rest.split(['?', '#']).next().unwrap_or_default();
        if email.contains(char::is_whitespace)
            || email.contains(['/', '\\'])
            || !email
                .split_once('@')
                .is_some_and(|(user, host)| !user.is_empty() && !host.is_empty())
        {
            return Err(INVALID);
        }
        Ok(Destination::External(
            url::Url::parse(url).map_err(|_| INVALID)?,
        ))
    } else {
        Err("支持 HTTP、HTTPS、mailto、相对路径和标题锚点")
    }
}

/// The parser reports the entire link for both Start and End. The furthest
/// child end is the label boundary, even if the label, URL or title includes
/// escaped brackets, code, entities or the literal string ']('.
fn locate(
    source: &str,
    references: &ReferenceDefinitions,
    target: &mut Range<usize>,
) -> Result<Option<Inline>, &'static str> {
    if source.contains("]:")
        && pulldown_cmark::Parser::new_ext(source, markdown::parser_options())
            .reference_definitions()
            .iter()
            .any(|(_, def)| def.span.start <= target.end && target.start <= def.span.end)
    {
        return Err("引用式链接的定义请在源码中编辑");
    }
    let mut events = markdown::events_with_references(source, references);
    let mut preceding = None;
    let mut table = false;
    let mut cell = false;
    while let Some((event, range)) = events.next() {
        let inside = range.start <= target.start && target.end <= range.end;
        let crosses = range.start < target.end && target.start < range.end;
        let caret =
            target.start == target.end && range.start < target.start && target.start < range.end;
        match event {
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                ..
            }) if inside || crosses => {
                if !inside {
                    return Err("请只选择一个链接或一段不含链接的文字");
                }
                if link_type != LinkType::Inline {
                    if target.start == target.end && target.start == range.end {
                        continue;
                    }
                    return Err("引用式链接和自动链接请在源码中编辑");
                }
                let raw = &source[range.clone()];
                if raw.len() > MAX_BYTES {
                    return Err(TOO_LONG);
                }
                if raw.contains(['\r', '\n']) {
                    return Err(SINGLE_LINE);
                }
                let mut label_end = 1;
                for (child, bounds) in events.by_ref() {
                    if matches!(child, Event::End(TagEnd::Link)) {
                        break;
                    }
                    if matches!(child, Event::Start(Tag::Image { .. })) {
                        return Err("图片链接请在源码中编辑");
                    }
                    label_end = label_end.max(bounds.end.saturating_sub(range.start));
                }
                let destination = destination_range(raw, label_end).ok_or(UNSUPPORTED)?;
                let old = Inline {
                    label: 1..label_end,
                    destination,
                    url: dest_url.into_string(),
                    title: title.into_string(),
                };
                if target.start == target.end && target.start == range.end {
                    // At [a](one)[b](two), prefer the link beginning here.
                    preceding = Some((range, old));
                } else {
                    *target = range;
                    return Ok(Some(old));
                }
            }
            Event::Start(Tag::Table(_)) if inside => table = true,
            Event::Start(Tag::TableCell) if inside => cell = true,
            Event::Start(Tag::CodeBlock(_) | Tag::HtmlBlock) if inside || crosses => {
                return Err(UNSUPPORTED);
            }
            Event::Start(Tag::Image { .. })
            | Event::InlineMath(_)
            | Event::DisplayMath(_)
            | Event::InlineHtml(_)
            | Event::Html(_)
            | Event::TaskListMarker(_)
                if crosses || caret =>
            {
                return Err(UNSUPPORTED);
            }
            Event::Code(_)
                if caret || (crosses && (target.start > range.start || target.end < range.end)) =>
            {
                return Err(UNSUPPORTED);
            }
            _ => {}
        }
    }
    if table && !cell {
        return Err("请在表格的单个单元格内编辑链接");
    }
    if let Some((range, old)) = preceding {
        *target = range;
        return Ok(Some(old));
    }
    Ok(None)
}

/// Only a complete label (possibly inside styled wrappers) identifies the
/// entire link. Pasting into part of its source remains plain text editing.
fn covers_label(source: &str, label: Range<usize>, selected: &Range<usize>) -> bool {
    if label == *selected {
        return true;
    }
    if selected.start < label.start || selected.end > label.end {
        return false;
    }
    let local = selected.start - label.start..selected.end - label.start;
    let raw = &source[label];
    let spans: Vec<_> = crate::inline_format::style_spans(raw).collect();
    crate::inline_format::matching_body(&spans, &local)
        .first()
        .is_some_and(|wrapper| wrapper.syntax == (0..raw.len()))
}

pub(super) fn paste_url(
    source: &mut String,
    selected: Range<usize>,
    url: &str,
    references: &ReferenceDefinitions,
) -> Option<usize> {
    let destination = super::escape_link_destination(url);
    if source.contains(['[', '<']) {
        let mut target = selected.clone();
        if let Some(link) = locate(source, references, &mut target).ok()? {
            let label = target.start + link.label.start..target.start + link.label.end;
            if selected != target && !covers_label(source, label, &selected) {
                return None;
            }
            let address =
                target.start + link.destination.start..target.start + link.destination.end;
            let encoded = escape_value(&destination);
            let end = target.end - address.len() + encoded.len();
            source.replace_range(address, &encoded);
            return Some(end);
        }
    }
    let label = super::escape_link_label(&source[selected.clone()]);
    Some(insert(source, selected, &label, &destination).link.end)
}

// The raw formatting API has no dialog. Do not nest links or rewrite an
// enclosing reference when a caller asks to apply the same command twice.
pub(super) fn overlaps_link(source: &str, selected: Range<usize>) -> bool {
    source.contains(['[', '<'])
        && pulldown_cmark::Parser::new_ext(source, markdown::parser_options())
            .into_offset_iter()
            .any(|(event, range)| {
                matches!(event, Event::Start(Tag::Link { .. }))
                    && range.start < selected.end
                    && selected.start < range.end
            })
}

fn destination_range(raw: &str, label_end: usize) -> Option<Range<usize>> {
    let body = raw
        .get(label_end..)?
        .strip_prefix("](")?
        .strip_suffix(')')?;
    let value = body.trim_start_matches([' ', '\t']);
    let start = raw.len() - 1 - value.len();
    let len = if value.starts_with('<') {
        value
            .match_indices('>')
            .find(|(at, _)| !super::has_odd_trailing_backslashes(&value[..*at]))?
            .0
            + 1
    } else {
        value.find([' ', '\t']).unwrap_or(value.len())
    };
    Some(start..start + len)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn doc(source: &str) -> Document {
        let mut d = Document::untitled(1);
        d.edit(EditKind::Other, None, |text| {
            text.push_str(source);
            None
        });
        d
    }

    #[test]
    fn quick_link_never_wraps_an_existing_link_or_reference() {
        use crate::editing::{MarkdownCommand, apply_markdown_command};
        for (source, selection) in [
            ("[**中文**](https://)", 3..5),
            ("A[甲](one)B", 3..3),
            ("A[甲](one)B", 0..4),
            ("[甲](one)[乙](two)", 1..9),
            ("[中文][注]\n\n[注]: https://example.org", 1..3),
            ("<https://example.org>", 1..5),
        ] {
            let mut updated = source.to_owned();
            let range =
                apply_markdown_command(&mut updated, selection.clone(), MarkdownCommand::Link);
            assert_eq!(updated, source);
            assert_eq!(range, selection);
        }
    }

    #[test]
    fn smart_paste_leaves_partial_link_edits_and_references_to_text_input() {
        use crate::editing::paste_url_with_references;
        let refs = markdown::reference_definitions("[路径]: old.md");
        for (original, selection) in [
            ("[中文](old.md)", 1..2),
            ("[中文](old.md)", 5..11),
            ("[中文][路径]", 1..3),
            ("[中](a)[文](b)", 1..8),
            ("<https://example.org>", 1..6),
            ("![中文](photo.jpg)", 2..4),
        ] {
            let mut source = original.to_owned();
            assert!(
                paste_url_with_references(&mut source, selection, "https://example.org/new", &refs)
                    .is_none(),
                "{original}"
            );
            assert_eq!(source, original);
        }
    }

    #[test]
    fn retargeting_a_url_preserves_escaped_labels_nested_styles_and_neighbours() {
        use crate::editing::paste_url_as_markdown_link;
        let url = "https://example.org/?a=1&copy;=2";
        for (raw, selection) in [
            (r#"[a\[文\]🙂](old '原题')[末](b)"#, 1..8),
            (r#"[~~**中文**~~](old '原题')[末](b)"#, 5..7),
            (r#"[<em>中文</em>](old '原题')[末](b)"#, 5..7),
        ] {
            let mut source = raw.to_owned();
            let caret = paste_url_as_markdown_link(&mut source, selection, url).unwrap();
            assert_eq!(
                source,
                raw.replace("old", "https://example.org/?a=1&amp;copy;=2")
            );
            let at = source.chars().count() - 6;
            assert_eq!(caret, at..at);
            let links: Vec<_> =
                pulldown_cmark::Parser::new_ext(&source, markdown::parser_options())
                    .filter_map(|e| match e {
                        Event::Start(Tag::Link {
                            dest_url, title, ..
                        }) => Some((dest_url.into_string(), title.into_string())),
                        _ => None,
                    })
                    .collect();
            assert_eq!(
                links,
                [(url.to_owned(), "原题".into()), ("b".into(), String::new())]
            );
        }
    }

    #[test]
    fn pasting_a_url_on_a_link_label_keeps_the_label_syntax_and_title() {
        use crate::editing::paste_url_as_markdown_link;
        let url = "https://example.org/a_(b)";
        for (source, range) in [
            (r#"前[**中文**](<old path> "说明")🙂"#, 4..6),
            (r#"前[**中文**](<old path> "说明")🙂"#, 2..8),
            (r#"前[中文](<old path> "说明")🙂"#, 2..4),
            (r#"前[中文](<old path> "说明")🙂"#, 1..22),
        ] {
            let mut actual = source.to_owned();
            let caret = paste_url_as_markdown_link(&mut actual, range, url).unwrap();
            let expected = source.replace("<old path>", "https://example.org/a_%28b%29");
            assert_eq!(actual, expected);
            let at = actual.chars().count() - 1;
            assert_eq!(caret, at..at);
        }
    }

    #[test]
    fn link_placement_only_adds_link_style_to_selected_characters() {
        use crate::editing::{MarkdownCommand, apply_markdown_command};
        use crate::wysiwyg::VisualProjection;
        let styles = |p: &VisualProjection| {
            p.runs_for(p.text())
                .into_iter()
                .flat_map(|r| std::iter::repeat_n(r.style, r.range.len()))
                .collect::<Vec<_>>()
        };
        let mut count = 0;
        for (open, close) in [
            ("*", "*"),
            ("**", "**"),
            ("***", "***"),
            ("_", "_"),
            ("__", "__"),
            ("~", "~"),
            ("~~", "~~"),
            ("*~~", "~~*"),
            ("~~**", "**~~"),
            ("**_", "_**"),
            ("<em>", "</em>"),
            ("<strong>", "</strong>"),
            ("<del>", "</del>"),
        ] {
            for (prefix, suffix) in [
                ("A", "B"),
                ("前", "🙂"),
                ("!", "B"),
                ("", ""),
                ("。", "。"),
                ("A", ""),
                ("", "B"),
                (" ", " "),
            ] {
                let before = format!("{prefix}{open}中甲文{close}{suffix}");
                let old = VisualProjection::from_markdown(&before);
                // A delimiter can be literal in this context, e.g. a_b_c.
                if old.text() != format!("{prefix}中甲文{suffix}") {
                    continue;
                }
                for selected in ["中", "中甲", "中甲文", "甲", "甲文", "文"] {
                    let start = before.find(selected).unwrap();
                    let original = byte_range_to_char_range(&before, start..start + selected.len());
                    let range = old.visual_char_range(&before, original.clone());
                    let mut wanted = styles(&old);
                    for style in &mut wanted[range.clone()] {
                        style.link = true;
                    }
                    let mut actual = before.clone();
                    let next = apply_markdown_command(&mut actual, original, MarkdownCommand::Link);
                    let new = VisualProjection::from_markdown(&actual);
                    assert_eq!(
                        new.text(),
                        old.text(),
                        "{before:?} with {selected} → {actual:?}"
                    );
                    assert_eq!(new.visual_char_range(&actual, next), range, "{actual:?}");
                    assert_eq!(
                        styles(&new),
                        wanted,
                        "{before:?} with {selected} → {actual:?}"
                    );
                    count += 1;
                }
            }
        }
        assert_eq!(count, 456);
    }

    #[test]
    fn links_over_styled_words_retain_emphasis_and_the_exact_selection() {
        use crate::editing::{MarkdownCommand, apply_markdown_command, paste_url_as_markdown_link};
        use crate::wysiwyg::VisualProjection;
        let url = "https://example.org/a";
        for (before, selected, tag) in [
            ("A**中文**🙂B", "中文", "strong"),
            ("A***中文***🙂B", "中文", "em"),
            ("A*中文*B", "中文", "em"),
            ("A**中文**B", "中", "strong"),
            ("A**中文**B", "文", "strong"),
            ("前**中文**后", "中文", "strong"),
            ("!**中文**B", "中文", "strong"),
            ("A~~中文~~B", "中文", "del"),
            ("A~~中文~~B", "中", "del"),
            ("A~~中文~~B", "文", "del"),
            ("A***中文**行*B", "中文", "strong"),
            ("A***中文***B", "中", "strong"),
            ("A**中文**B", "中文", "strong"),
            ("A<strong>中文</strong>B", "中文", "strong"),
            ("**中文**", "中文", "strong"),
        ] {
            let at = before.find(selected).unwrap();
            let original = byte_range_to_char_range(before, at..at + selected.len());
            let old = VisualProjection::from_markdown(before);
            for quick in [true, false] {
                let mut actual = before.to_owned();
                let next = if quick {
                    apply_markdown_command(&mut actual, original.clone(), MarkdownCommand::Link)
                } else {
                    paste_url_as_markdown_link(&mut actual, original.clone(), url).unwrap()
                };
                let projection = VisualProjection::from_markdown(&actual);
                assert_eq!(
                    projection.text(),
                    old.text(),
                    "{before:?} selecting {selected:?} → {actual:?}"
                );
                let html = markdown::render_html_fragment(&actual);
                assert!(html.contains(&format!("<{tag}>")), "{actual} → {html}");
                assert_eq!(html.matches("<a ").count(), 1, "{actual} → {html}");
                if !quick {
                    assert!(
                        html.contains(&format!("href=\"{url}\"")),
                        "{actual} → {html}"
                    );
                }
                if before.contains("***") {
                    assert!(html.contains("<strong>"), "{html}");
                }
                if quick {
                    assert_eq!(
                        &actual[char_to_byte(&actual, next.start)..char_to_byte(&actual, next.end)],
                        selected,
                        "{actual:?}"
                    );
                } else {
                    assert!(next.is_empty());
                    assert_eq!(actual.chars().nth(next.start - 1), Some(')'), "{actual}");
                }
            }
        }
    }

    #[test]
    fn replacing_styled_text_with_resource_links_keeps_the_original_context() {
        use crate::editing::insert_resource_link;
        use crate::wysiwyg::VisualProjection;
        for (before, selected, expected) in [
            ("A**中文**🙂", "中文", "A[**附件**](notes%20a.md)🙂"),
            ("前***中文***后", "中文", "前[***附件***](notes%20a.md)后"),
            ("!**中文**B", "中文", r"\![**附件**](notes%20a.md)B"),
            ("**中文**", "中文", "**[附件](notes%20a.md)**"),
            ("A~~中文~~B", "文", "A<del>中[附件](notes%20a.md)</del>B"),
        ] {
            let mut actual = before.to_owned();
            let at = before.find(selected).unwrap();
            let range = byte_range_to_char_range(before, at..at + selected.len());
            let result = insert_resource_link(&mut actual, range, "附件", "notes a.md", false);
            assert_eq!(actual, expected);
            assert!(result.is_empty());
            assert_eq!(actual.chars().nth(result.start - 1), Some(')'));
            let projected = VisualProjection::from_markdown(&actual);
            let old = VisualProjection::from_markdown(before);
            assert_eq!(projected.text(), old.text().replace(selected, "附件"));
        }
    }

    #[test]
    fn linking_a_partial_span_does_not_rewrite_unrelated_outer_markers() {
        let mut source = "**外侧 A*中文*B 末尾**".to_owned();
        let at = source.chars().position(|ch| ch == '中').unwrap();
        let selected = crate::editing::apply_markdown_command(
            &mut source,
            at..at + 1,
            crate::editing::MarkdownCommand::Link,
        );
        assert_eq!(source, "**外侧 A<em>[中](https://)文</em>B 末尾**");
        assert_eq!(selected, 11..12);
    }

    #[test]
    fn editing_the_label_of_a_partial_link_keeps_unselected_text_styled() {
        let mut d = doc("A**中文**B");
        let mut draft = LinkDraft::open(&mut d, 3..4).unwrap();
        draft.label = "标签".into();
        draft.destination = "notes.md".into();
        draft.apply(&mut d, false).unwrap();
        assert_eq!(d.content, "A<strong>[标签](notes.md)文</strong>B");
        let mut again = LinkDraft::open(&mut d, 10..11).unwrap();
        assert!(again.existing());
        assert_eq!(again.label, "标签");
        again.label = "章".into();
        again.apply(&mut d, false).unwrap();
        assert_eq!(d.content, "A<strong>[章](notes.md)文</strong>B");
        let draft = LinkDraft::open(&mut d, 10..11).unwrap();
        let selection = draft.apply(&mut d, true).unwrap();
        assert_eq!(d.content, "A<strong>章文</strong>B");
        assert_eq!(selection, 9..10);
        for _ in 0..3 {
            d.undo().unwrap();
        }
        assert_eq!(d.content, "A**中文**B");
    }

    #[test]
    fn styled_link_dialog_preserves_undo_and_link_fields() {
        let before = "# 湖岸记\n\nA**中文**🙂B\n\n甲🙂\n乙\n";
        let position = before[..before.find('中').unwrap()].chars().count();
        let selected = position..position + 2;
        let mut d = doc(before);
        let mut draft = LinkDraft::open(&mut d, selected.clone()).unwrap();
        assert_eq!(draft.label, "中文");
        draft.destination = "#湖岸记".to_owned();
        draft.title = "读者提示".to_owned();
        let after = draft.apply(&mut d, false).unwrap();
        assert_eq!(
            d.content,
            before.replace("**中文**", "[**中文**](#湖岸记 \"读者提示\")")
        );
        assert_eq!(d.content.chars().nth(after.start), Some('🙂'));
        assert_eq!(d.undo().unwrap().selection, Some(selected));
        assert_eq!(d.content, before);
        assert_eq!(d.redo().unwrap().selection, Some(after));
        let mut again = LinkDraft::open(&mut d, position..position).unwrap();
        assert!(again.existing());
        assert_eq!(again.destination, "#湖岸记");
        assert_eq!(again.title, "读者提示");
        again.destination = "notes.md".into();
        again.apply(&mut d, false).unwrap();
        assert!(d.content.contains("[**中文**](notes.md \"读者提示\")"));
        let remove = LinkDraft::open(&mut d, position..position).unwrap();
        remove.apply(&mut d, true).unwrap();
        assert_eq!(d.content, before);
    }

    #[test]
    fn edits_only_the_url_keeping_source_spelling_and_selection_history() {
        let source = r#"开头🙂 [**白鹭** \[注\] `a](b`](  <old a>  '说明 ]( 甲' )，尾"#;
        let mut d = doc(source);
        let original = 6..9;
        let mut draft = LinkDraft::open(&mut d, original.clone()).unwrap();
        assert!(draft.existing());
        assert_eq!(draft.label, r#"**白鹭** \[注\] `a](b`"#);
        assert_eq!(draft.destination, "old a");
        assert_eq!(draft.title, "说明 ]( 甲");
        draft.destination = "笔记/北 岸(新).md#第1节".into();
        let after = draft.apply(&mut d, false).unwrap();
        assert_eq!(d.content, source.replace("old a", &draft.destination));
        assert_eq!(after.start, d.content.chars().count() - 2);
        assert_eq!(d.undo().unwrap().selection, Some(original));
        assert_eq!(d.content, source);
        assert_eq!(d.redo().unwrap().selection, Some(after));
        assert!(draft.apply(&mut d, true).is_err());
    }

    #[test]
    fn changing_one_field_and_removing_the_link_preserve_other_source() {
        let source = "前 [白](a\\)b?x=1&amp;y=2 \"示例\") 后";
        let mut d = doc(source);
        let mut draft = LinkDraft::open(&mut d, 12..12).unwrap();
        assert_eq!(draft.destination, "a)b?x=1&y=2");
        draft.label = "**白鹭** [图]".into();
        draft.apply(&mut d, false).unwrap();
        assert_eq!(d.content, source.replace("白", r"**白鹭** \[图\]"));
        let mut draft = LinkDraft::open(&mut d, 4..4).unwrap();
        draft.title = "引号 \" 和 &copy;".into();
        draft.apply(&mut d, false).unwrap();
        let draft = LinkDraft::open(&mut d, 4..4).unwrap();
        assert_eq!(draft.title, "引号 \" 和 &copy;");
        let after = draft.apply(&mut d, true).unwrap();
        let kept = r"**白鹭** \[图\]";
        assert_eq!(d.content, format!("前 {kept} 后"));
        assert_eq!(after, 2..2 + kept.chars().count());
    }

    #[test]
    fn insert_links_reparse_to_the_entered_value_and_escape_literal_bangs() {
        for url in [
            "https://example.org/考察(一)?x=1&copy;=2",
            "http://localhost:3000/",
            "mailto:me@example.org",
            "./水 文(1).md#日期",
            "#观测-1",
            "docs/a%20b.md",
            "a/b|c",
        ] {
            let mut d = doc("🙂!鸟群。");
            let mut draft = LinkDraft::open(&mut d, 2..4).unwrap();
            assert!(!draft.existing());
            assert_eq!(draft.label, "鸟群");
            draft.destination = url.to_owned();
            let next = draft.apply(&mut d, false).unwrap();
            assert!(d.content.starts_with("🙂\\![鸟群]("));
            assert_eq!(d.content.chars().nth(next.start), Some('。'));
            assert_eq!(LinkDraft::open(&mut d, 5..5).unwrap().destination, url);
            d.undo().unwrap();
            assert_eq!(d.content, "🙂!鸟群。");
        }
    }

    #[test]
    fn address_and_escaped_output_limits_never_commit_a_truncated_link() {
        let mut d = doc("原文");
        let mut draft = LinkDraft::open(&mut d, 0..2).unwrap();
        for url in [
            "a".repeat(LinkDraft::FIELD_LIMIT),
            "路径|".repeat(MAX_BYTES / 7 - 1),
        ] {
            draft.destination = url;
            assert_eq!(draft.apply(&mut d, false), Err(TOO_LONG));
            assert_eq!(d.content, "原文");
        }
    }

    #[test]
    fn links_can_start_on_blank_lines_but_never_in_definitions_or_open_fences() {
        for (source, at) in [
            ("正文\n", 3),
            ("正文\n\n标题", 3),
            ("\n", 1),
            ("文字\r\n", 4),
        ] {
            let mut d = doc(source);
            let mut a = LinkDraft::open(&mut d, at..at).unwrap();
            a.label = "路".into();
            a.destination = "路径.md".into();
            a.apply(&mut d, false).unwrap();
            let mut expected = source.to_owned();
            expected.insert_str(char_to_byte(source, at), "[路](路径.md)");
            assert_eq!(d.content, expected);
            d.undo().unwrap();
            assert_eq!(d.content, source);
        }
        for (source, at) in [("[a]: old.md", 6), ("~~~\n文\n", 6), ("    code", 5)] {
            let mut d = doc(source);
            if let Ok(mut draft) = LinkDraft::open(&mut d, at..at) {
                draft.destination = "new.md".into();
                assert!(draft.apply(&mut d, false).is_err(), "{source}");
            }
            assert_eq!(d.content, source);
        }
    }

    #[test]
    fn invalid_or_stale_edits_never_mutate_text_or_history() {
        let mut d = doc("[稿](draft.md)");
        let mut draft = LinkDraft::open(&mut d, 1..2).unwrap();
        let before = d.snapshot_token();
        for bad in [
            "",
            "  ",
            "https://",
            "file:///a",
            "//site",
            "data:text/plain,Hello",
            "a\nb",
            "<link>",
            "javascript:alert(1)",
            "mailto:",
            "C:\\doc.md",
        ] {
            draft.destination = bad.to_owned();
            assert!(draft.apply(&mut d, false).is_err(), "{bad}");
            assert_eq!(d.snapshot_token(), before);
        }
        draft.destination = "draft.md".into();
        assert_eq!(draft.apply(&mut d, false).unwrap(), 1..2);
        assert_eq!(d.snapshot_token(), before);
        assert!(draft.apply(&mut doc(&d.content), true).is_err());
        d.edit(EditKind::Typing, None, |s| {
            s.push('.');
            None
        });
        d.undo().unwrap();
        assert!(draft.apply(&mut d, true).is_err());
        assert!(d.redo().is_some());
    }

    #[test]
    fn references_code_images_and_crossing_selections_stay_untouched() {
        for (source, selection) in [
            ("[abc][r]\n\n[r]: real.md", 1..1),
            ("<https://example.org>", 5..5),
            ("![img](photo.png)", 3..3),
            ("[![img](photo.png)](url)", 4..4),
            ("`[a](b)`", 3..3),
            ("~~~\n[x](doc)\n~~~", 6..6),
            ("前[x](doc)", 0..3),
            ("一\n二", 0..3),
            ("---\ntitle: [x](a)\n---\n内容", 13..13),
        ] {
            let mut d = doc(source);
            assert!(LinkDraft::open(&mut d, selection).is_err(), "{source}");
        }
    }

    #[test]
    fn prefers_right_link_at_shared_boundary_and_handles_empty_documents() {
        let mut d = doc("[a](b)[c](d)");
        assert_eq!(LinkDraft::open(&mut d, 6..6).unwrap().label, "c");
        let mut d = doc("");
        let mut draft = LinkDraft::open(&mut d, 0..0).unwrap();
        draft.destination = "https://example.org".into();
        draft.apply(&mut d, false).unwrap();
        assert_eq!(d.content, "[https://example.org](https://example.org)");
    }
}
