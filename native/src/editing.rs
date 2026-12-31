use std::ops::Range;

pub(crate) mod find;
pub(crate) mod link;
pub(crate) mod location;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkdownCommand {
    Bold,
    Italic,
    Strikethrough,
    InlineCode,
    Link,
    Heading(u8),
    Quote,
    BulletList,
    OrderedList,
    CodeBlock,
}

pub fn apply_markdown_command(
    text: &mut String,
    selection: Range<usize>,
    command: MarkdownCommand,
) -> Range<usize> {
    let selection = clamp_char_range(text, selection);
    match command {
        MarkdownCommand::Bold => toggle_emphasis(text, selection, "**"),
        MarkdownCommand::Italic => toggle_emphasis(text, selection, "*"),
        MarkdownCommand::Strikethrough => toggle_emphasis(text, selection, "~~"),
        MarkdownCommand::InlineCode => toggle_inline_code(text, selection),
        MarkdownCommand::Link => insert_link(text, selection),
        MarkdownCommand::Heading(level) => {
            transform_selected_lines(text, selection, LineCommand::Heading(level.clamp(1, 6)))
        }
        MarkdownCommand::Quote => transform_selected_lines(text, selection, LineCommand::Quote),
        MarkdownCommand::BulletList => {
            transform_selected_lines(text, selection, LineCommand::BulletList)
        }
        MarkdownCommand::OrderedList => {
            transform_selected_lines(text, selection, LineCommand::OrderedList)
        }
        MarkdownCommand::CodeBlock => toggle_code_block(text, selection),
    }
}

pub fn find_next(
    text: &str,
    query: &str,
    start_char: usize,
    match_case: bool,
) -> Option<Range<usize>> {
    if query.is_empty() {
        return None;
    }
    let start = char_to_byte(text, start_char);
    if let Some(range) = byte_matches(&text[start..], query, match_case).next() {
        let local = byte_range_to_char_range(&text[start..], range);
        return Some(start_char + local.start..start_char + local.end);
    }
    if start == 0 {
        return None;
    }
    byte_matches(text, query, match_case)
        .next()
        .map(|range| byte_range_to_char_range(text, range))
}

pub fn find_previous(
    text: &str,
    query: &str,
    before_char: usize,
    match_case: bool,
) -> Option<Range<usize>> {
    if query.is_empty() {
        return None;
    }
    let before = char_to_byte(text, before_char);
    let mut matches = byte_matches(text, query, match_case);
    // Keep the forward, non-overlapping partition used by Replace All.
    // A reverse search for "aa" in "aaa" would choose a different occurrence.
    let mut previous = None;
    while let Some(range) = matches.next() {
        if range.end > before {
            if previous.is_none() {
                previous = Some(matches.last().unwrap_or(range));
            }
            break;
        }
        previous = Some(range);
    }
    previous.map(|range| byte_range_to_char_range(text, range))
}

pub fn replace_range(text: &mut String, range: Range<usize>, replacement: &str) -> Range<usize> {
    let range = clamp_char_range(text, range);
    let start_byte = char_to_byte(text, range.start);
    let end_byte = char_to_byte(text, range.end);
    text.replace_range(start_byte..end_byte, replacement);
    let end = range.start + replacement.chars().count();
    end..end
}

pub fn replace_all(text: &mut String, query: &str, replacement: &str, match_case: bool) -> usize {
    let Ok(Some((output, count))) =
        prepare_replace_all(text, query, replacement, match_case, usize::MAX, None)
    else {
        return 0;
    };
    *text = output;
    count
}

/// Build one complete edit before touching the document or its history.
/// Growing replacements need a sizing pass, never a list of every match.
/// If supplied, update the character selection only after the full edit succeeds.
pub(crate) fn prepare_replace_all(
    text: &str,
    query: &str,
    replacement: &str,
    match_case: bool,
    max_bytes: usize,
    selection: Option<&mut Range<usize>>,
) -> Result<Option<(String, usize)>, String> {
    let mut matches = byte_matches(text, query, match_case).peekable();
    if matches.peek().is_none() {
        return Ok(None);
    }
    let capacity = if replacement.len() > query.len() || text.len() > max_bytes {
        let count = matches.count();
        let retained = text.len() - count * query.len();
        let capacity = count
            .checked_mul(replacement.len())
            .and_then(|added| retained.checked_add(added))
            .filter(|&bytes| bytes <= max_bytes)
            .ok_or_else(|| "替换结果过大，未修改文稿".to_owned())?;
        // Drop the sizing pass's scratch space before starting the copy.
        matches = byte_matches(text, query, match_case).peekable();
        capacity
    } else {
        text.len()
    };
    let mut output = String::new();
    output
        .try_reserve_exact(capacity)
        .map_err(|_| "内存不足，未修改文稿".to_owned())?;
    // Track the two endpoints in bytes through the same non-overlapping
    // matches as the copy. No per-match rescans of Unicode prefixes.
    let mut mapped = selection.as_deref().map(|r| {
        let start = char_to_byte(text, r.start);
        start..start + char_to_byte(&text[start..], r.end.saturating_sub(r.start))
    });
    let mut cursor = 0;
    let mut count = 0;
    for range in matches {
        output.push_str(&text[cursor..range.start]);
        if let Some(span) = &mut mapped {
            map_replacement(span, output.len(), &text[range.clone()], replacement);
        }
        output.push_str(replacement);
        cursor = range.end;
        count += 1;
    }
    output.push_str(&text[cursor..]);
    if let (Some(selection), Some(span)) = (selection, mapped) {
        *selection = byte_range_to_char_range(&output, span);
    }
    Ok(Some((output, count)))
}

// A selection touching part of a match includes its entire replacement.
// An insertion point inside a match stays collapsed just after the new text.
fn map_replacement(span: &mut Range<usize>, start: usize, removed: &str, inserted: &str) {
    if span.end <= start || removed == inserted {
        return;
    }
    let end = start + removed.len();
    let after = start + inserted.len();
    let map = |position, inside| {
        if position <= start {
            position
        } else if position < end {
            inside
        } else {
            position - end + after
        }
    };
    let left = if span.start == span.end { after } else { start };
    *span = map(span.start, left)..map(span.end, after);
}

pub fn selection_matches(text: &str, range: Range<usize>, query: &str, match_case: bool) -> bool {
    if query.is_empty() {
        return false;
    }
    let range = clamp_char_range(text, range);
    let selected = &text[char_to_byte(text, range.start)..char_to_byte(text, range.end)];
    if match_case {
        selected == query
    } else {
        selected.eq_ignore_ascii_case(query)
    }
}

pub fn char_index_for_line(text: &str, one_based_line: usize) -> usize {
    let start = location::line_start_byte(text, one_based_line.max(1)).unwrap_or(text.len());
    text[..start].chars().count()
}

pub fn continue_markdown_line(text: &mut String, cursor: usize) -> Option<Range<usize>> {
    let cursor = cursor.min(text.chars().count());
    let cursor_byte = char_to_byte(text, cursor);
    let previous_newline = text[..cursor_byte].rfind('\n')?;
    let editor_indent = &text[previous_newline + 1..cursor_byte];
    if !editor_indent
        .bytes()
        .all(|byte| matches!(byte, b' ' | b'\t'))
    {
        return None;
    }

    let line_start = text[..previous_newline]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    let previous_line = &text[line_start..previous_newline];
    let continuation = continuation_prefix(previous_line)?;
    // Markdown-looking lines inside fenced/indented code remain literal. Use
    // the parser so nested containers and unclosed fences follow the same rule.
    if pulldown_cmark::Parser::new_ext(text, crate::markdown::parser_options())
        .into_offset_iter()
        .any(|(event, range)| {
            matches!(
                event,
                pulldown_cmark::Event::Start(pulldown_cmark::Tag::CodeBlock(_))
            ) && range.contains(&previous_newline)
        })
    {
        return None;
    }
    let content = &previous_line[continuation.content_start..];
    let editor_indent_chars = editor_indent.chars().count();

    if content.trim().is_empty() {
        let removed_chars = previous_line[..continuation.source_prefix_len]
            .chars()
            .count();
        text.replace_range(previous_newline + 1..cursor_byte, "");
        text.replace_range(line_start..line_start + continuation.source_prefix_len, "");
        let next = cursor
            .saturating_sub(editor_indent_chars)
            .saturating_sub(removed_chars);
        return Some(next..next);
    }

    text.replace_range(previous_newline + 1..cursor_byte, &continuation.next_prefix);
    let next = cursor - editor_indent_chars + continuation.next_prefix.chars().count();
    Some(next..next)
}

pub fn indent_selected_lines(
    text: &mut String,
    selection: Range<usize>,
    outdent: bool,
) -> Range<usize> {
    let selection = clamp_char_range(text, selection);
    let collapsed = selection.is_empty();
    let start_byte = char_to_byte(text, selection.start);
    let end_byte = char_to_byte(text, selection.end);
    let Range {
        start: block_start,
        end: block_end,
    } = selected_line_bytes(text, start_byte..end_byte);
    let original = text[block_start..block_end].to_owned();
    let transformed = original
        .split('\n')
        .map(|line| {
            if outdent {
                line.strip_prefix('\t')
                    .or_else(|| line.strip_prefix("    "))
                    .or_else(|| line.strip_prefix("   "))
                    .or_else(|| line.strip_prefix("  "))
                    .or_else(|| line.strip_prefix(' '))
                    .unwrap_or(line)
                    .to_owned()
            } else {
                format!("    {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    text.replace_range(block_start..block_end, &transformed);
    let start = text[..block_start].chars().count();
    if collapsed {
        let mapped = map_prefix_edit_cursor(
            &original,
            &transformed,
            start_byte.saturating_sub(block_start),
        );
        start + mapped..start + mapped
    } else {
        start..start + transformed.chars().count()
    }
}

pub fn paste_url_as_markdown_link(
    text: &mut String,
    selection: Range<usize>,
    url: &str,
) -> Option<Range<usize>> {
    paste_url_with_references(text, selection, url, &Default::default())
}

pub(crate) fn paste_url_with_references(
    text: &mut String,
    selection: Range<usize>,
    url: &str,
    references: &crate::markdown::ReferenceDefinitions,
) -> Option<Range<usize>> {
    if !is_probable_url(url) || selection.is_empty() {
        return None;
    }
    let selection = clamp_char_range(text, selection);
    let start = char_to_byte(text, selection.start);
    let end = char_to_byte(text, selection.end);
    if start == end {
        return None;
    }
    let next = link::paste_url(text, start..end, url.trim(), references)?;
    let cursor = text[..next].chars().count();
    Some(cursor..cursor)
}

pub fn insert_resource_link(
    text: &mut String,
    selection: Range<usize>,
    label: &str,
    destination: &str,
    image: bool,
) -> Range<usize> {
    let selection = clamp_char_range(text, selection);
    let label = escape_link_label(label);
    let destination = escape_link_destination(destination);
    if image {
        let extra = protect_link_prefix(text, char_to_byte(text, selection.start), true);
        return replace_range(
            text,
            selection.start + extra..selection.end + extra,
            &format!("![{label}]({destination})"),
        );
    }
    let start = char_to_byte(text, selection.start);
    let end = char_to_byte(text, selection.end);
    let inserted = link::insert(text, start..end, &label, &destination);
    let cursor = text[..inserted.link.end].chars().count();
    cursor..cursor
}

/// Escape an ambiguous prefix before a link or image at byte `start`.
/// The added character, if any, is always one ASCII byte.
fn protect_link_prefix(text: &mut String, start: usize, image: bool) -> usize {
    let prefix = &text[..start];
    let escape_at = if !image
        && prefix.ends_with('!')
        && !has_odd_trailing_backslashes(&prefix[..prefix.len() - 1])
    {
        // Keep a literal '!' outside the new link instead of making an image.
        Some(start - 1)
    } else if has_odd_trailing_backslashes(prefix)
        && !text[start..]
            .starts_with(|ch: char| ch.is_ascii_punctuation() || matches!(ch, '\r' | '\n'))
    {
        // Only repair a literal backslash. A raw source selection inside an
        // existing escape retains its previous syntax-edit behavior.
        Some(start)
    } else {
        None
    };
    if let Some(at) = escape_at {
        // Backslashes are literal inside code and raw HTML; adding one there
        // would change source outside the user's selection without protection.
        let literal_context =
            pulldown_cmark::Parser::new_ext(text, crate::markdown::parser_options())
                .into_offset_iter()
                .any(|(event, range)| {
                    range.contains(&(start - 1))
                        && matches!(
                            event,
                            pulldown_cmark::Event::Code(_)
                                | pulldown_cmark::Event::Start(pulldown_cmark::Tag::CodeBlock(_))
                                | pulldown_cmark::Event::Html(_)
                                | pulldown_cmark::Event::InlineHtml(_)
                        )
                });
        if literal_context {
            return 0;
        }
        text.insert(at, '\\');
        1
    } else {
        0
    }
}

pub fn apply_smart_pair(
    text: &mut String,
    selection: Range<usize>,
    typed: &str,
) -> Option<Range<usize>> {
    let selection = clamp_char_range(text, selection);
    if selection.is_empty() && matches!(typed, ")" | "]" | "}" | "\"" | "'") {
        let start = char_to_byte(text, selection.start);
        let end = start + typed.len();
        if text.get(start..end) == Some(typed) {
            let cursor = selection.start + 1;
            return Some(cursor..cursor);
        }
    }
    let (opening, closing) = match typed {
        "(" => ("(", ")"),
        "[" => ("[", "]"),
        "{" => ("{", "}"),
        "\"" => ("\"", "\""),
        "'" => ("'", "'"),
        _ => return None,
    };

    let start = char_to_byte(text, selection.start);
    let end = char_to_byte(text, selection.end);
    let selected = text[start..end].to_owned();
    let replacement = format!("{opening}{selected}{closing}");
    text.replace_range(start..end, &replacement);
    if selection.is_empty() {
        let cursor = selection.start + opening.chars().count();
        Some(cursor..cursor)
    } else {
        Some(selection.start + opening.chars().count()..selection.end + opening.chars().count())
    }
}

pub(crate) fn byte_matches<'a>(
    text: &'a str,
    query: &'a str,
    match_case: bool,
) -> impl Iterator<Item = Range<usize>> + 'a {
    let exact = match_case || !query.as_bytes().iter().any(u8::is_ascii_alphabetic);
    let mut literal = text.match_indices(query);
    let mut next = 0;
    let mut folded =
        (!exact && query.len() >= 8 && query.len() <= text.len()).then(|| FoldedSearch {
            needle: query.to_ascii_lowercase(),
            window: String::new(),
            base: 0,
            cursor: 0,
        });
    std::iter::from_fn(move || {
        if query.is_empty() {
            return None;
        }
        if exact {
            let (start, matched) = literal.next()?;
            return Some(start..start + matched.len());
        }
        if let Some(search) = &mut folded {
            return search.next(text);
        }
        // ASCII folding cannot change a UTF-8 continuation byte. A matching
        // window therefore always starts and ends at character boundaries.
        let rest = &text.as_bytes()[next..];
        let needle = query.as_bytes();
        let start = if rest.get(..needle.len())?.eq_ignore_ascii_case(needle) {
            next
        } else {
            next + 1 + short_match(&rest[1..], needle)?
        };
        next = start + needle.len();
        Some(start..next)
    })
}

// Adjacent hits need only one comparison. For other short queries, test a
// few nearby starts before paying for a byte search across a larger gap.
#[inline(never)]
fn short_match(bytes: &[u8], needle: &[u8]) -> Option<usize> {
    const NEAR: usize = 6;
    let mut start = 0;
    loop {
        let rest = &bytes[start..];
        let near = rest.get(..needle.len() + NEAR).unwrap_or(rest);
        if let Some(i) = near
            .windows(needle.len())
            .position(|w| w.eq_ignore_ascii_case(needle))
        {
            return Some(start + i);
        }

        // In the last rejected window, find one byte that differed. No
        // later window can match until that byte lines up with the needle.
        start += NEAR;
        let window = bytes.get(start..start + needle.len())?;
        let i = window
            .iter()
            .zip(needle)
            .rposition(|(a, b)| !a.eq_ignore_ascii_case(b))?;
        let byte = needle[i];
        let tail = &bytes[start + i + 1..];
        let skip = if byte.is_ascii_alphabetic() {
            memchr::memchr2(byte.to_ascii_lowercase(), byte.to_ascii_uppercase(), tail)?
        } else {
            memchr::memchr(byte, tail)?
        };
        start += 1 + skip;
    }
}

// Comparing every starting position with a long needle becomes quadratic
// on repetitive text. Use str::find on bounded ASCII-folded windows instead.
// Adjacent matches reuse the same window, even for a growing replacement.
struct FoldedSearch {
    needle: String,
    window: String,
    base: usize,
    cursor: usize,
}

impl FoldedSearch {
    // Keep the window machinery out of the hot path for short terms.
    #[inline(never)]
    fn next(&mut self, text: &str) -> Option<Range<usize>> {
        let width = self.needle.len();
        while text.len() - self.cursor >= width {
            if self.base + self.window.len() - self.cursor < width {
                self.base = self.cursor;
                let end =
                    text.floor_char_boundary(self.base.saturating_add((2 * width).max(32 * 1024)));
                self.window.clear();
                self.window.push_str(&text[self.base..end]);
                self.window.make_ascii_lowercase();
            }
            // Avoid rebuilding the substring searcher for adjacent hits.
            let rest = &self.window[self.cursor - self.base..];
            let offset = if rest.starts_with(&self.needle) {
                Some(0)
            } else {
                rest.find(&self.needle)
            };
            if let Some(offset) = offset {
                let start = self.cursor + offset;
                self.cursor = start + width;
                return Some(start..self.cursor);
            }
            // Only the last width - 1 bytes might begin a match ending in
            // the next window. Resume at a complete UTF-8 character.
            self.cursor = text.ceil_char_boundary(self.base + self.window.len() - width + 1);
        }
        None
    }
}

/// Stars in code are literal, even when they look like an empty format pair.
/// Allow emphasis around a complete code span and at either prose boundary.
fn emphasis_cuts_code(text: &str, selected: &Range<usize>) -> bool {
    use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag};

    Parser::new_ext(text, crate::markdown::parser_options())
        .into_offset_iter()
        .take_while(|(_, range)| range.start <= selected.end)
        .any(|(event, range)| match event {
            Event::Code(_) if range.end > selected.start => {
                let syntax = crate::markdown::inline_code_source_ranges(text, range.clone())
                    .map_or(range, |(syntax, _)| syntax);
                let inside = |at| syntax.start < at && at < syntax.end;
                inside(selected.start) || inside(selected.end)
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                // An indented block's range can include its final newline.
                selected.start < range.end
                    || (selected.start == range.end
                        && (matches!(kind, CodeBlockKind::Fenced(_))
                            || !text[range].ends_with(['\r', '\n'])))
            }
            _ => false,
        })
}

fn toggle_emphasis(text: &mut String, selection: Range<usize>, marker: &str) -> Range<usize> {
    let Some(kind) = crate::inline_format::InlineFormat::for_marker(marker) else {
        return toggle_markdown_emphasis(text, selection, marker);
    };
    let selected = char_to_byte(text, selection.start)..char_to_byte(text, selection.end);
    if text[selected.clone()].contains(['\r', '\n']) {
        return toggle_markdown_emphasis(text, selection, marker);
    }
    if emphasis_cuts_code(text, &selected) {
        return selection;
    }
    if selection.is_empty() {
        // Filling a blank line can join two unmatched backticks into a
        // single code span. A placeholder inside code cannot be toggled off.
        let mut candidate = text.clone();
        let next = toggle_wrap(&mut candidate, selection.clone(), marker, marker);
        let caret = char_to_byte(&candidate, next.start);
        if emphasis_cuts_code(&candidate, &(caret..caret))
            || (candidate.len() < text.len()
                && candidate[..caret].ends_with(marker)
                && candidate[caret..].starts_with(marker))
        {
            return selection;
        }
        *text = candidate;
        return next;
    }
    // Triple-star runs can combine bold and italics, repeat a style or
    // include an escaped star. Check the inverse before peeling a layer.
    if text[..selected.start].ends_with("***") && text[selected.end..].starts_with("***") {
        let mut candidate = text.clone();
        let next =
            toggle_inline_emphasis(&mut candidate, selection.clone(), selected, marker, kind);
        if candidate == *text {
            return selection;
        }
        let mut reverse = candidate.clone();
        let next_bytes = char_to_byte(&reverse, next.start)..char_to_byte(&reverse, next.end);
        toggle_inline_emphasis(&mut reverse, next.clone(), next_bytes, marker, kind);
        if reverse != *text {
            return selection;
        }
        *text = candidate;
        return next;
    }
    toggle_inline_emphasis(text, selection, selected, marker, kind)
}

fn toggle_inline_emphasis(
    text: &mut String,
    selection: Range<usize>,
    selected: Range<usize>,
    marker: &str,
    kind: crate::inline_format::InlineFormat,
) -> Range<usize> {
    let spans = crate::inline_format::spans(text);
    let matching = crate::inline_format::matching_body(&spans, &selected);
    if matching.iter().any(|span| span.html) {
        // Mixed Markdown/HTML wrappers describe the same selected body. Toggle
        // their semantic styles together: removing an outer HTML tag must not
        // invalidate an inner Markdown delimiter's flanking boundary.
        use crate::inline_format::InlineFormat::{Emphasis, Strong};
        let strong = matching.iter().any(|span| span.kind == Strong) ^ (kind == Strong);
        let emphasis = matching.iter().any(|span| span.kind == Emphasis) ^ (kind == Emphasis);
        let mut opening = String::new();
        let mut closing = String::new();
        for style in [strong.then_some(Strong), emphasis.then_some(Emphasis)]
            .into_iter()
            .flatten()
        {
            let (open, close) = style.html();
            opening.push_str(open);
            closing.insert_str(0, close);
        }
        let outer = &matching[0].syntax;
        let start = outer.start + opening.len();
        let end = start + selected.len();
        let replacement = format!("{opening}{}{closing}", &text[selected]);
        text.replace_range(outer.clone(), &replacement);
        return byte_range_to_char_range(text, start..end);
    }
    let mut candidate = text.clone();
    let next = toggle_markdown_emphasis(&mut candidate, selection.clone(), marker);
    if candidate == *text {
        return next;
    }
    // Adjacent stars can be literal or part of another delimiter. Check the
    // parsed wrapper on the styled side of both addition and removal.
    let recognized = if candidate.len() < text.len() {
        matching.iter().any(|span| span.kind == kind)
    } else {
        let added = char_to_byte(&candidate, next.start)..char_to_byte(&candidate, next.end);
        let candidate_spans = crate::inline_format::spans(&candidate);
        crate::inline_format::matching_body(&candidate_spans, &added)
            .iter()
            .any(|span| span.kind == kind)
    };
    if recognized {
        *text = candidate;
        return next;
    }
    // A partial escape or delimiter cannot safely be converted into an
    // HTML wrapper. Do not insert literal stars that cannot be toggled off.
    let cuts_escape = has_odd_trailing_backslashes(&text[..selected.end])
        && text[selected.end..]
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_punctuation() || matches!(ch, '\r' | '\n'));
    if cuts_escape
        || spans.iter().any(|span| {
            span.syntax.start < selected.end
                && selected.start < span.syntax.end
                && !(span.body.start <= selected.start && selected.end <= span.body.end)
        })
    {
        return selection;
    }
    wrap_html_emphasis(text, selection, selected, kind)
}

/// HTML can express emphasis where the Markdown flanking rules prevent
/// it. Require a balanced pair and keep the surrounding visible content.
fn wrap_html_emphasis(
    text: &mut String,
    selection: Range<usize>,
    selected: Range<usize>,
    kind: crate::inline_format::InlineFormat,
) -> Range<usize> {
    let body = &text[selected.clone()];
    let start = selected.start + body.len() - body.trim_start().len();
    let end = start + body.trim().len();
    if start == end || text[start..end].contains(['\r', '\n']) {
        return selection;
    }
    let (open, close) = kind.html();
    let mut fallback = text.clone();
    // A literal trailing backslash would escape the '<' in the closing tag.
    // Escape just that unmatched slash; CommonMark still displays the same
    // character, and the source selection includes its complete encoding.
    let escape = usize::from(has_odd_trailing_backslashes(&text[start..end]));
    fallback.insert_str(end, close);
    if escape != 0 {
        fallback.insert(end, '\\');
    }
    fallback.insert_str(start, open);
    // A preceding literal backslash would instead escape the opening '<'.
    // Preserve it as an escaped backslash, without including that neighbor
    // in the new format. A source selection inside an existing ASCII escape
    // is a syntax edit and must not reinterpret that escape as visible text.
    let preceding_escape = usize::from(
        !text[start..end].starts_with(|ch: char| ch.is_ascii_punctuation())
            && has_odd_trailing_backslashes(&text[..start]),
    );
    if preceding_escape != 0 {
        fallback.insert(start, '\\');
    }
    let start = start + preceding_escape;
    let end = end + preceding_escape;
    let syntax = start..end + escape + open.len() + close.len();
    if !crate::inline_format::spans(&fallback)
        .iter()
        .any(|span| span.html && span.kind == kind && span.syntax == syntax)
        || !content_without_emphasis(text, |_| {}).eq(content_without_emphasis(&fallback, |_| {}))
    {
        return selection;
    }
    let next = byte_range_to_char_range(&fallback, start + open.len()..end + escape + open.len());
    *text = fallback;
    next
}

fn has_odd_trailing_backslashes(text: &str) -> bool {
    text.bytes().rev().take_while(|byte| *byte == b'\\').count() % 2 == 1
}

fn toggle_markdown_emphasis(
    text: &mut String,
    selection: Range<usize>,
    marker: &str,
) -> Range<usize> {
    if selection.is_empty() && marker != "~~" {
        return toggle_wrap(text, selection, marker, marker);
    }
    if let Some(next) = toggle_paragraph_emphasis(text, selection.clone(), marker) {
        return next;
    }
    let selected = &text[char_to_byte(text, selection.start)..char_to_byte(text, selection.end)];
    let trimmed = selected.trim();
    if trimmed.is_empty() {
        return selection;
    }
    // Emphasis delimiters touching whitespace remain literal Markdown. Keep
    // that whitespace intact and select only the text receiving the format.
    let leading = selected.chars().take_while(|ch| ch.is_whitespace()).count();
    let start = selection.start + leading;
    let end = start + trimmed.chars().count();
    let start_byte = char_to_byte(text, start);
    let end_byte = char_to_byte(text, end);
    let surrounded = start_byte >= marker.len()
        && text.get(start_byte - marker.len()..start_byte) == Some(marker)
        && text.get(end_byte..end_byte + marker.len()) == Some(marker);
    if marker == "*"
        && surrounded
        && pulldown_cmark::Parser::new_ext(text, crate::markdown::parser_options())
            .into_offset_iter()
            .fold((false, false), |(strong, emphasis), (event, range)| {
                if range.start < start_byte && end_byte < range.end {
                    match event {
                        pulldown_cmark::Event::Start(pulldown_cmark::Tag::Strong)
                            if range.start + 2 == start_byte && end_byte + 2 == range.end =>
                        {
                            (true, emphasis)
                        }
                        pulldown_cmark::Event::Start(pulldown_cmark::Tag::Emphasis) => {
                            (strong, true)
                        }
                        _ => (strong, emphasis),
                    }
                } else {
                    (strong, emphasis)
                }
            })
            == (true, false)
    {
        // One star beside the selection may belong to a strong delimiter.
        // Adding italic must not remove half of the existing bold syntax.
        text.insert_str(end_byte, marker);
        text.insert_str(start_byte, marker);
        return start + marker.len()..end + marker.len();
    }
    toggle_wrap(text, start..end, marker, marker)
}

/// Formatting may split a text event, but must not change its visible text
/// or turn an image, link, entity or other inline object into something else.
/// Observe offsets before merging, so both checks share the same parser.
fn content_without_emphasis<'a>(
    source: &'a str,
    observe: impl FnMut(&(pulldown_cmark::Event<'a>, Range<usize>)),
) -> impl Iterator<Item = pulldown_cmark::Event<'a>> {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd, TextMergeStream};

    let events = Parser::new_ext(source, crate::markdown::parser_options())
        .into_offset_iter()
        .inspect(observe);
    TextMergeStream::new(
        crate::inline_format::events(source, events).filter_map(|(event, _)| match event {
            Event::Start(Tag::Strong | Tag::Emphasis | Tag::Strikethrough)
            | Event::End(TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough) => None,
            _ => Some(event),
        }),
    )
}

/// Check the entire inline event sequence except for the requested pair.
/// Tildes in code fences and escaped or adjacent runs are not wrappers.
fn toggle_single_line_strikethrough(
    text: &mut String,
    selection: Range<usize>,
    mut body: Range<usize>,
) -> Range<usize> {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd, TextMergeStream};

    let surrounded = text[..body.start].ends_with("~~") && text[body.end..].starts_with("~~");
    let selected = &text[body.clone()];
    // Selecting a complete wrapper should remove it just like selecting its body.
    if !surrounded && selected.len() > 4 && selected.starts_with("~~") && selected.ends_with("~~") {
        body = body.start + 2..body.end - 2;
    }
    let mut candidate = text.clone();
    let next = toggle_wrap(
        &mut candidate,
        byte_range_to_char_range(text, body.clone()),
        "~~",
        "~~",
    );
    let (plain, formatted, syntax) = if candidate.len() < text.len() {
        (&candidate, &*text, body.start - 2..body.end + 2)
    } else {
        (&*text, &candidate, body.start..body.end + 4)
    };
    let events = |source| {
        crate::inline_format::events(
            source,
            Parser::new_ext(source, crate::markdown::parser_options()).into_offset_iter(),
        )
    };
    if body.is_empty()
        && (plain[..syntax.start].ends_with('~')
            || plain[syntax.start..].starts_with('~')
            || has_odd_trailing_backslashes(&plain[..syntax.start]))
    {
        return selection;
    }
    let mut found = false;
    let mut in_code = false;
    let stripped = events(formatted).filter_map(|(event, range)| match event {
        Event::Start(Tag::CodeBlock(_)) => {
            in_code = range.contains(&syntax.start);
            Some(event)
        }
        // An empty pair is literal text until the user types. Remove only
        // those four bytes from the matching source-backed text event, then
        // check the surrounding Markdown just as for a nonempty selection.
        Event::Text(value)
            if body.is_empty()
                && !in_code
                && range.start <= syntax.start
                && syntax.end <= range.end
                && value.as_ref() == &formatted[range.clone()] =>
        {
            found = true;
            let mut content = value.into_string();
            content.replace_range(syntax.start - range.start..syntax.end - range.start, "");
            // At line end the parser omits spaces that became visible only
            // because the user invoked the command after typing a space.
            if syntax.end == formatted.len() || formatted[syntax.end..].starts_with(['\r', '\n']) {
                content.truncate(content.trim_end_matches([' ', '\t']).len());
            }
            (!content.is_empty()).then(|| Event::Text(content.into()))
        }
        Event::Start(Tag::Strikethrough) if range == syntax => {
            found = true;
            None
        }
        Event::End(TagEnd::Strikethrough) if range == syntax => None,
        _ => Some(event),
    });
    // Adding delimiters can split one text event into several pieces.
    let unchanged = TextMergeStream::new(stripped)
        .eq(TextMergeStream::new(events(plain).map(|(event, _)| event)));
    if !found || !unchanged {
        return selection;
    }
    *text = candidate;
    next
}

fn toggle_paragraph_emphasis(
    text: &mut String,
    selection: Range<usize>,
    marker: &str,
) -> Option<Range<usize>> {
    let selected = char_to_byte(text, selection.start)..char_to_byte(text, selection.end);
    let body = &text[selected.clone()];
    if !body.contains(['\r', '\n']) {
        if marker != "~~" {
            return None;
        }
        let start = selected.start + body.len() - body.trim_start().len();
        let end = start + body.trim().len();
        if start == end && !selection.is_empty() {
            return Some(selection);
        }
        return Some(toggle_single_line_strikethrough(
            text,
            selection,
            start..end,
        ));
    }
    let Some((output, next)) = paragraph_emphasis_candidate(text, selected, marker) else {
        return Some(selection);
    };
    // The next command acts on the returned selection, which may exclude
    // outer markup, whitespace or even the last newline. Check the reverse
    // edit before committing: adjacent stars alone cannot tell an escaped
    // character from a second layer of the same format.
    let next_bytes = char_to_byte(&output, next.start)..char_to_byte(&output, next.end);
    let reversible = if output[next_bytes.clone()].contains(['\r', '\n']) {
        paragraph_emphasis_candidate(&output, next_bytes, marker)
            .is_some_and(|(restored, _)| restored == *text)
    } else {
        // Trimming may leave only a single line. Check its actual command.
        let mut restored = output.clone();
        toggle_emphasis(&mut restored, next.clone(), marker);
        restored == *text
    };
    if !reversible {
        return Some(selection);
    }
    *text = output;
    Some(next)
}

fn paragraph_emphasis_candidate(
    text: &str,
    selected: Range<usize>,
    marker: &str,
) -> Option<(String, Range<usize>)> {
    use pulldown_cmark::{Event, Tag, TagEnd};

    struct Wrapper {
        range: Range<usize>,
        delimiter_len: usize,
        kind: TagEnd,
    }
    let requested_kind = match marker {
        "**" => TagEnd::Strong,
        "*" => TagEnd::Emphasis,
        _ => TagEnd::Strikethrough,
    };
    let mut paragraphs = Vec::new();
    let mut paragraph = None;
    let original_content: Vec<_> = content_without_emphasis(text, |(event, range)| match event {
        Event::Start(Tag::Paragraph) => {
            paragraph = (range.start < selected.end && selected.start < range.end).then(|| {
                paragraphs.push((range.clone(), Vec::<Wrapper>::new(), Vec::new()));
                paragraphs.len() - 1
            });
        }
        Event::End(TagEnd::Paragraph) => paragraph = None,
        Event::Start(tag @ (Tag::Strong | Tag::Emphasis | Tag::Strikethrough)) => {
            if let Some(index) = paragraph {
                let delimiter_len = match tag {
                    Tag::Strong => 2,
                    Tag::Strikethrough if text[range.clone()].starts_with("~~") => 2,
                    _ => 1,
                };
                paragraphs[index].1.push(Wrapper {
                    range: range.clone(),
                    delimiter_len,
                    kind: tag.to_end(),
                });
            }
        }
        Event::Code(_) | Event::InlineHtml(_) | Event::InlineMath(_) | Event::DisplayMath(_) => {
            if let Some(index) = paragraph {
                paragraphs[index].2.push(range.clone());
            }
        }
        _ => {}
    })
    .collect();
    if paragraphs.len() < 2 {
        // Wrapping across a block boundary can change how the next toggle
        // parses the document. Keep unsupported mixed-block selections intact.
        // Even one paragraph needs the validation below: adding `~~` before a
        // literal line-leading `~` can turn its soft line break into fenced code.
        let body = &text[selected.clone()];
        let start = selected.start + body.len() - body.trim_start().len();
        let end = start + body.trim().len();
        if !paragraphs
            .first()
            .is_some_and(|(paragraph, _, _)| paragraph.start <= start && end <= paragraph.end)
        {
            return None;
        }
    }
    let mut ranges = Vec::new();
    for (mut scope, wrappers, literals) in paragraphs {
        let body = &text[scope.clone()];
        scope.start += body.len() - body.trim_start().len();
        scope.end = scope.start + body.trim().len();
        if scope.start >= selected.end || selected.start >= scope.end {
            continue;
        }
        let mut range = scope.start.max(selected.start)..scope.end.min(selected.end);
        let body = &text[range.clone()];
        range.start += body.len() - body.trim_start().len();
        range.end = range.start + body.trim().len();
        if range.is_empty() {
            continue;
        }
        // A delimiter inserted inside code, math or an HTML tag is literal,
        // so it cannot apply emphasis or be recognized on the next toggle.
        // Keep that paragraph intact when the selection cuts such a token.
        if literals.iter().any(|literal| {
            (literal.start < range.start && range.start < literal.end)
                || (literal.start < range.end && range.end < literal.end)
        }) {
            continue;
        }
        // Work inside existing whole-paragraph emphasis. This preserves outer
        // formats and avoids interpreting one '*' from '**' as italic syntax.
        for wrapper in &wrappers {
            if wrapper.range.start <= range.start && range.end <= wrapper.range.end {
                if wrapper.kind == requested_kind
                    && wrapper.range.start + wrapper.delimiter_len == range.start
                    && wrapper.range.end.saturating_sub(wrapper.delimiter_len) == range.end
                {
                    // The selection is exactly the body of this format. Keep
                    // nested emphasis markers selected so the outer wrapper
                    // can be removed as one toggle.
                    break;
                }
                range.start = range.start.max(wrapper.range.start + wrapper.delimiter_len);
                range.end = range.end.min(wrapper.range.end - wrapper.delimiter_len);
            }
        }
        if !range.is_empty() {
            // A partial range may have a star from the outer wrapper before it
            // and a star from a nested wrapper after it. Only remove markers
            // when the range is the complete body of some parsed wrapper.
            let whole_wrapper_body = wrappers.iter().any(|wrapper| {
                wrapper.range.start + wrapper.delimiter_len == range.start
                    && wrapper.range.end.saturating_sub(wrapper.delimiter_len) == range.end
            });
            let formatted = whole_wrapper_body
                && wrappers.iter().any(|wrapper| {
                    wrapper.kind == requested_kind
                        && wrapper.range.start <= range.start
                        && range.end <= wrapper.range.end
                });
            ranges.push((range, formatted, wrappers, scope));
        }
    }
    if ranges.is_empty() {
        return None;
    }
    // Build once so formatting many paragraphs does not repeatedly shift or
    // scan the full document. Positions returned to the editor are characters.
    let mut output = String::with_capacity(text.len() + ranges.len() * marker.len() * 2);
    let mut read = 0;
    let mut written_chars = 0;
    let mut result = None;
    let mut changed_bodies = Vec::new();
    let mut changed_paragraphs = Vec::new();
    let mut added_wrappers = Vec::new();
    let mut retained_wrappers = Vec::new();
    let original_delimiters = EmphasisDelimiters::new(text);
    for (range, formatted, wrappers, scope) in ranges {
        let remove = formatted
            && range.start >= marker.len()
            && text.get(range.start - marker.len()..range.start) == Some(marker)
            && text.get(range.end..range.end + marker.len()) == Some(marker);
        let start = range.start - if remove { marker.len() } else { 0 };
        let end = range.end + if remove { marker.len() } else { 0 };
        // The preceding escape would consume the inserted opener. An
        // adjacent literal star can then masquerade as the new delimiter.
        if !remove && has_odd_trailing_backslashes(&text[..start]) {
            return None;
        }
        let gap = &text[read..start];
        output.push_str(gap);
        written_chars += gap.chars().count();
        let wrapper_start = output.len();
        let mut removal_key =
            remove.then(|| original_delimiters.key(start..end, marker.as_bytes()[0]));
        let map_position = |position: usize, closing: bool| {
            let shifted = if position >= start {
                wrapper_start + (position - start)
            } else {
                wrapper_start - (start - position)
            };
            if remove {
                shifted
                    - position.saturating_sub(start).min(marker.len())
                    - position.saturating_sub(range.end).min(marker.len())
            } else {
                let precedes = |boundary| {
                    if closing {
                        boundary < position
                    } else {
                        boundary <= position
                    }
                };
                shifted
                    + marker.len()
                        * (usize::from(precedes(range.start)) + usize::from(precedes(range.end)))
            }
        };
        changed_paragraphs.push(map_position(scope.start, true)..map_position(scope.end, false));
        for wrapper in wrappers {
            if removal_key.is_some()
                && wrapper.kind == requested_kind
                && Some(original_delimiters.key(wrapper.range.clone(), marker.as_bytes()[0]))
                    == removal_key
            {
                removal_key = None;
                continue;
            }
            retained_wrappers.push((
                wrapper.kind,
                map_position(wrapper.range.start, false)..map_position(wrapper.range.end, true),
                text.as_bytes()[wrapper.range.start],
            ));
        }
        if removal_key.is_some() {
            return None;
        }
        if !remove {
            output.push_str(marker);
            written_chars += marker.len();
        }
        let first = result.get_or_insert(written_chars..written_chars);
        let body_start = output.len();
        let body = &text[range];
        output.push_str(body);
        changed_bodies.push(body_start..output.len());
        written_chars += body.chars().count();
        first.end = written_chars;
        if !remove {
            output.push_str(marker);
            written_chars += marker.len();
            added_wrappers.push(wrapper_start..output.len());
        }
        read = end;
    }
    output.push_str(&text[read..]);
    // Escapes, partial links and delimiter-only paragraphs can turn new
    // markers into literal text or change the block type. Commit only an
    // emphasis edit that the parser can render and subsequently toggle.
    let mut output_paragraphs = Vec::new();
    let mut output_wrappers = std::collections::HashMap::<_, usize>::new();
    let output_delimiters = EmphasisDelimiters::new(&output);
    let same_content = content_without_emphasis(&output, |(event, range)| match event {
        Event::Start(Tag::Paragraph) => output_paragraphs.push(range.clone()),
        Event::Start(tag @ (Tag::Strong | Tag::Emphasis | Tag::Strikethrough)) => {
            let delimiter = output.as_bytes()[range.start];
            *output_wrappers
                .entry((
                    tag.to_end(),
                    output_delimiters.key(range.clone(), delimiter),
                ))
                .or_default() += 1;
        }
        _ => {}
    })
    .eq(original_content);
    if !same_content {
        return None;
    }
    let mut expected_wrappers = retained_wrappers
        .into_iter()
        .map(|(kind, range, delimiter)| (kind, output_delimiters.key(range, delimiter)))
        .chain(added_wrappers.into_iter().map(|range| {
            (
                requested_kind,
                output_delimiters.key(range, marker.as_bytes()[0]),
            )
        }));
    if changed_bodies.iter().any(|body| {
        let index = output_paragraphs.partition_point(|paragraph| paragraph.end <= body.start);
        !output_paragraphs
            .get(index)
            .is_some_and(|paragraph| paragraph.start <= body.start && body.end <= paragraph.end)
    }) || expected_wrappers.any(|key| match output_wrappers.get_mut(&key) {
        Some(count) if *count > 0 => {
            *count -= 1;
            false
        }
        _ => true,
    }) || output_wrappers.into_iter().any(|((_, (range, _)), count)| {
        // A new delimiter can also promote previously literal markers
        // into an unrequested format outside the selection. Account for
        // every style in each affected paragraph, including its suffix.
        let index = changed_paragraphs.partition_point(|scope| scope.end <= range.start);
        count > 0
            && changed_paragraphs
                .get(index)
                .is_some_and(|scope| scope.start < range.end)
    }) {
        return None;
    }
    Some((output, result?))
}

struct EmphasisDelimiters(Vec<(u8, Range<usize>)>);

impl EmphasisDelimiters {
    fn new(text: &str) -> Self {
        let bytes = text.as_bytes();
        let mut runs = Vec::new();
        let mut offset = 0;
        while offset < bytes.len() {
            let delimiter = bytes[offset];
            let start = offset;
            offset += 1;
            if matches!(delimiter, b'*' | b'_' | b'~') {
                while bytes.get(offset) == Some(&delimiter) {
                    offset += 1;
                }
                runs.push((delimiter, start..offset));
            }
        }
        Self(runs)
    }

    fn key(&self, mut range: Range<usize>, delimiter: u8) -> (Range<usize>, usize) {
        // Nested *** can assign outer stars to either format. Keep the
        // center, so only balanced shifts match. Adjacent literal stars
        // need not be symmetric: the content comparison protects them.
        let center = range.start + range.end;
        let left = self.0.partition_point(|(_, run)| run.end < range.start);
        if let Some((byte, run)) = self.0.get(left)
            && *byte == delimiter
            && run.start < range.start
            && range.start <= run.end
        {
            range.start = run.start;
        }
        let right = self.0.partition_point(|(_, run)| run.end <= range.end);
        if let Some((byte, run)) = self.0.get(right)
            && *byte == delimiter
            && run.start <= range.end
            && range.end < run.end
        {
            range.end = run.end;
        }
        (range, center)
    }
}

fn toggle_wrap(
    text: &mut String,
    selection: Range<usize>,
    before: &str,
    after: &str,
) -> Range<usize> {
    let start_byte = char_to_byte(text, selection.start);
    let end_byte = char_to_byte(text, selection.end);
    let before_chars = before.chars().count();

    let has_wrapper = start_byte >= before.len()
        && text.get(start_byte - before.len()..start_byte) == Some(before)
        && text.get(end_byte..end_byte + after.len()) == Some(after);
    if has_wrapper {
        text.replace_range(end_byte..end_byte + after.len(), "");
        text.replace_range(start_byte - before.len()..start_byte, "");
        let start = selection.start.saturating_sub(before_chars);
        return start..selection.end.saturating_sub(before_chars);
    }

    text.insert_str(end_byte, after);
    text.insert_str(start_byte, before);
    if selection.is_empty() {
        let cursor = selection.start + before_chars;
        cursor..cursor
    } else {
        selection.start + before_chars..selection.end + before_chars
    }
}

fn longest_backtick_run(text: &str) -> usize {
    let mut longest = 0;
    let mut current = 0;
    for byte in text.bytes() {
        if byte == b'`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    longest
}

fn inline_code_wrappers(content: &str) -> (String, String) {
    let fence = "`".repeat(longest_backtick_run(content) + 1);
    let needs_padding = content.starts_with('`')
        || content.ends_with('`')
        || content.starts_with(' ')
            && content.ends_with(' ')
            && content.bytes().any(|byte| byte != b' ');
    let padding = if needs_padding { " " } else { "" };
    (format!("{fence}{padding}"), format!("{padding}{fence}"))
}

fn parsed_inline_code(
    text: &str,
    selected: &Range<usize>,
    expanded: &Range<usize>,
) -> Option<(Range<usize>, Range<usize>)> {
    pulldown_cmark::Parser::new_ext(text, crate::markdown::parser_options())
        .into_offset_iter()
        .find_map(|(event, syntax)| {
            if !matches!(event, pulldown_cmark::Event::Code(_)) {
                return None;
            }
            let (syntax, mut body) = crate::markdown::inline_code_source_ranges(text, syntax)?;
            let raw = &text[body.clone()];
            // CommonMark strips one padding space only when both ends are
            // spaces and the body contains a non-space character.
            if raw.starts_with(' ') && raw.ends_with(' ') && raw.bytes().any(|byte| byte != b' ') {
                body.start += 1;
                body.end -= 1;
            }
            (&body == selected || &body == expanded).then_some((syntax, body))
        })
}

fn generated_inline_code(text: &str, body: &Range<usize>) -> Option<(Range<usize>, Range<usize>)> {
    if body.start == 0 || body.end == text.len() {
        return None;
    }
    // A generated fence never cuts a longer backtick run in half.
    let (before, after) = inline_code_wrappers(&text[body.clone()]);
    let start = body.start.checked_sub(before.len())?;
    let end = body.end + after.len();
    (text.get(start..body.start) == Some(before.as_str())
        && text.get(body.end..end) == Some(after.as_str())
        && !text[..start].ends_with('`')
        && !text[end..].starts_with('`'))
    .then(|| (start..end, body.clone()))
}

fn toggle_inline_code(text: &mut String, selection: Range<usize>) -> Range<usize> {
    let selected = char_to_byte(text, selection.start)..char_to_byte(text, selection.end);
    if selection.is_empty() {
        return toggle_wrap(text, selection, "`", "`");
    }
    let mut expanded = selected.clone();
    // Adjacent source backticks would merge with the inserted fence, and a
    // later toggle would then remove them as syntax. Include those runs in
    // the content selection so they stay literal and can be restored intact.
    expanded.start -= text[..expanded.start]
        .bytes()
        .rev()
        .take_while(|byte| *byte == b'`')
        .count();
    expanded.end += text[expanded.end..]
        .bytes()
        .take_while(|byte| *byte == b'`')
        .count();

    let parsed = parsed_inline_code(text, &selected, &expanded);
    let wrapper = match parsed {
        Some((syntax, body)) if body != selected => {
            // A new inner pair can change block parsing, e.g. a fence with
            // backticks in its info string becomes an inline span. Prefer the
            // outer span only if it also existed before the inner pair.
            if let Some((inner, _)) = generated_inline_code(text, &selected) {
                let mut previous = text.clone();
                previous.replace_range(inner.clone(), &text[selected.clone()]);
                let bare = inner.start..inner.start + selected.len();
                if parsed_inline_code(&previous, &bare, &bare).is_none() {
                    *text = previous;
                    return byte_range_to_char_range(text, bare);
                }
            }
            Some((syntax, body))
        }
        // Surrounding Markdown may hide a generated pair from the parser.
        None => generated_inline_code(text, &selected).or_else(|| {
            (selected != expanded)
                .then(|| generated_inline_code(text, &expanded))
                .flatten()
        }),
        exact => exact,
    };
    if let Some((syntax, body)) = wrapper {
        let removed = text[syntax.start..body.start].chars().count();
        text.replace_range(body.end..syntax.end, "");
        text.replace_range(syntax.start..body.start, "");
        return selection.start - removed..selection.end - removed;
    }
    let (before, after) = inline_code_wrappers(&text[expanded.clone()]);
    text.insert_str(expanded.end, &after);
    text.insert_str(expanded.start, &before);
    let start = expanded.start + before.len();
    byte_range_to_char_range(text, start..start + expanded.len())
}

fn toggle_code_block(text: &mut String, selection: Range<usize>) -> Range<usize> {
    let selected = char_to_byte(text, selection.start)..char_to_byte(text, selection.end);
    let wrapper = pulldown_cmark::Parser::new_ext(text, crate::markdown::parser_options())
        .into_offset_iter()
        .find_map(|(event, syntax)| {
            if !matches!(
                event,
                pulldown_cmark::Event::Start(pulldown_cmark::Tag::CodeBlock(
                    pulldown_cmark::CodeBlockKind::Fenced(_)
                ))
            ) {
                return None;
            }
            let fragment = &text[syntax.clone()];
            let opening_end = fragment.find('\n')?;
            let opening = fragment[..opening_end].trim_start_matches(' ');
            let marker = opening.chars().next()?;
            let marker_len = opening
                .chars()
                .take_while(|character| *character == marker)
                .count();
            let end = syntax.start + fragment.trim_end_matches(['\r', '\n']).len();
            let closing_start = syntax.start + text[syntax.start..end].rfind('\n')? + 1;
            let closing_line = &text[closing_start..end];
            let closing = closing_line.trim_start_matches(' ');
            if closing_line.len() - closing.len() > 3 {
                return None;
            }
            let closing_len = closing
                .chars()
                .take_while(|character| *character == marker)
                .count();
            if closing_len < marker_len || !closing[closing_len..].trim().is_empty() {
                return None;
            }
            let body_start = syntax.start + opening_end + 1;
            let body_end = if closing_start > body_start {
                line_break_before(text, closing_start)?.start
            } else {
                body_start
            };
            (selected == (body_start..body_end)).then_some(syntax.start..end)
        });
    if let Some(wrapper) = wrapper {
        let start = text[..wrapper.start].chars().count();
        let content = text[selected].to_owned();
        let end = start + content.chars().count();
        text.replace_range(wrapper, &content);
        return start..end;
    }

    let fence = "`".repeat((longest_backtick_run(&text[selected.clone()]) + 1).max(3));
    let leading = if selected.start > 0 && text.as_bytes()[selected.start - 1] != b'\n' {
        "\n\n"
    } else {
        ""
    };
    let trailing = if selected.end < text.len() && text.as_bytes()[selected.end] != b'\n' {
        "\n\n"
    } else {
        ""
    };
    toggle_wrap(
        text,
        selection,
        &format!("{leading}{fence}\n"),
        &format!("\n{fence}{trailing}"),
    )
}

fn insert_link(text: &mut String, selection: Range<usize>) -> Range<usize> {
    let start = char_to_byte(text, selection.start);
    let end = char_to_byte(text, selection.end);
    if link::overlaps_link(text, start..end) {
        return selection;
    }
    let label = escape_selected_link_label(&text[start..end]);
    let inserted = link::insert(text, start..end, &label, "https://");
    byte_range_to_char_range(text, inserted.label)
}

fn escape_selected_link_label(label: &str) -> String {
    let literal_ranges = pulldown_cmark::Parser::new_ext(label, crate::markdown::parser_options())
        .into_offset_iter()
        .filter_map(|(event, range)| {
            matches!(
                event,
                pulldown_cmark::Event::Code(_)
                    | pulldown_cmark::Event::Html(_)
                    | pulldown_cmark::Event::InlineHtml(_)
            )
            .then_some(range)
        })
        .collect::<Vec<_>>();
    let mut literal = literal_ranges.iter().peekable();
    let mut output = String::with_capacity(label.len());
    let mut cursor = 0;
    while cursor < label.len() {
        if let Some(range) = literal.peek()
            && range.start == cursor
        {
            output.push_str(&label[(**range).clone()]);
            cursor = range.end;
            literal.next();
            continue;
        }
        let mut characters = label[cursor..].chars();
        let character = characters.next().expect("cursor precedes label end");
        cursor += character.len_utf8();
        if character == '\\' {
            output.push(character);
            if let Some(escaped) = characters.next() {
                output.push(escaped);
                cursor += escaped.len_utf8();
            } else {
                // A literal final backslash must not escape the new closing ].
                output.push('\\');
            }
        } else {
            if matches!(character, '[' | ']') {
                output.push('\\');
            }
            output.push(character);
        }
    }
    output
}

#[derive(Clone, Copy)]
enum LineCommand {
    Heading(u8),
    Quote,
    BulletList,
    OrderedList,
}

fn transform_selected_lines(
    text: &mut String,
    selection: Range<usize>,
    command: LineCommand,
) -> Range<usize> {
    let collapsed = selection.is_empty();
    let selection_start_byte = char_to_byte(text, selection.start);
    let selection_end_byte = char_to_byte(text, selection.end);
    let Range {
        start: block_start,
        end: block_end,
    } = selected_line_bytes(text, selection_start_byte..selection_end_byte);
    let original = text[block_start..block_end].to_owned();
    let lines = original.split('\n').collect::<Vec<_>>();
    let all_prefixed = lines
        .iter()
        .all(|line| line_has_command_prefix(line, command));
    let transformed = lines
        .iter()
        .enumerate()
        .map(|(index, line)| transform_line(line, command, all_prefixed, index + 1))
        .collect::<Vec<_>>()
        .join("\n");
    text.replace_range(block_start..block_end, &transformed);

    let start = text[..block_start].chars().count();
    if collapsed {
        let mapped = map_prefix_edit_cursor(
            &original,
            &transformed,
            selection_start_byte.saturating_sub(block_start),
        );
        start + mapped..start + mapped
    } else {
        start..start + transformed.chars().count()
    }
}

fn selected_line_bytes(text: &str, selection: Range<usize>) -> Range<usize> {
    let start = text[..selection.start]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    let end = if !selection.is_empty() && text.as_bytes().get(selection.end - 1) == Some(&b'\n') {
        selection.end - 1
    } else {
        text[selection.end..]
            .find('\n')
            .map_or(text.len(), |index| selection.end + index)
    };
    start..end
}

// Compare long unchanged runs a block at a time. A mismatch may be
// inside a multi-byte scalar, including at the edge of a block.
const MATCH_BLOCK: usize = 32;

pub(crate) fn shared_prefix_bytes(a: &str, b: &str) -> usize {
    let (left, right) = (a.as_bytes(), b.as_bytes());
    let equal = left
        .chunks_exact(MATCH_BLOCK)
        .zip(right.chunks_exact(MATCH_BLOCK))
        .take_while(|(x, y)| x == y)
        .count()
        * MATCH_BLOCK;
    let extra = left[equal..]
        .iter()
        .zip(&right[equal..])
        .take_while(|(x, y)| x == y)
        .count();
    a.floor_char_boundary(equal + extra)
}

pub(crate) fn shared_suffix_bytes(a: &str, b: &str) -> usize {
    let (left, right) = (a.as_bytes(), b.as_bytes());
    let equal = left
        .rchunks_exact(MATCH_BLOCK)
        .zip(right.rchunks_exact(MATCH_BLOCK))
        .take_while(|(x, y)| x == y)
        .count()
        * MATCH_BLOCK;
    let extra = left[..left.len() - equal]
        .iter()
        .rev()
        .zip(right[..right.len() - equal].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    a.len() - a.ceil_char_boundary(a.len() - equal - extra)
}

fn map_prefix_edit_cursor(original: &str, transformed: &str, original_byte_offset: usize) -> usize {
    let suffix = shared_suffix_bytes(original, transformed);
    let within = original_byte_offset
        .saturating_sub(original.len() - suffix)
        .min(suffix);
    transformed[..transformed.len() - suffix + within]
        .chars()
        .count()
}

fn escape_link_label(label: &str) -> String {
    label
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace(['\r', '\n'], " ")
}

fn escape_link_destination(destination: &str) -> String {
    destination
        .replace(' ', "%20")
        .replace('<', "%3C")
        .replace('>', "%3E")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace(['\r', '\n'], "")
}

fn line_has_command_prefix(line: &str, command: LineCommand) -> bool {
    match command {
        LineCommand::Heading(level) => {
            line.starts_with(&format!("{} ", "#".repeat(level as usize)))
        }
        LineCommand::Quote => line.starts_with("> "),
        LineCommand::BulletList => {
            line.starts_with("- ") || line.starts_with("* ") || line.starts_with("+ ")
        }
        LineCommand::OrderedList => strip_ordered_prefix(line).is_some(),
    }
}

fn transform_line(line: &str, command: LineCommand, remove: bool, ordinal: usize) -> String {
    match command {
        LineCommand::Heading(level) => {
            let without_heading = strip_heading_prefix(line);
            if remove {
                without_heading.to_owned()
            } else {
                format!("{} {without_heading}", "#".repeat(level as usize))
            }
        }
        LineCommand::Quote => {
            if remove {
                line.strip_prefix("> ").unwrap_or(line).to_owned()
            } else {
                format!("> {line}")
            }
        }
        LineCommand::BulletList => {
            if remove {
                line.get(2..).unwrap_or(line).to_owned()
            } else {
                format!("- {line}")
            }
        }
        LineCommand::OrderedList => {
            if remove {
                strip_ordered_prefix(line).unwrap_or(line).to_owned()
            } else {
                format!("{ordinal}. {line}")
            }
        }
    }
}

fn strip_heading_prefix(line: &str) -> &str {
    let hash_count = line.bytes().take_while(|byte| *byte == b'#').count();
    if (1..=6).contains(&hash_count) && line.as_bytes().get(hash_count) == Some(&b' ') {
        &line[hash_count + 1..]
    } else {
        line
    }
}

fn strip_ordered_prefix(line: &str) -> Option<&str> {
    let digit_count = line.bytes().take_while(u8::is_ascii_digit).count();
    let delimiter = line.as_bytes().get(digit_count);
    (digit_count > 0
        && matches!(delimiter, Some(b'.' | b')'))
        && line.as_bytes().get(digit_count + 1) == Some(&b' '))
    .then(|| &line[digit_count + 2..])
}

struct ContinuationPrefix {
    source_prefix_len: usize,
    content_start: usize,
    next_prefix: String,
}

fn continuation_prefix(line: &str) -> Option<ContinuationPrefix> {
    let indent_len = line
        .bytes()
        .take_while(|byte| matches!(byte, b' ' | b'\t'))
        .count();
    let mut cursor = indent_len;
    while line[cursor..].starts_with("> ") {
        cursor += 2;
    }
    let structural_prefix = &line[..cursor];
    let rest = &line[cursor..];

    for marker in ["- ", "* ", "+ "] {
        if let Some(after_marker) = rest.strip_prefix(marker) {
            let task_len = if after_marker.starts_with("[ ] ")
                || after_marker.starts_with("[x] ")
                || after_marker.starts_with("[X] ")
            {
                4
            } else {
                0
            };
            let source_prefix_len = cursor + marker.len() + task_len;
            let next_marker = if task_len > 0 {
                format!("{marker}[ ] ")
            } else {
                marker.to_owned()
            };
            return Some(ContinuationPrefix {
                source_prefix_len,
                content_start: source_prefix_len,
                next_prefix: format!("{structural_prefix}{next_marker}"),
            });
        }
    }

    let digit_count = rest.bytes().take_while(u8::is_ascii_digit).count();
    let delimiter = rest.as_bytes().get(digit_count).copied();
    if digit_count > 0
        && matches!(delimiter, Some(b'.' | b')'))
        && rest.as_bytes().get(digit_count + 1) == Some(&b' ')
    {
        let ordinal = rest[..digit_count].parse::<u64>().unwrap_or(0);
        let source_prefix_len = cursor + digit_count + 2;
        return Some(ContinuationPrefix {
            source_prefix_len,
            content_start: source_prefix_len,
            next_prefix: format!(
                "{structural_prefix}{}{} ",
                ordinal.saturating_add(1),
                char::from(delimiter.unwrap_or(b'.'))
            ),
        });
    }

    (cursor > indent_len).then(|| ContinuationPrefix {
        source_prefix_len: cursor,
        content_start: cursor,
        next_prefix: structural_prefix.to_owned(),
    })
}

fn is_probable_url(text: &str) -> bool {
    let text = text.trim();
    !text.contains(char::is_whitespace)
        && ["https://", "http://", "mailto:", "file://"]
            .iter()
            .any(|prefix| text.starts_with(prefix))
}

fn clamp_char_range(text: &str, range: Range<usize>) -> Range<usize> {
    let length = text.chars().count();
    range.start.min(length).min(range.end)..range.start.max(range.end).min(length)
}

pub(crate) fn char_to_byte(text: &str, mut char_index: usize) -> usize {
    let mut offset = 0;
    // A Unicode scalar occupies at least one byte. Skip that safe lower
    // bound using str's bulk character count, then walk the short tail.
    while char_index >= 32 {
        if char_index >= text.len() - offset {
            return text.len();
        }
        let next = text.floor_char_boundary(offset + char_index);
        char_index -= text[offset..next].chars().count();
        offset = next;
    }
    text[offset..]
        .char_indices()
        .nth(char_index)
        .map_or(text.len(), |(index, _)| offset + index)
}

/// Finds the complete line break ending at a UTF-8 byte boundary.
pub(crate) fn line_break_before(source: &str, byte_index: usize) -> Option<Range<usize>> {
    let before = source.get(..byte_index)?;
    if before.ends_with("\r\n") {
        Some(byte_index - 2..byte_index)
    } else if before.ends_with(['\n', '\r']) {
        Some(byte_index - 1..byte_index)
    } else {
        None
    }
}

fn byte_range_to_char_range(text: &str, range: Range<usize>) -> Range<usize> {
    let start = text[..range.start].chars().count();
    start..start + text[range].chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_offsets_match_every_unicode_boundary_and_clamp_beyond_the_end() {
        for motif in ["", "ASCII ", "😀", "小巷里的书店", "e\u{301}\r\n猫 🧑‍💻"] {
            let text = motif.repeat(101);
            let mut count = 0;
            for (n, (index, _)) in text.char_indices().enumerate() {
                assert_eq!(char_to_byte(&text, n), index);
                count += 1;
            }
            for n in [count, count + 1, text.len(), usize::MAX] {
                assert_eq!(char_to_byte(&text, n), text.len());
            }
        }
    }

    #[test]
    fn prefix_edits_preserve_unicode_cursor_positions_without_splitting_shared_bytes() {
        for prefix in ["", "# ", "旧", "😄", "ä", "    "] {
            for replacement in ["", "## ", "改", "😅", "δ", "  "] {
                let tail = "树🌱e\u{301}".repeat(8);
                let original = format!("{prefix}{tail}");
                let transformed = format!("{replacement}{tail}");
                let shared = original
                    .chars()
                    .rev()
                    .zip(transformed.chars().rev())
                    .take_while(|(left, right)| left == right)
                    .count();
                let old_start = original.chars().count() - shared;
                let new_start = transformed.chars().count() - shared;
                for (i, at) in original
                    .char_indices()
                    .map(|(i, _)| i)
                    .chain(std::iter::once(original.len()))
                    .enumerate()
                {
                    assert_eq!(
                        map_prefix_edit_cursor(&original, &transformed, at),
                        new_start + i.saturating_sub(old_start)
                    );
                }
            }
        }
    }

    #[test]
    fn line_break_boundaries_preserve_unicode_and_all_supported_newlines() {
        for newline in ["\n", "\r", "\r\n"] {
            let source = format!("中文🙂{newline}后文");
            let start = "中文🙂".len();
            let end = start + newline.len();
            assert_eq!(line_break_before(&source, end), Some(start..end));
            for invalid in [0, 1, start, end + 1, source.len(), source.len() + 1] {
                assert_eq!(line_break_before(&source, invalid), None);
            }
        }
    }

    #[test]
    fn inline_code_command_preserves_backticks_spaces_and_can_be_toggled_off() {
        for original in ["a`b", "`", "``", " 中文`🙂 ", "   "] {
            let mut source = original.to_owned();
            let selected = apply_markdown_command(
                &mut source,
                0..original.chars().count(),
                MarkdownCommand::InlineCode,
            );
            let codes = pulldown_cmark::Parser::new_ext(&source, crate::markdown::parser_options())
                .filter_map(|event| match event {
                    pulldown_cmark::Event::Code(code) => Some(code.into_string()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(codes, [original], "generated Markdown: {source:?}");
            assert_eq!(
                &source[char_to_byte(&source, selected.start)..char_to_byte(&source, selected.end)],
                original,
                "the selection must address the original content, not synthetic padding",
            );
            let unwrapped =
                apply_markdown_command(&mut source, selected, MarkdownCommand::InlineCode);
            assert_eq!(source, original);
            assert_eq!(unwrapped, 0..original.chars().count());
        }
    }

    #[test]
    fn inline_code_command_preserves_unicode_selection_and_empty_cursor() {
        let original = "前甲`🙂后";
        let mut source = original.to_owned();
        let selected = apply_markdown_command(&mut source, 1..4, MarkdownCommand::InlineCode);
        assert_eq!(
            &source[char_to_byte(&source, selected.start)..char_to_byte(&source, selected.end)],
            "甲`🙂",
        );
        assert!(source.starts_with('前') && source.ends_with('后'));
        assert_eq!(
            crate::wysiwyg::VisualProjection::from_markdown(&source).text(),
            original,
        );
        assert_eq!(
            apply_markdown_command(&mut source, selected, MarkdownCommand::InlineCode),
            1..4,
        );
        assert_eq!(source, original);

        let mut source = "前后".to_owned();
        let cursor = apply_markdown_command(&mut source, 1..1, MarkdownCommand::InlineCode);
        assert_eq!(source, "前``后");
        assert_eq!(cursor, 2..2);
        assert_eq!(
            apply_markdown_command(&mut source, cursor, MarkdownCommand::InlineCode),
            1..1,
        );
        assert_eq!(source, "前后");
    }

    #[test]
    fn inline_code_command_keeps_adjacent_backticks_as_content() {
        for (original, selection, expanded) in [
            ("```", 1..2, 0..3),
            ("前`中`🙂`后", 2..5, 1..6),
            ("前``🙂后", 3..4, 1..4),
            ("前🙂``后", 1..2, 1..4),
        ] {
            let mut source = original.to_owned();
            let expected_content = &original
                [char_to_byte(original, expanded.start)..char_to_byte(original, expanded.end)];
            let selected =
                apply_markdown_command(&mut source, selection, MarkdownCommand::InlineCode);
            assert_eq!(
                &source[char_to_byte(&source, selected.start)..char_to_byte(&source, selected.end)],
                expected_content,
                "neighboring backticks must remain content rather than join the new fence",
            );
            let codes = pulldown_cmark::Parser::new_ext(&source, crate::markdown::parser_options())
                .filter_map(|event| match event {
                    pulldown_cmark::Event::Code(code) => Some(code.into_string()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(codes, [expected_content]);
            assert_eq!(
                apply_markdown_command(&mut source, selected, MarkdownCommand::InlineCode),
                expanded,
            );
            assert_eq!(source, original);
        }
    }

    #[test]
    fn inline_code_keeps_the_original_selection_when_literal_backticks_touch_a_padded_fence() {
        for (source, selected, expected, remaining) in [
            ("前`` `中🙂 ``后", 5..7, "前`中🙂后", 2..4),
            ("前`` 中🙂` ``后", 4..6, "前中🙂`后", 1..3),
            ("前`` `中🙂` ``后", 5..7, "前`中🙂`后", 2..4),
            ("前``` ``中🙂` ```后", 7..9, "前``中🙂`后", 3..5),
        ] {
            let mut text = source.to_owned();
            let next = apply_markdown_command(&mut text, selected, MarkdownCommand::InlineCode);
            assert_eq!(text, expected);
            assert_eq!(next, remaining);
        }
    }

    #[test]
    fn inline_code_round_trips_inside_unparsed_fences_and_space_only_spans() {
        for (original, selection) in [
            ("``` a\nb ```", 4..7),
            ("``    ``", 3..5),
            ("\\`` a ``", 4..5),
            ("~~~\n`` a ``\n~~~", 7..8),
        ] {
            let mut text = original.to_owned();
            let next =
                apply_markdown_command(&mut text, selection.clone(), MarkdownCommand::InlineCode);
            assert!(text.len() > original.len(), "{original:?}");
            let restored = apply_markdown_command(&mut text, next, MarkdownCommand::InlineCode);
            assert_eq!(text, original);
            assert_eq!(restored, selection);
        }
    }

    #[test]
    fn inline_code_command_removes_nonminimal_fences() {
        for original in ["``foo``", "`` foo ``", "```foo```"] {
            let mut source = original.to_owned();
            let start = original.find("foo").unwrap();
            let selected =
                apply_markdown_command(&mut source, start..start + 3, MarkdownCommand::InlineCode);
            assert_eq!(source, "foo");
            assert_eq!(selected, 0..3);
            assert_eq!(
                apply_markdown_command(&mut source, selected, MarkdownCommand::InlineCode),
                1..4,
            );
            assert_eq!(source, "`foo`");
        }
    }

    #[test]
    fn inline_code_command_round_trips_when_context_hides_the_fence() {
        for (original, selection) in [("\\中🙂", 1..3), ("```\n中🙂\n```", 4..6)] {
            let mut source = original.to_owned();
            let selected =
                apply_markdown_command(&mut source, selection.clone(), MarkdownCommand::InlineCode);
            assert_eq!(
                &source[char_to_byte(&source, selected.start)..char_to_byte(&source, selected.end)],
                "中🙂",
            );
            assert_eq!(
                apply_markdown_command(&mut source, selected, MarkdownCommand::InlineCode),
                selection,
            );
            assert_eq!(source, original);
        }
    }

    #[test]
    fn link_command_escapes_selected_labels_and_selects_the_escaped_unicode_source() {
        for (original, escaped) in [
            ("a]b", r"a\]b"),
            ("[中文]🙂", r"\[中文\]🙂"),
            (r"C:\文档", r"C:\文档"),
        ] {
            let mut source = original.to_owned();
            let selected = apply_markdown_command(
                &mut source,
                0..original.chars().count(),
                MarkdownCommand::Link,
            );
            let links = pulldown_cmark::Parser::new_ext(&source, crate::markdown::parser_options())
                .filter_map(|event| match event {
                    pulldown_cmark::Event::Start(pulldown_cmark::Tag::Link {
                        dest_url, ..
                    }) => Some(dest_url.into_string()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(links, ["https://"], "generated Markdown: {source:?}");
            assert_eq!(
                crate::wysiwyg::VisualProjection::from_markdown(&source).text(),
                original,
            );
            assert_eq!(
                &source[char_to_byte(&source, selected.start)..char_to_byte(&source, selected.end)],
                escaped,
            );
        }
    }

    #[test]
    fn link_command_keeps_existing_markdown_escapes_and_literal_code() {
        for original in [r"\*literal\*", r"\\*emphasis*", "`a[b]`", r"tail\"] {
            let expected = crate::wysiwyg::VisualProjection::from_markdown(original)
                .text()
                .to_owned();
            let mut source = original.to_owned();
            apply_markdown_command(
                &mut source,
                0..original.chars().count(),
                MarkdownCommand::Link,
            );
            assert_eq!(
                crate::wysiwyg::VisualProjection::from_markdown(&source).text(),
                expected,
                "generated Markdown: {source:?}",
            );
            assert!(
                pulldown_cmark::Parser::new_ext(&source, crate::markdown::parser_options()).any(
                    |event| matches!(
                        event,
                        pulldown_cmark::Event::Start(pulldown_cmark::Tag::Link { .. })
                    )
                ),
                "the selected Markdown must remain a valid link label: {source:?}",
            );
        }
    }

    #[test]
    fn code_block_removal_preserves_unicode_body_for_each_line_ending() {
        for newline in ["\n", "\r\n"] {
            for fence in ["```rust", "~~~text"] {
                for body in [
                    String::new(),
                    "中文🙂".to_owned(),
                    format!("中文🙂{newline}第二行"),
                ] {
                    let closer = &fence[..3];
                    let mut source = format!("{fence}{newline}{body}{newline}{closer}");
                    let start = fence.chars().count() + newline.len();
                    let selected = apply_markdown_command(
                        &mut source,
                        start..start + body.chars().count(),
                        MarkdownCommand::CodeBlock,
                    );
                    assert_eq!(source, body, "newline={newline:?} fence={fence}");
                    assert_eq!(selected, 0..body.chars().count());
                }
            }
        }
    }

    #[test]
    fn code_block_command_preserves_embedded_fences_and_can_be_toggled_off() {
        for original in ["first\n```\nlast", "中文🙂\n````\nend"] {
            let mut source = original.to_owned();
            let selected = apply_markdown_command(
                &mut source,
                0..original.chars().count(),
                MarkdownCommand::CodeBlock,
            );
            assert_eq!(crate::wysiwyg::fenced_code_content(&source), Some(original));
            assert_eq!(
                &source[char_to_byte(&source, selected.start)..char_to_byte(&source, selected.end)],
                original,
            );
            let unwrapped =
                apply_markdown_command(&mut source, selected, MarkdownCommand::CodeBlock);
            assert_eq!(source, original);
            assert_eq!(unwrapped, 0..original.chars().count());
        }
    }

    #[test]
    fn code_block_command_at_a_midline_caret_preserves_the_surrounding_prose() {
        let mut source = "before after".to_owned();
        let cursor = apply_markdown_command(&mut source, 7..7, MarkdownCommand::CodeBlock);
        let projected = crate::wysiwyg::VisualProjection::from_markdown(&source);
        assert!(projected.text().contains("before"), "source: {source:?}");
        assert!(projected.text().contains("after"), "source: {source:?}");
        let cursor_byte = char_to_byte(&source, cursor.end);
        assert!(
            pulldown_cmark::Parser::new_ext(&source, crate::markdown::parser_options())
                .into_offset_iter()
                .any(|(event, range)| matches!(
                    event,
                    pulldown_cmark::Event::Start(pulldown_cmark::Tag::CodeBlock(_))
                ) && range.contains(&cursor_byte)),
            "caret must be inside the inserted code block: {source:?} at {cursor:?}",
        );
    }

    #[test]
    fn code_block_command_preserves_a_unicode_line_selection_when_toggled() {
        let original = "前\n甲🙂\n后";
        let mut source = original.to_owned();
        let selected = apply_markdown_command(&mut source, 2..4, MarkdownCommand::CodeBlock);
        assert_eq!(
            &source[char_to_byte(&source, selected.start)..char_to_byte(&source, selected.end)],
            "甲🙂",
        );
        assert_eq!(
            apply_markdown_command(&mut source, selected, MarkdownCommand::CodeBlock),
            2..4,
        );
        assert_eq!(source, original);
    }

    #[test]
    fn emphasis_placeholders_do_not_bridge_code_or_peel_ambiguous_star_runs() {
        for newline in ["\n", "\r", "\r\n"] {
            let original = format!("`a{newline}{newline}b`");
            let at = 2 + newline.len();
            let mut text = original.clone();
            let next = apply_markdown_command(&mut text, at..at, MarkdownCommand::Italic);
            assert_eq!(text, original);
            assert_eq!(next, at..at);
        }
        for (source, caret, command) in [
            ("a****b", 3, MarkdownCommand::Italic),
            ("a********b", 5, MarkdownCommand::Bold),
        ] {
            let mut text = source.to_owned();
            let next = apply_markdown_command(&mut text, caret..caret, command);
            assert_eq!(text, source);
            assert_eq!(next, caret..caret);
        }
    }

    #[test]
    fn emphasis_keeps_repeated_layers_of_the_same_style_intact() {
        for (source, selection, command) in [
            ("****甲🙂****", 4..6, MarkdownCommand::Bold),
            (r"\****!****", 5..6, MarkdownCommand::Bold),
            (r"\******!******", 7..8, MarkdownCommand::Italic),
            ("*****a*b*****", 5..8, MarkdownCommand::Italic),
        ] {
            let original = source.to_owned();
            let mut text = original.clone();
            let next = apply_markdown_command(&mut text, selection.clone(), command);
            assert_eq!(text, original);
            assert_eq!(next, selection);
        }
    }

    #[test]
    fn emphasis_keeps_stars_that_the_parser_renders_as_text() {
        for (source, selection, command, html) in [
            (
                "甲*！*乙",
                2..3,
                MarkdownCommand::Italic,
                "甲*<em>！</em>*乙",
            ),
            (
                "a**?**b",
                3..4,
                MarkdownCommand::Bold,
                "a**<strong>?</strong>**b",
            ),
            ("a**?**b", 3..4, MarkdownCommand::Italic, "a**<em>?</em>**b"),
            (r"\*abc*", 2..5, MarkdownCommand::Italic, "*<em>abc</em>*"),
            ("a*[x*b", 2..4, MarkdownCommand::Italic, "a*<em>[x</em>*b"),
        ] {
            let mut text = source.to_owned();
            let next = apply_markdown_command(&mut text, selection.clone(), command);
            assert_eq!(
                crate::markdown::render_html_fragment(&text),
                format!("<p>{html}</p>\n"),
                "{source}"
            );
            let restored = apply_markdown_command(&mut text, next, command);
            assert_eq!(text, source);
            assert_eq!(restored, selection);
        }
    }

    #[test]
    fn emphasis_renders_symbols_next_to_unselected_text() {
        for (original, selection, selected_text, tail) in
            [("!a", 0..1, "!", "a"), ("甲🙂尾\n\n乙", 0..2, "甲🙂", "尾")]
        {
            for (command, tag) in [
                (MarkdownCommand::Bold, "strong"),
                (MarkdownCommand::Italic, "em"),
            ] {
                let mut source = original.to_owned();
                let next = apply_markdown_command(&mut source, selection.clone(), command);
                let html = crate::markdown::render_html_fragment(&source);
                assert!(
                    html.contains(&format!("<{tag}>{selected_text}</{tag}>{tail}")),
                    "{source:?} => {html}"
                );
                apply_markdown_command(&mut source, next, command);
                assert_eq!(source, original);
            }
        }
    }

    #[test]
    fn wraps_and_unwraps_unicode_selection() {
        let mut text = "你好 world".to_owned();
        let selection = apply_markdown_command(&mut text, 0..2, MarkdownCommand::Bold);
        assert_eq!(text, "**你好** world");
        assert_eq!(selection, 2..4);

        let selection = apply_markdown_command(&mut text, selection, MarkdownCommand::Bold);
        assert_eq!(text, "你好 world");
        assert_eq!(selection, 0..2);
    }

    #[test]
    fn emphasis_keeps_literal_code_at_carets_and_selections() {
        for (original, selection) in [
            ("```\n****\n```", 6..6),
            ("`****`", 3..3),
            ("~~~rust\r\n**中🙂**\r\n~~~", 11..13),
            ("> ````\n> ****\n> ````", 11..11),
            ("    ****", 6..6),
            ("甲🙂``**中🙂**``尾", 6..8),
            ("前`中🙂`后", 2..4),
            ("前`中🙂`后", 3..3),
            ("**`****`**", 5..5),
            ("```\n中", 5..5),
            ("    中", 4..5),
            ("- ~~~\n  ****\n  ~~~", 10..10),
            ("甲 `中🙂` 乙", 0..4),
            ("甲 `中🙂` 乙", 4..8),
        ] {
            for command in [MarkdownCommand::Bold, MarkdownCommand::Italic] {
                let mut text = original.to_owned();
                let next = apply_markdown_command(&mut text, selection.clone(), command);
                assert_eq!(
                    crate::markdown::render_html_fragment(&text),
                    crate::markdown::render_html_fragment(original),
                    "{command:?} {selection:?}: {original:?} -> {text:?}"
                );
                assert_eq!(text, original);
                assert_eq!(next, selection);
            }
        }
    }

    #[test]
    fn emphasis_keeps_prose_and_outer_code_span_toggles() {
        for (command, marker, tag) in [
            (MarkdownCommand::Bold, "**", "strong"),
            (MarkdownCommand::Italic, "*", "em"),
        ] {
            let original = "甲 `中🙂` 乙";
            let mut text = original.to_owned();
            let next = apply_markdown_command(&mut text, 2..6, command);
            assert_eq!(text, format!("甲 {marker}`中🙂`{marker} 乙"));
            assert!(
                crate::markdown::render_html_fragment(&text)
                    .contains(&format!("<{tag}><code>中🙂</code></{tag}>"))
            );
            assert_eq!(apply_markdown_command(&mut text, next, command), 2..6);
            assert_eq!(text, original);
            for (original, caret) in [
                (original, 2),
                (original, 6),
                ("    code\n正文", 9),
                ("```\ncode\n```\n正文", 13),
            ] {
                let mut text = original.to_owned();
                let next = apply_markdown_command(&mut text, caret..caret, command);
                assert_eq!(next.start, caret + marker.len());
                assert_eq!(
                    apply_markdown_command(&mut text, next, command),
                    caret..caret
                );
                assert_eq!(text, original);
            }
        }
    }

    #[test]
    fn single_line_strikethrough_preserves_fences_literal_runs_and_inline_objects() {
        for (original, selection) in [
            ("~~~~a~~~~", 2..7),
            ("~~~~中🙂~~~~", 2..8),
            ("x~~~~a~~~~", 3..8),
            ("~~~a~~~", 3..4),
            ("~~~~a~~~~\ncode\n~~~~", 2..7),
            ("~~~~\ncode\n~~~~", 2..2),
            ("~~~~\ncode\n~~~~", 12..12),
            ("~~~~\n~~a~~\n~~~~", 7..8),
            ("a~", 0..1),
            ("a~", 0..2),
            ("\\~~a~~", 3..4),
            ("<strong>b</strong>", 0..9),
            ("a <strong>b c</strong> d", 12..22),
            ("![b](url)", 0..1),
        ] {
            let mut text = original.to_owned();
            let next = apply_markdown_command(
                &mut text,
                selection.clone(),
                MarkdownCommand::Strikethrough,
            );
            assert_eq!(
                crate::markdown::render_html_fragment(&text),
                crate::markdown::render_html_fragment(original),
                "{original:?} -> {text:?}"
            );
            assert_eq!(text, original);
            assert_eq!(next, selection);
        }
    }

    #[test]
    fn single_line_strikethrough_keeps_cursor_edits_out_of_syntax() {
        for (original, cursor) in [
            ("", 0),
            ("正文", 0),
            ("前文\n下一段", 3),
            ("# 标题", 1),
            (r"\~~~~y", 3),
            (r"\*文字", 1),
            ("![b](url)", 1),
            ("[b](url)", 3),
            ("[b](url)", 5),
            ("<strong>b</strong>", 3),
            ("`code`", 2),
            ("```rust\ncode\n```", 1),
            ("```rust\ncode\n```", 9),
            ("x~y", 1),
            ("x~y", 2),
        ] {
            let mut text = original.to_owned();
            let next =
                apply_markdown_command(&mut text, cursor..cursor, MarkdownCommand::Strikethrough);
            assert_eq!(text, original, "{original:?} at {cursor}");
            assert_eq!(next, cursor..cursor);
        }
    }

    #[test]
    fn single_line_strikethrough_handles_complete_wrappers_and_cursor_placeholders() {
        for (original, selection, expected, next) in [
            ("~~a~~", 0..5, "a", 0..1),
            ("~~中🙂~~", 0..6, "中🙂", 0..2),
            ("~~*a*~~", 0..7, "*a*", 0..3),
            ("\\~~~a~~", 4..5, "\\~a", 2..3),
            ("<strong>b</strong>", 0..18, "~~<strong>b</strong>~~", 2..20),
            ("正文", 1..1, "正~~~~文", 3..3),
            ("正文🙂", 3..3, "正文🙂~~~~", 5..5),
            ("hello ", 6..6, "hello ~~~~", 8..8),
            ("正文 \n后文", 3..3, "正文 ~~~~\n后文", 5..5),
            ("[正文](url)", 2..2, "[正~~~~文](url)", 4..4),
            ("<em>正文</em>", 5..5, "<em>正~~~~文</em>", 7..7),
            ("a~~~~bcd", 7..7, "a~~~~bc~~~~d", 9..9),
        ] {
            let mut text = original.to_owned();
            let actual =
                apply_markdown_command(&mut text, selection, MarkdownCommand::Strikethrough);
            assert_eq!(text, expected);
            assert_eq!(actual, next);
            apply_markdown_command(&mut text, actual, MarkdownCommand::Strikethrough);
            assert_eq!(text, original);
        }
    }

    #[test]
    fn single_line_strikethrough_rejects_an_opening_tilde_collision() {
        for original in ["~a", "~中🙂", "   ~中🙂", "- ~中🙂", "> ~中🙂", "# ~中🙂"]
        {
            let tilde = original
                .chars()
                .position(|character| character == '~')
                .unwrap();
            for start in [tilde, tilde + 1] {
                let selection = start..original.chars().count();
                let mut source = original.to_owned();
                let next = apply_markdown_command(
                    &mut source,
                    selection.clone(),
                    MarkdownCommand::Strikethrough,
                );
                assert_eq!(
                    source, original,
                    "a delimiter collision must not create code or literal markers"
                );
                assert_eq!(next, selection);
            }
        }
    }

    #[test]
    fn single_line_strikethrough_keeps_heading_list_and_quote_toggles() {
        for (original, selection, expected) in [
            ("中文🙂", 0..3, "~~中文🙂~~"),
            ("# 中文🙂", 2..5, "# ~~中文🙂~~"),
            ("- 中文🙂", 2..5, "- ~~中文🙂~~"),
            ("> 中文🙂", 2..5, "> ~~中文🙂~~"),
            ("前~中🙂后", 0..5, "~~前~中🙂后~~"),
        ] {
            let mut source = original.to_owned();
            let next = apply_markdown_command(
                &mut source,
                selection.clone(),
                MarkdownCommand::Strikethrough,
            );
            assert_eq!(source, expected);
            let html = crate::markdown::render_html_fragment(&source);
            assert_eq!(html.matches("<del>").count(), 1, "{html}");
            assert_eq!(
                apply_markdown_command(&mut source, next, MarkdownCommand::Strikethrough),
                selection
            );
            assert_eq!(source, original);
        }
    }

    #[test]
    fn multiline_strikethrough_never_turns_a_literal_tilde_into_a_code_fence() {
        for newline in ["\n", "\r", "\r\n"] {
            for (initial, start) in [
                (format!("~a{newline}b"), 0),
                (
                    format!("前{newline}~中🙂{newline}后"),
                    1 + newline.chars().count(),
                ),
                (format!("前~a{newline}b"), 1),
            ] {
                let mut source = initial.clone();
                let selected = start..initial.chars().count();
                let next =
                    apply_markdown_command(&mut source, selected, MarkdownCommand::Strikethrough);
                assert_eq!(
                    source, initial,
                    "an unsafe delimiter must leave the paragraph intact"
                );
                assert!(
                    !pulldown_cmark::Parser::new_ext(&source, crate::markdown::parser_options())
                        .any(|event| matches!(
                            event,
                            pulldown_cmark::Event::Start(pulldown_cmark::Tag::CodeBlock(_))
                        )),
                    "strikethrough changed a paragraph into code: {source:?}",
                );
                apply_markdown_command(&mut source, next, MarkdownCommand::Strikethrough);
                assert_eq!(source, initial);
            }
        }
    }

    #[test]
    fn emphasis_formats_soft_line_breaks_and_interior_literal_tildes() {
        for (command, marker, tag) in [
            (MarkdownCommand::Bold, "**", "strong"),
            (MarkdownCommand::Italic, "*", "em"),
            (MarkdownCommand::Strikethrough, "~~", "del"),
        ] {
            for newline in ["\n", "\r", "\r\n"] {
                for body in [format!("中🙂{newline}文"), format!("前~a{newline}b~后")] {
                    let mut source = body.clone();
                    let selected =
                        apply_markdown_command(&mut source, 0..body.chars().count(), command);
                    assert_eq!(source, format!("{marker}{body}{marker}"));
                    let html = crate::markdown::render_html_fragment(&source);
                    assert_eq!(html.matches(&format!("<{tag}>")).count(), 1, "{html}");
                    assert_eq!(
                        apply_markdown_command(&mut source, selected, command),
                        0..body.chars().count(),
                    );
                    assert_eq!(source, body);
                }
            }
        }
    }

    #[test]
    fn emphasis_commands_format_each_selected_paragraph_and_toggle_back() {
        for (command, marker, tag) in [
            (MarkdownCommand::Bold, "**", "strong"),
            (MarkdownCommand::Italic, "*", "em"),
            (MarkdownCommand::Strikethrough, "~~", "del"),
        ] {
            for (source, selection, expected) in [
                (
                    "中🙂\n\n文",
                    0..5,
                    format!("{marker}中🙂{marker}\n\n{marker}文{marker}"),
                ),
                (
                    "甲乙\n\n丙丁",
                    1..5,
                    format!("甲{marker}乙{marker}\n\n{marker}丙{marker}丁"),
                ),
                (
                    "> 中文\n>\n> 后文",
                    0..12,
                    format!("> {marker}中文{marker}\n>\n> {marker}后文{marker}"),
                ),
                (
                    "- 中文\n\n- 后文",
                    0..10,
                    format!("- {marker}中文{marker}\n\n- {marker}后文{marker}"),
                ),
                (
                    "`中文`\n\n后文",
                    0..8,
                    format!("{marker}`中文`{marker}\n\n{marker}后文{marker}"),
                ),
            ] {
                let mut text = source.to_owned();
                let next = apply_markdown_command(&mut text, selection, command);
                assert_eq!(text, expected, "{command:?} source={source:?}");
                let html = crate::markdown::render_html_fragment(&text);
                assert_eq!(html.matches(&format!("<{tag}>")).count(), 2, "{html}");
                apply_markdown_command(&mut text, next, command);
                assert_eq!(text, source, "toggle {command:?}");
            }
        }
    }

    #[test]
    fn italic_on_bold_text_keeps_both_formats_and_toggles_back() {
        let mut text = "**中文🙂**".to_owned();
        let next = apply_markdown_command(&mut text, 2..5, MarkdownCommand::Italic);
        let html = crate::markdown::render_html_fragment(&text);
        assert!(html.contains("<strong>") && html.contains("<em>"), "{html}");
        apply_markdown_command(&mut text, next, MarkdownCommand::Italic);
        assert_eq!(text, "**中文🙂**");
    }

    #[test]
    fn strikethrough_around_multiline_emphasis_toggles_back() {
        // The adjacent 'a' makes the original opening '*' literal. Adding
        // strike markers would promote it to unrequested emphasis (#39).
        let original = "a*=\na*";
        let mut source = original.to_owned();
        let selected = apply_markdown_command(&mut source, 1..6, MarkdownCommand::Strikethrough);
        assert_eq!(
            crate::markdown::render_html_fragment(original),
            "<p>a*=\na*</p>\n"
        );
        assert_eq!(source, original);
        assert_eq!(selected, 1..6);
        apply_markdown_command(&mut source, selected, MarkdownCommand::Strikethrough);
        assert_eq!(source, original);

        // A whitespace boundary recognizes the original emphasis. Keep both
        // styles rendered and preserve the old format on the second toggle.
        let original = "a *=\na*";
        let mut source = original.to_owned();
        let selected = apply_markdown_command(&mut source, 2..7, MarkdownCommand::Strikethrough);
        assert_eq!(source, "a *~~=\na~~*");
        assert_eq!(selected, 5..8);
        assert!(crate::markdown::render_html_fragment(&source).contains("<em><del>"));
        apply_markdown_command(&mut source, selected, MarkdownCommand::Strikethrough);
        assert_eq!(source, original);
    }

    #[test]
    fn italic_partial_multiline_wrapper_preserves_nested_markers() {
        let original = "*a\n*a**";
        let mut source = original.to_owned();
        let selected = apply_markdown_command(&mut source, 0..5, MarkdownCommand::Italic);
        assert_eq!(source, original);
        apply_markdown_command(&mut source, selected, MarkdownCommand::Italic);
        assert_eq!(source, original);
    }

    #[test]
    fn multi_paragraph_emphasis_preserves_nested_formatting_on_toggle() {
        for source in [
            "a\n\n*b*",
            "*a*\n\nb",
            "a\n\n*b*\n\nc",
            "a\n\n**b**",
            "**a**\n\nb",
            "a\n\n~~b~~",
            "`a`\n\nb",
            "a\n\n`b`",
            "`a\nb`\r\rc",
            "a\r\rb",
            "a\r\n\r\nb",
            "<i>a</i>\n\nb",
            "$a$\n\nb",
            "a\\\n\nb",
            "[a](b)\n\nc",
            "a\n\n**",
            "**# a**\n\nb",
            "- a\n\n- b",
            "a\n\n**b",
        ] {
            for command in [
                MarkdownCommand::Bold,
                MarkdownCommand::Italic,
                MarkdownCommand::Strikethrough,
            ] {
                for start in 0..=source.chars().count() {
                    for end in start..=source.chars().count() {
                        let mut text = source.to_owned();
                        let next = apply_markdown_command(&mut text, start..end, command);
                        apply_markdown_command(&mut text, next, command);
                        assert_eq!(
                            text, source,
                            "{source:?} {command:?} selection={start}..{end}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn emphasis_commands_keep_selection_whitespace_outside_rendered_markers() {
        for (command, marker, tag) in [
            (MarkdownCommand::Bold, "**", "strong"),
            (MarkdownCommand::Italic, "*", "em"),
            (MarkdownCommand::Strikethrough, "~~", "del"),
        ] {
            for (original, selection, expected, body_start, body) in [
                (
                    "hello world",
                    5..11,
                    format!("hello {marker}world{marker}"),
                    6,
                    "world",
                ),
                (
                    "hello world ",
                    6..12,
                    format!("hello {marker}world{marker} "),
                    6,
                    "world",
                ),
                (
                    "前　中🙂 后",
                    1..5,
                    format!("前　{marker}中🙂{marker} 后"),
                    2,
                    "中🙂",
                ),
            ] {
                let mut source = original.to_owned();
                let selected = apply_markdown_command(&mut source, selection, command);
                let html = crate::markdown::render_html_fragment(&source);
                assert!(
                    html.contains(&format!("<{tag}>{body}</{tag}>")),
                    "{command:?} must render the selected text: {source:?} => {html:?}",
                );
                assert_eq!(source, expected);
                assert_eq!(
                    selected,
                    body_start + marker.len()..body_start + marker.len() + body.chars().count(),
                );
                let restored = apply_markdown_command(&mut source, selected, command);
                assert_eq!(source, original);
                assert_eq!(restored, body_start..body_start + body.chars().count());
            }
        }
    }

    #[test]
    fn emphasis_commands_leave_whitespace_only_selections_unchanged() {
        for command in [
            MarkdownCommand::Bold,
            MarkdownCommand::Italic,
            MarkdownCommand::Strikethrough,
        ] {
            let mut source = "前　 \t后".to_owned();
            assert_eq!(apply_markdown_command(&mut source, 1..4, command), 1..4);
            assert_eq!(source, "前　 \t后");

            let mut source = "前后".to_owned();
            let cursor = apply_markdown_command(&mut source, 1..1, command);
            assert!(cursor.is_empty());
            assert_eq!(apply_markdown_command(&mut source, cursor, command), 1..1);
            assert_eq!(source, "前后");
        }
    }

    #[test]
    fn toggles_heading_without_stacking_prefixes() {
        let mut text = "## title\nbody".to_owned();
        let selection = apply_markdown_command(&mut text, 0..0, MarkdownCommand::Heading(3));
        assert_eq!(text, "### title\nbody");
        assert_eq!(selection, 1..1);
        let selection = apply_markdown_command(&mut text, selection, MarkdownCommand::Heading(3));
        assert_eq!(text, "title\nbody");
        assert_eq!(selection, 0..0);
    }

    #[test]
    fn creates_and_removes_ordered_lists() {
        let mut text = "one\ntwo".to_owned();
        let selected = apply_markdown_command(&mut text, 0..7, MarkdownCommand::OrderedList);
        assert_eq!(text, "1. one\n2. two");
        apply_markdown_command(&mut text, selected, MarkdownCommand::OrderedList);
        assert_eq!(text, "one\ntwo");
    }

    #[test]
    fn search_wraps_and_handles_chinese() {
        let text = "Alpha 中文 alpha";
        assert_eq!(find_next(text, "中文", 0, false), Some(6..8));
        assert_eq!(find_next(text, "alpha", 6, false), Some(9..14));
        assert_eq!(find_next(text, "Alpha", 14, true), Some(0..5));
    }

    #[test]
    fn previous_search_wraps_and_preserves_forward_match_boundaries() {
        let text = "🙂aaa甲aa";
        for case in [false, true] {
            let query = if case { "aa" } else { "Aa" };
            for before in [0, 1, 2, 7, usize::MAX] {
                assert_eq!(find_previous(text, query, before, case), Some(5..7));
            }
            for before in 3..=6 {
                assert_eq!(find_previous(text, query, before, case), Some(1..3));
            }
            assert_eq!(find_next(text, query, usize::MAX, case), Some(1..3));
            assert_eq!(find_next(text, query, 3, case), Some(5..7));
            assert_eq!(find_previous(text, "🙂", 0, case), Some(0..1));
            assert_eq!(find_previous(text, "空", 2, case), None);
            assert_eq!(find_previous(text, "", 2, case), None);
            assert_eq!(find_next(text, "", 2, case), None);
        }
    }

    #[test]
    fn mixed_utf8_matches_never_split_characters_or_match_insertions() {
        let mut text = "é🙂Aa中é🙂aA中尾".to_owned();
        assert_eq!(find_next(&text, "🙂aa中", 3, false), Some(6..10));
        assert_eq!(find_previous(&text, "É", 0, false), None);
        assert_eq!(replace_all(&mut text, "🙂aa中", "🙂aa中!", false), 2);
        assert_eq!(text, "é🙂aa中!é🙂aa中!尾");
        assert_eq!(replace_all(&mut text, "", "*", true), 0);
        assert_eq!(text, "é🙂aa中!é🙂aa中!尾");
    }

    #[test]
    fn short_folded_matches_and_replacements_follow_literal_utf8_boundaries() {
        for query in [
            "A", "aa", "bAa", "aBa", "aaB", "A.", "ToDo", "新X", "k🙂", "🙂.Ab", "A中文", "éCé",
        ] {
            for padding in 0..=24 {
                let hit = query.to_ascii_lowercase();
                let input = format!(
                    "{}🙂{hit}{query}甲ÉcÉ。{}!{hit}尾",
                    "aA".repeat(padding),
                    "B".repeat(padding)
                );
                // ASCII folding preserves each UTF-8 byte offset.
                let lower = input.to_ascii_lowercase();
                let expected: Vec<_> = lower
                    .match_indices(&hit)
                    .map(|(i, s)| i..i + s.len())
                    .collect();
                let actual: Vec<_> = byte_matches(&input, query, false).collect();
                assert_eq!(actual, expected, "{query:?} with {padding} pairs");
                let mut output = input.clone();
                assert_eq!(
                    replace_all(&mut output, query, "文🙂", false),
                    expected.len()
                );
                let mut reference = input.clone();
                for range in expected.into_iter().rev() {
                    reference.replace_range(range, "文🙂");
                }
                assert_eq!(output, reference);
            }
        }
    }

    #[test]
    fn long_ascii_folded_search_matches_across_every_utf8_window_boundary() {
        let query = "Ab中cD🙂ef";
        for split in 0..=query.len() {
            let start = 32 * 1024 - split;
            let prefix = "x".repeat(start);
            let mut source = format!("{prefix}aB中Cd🙂EF{query}aB中Cd🙂E");
            let width = query.chars().count();
            assert_eq!(
                find_next(&source, query, 0, false),
                Some(start..start + width)
            );
            assert_eq!(
                find_next(&source, query, 0, true),
                Some(start + width..start + width * 2)
            );
            assert_eq!(
                find_previous(&source, query, 0, false),
                Some(start + width..start + width * 2)
            );
            assert_eq!(
                find_previous(&source, query, start + width, false),
                Some(start..start + width)
            );
            let replacement = "更长的文字🙂🙂";
            assert_eq!(replace_all(&mut source, query, replacement, false), 2);
            assert_eq!(
                source,
                format!("{prefix}{replacement}{replacement}aB中Cd🙂E")
            );
        }
    }

    #[test]
    fn repeated_long_prefixes_and_queries_larger_than_the_window_keep_nonoverlap() {
        for length in [8, 257, 16_385, 40_000] {
            let query = "a".repeat(length);
            let mut text = "A".repeat(3 * length - 1);
            let mut ranges = byte_matches(&text, &query, false);
            assert_eq!(ranges.next(), Some(0..length));
            assert_eq!(ranges.next(), Some(length..2 * length));
            assert_eq!(ranges.next(), None);
            assert_eq!(ranges.next(), None);
            drop(ranges);
            assert!(find_next(&text, &format!("{query}X"), 3, false).is_none());
            assert_eq!(replace_all(&mut text, &query, "文", false), 2);
            assert_eq!(text, format!("文文{}", "A".repeat(length - 1)));
        }
    }

    #[test]
    fn replacement_endpoints_follow_adjacent_growth_and_deletion_for_every_selection() {
        let text = "🙂aAaA界aA";
        for (replacement, expected, left, right) in [
            (
                "猫🍀x",
                "🙂猫🍀x猫🍀x界猫🍀x",
                [0, 1, 1, 4, 4, 7, 8, 8, 11],
                [0, 1, 4, 4, 7, 7, 8, 11, 11],
            ),
            (
                "",
                "🙂界",
                [0, 1, 1, 1, 1, 1, 2, 2, 2],
                [0, 1, 1, 1, 1, 1, 2, 2, 2],
            ),
        ] {
            for start in 0..=8 {
                for end in start..=8 {
                    let mut span = start..end;
                    let result =
                        prepare_replace_all(text, "aa", replacement, false, 100, Some(&mut span));
                    assert_eq!(result.unwrap(), Some((expected.to_owned(), 3)));
                    let first = if start == end {
                        right[start]
                    } else {
                        left[start]
                    };
                    assert_eq!(span, first..right[end], "{start}..{end} / {replacement:?}");
                }
            }
        }
    }

    #[test]
    fn replacement_preserves_exact_occurrences_and_leaves_endpoints_alone_on_failure() {
        let mut span = 3..3;
        let result = prepare_replace_all("Abab", "ab", "ab", false, 4, Some(&mut span));
        assert_eq!(result.unwrap(), Some(("abab".to_owned(), 2)));
        assert_eq!(span, 3..3);
        let result = prepare_replace_all("Abab", "ab", "中文", false, 4, Some(&mut span));
        assert!(result.is_err());
        assert_eq!(span, 3..3);
    }

    #[test]
    fn replacement_budget_includes_retained_utf8_and_allows_exact_fit_or_shrinking() {
        let text = "🙂aA";
        assert_eq!(
            prepare_replace_all(text, "a", "中", false, 10, None).unwrap(),
            Some(("🙂中中".to_owned(), 2))
        );
        assert!(prepare_replace_all(text, "a", "中", false, 9, None).is_err());
        assert_eq!(
            prepare_replace_all(text, "a", "", false, 4, None).unwrap(),
            Some(("🙂".to_owned(), 2))
        );
        assert_eq!(
            prepare_replace_all(text, "", "x", true, 0, None).unwrap(),
            None
        );
    }

    #[test]
    fn replaces_all_without_invalidating_later_ranges() {
        let mut text = "one ONE 中文 one".to_owned();
        let count = replace_all(&mut text, "one", "two", false);
        assert_eq!(count, 3);
        assert_eq!(text, "two two 中文 two");
    }

    #[test]
    fn maps_one_based_lines_to_unicode_character_offsets() {
        let text = "一行\nsecond\n第三行";
        assert_eq!(char_index_for_line(text, 1), 0);
        assert_eq!(char_index_for_line(text, 2), 3);
        assert_eq!(char_index_for_line(text, 3), 10);
        assert_eq!(char_index_for_line(text, 99), text.chars().count());
    }

    #[test]
    fn continues_lists_quotes_ordering_and_tasks() {
        for (before, cursor, expected, next) in [
            ("- item\n", 7, "- item\n- ", 9),
            ("3. item\n", 8, "3. item\n4. ", 11),
            ("> quote\n", 8, "> quote\n> ", 10),
            ("- [x] done\n", 11, "- [x] done\n- [ ] ", 17),
            ("- [X] done\n", 11, "- [X] done\n- [ ] ", 17),
            ("  - 中文\n", 7, "  - 中文\n  - ", 11),
        ] {
            let mut text = before.to_owned();
            assert_eq!(continue_markdown_line(&mut text, cursor), Some(next..next));
            assert_eq!(text, expected);
        }
    }

    #[test]
    fn replaces_code_editor_auto_indent_when_continuing_markdown() {
        for (before, expected) in [
            ("  - item\n  ", "  - item\n  - "),
            ("  9) item\n  ", "  9) item\n  10) "),
            ("  > quote\n  ", "  > quote\n  > "),
        ] {
            let mut text = before.to_owned();
            let cursor = text.chars().count();
            let selection = continue_markdown_line(&mut text, cursor).unwrap();
            assert_eq!(text, expected, "source: {before:?}");
            assert_eq!(selection.end, expected.chars().count());
        }
    }

    #[test]
    fn exits_an_empty_list_item() {
        let mut text = "- item\n- \n".to_owned();
        assert_eq!(continue_markdown_line(&mut text, 10), Some(8..8));
        assert_eq!(text, "- item\n\n");

        let mut nested = "  - item\n  - \n  ".to_owned();
        let cursor = nested.chars().count();
        assert_eq!(continue_markdown_line(&mut nested, cursor), Some(10..10));
        assert_eq!(nested, "  - item\n\n");
    }

    #[test]
    fn indents_and_outdents_selected_unicode_lines() {
        let mut text = "一\n二".to_owned();
        let selected = indent_selected_lines(&mut text, 0..3, false);
        assert_eq!(text, "    一\n    二");
        indent_selected_lines(&mut text, selected, true);
        assert_eq!(text, "一\n二");
    }

    #[test]
    fn indentation_and_line_formats_preserve_a_collapsed_cursor() {
        let mut text = "alpha".to_owned();
        let selection = indent_selected_lines(&mut text, 5..5, false);
        assert_eq!(text, "    alpha");
        assert_eq!(selection, 9..9);

        let selection = apply_markdown_command(&mut text, selection, MarkdownCommand::BulletList);
        assert_eq!(text, "-     alpha");
        assert_eq!(selection, 11..11);

        let mut text = "    alpha".to_owned();
        let selection = indent_selected_lines(&mut text, 9..9, true);
        assert_eq!(text, "alpha");
        assert_eq!(selection, 5..5);
    }

    #[test]
    fn toggles_parenthesized_ordered_lists_without_stacking_markers() {
        let mut text = "1) one\n2) two".to_owned();
        let end = text.chars().count();
        let selection = apply_markdown_command(&mut text, 0..end, MarkdownCommand::OrderedList);
        assert_eq!(text, "one\ntwo");
        apply_markdown_command(&mut text, selection, MarkdownCommand::OrderedList);
        assert_eq!(text, "1. one\n2. two");
    }

    #[test]
    fn smart_paste_wraps_selected_text_as_a_link() {
        let mut text = "Open documentation now".to_owned();
        let cursor = paste_url_as_markdown_link(&mut text, 5..18, "https://example.com").unwrap();
        assert_eq!(text, "Open [documentation](https://example.com) now");
        assert_eq!(cursor, 41..41);
        assert!(paste_url_as_markdown_link(&mut text, 0..0, "not a url").is_none());
    }

    #[test]
    fn smart_paste_escapes_labels_and_ambiguous_destinations() {
        let mut text = "a]b".to_owned();
        let cursor =
            paste_url_as_markdown_link(&mut text, 0..3, "https://example.com/a_(b)").unwrap();
        assert_eq!(text, "[a\\]b](https://example.com/a_%28b%29)");
        assert_eq!(cursor, text.chars().count()..text.chars().count());

        let mut encoded = "label".to_owned();
        paste_url_as_markdown_link(&mut encoded, 0..5, "https://example.com/a%20b").unwrap();
        assert_eq!(encoded, "[label](https://example.com/a%20b)");

        let mut resource = String::new();
        insert_resource_link(&mut resource, 0..0, "a]b", "assets/a (1).png", true);
        assert_eq!(resource, "![a\\]b](assets/a%20%281%29.png)");
    }

    #[test]
    fn smart_pairs_wrap_selections_and_skip_existing_closers() {
        let mut text = "中文".to_owned();
        assert_eq!(apply_smart_pair(&mut text, 0..2, "("), Some(1..3));
        assert_eq!(text, "(中文)");

        let mut text = "call()".to_owned();
        assert_eq!(apply_smart_pair(&mut text, 5..5, ")"), Some(6..6));
        assert_eq!(text, "call()");

        let mut text = String::new();
        assert_eq!(apply_smart_pair(&mut text, 0..0, "`"), None);
        assert!(text.is_empty());
    }
}
