use crate::editing::{char_to_byte, line_break_before};

use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, LinkType, Parser, Tag, TagEnd};

use crate::markdown::parser_options;

mod tables;
pub(crate) use tables::{ProjectedCell, ProjectedTable};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VisualStyle {
    pub heading: u8,
    pub strong: bool,
    pub emphasis: bool,
    pub strikethrough: bool,
    pub code: bool,
    pub link: bool,
    pub marker: bool,
    pub quote: bool,
    pub footnote: bool,
    pub table: bool,
    pub table_header: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisualRun {
    pub range: Range<usize>,
    pub style: VisualStyle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisualProjection {
    references: std::sync::Arc<crate::markdown::ReferenceDefinitions>,
    text: String,
    source_left_boundaries: Vec<usize>,
    source_boundaries: Vec<usize>,
    runs: Vec<VisualRun>,
    atomic_ranges: Vec<AtomicVisualRange>,
    inline_wrappers: Vec<InlineWrapper>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AtomicVisualRange {
    visual: Range<usize>,
    source: Range<usize>,
    kind: AtomicVisualKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AtomicVisualKind {
    Generic,
    ContainerMarker,
    InlineCodeBody,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct InlineWrapper {
    visual: Range<usize>,
    source: Range<usize>,
    content: Range<usize>,
    implicit_reference: bool,
}

struct RetainedDelimiter {
    bytes: Range<usize>,
    closing: bool,
    flanking: bool,
}

struct PendingInlineWrapper {
    visual_start: usize,
    source_start: usize,
    content: Option<Range<usize>>,
    implicit_reference: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisualSourceEdit {
    pub source: String,
    pub selection: Range<usize>,
}

#[derive(Clone, Copy, Debug, Default)]
struct FormatState {
    heading: u8,
    strong: usize,
    emphasis: usize,
    strikethrough: usize,
    code: usize,
    link: usize,
    quote: usize,
    table: usize,
    table_header: usize,
}

impl FormatState {
    fn visual(self) -> VisualStyle {
        VisualStyle {
            heading: self.heading,
            strong: self.strong > 0,
            emphasis: self.emphasis > 0,
            strikethrough: self.strikethrough > 0,
            code: self.code > 0,
            link: self.link > 0,
            marker: false,
            quote: self.quote > 0,
            footnote: false,
            table: self.table > 0,
            table_header: self.table_header > 0,
        }
    }
}

impl VisualProjection {
    pub fn from_markdown(source: &str) -> Self {
        Self::from_markdown_with_selection(source, None)
    }

    pub fn from_markdown_with_selection(
        source: &str,
        source_selection: Option<Range<usize>>,
    ) -> Self {
        Self::from_markdown_with_context(source, source_selection, Default::default())
    }

    pub(crate) fn from_markdown_with_context(
        source: &str,
        source_selection: Option<Range<usize>>,
        references: std::sync::Arc<crate::markdown::ReferenceDefinitions>,
    ) -> Self {
        Self::project(source, source_selection, references, None)
    }

    fn project(
        source: &str,
        source_selection: Option<Range<usize>>,
        references: std::sync::Arc<crate::markdown::ReferenceDefinitions>,
        mut table: Option<&mut tables::TableCapture>,
    ) -> Self {
        let mut builder = ProjectionBuilder::new();
        let mut format = FormatState::default();
        let mut table_cell_start = None;
        let mut block_depth = 0usize;
        let mut trailing_container_block = false;
        let mut trailing_fenced_code_block = false;
        let mut revealed_inline_depth = None::<usize>;
        let source_selection = source_selection.map(|selection| {
            let selection = clamp_range(selection, source.chars().count());
            char_to_byte(source, selection.start)..char_to_byte(source, selection.end)
        });
        let collapsed_source_cursor = source_selection
            .as_ref()
            .filter(|selection| selection.is_empty())
            .map(|selection| selection.start);
        let mut cursor_in_literal_syntax = false;
        let standalone_footnotes = standalone_footnote_references(source, &references);
        let mut last_event_end = 0;

        let mut events = crate::inline_format::events(
            source,
            crate::markdown::events_with_references(source, &references),
        )
        .peekable();
        while let Some((event, range)) = events.next() {
            last_event_end = last_event_end.max(range.end);
            if collapsed_source_cursor.is_some_and(|cursor| range.contains(&cursor))
                && matches!(
                    &event,
                    Event::Start(Tag::CodeBlock(_) | Tag::Link { .. } | Tag::Image { .. })
                        | Event::Code(_)
                        | Event::Html(_)
                        | Event::InlineHtml(_)
                )
            {
                cursor_in_literal_syntax = true;
            }
            if let Some(depth) = revealed_inline_depth.as_mut() {
                match &event {
                    Event::Start(_) => *depth += 1,
                    Event::End(_) if *depth == 1 => revealed_inline_depth = None,
                    Event::End(_) => *depth -= 1,
                    _ => {}
                }
                continue;
            }
            match event {
                Event::Start(tag) => {
                    if block_depth == 0 && matches!(&tag, Tag::List(_) | Tag::BlockQuote(_)) {
                        // A loose block separator is represented by the surrounding block
                        // spacing. Do not let the first nested item mistake that separator for
                        // an editable blank line inside the container.
                        builder.set_current_boundary(range.start);
                    }
                    builder.append_source_line_breaks_until(source, range.start, format.visual());
                    if matches!(
                        &tag,
                        Tag::Emphasis
                            | Tag::Strong
                            | Tag::Strikethrough
                            | Tag::Link { .. }
                            | Tag::Image { .. }
                    ) && builder.inline_wrapper_stack.last().is_none_or(|wrapper| {
                        wrapper.visual_start < builder.char_count()
                            || source[wrapper.source_start..range.start].contains(['\r', '\n'])
                    }) {
                        // Leading indentation belongs to the enclosing state.
                        // A parent at this visual position already checked the
                        // same source line. Hidden HTML can cross a source line
                        // without advancing the visual position, so check again.
                        builder.append_container_prefix(source, range.start, format);
                    }
                    let autolink = matches!(&tag, Tag::Link { .. })
                        && source[range.clone()].starts_with('<')
                        && source[range.clone()].ends_with('>');
                    let implicit_reference = matches!(
                        &tag,
                        Tag::Link {
                            link_type: LinkType::Collapsed
                                | LinkType::CollapsedUnknown
                                | LinkType::Shortcut
                                | LinkType::ShortcutUnknown,
                            ..
                        }
                    );
                    if matches!(&tag, Tag::Link { .. } | Tag::Image { .. })
                        && !autolink
                        && !implicit_reference
                        // A wider visual selection may start in the label
                        // and end in neighboring prose. Revealing the URL
                        // mid-selection would turn its delimiters into plain
                        // replacement text and leave an unclosed link.
                        && source_selection.as_ref().is_some_and(|selection| {
                            range.start <= selection.start && selection.end <= range.end
                                && selection_reveals_hidden_source(selection, &range)
                        })
                    {
                        let mut style = format.visual();
                        style.link = true;
                        style.marker = true;
                        builder.append_mapped(source, &source[range.clone()], range, style);
                        revealed_inline_depth = Some(1);
                        continue;
                    }
                    if block_depth == 0 {
                        trailing_container_block =
                            matches!(&tag, Tag::List(_) | Tag::BlockQuote(_));
                        trailing_fenced_code_block =
                            matches!(&tag, Tag::CodeBlock(CodeBlockKind::Fenced(_)));
                    }
                    block_depth += 1;
                    match tag {
                        Tag::Heading { level, .. } => format.heading = level as u8,
                        Tag::BlockQuote(_) => format.quote += 1,
                        Tag::CodeBlock(CodeBlockKind::Fenced(_)) => {
                            format.code += 1;
                            builder.set_current_boundary(fenced_code_content_start(
                                source,
                                range.start,
                            ));
                        }
                        Tag::CodeBlock(_) | Tag::HtmlBlock => format.code += 1,
                        Tag::Item => {
                            // A same-line parent item may already own part of
                            // this physical line. Capture the consumed prefix
                            // before adding the child's virtual line break.
                            let mapped_until = builder
                                .source_left_boundaries
                                .last()
                                .copied()
                                .unwrap_or_default();
                            builder.ensure_line_break(range.start, format.visual());
                            // The parser may leave tabs after a list marker for an
                            // indented code block. Those tabs belong to the next
                            // event and must not be mapped into the marker too.
                            let content_start = events.peek().and_then(|(next, next_range)| {
                                (!matches!(next, Event::End(_)) && next_range.start > range.start)
                                    .then_some(next_range.start)
                            });
                            if let Some((prefix_range, prefix)) =
                                item_prefix(source, range.start, mapped_until, content_start)
                            {
                                builder.append_container_marker(
                                    source,
                                    &prefix,
                                    prefix_range,
                                    format.visual(),
                                );
                            }
                        }
                        Tag::Table(columns) => {
                            format.table += 1;
                            if block_depth == 1
                                && let Some(table) = table.as_deref_mut()
                                && source[..range.start].trim().is_empty()
                                && source[range.end..].trim().is_empty()
                            {
                                table.columns = columns.into_iter().map(Into::into).collect();
                            }
                        }
                        Tag::TableHead => {
                            table_cell_start = None;
                            format.table_header += 1;
                        }
                        Tag::TableRow => table_cell_start = None,
                        Tag::TableCell => {
                            if let Some(start) = table_cell_start {
                                let edge = builder.char_count();
                                let previous = builder.source_boundaries[edge];
                                if let Some(separator) = table_separator_range(source, range.start)
                                    .filter(|separator| separator.start >= previous)
                                {
                                    let pipe = separator.start;
                                    builder.append_marker(
                                        source,
                                        "  │  ",
                                        separator,
                                        marker_style(format),
                                    );
                                    // Keep the caret after the visible value and any
                                    // inline closers, before the hidden padding. Empty
                                    // cells retain their insertion point between pipes.
                                    if edge > start {
                                        let gap = &source[previous..pipe];
                                        builder.source_boundaries[edge] =
                                            previous + gap.trim_end_matches([' ', '\t']).len();
                                    }
                                } else {
                                    builder.append_virtual(
                                        "  │  ",
                                        range.start,
                                        marker_style(format),
                                    );
                                }
                            }
                            if let Some(table) = table.as_deref_mut() {
                                table.start_cell(range, &builder);
                            }
                            table_cell_start = Some(builder.char_count());
                        }
                        Tag::Emphasis => {
                            builder.begin_inline_wrapper(range.start, false);
                            format.emphasis += 1;
                        }
                        Tag::Strong => {
                            builder.begin_inline_wrapper(range.start, false);
                            format.strong += 1;
                        }
                        Tag::Strikethrough => {
                            builder.begin_inline_wrapper(range.start, false);
                            format.strikethrough += 1;
                        }
                        Tag::Link { link_type, .. } => {
                            builder.begin_inline_wrapper(
                                range.start,
                                matches!(
                                    link_type,
                                    LinkType::Collapsed
                                        | LinkType::CollapsedUnknown
                                        | LinkType::Shortcut
                                        | LinkType::ShortcutUnknown
                                ),
                            );
                            format.link += 1;
                        }
                        Tag::Image { .. } => {
                            builder.begin_inline_wrapper(range.start, false);
                            format.link += 1;
                            let marker_end = source[range.clone()]
                                .find('[')
                                .map_or(range.start, |offset| range.start + offset + 1);
                            builder.append_marker(
                                source,
                                "▧ ",
                                range.start..marker_end,
                                marker_style(format),
                            );
                        }
                        Tag::FootnoteDefinition(label) => {
                            let marker = format!("〔{label}〕 ");
                            let marker_end = source[range.clone()]
                                .find(':')
                                .map_or(range.start, |offset| range.start + offset + 1);
                            builder.append_marker(
                                source,
                                &marker,
                                range.start..marker_end,
                                marker_style(format),
                            );
                        }
                        _ => {}
                    }
                }
                Event::End(tag) => {
                    if matches!(
                        tag,
                        TagEnd::Emphasis
                            | TagEnd::Strong
                            | TagEnd::Strikethrough
                            | TagEnd::Link
                            | TagEnd::Image
                    ) {
                        builder.end_inline_wrapper(range.end);
                    }
                    if matches!(tag, TagEnd::Link | TagEnd::Image) {
                        // A destination or title may contain newlines. They
                        // are hidden link syntax, not blank rows before the
                        // next visible inline or block element.
                        builder.set_current_boundary(range.end);
                    }
                    match tag {
                        TagEnd::Paragraph
                        | TagEnd::Heading(_)
                        | TagEnd::CodeBlock
                        | TagEnd::Item
                        | TagEnd::TableRow
                        | TagEnd::FootnoteDefinition => {
                            builder.ensure_line_break(
                                trailing_line_break_boundary(source, &range),
                                format.visual(),
                            );
                        }
                        _ => {}
                    }
                    match tag {
                        TagEnd::Heading(_) => format.heading = 0,
                        TagEnd::BlockQuote(_) => format.quote = format.quote.saturating_sub(1),
                        TagEnd::CodeBlock | TagEnd::HtmlBlock => {
                            format.code = format.code.saturating_sub(1);
                        }
                        TagEnd::Emphasis => format.emphasis = format.emphasis.saturating_sub(1),
                        TagEnd::Strong => format.strong = format.strong.saturating_sub(1),
                        TagEnd::Strikethrough => {
                            format.strikethrough = format.strikethrough.saturating_sub(1);
                        }
                        TagEnd::TableCell => {
                            // Every position in the padding of a blank final cell
                            // belongs to that cell, before the next row's newline.
                            let padded_blank = table_cell_start == Some(builder.char_count())
                                && !range.is_empty()
                                && source[range.clone()]
                                    .bytes()
                                    .all(|b| matches!(b, b' ' | b'\t'));
                            if padded_blank {
                                builder.set_current_boundary(range.end);
                            }
                            if let Some(table) = table.as_deref_mut() {
                                table.finish_cell(&builder, padded_blank);
                            }
                        }
                        TagEnd::Table => format.table = format.table.saturating_sub(1),
                        TagEnd::TableHead => {
                            format.table_header = format.table_header.saturating_sub(1);
                        }
                        TagEnd::Link | TagEnd::Image => {
                            format.link = format.link.saturating_sub(1);
                        }
                        _ => {}
                    }
                    block_depth = block_depth.saturating_sub(1);
                }
                Event::Text(text) => {
                    builder.append_container_prefix(source, range.start, format);
                    if format.code == 0
                        && text.as_ref() == "\\"
                        && &source[range.clone()] == "\\"
                        && source[range.end..].starts_with(['\r', '\n'])
                        && source[range.end..].trim().is_empty()
                    {
                        // At EOF the parser emits the last hard-break marker
                        // as literal text until another character is entered.
                        builder.set_current_boundary(range.end);
                        continue;
                    }
                    if format.code == 0 {
                        builder.append_text_with_footnote_references(
                            source,
                            &text,
                            range,
                            format.visual(),
                            &standalone_footnotes,
                            source_selection.as_ref(),
                        );
                    } else {
                        builder.append_mapped(source, &text, range, format.visual());
                    }
                }
                Event::Code(text) => {
                    let syntax = crate::markdown::inline_code_source_ranges(source, range.clone())
                        .map_or(range, |(syntax, _)| syntax);
                    builder.begin_inline_wrapper(syntax.start, false);
                    builder.append_container_prefix(source, syntax.start, format);
                    let mut style = format.visual();
                    style.code = true;
                    let content_range = inline_code_content_range(source, &text, syntax.clone());
                    if source_selection.as_ref().is_some_and(|selection| {
                        selection_reveals_inline_code(selection, &content_range)
                    }) {
                        builder.append_revealed_inline_code(
                            source,
                            syntax.clone(),
                            content_range,
                            style,
                        );
                    } else {
                        builder.append_inline_code_body(source, &text, content_range, style);
                    }
                    builder.end_inline_wrapper(syntax.end);
                }
                Event::InlineMath(text) | Event::DisplayMath(text) => {
                    builder.append_container_prefix(source, range.start, format);
                    let mut style = format.visual();
                    style.code = true;
                    let syntax = &source[range.clone()];
                    let delimiter = if syntax.starts_with("$$") && syntax.ends_with("$$") {
                        2
                    } else if syntax.starts_with('$') && syntax.ends_with('$') {
                        1
                    } else {
                        0
                    };
                    if delimiter > 0 && range.len() >= delimiter * 2 {
                        // Treat the hidden dollar signs as one wrapper, like
                        // emphasis or inline code. Edits crossing a math edge
                        // must retain or remove its matching delimiter.
                        builder.begin_inline_wrapper(range.start, false);
                        builder.append_mapped(
                            source,
                            &text,
                            range.start + delimiter..range.end - delimiter,
                            style,
                        );
                        builder.end_inline_wrapper(range.end);
                    } else {
                        builder.append_mapped(source, &text, range, style);
                    }
                }
                Event::Html(_) => {
                    builder.append_container_prefix(source, range.start, format);
                    builder.append_html(source, range, format.visual(), source_selection.as_ref());
                }
                Event::InlineHtml(_) => {
                    builder.append_html(source, range, format.visual(), source_selection.as_ref());
                }
                Event::FootnoteReference(label) => {
                    let mut style = format.visual();
                    style.link = true;
                    style.footnote = true;
                    builder.append_footnote_reference(
                        source,
                        &label,
                        range,
                        style,
                        source_selection.as_ref(),
                    );
                }
                Event::SoftBreak | Event::HardBreak => {
                    let next_line_start = range.end;
                    builder.append_transformed(source, "\n", range, format.visual());
                    let next_content_start = events.peek().and_then(|(next, next_range)| {
                        (!matches!(next, Event::End(_))).then_some(next_range.start)
                    });
                    builder.append_container_prefix_at_line_start(
                        source,
                        next_line_start,
                        next_content_start,
                        format,
                    );
                }
                Event::Rule => {
                    if block_depth == 0 {
                        trailing_container_block = false;
                        trailing_fenced_code_block = false;
                    }
                    builder.append_transformed(
                        source,
                        "────────────────",
                        range.clone(),
                        marker_style(format),
                    );
                    builder.ensure_line_break(range.end, format.visual());
                }
                Event::TaskListMarker(_) => {}
            }
        }

        drop(events);
        builder.append_trailing_container_line(source);
        let hidden_reference_tail =
            trailing_reference_definition_tail(source, last_event_end).then_some(last_event_end);
        let mut projection = builder.finish(
            source,
            trailing_container_block,
            trailing_fenced_code_block,
            hidden_reference_tail,
        );
        projection.references = references;
        if let Some(selection) = source_selection.as_ref()
            && selection.is_empty()
            && !cursor_in_literal_syntax
            && let Some((syntax, style)) = empty_inline_wrapper_at(source, selection.start)
        {
            projection.collapse_source_range(syntax, selection.start, style);
        }
        if let Some(source_byte) = collapsed_source_cursor {
            projection.anchor_source_cursor(source_byte);
        }
        projection
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// The writing caret belongs in the text, after any heading or list marker.
    pub(crate) fn first_text_byte(&self) -> usize {
        let index = self
            .runs
            .iter()
            .find(|run| !run.style.marker)
            .map_or_else(|| self.char_count(), |run| run.range.start);
        self.source_boundaries[index]
    }

    pub fn visual_char_for_source_byte(&self, source_byte: usize) -> usize {
        self.source_boundaries
            .partition_point(|boundary| *boundary < source_byte)
            .min(self.char_count())
    }

    // The paint pass only needs the bytes represented by visible glyphs.
    // Avoid counting or slicing the hidden prefix of a tall paragraph.
    pub(crate) fn visual_source_bytes(&self, visual: Range<usize>) -> Range<usize> {
        let start = visual.start.min(self.char_count());
        let end = visual.end.min(self.char_count());
        self.source_boundaries[start]..self.source_left_boundaries[end]
    }

    pub fn source_char_range(&self, source: &str, visual_range: Range<usize>) -> Range<usize> {
        let range = clamp_range(visual_range, self.char_count());
        let start = self.source_boundaries[range.start];
        let end = if range.is_empty() {
            start
        } else {
            self.source_left_boundaries[range.end]
        };
        source[..start].chars().count()..source[..end].chars().count()
    }

    pub fn visual_char_range(&self, source: &str, source_range: Range<usize>) -> Range<usize> {
        let source_length = source.chars().count();
        let range = clamp_range(source_range, source_length);
        self.visual_char_for_source_byte(char_to_byte(source, range.start))
            ..self.visual_char_for_source_byte(char_to_byte(source, range.end))
    }

    pub(crate) fn replace_across_inline_spans(
        &self,
        source: &str,
        bytes: Range<usize>,
        replacement: &str,
    ) -> Option<VisualSourceEdit> {
        if !self.inline_wrappers.iter().any(|wrapper| {
            [bytes.start, bytes.end]
                .into_iter()
                .any(|edge| wrapper.source.start < edge && edge < wrapper.source.end)
        }) {
            return None;
        }
        let start = self.visual_char_for_source_byte(bytes.start);
        let end = self.visual_char_for_source_byte(bytes.end);
        let mut edited = self.text.clone();
        edited.replace_range(
            char_to_byte(&edited, start)..char_to_byte(&edited, end),
            replacement,
        );
        let at = start + replacement.chars().count();
        // The selection is known here. A minimal text diff can shrink past a
        // hidden delimiter or vanish when pasted text matches the selection.
        let change = TextChange {
            old: start..end,
            new: start..at,
        };
        Some(self.apply_change(source, &edited, at..at, change))
    }

    pub fn apply_edit(
        &self,
        source: &str,
        edited: &str,
        visual_selection: Range<usize>,
    ) -> Option<VisualSourceEdit> {
        let selection = clamp_range(visual_selection, edited.chars().count());
        let change = text_change_anchored_at_selection(&self.text, edited, &selection)?;
        Some(self.apply_change(source, edited, selection, change))
    }

    fn apply_change(
        &self,
        source: &str,
        edited: &str,
        selection: Range<usize>,
        mut change: TextChange,
    ) -> VisualSourceEdit {
        for wrapper in &self.inline_wrappers {
            let touches_wrapper = if change.old.is_empty() {
                wrapper.visual.start <= change.old.start && change.old.start <= wrapper.visual.end
            } else {
                change.old.start < wrapper.visual.end && wrapper.visual.start < change.old.end
            };
            if !touches_wrapper {
                continue;
            }
            let Some((insertion_byte, original_label, needs_brackets)) =
                implicit_reference_expansion(source, wrapper)
            else {
                continue;
            };
            // A collapsed/shortcut reference uses its visible label as its
            // lookup ID. Make that ID explicit before editing the label, so
            // changing visible text cannot turn the link into literal syntax.
            let mut explicit_source = source.to_owned();
            let expansion = if needs_brackets {
                format!("[{original_label}]")
            } else {
                original_label.to_owned()
            };
            explicit_source.insert_str(insertion_byte, &expansion);
            let explicit =
                Self::from_markdown_with_context(&explicit_source, None, self.references.clone());
            if explicit.text() == self.text {
                return explicit.apply_change(&explicit_source, edited, selection, change);
            }
        }
        for wrapper in &self.inline_wrappers {
            if source[wrapper.source.clone()].starts_with("![")
                && change.old.start <= wrapper.visual.start
                && wrapper.visual.start < change.old.end
                && change.old.end < wrapper.visual.end
            {
                // A replacement may share a suffix with the old image label.
                // Include that suffix only when the new selection reaches it;
                // otherwise it is still unselected image content.
                let shared_suffix = wrapper.visual.end - change.old.end;
                if change.new.end + shared_suffix <= selection.end {
                    change.old.end += shared_suffix;
                    change.new.end += shared_suffix;
                }
            }
        }
        let insertion = change.old.is_empty();
        let replacement_start = char_to_byte(edited, change.new.start);
        let replacement_end = char_to_byte(edited, change.new.end);
        let replacement = &edited[replacement_start..replacement_end];
        let mut source_start = self.source_boundaries[change.old.start];
        let mut source_end = if insertion {
            source_start
        } else {
            self.source_left_boundaries[change.old.end]
        };
        let table_divider_insertion = (insertion
            && !replacement.contains(['\r', '\n'])
            && change.old.start > 0
            && change.old.start < self.char_count()
            && self.text.chars().nth(change.old.start - 1) == Some('\n')
            && self.text.chars().nth(change.old.start) == Some('\n')
            && self.runs.iter().any(|run| {
                run.style.table
                    && run.range.start <= change.old.start
                    && change.old.start < run.range.end
            }))
        .then(|| table_body_first_cell_start(source, source_start))
        .flatten();
        let table_separator_insertion = insertion
            .then(|| {
                self.atomic_ranges.iter().find(|atomic| {
                    atomic.visual.start < change.old.start
                        && change.old.start < atomic.visual.end
                        && source.get(atomic.source.clone()) == Some("|")
                        && self.runs.iter().any(|run| {
                            run.style.table
                                && run.style.marker
                                && run.range.start <= atomic.visual.start
                                && atomic.visual.end <= run.range.end
                        })
                })
            })
            .flatten();
        let container_marker_insertion = insertion
            .then(|| {
                self.atomic_ranges.iter().find(|atomic| {
                    atomic.kind == AtomicVisualKind::ContainerMarker
                        && atomic.visual.start < change.old.start
                        && change.old.start < atomic.visual.end
                })
            })
            .flatten();
        if let Some(first_cell) = table_divider_insertion {
            // The separator row is a visual spacer, not an editable table
            // row. Typing there must not invalidate the table syntax.
            source_start = first_cell;
            source_end = first_cell;
        } else if let Some(separator) = table_separator_insertion {
            // The five visible separator characters all represent one pipe.
            // Typing between them must not replace that pipe and collapse two
            // columns. Put the new text in the nearer adjacent cell instead.
            let left_half =
                (change.old.start - separator.visual.start) * 2 <= separator.visual.len();
            if left_half {
                source_start = separator.source.start;
                while source_start > 0
                    && matches!(source.as_bytes()[source_start - 1], b' ' | b'\t')
                {
                    source_start -= 1;
                }
                source_end = separator.source.start;
            } else {
                source_start = separator.source.end;
                source_end = source_start;
                while source_end < source.len()
                    && matches!(source.as_bytes()[source_end], b' ' | b'\t')
                {
                    source_end += 1;
                }
            }
        } else if let Some(marker) = container_marker_insertion {
            // A quote line or list marker is one structural unit even though
            // it occupies multiple visual characters. Typing inside it
            // starts the item body instead of replacing the Markdown syntax.
            source_start = marker.source.end;
            source_end = source_start;
        }
        if insertion
            && self.runs.iter().any(|run| {
                run.style.table && !run.style.marker && run.range.end == change.old.start
            })
        {
            let left = self.source_left_boundaries[change.old.start];
            if left < source_start
                && source[left..source_start]
                    .bytes()
                    .all(|byte| matches!(byte, b' ' | b'\t'))
            {
                // A cell's trailing padding is hidden. Insert before that
                // padding when the caret is at the end of visible content.
                source_start = left;
                source_end = left;
            }
        }
        if insertion
            && self.text.chars().nth(change.old.start) == Some('\n')
            // Synthetic table spacers also render as newlines, but their
            // insertion target is cell content rather than a source break.
            && source[source_start..]
                .trim_start_matches([' ', '\t'])
                .starts_with(['\r', '\n'])
        {
            // Keep hidden line-end whitespace after the inserted text, without
            // crossing an inline closer or consuming Markdown hard-break syntax.
            let left = self.source_left_boundaries[change.old.start];
            while source_start > left && matches!(source.as_bytes()[source_start - 1], b' ' | b'\t')
            {
                source_start -= 1;
            }
            source_end = source_start;
        }
        let mut decoded_prefix = String::new();
        let mut decoded_suffix = String::new();
        for atomic in self
            .atomic_ranges
            .iter()
            .filter(|atomic| visual_change_intersects(&change.old, &atomic.visual))
        {
            if table_separator_insertion.is_some_and(|separator| {
                separator.visual == atomic.visual && separator.source == atomic.source
            }) || container_marker_insertion.is_some_and(|marker| {
                marker.visual == atomic.visual && marker.source == atomic.source
            }) {
                continue;
            }
            source_start = source_start.min(atomic.source.start);
            source_end = source_end.max(atomic.source.end);
            let syntax = &source[atomic.source.clone()];
            if (syntax.starts_with('&') && syntax.ends_with(';'))
                || atomic.kind == AtomicVisualKind::InlineCodeBody
            {
                // An entity can decode to multiple characters. Replacing
                // its syntax must retain any unselected decoded characters.
                if atomic.visual.start < change.old.start {
                    let prefix = &self.text[char_to_byte(&self.text, atomic.visual.start)
                        ..char_to_byte(&self.text, change.old.start)];
                    if atomic.kind == AtomicVisualKind::InlineCodeBody {
                        decoded_prefix.push_str(prefix);
                    } else {
                        append_literal_inline_text(&mut decoded_prefix, prefix);
                    }
                }
                if change.old.end < atomic.visual.end {
                    let suffix = &self.text[char_to_byte(&self.text, change.old.end)
                        ..char_to_byte(&self.text, atomic.visual.end)];
                    if atomic.kind == AtomicVisualKind::InlineCodeBody {
                        decoded_suffix.push_str(suffix);
                    } else {
                        append_literal_inline_text(&mut decoded_suffix, suffix);
                    }
                }
            }
        }
        let multiline = replacement.contains(['\r', '\n']);
        let mut unwrapped_inline = Vec::new();
        for wrapper in &self.inline_wrappers {
            let syntax = &source[wrapper.source.clone()];
            let is_math = syntax.starts_with('$') && syntax.ends_with('$');
            let is_autolink = source.get(wrapper.source.start..wrapper.content.start) == Some("<")
                && source.get(wrapper.content.end..wrapper.source.end) == Some(">");
            let leading_space = replacement.chars().next().is_some_and(char::is_whitespace);
            let trailing_space = replacement.chars().last().is_some_and(char::is_whitespace);
            let touches_start = (change.old.start <= wrapper.visual.start
                && wrapper.visual.start < change.old.end)
                || (insertion && change.old.start == wrapper.visual.start);
            let touches_end = (change.old.start < wrapper.visual.end
                && wrapper.visual.end <= change.old.end)
                || (insertion && change.old.start == wrapper.visual.end);
            // Multiline replacements crossing an edge leave the surviving
            // math on its own side of the break, outside the inserted text.
            let outside_math = multiline
                && (change.old.start < wrapper.visual.start || change.old.end > wrapper.visual.end);
            let invalid_math = is_math
                && !outside_math
                && (leading_space && touches_start || trailing_space && touches_end);
            let intersects_autolink = (change.old.start < wrapper.visual.end
                && wrapper.visual.start < change.old.end)
                || (insertion
                    && wrapper.visual.start <= change.old.start
                    && change.old.start <= wrapper.visual.end);
            let invalid_autolink = is_autolink
                && intersects_autolink
                && (change.old.start < wrapper.visual.start
                    || change.old.end > wrapper.visual.end
                    || {
                        let mut content = self.text[char_to_byte(&self.text, wrapper.visual.start)
                            ..char_to_byte(&self.text, change.old.start)]
                            .to_owned();
                        content.push_str(replacement);
                        content.push_str(
                            &self.text[char_to_byte(&self.text, change.old.end)
                                ..char_to_byte(&self.text, wrapper.visual.end)],
                        );
                        !autolink_content_stays_valid(&content)
                    });
            if !(invalid_math || invalid_autolink) {
                continue;
            }
            // Invalid math and autolinks expose or reinterpret hidden
            // delimiters. Unwrap the span and keep unselected visible text.
            source_start = source_start.min(wrapper.source.start);
            source_end = source_end.max(wrapper.source.end);
            if wrapper.visual.start < change.old.start {
                let prefix = &self.text[char_to_byte(&self.text, wrapper.visual.start)
                    ..char_to_byte(&self.text, change.old.start)];
                append_literal_inline_text(&mut decoded_prefix, prefix);
            }
            if change.old.end < wrapper.visual.end {
                let suffix = &self.text[char_to_byte(&self.text, change.old.end)
                    ..char_to_byte(&self.text, wrapper.visual.end)];
                append_literal_inline_text(&mut decoded_suffix, suffix);
            }
            unwrapped_inline.push(wrapper.source.clone());
        }
        for wrapper in self.inline_wrappers.iter().filter(|wrapper| {
            change.old.start <= wrapper.visual.start && change.old.end >= wrapper.visual.end
        }) {
            if replacement.is_empty()
                || source[wrapper.source.clone()].starts_with("![")
                || (replacement.trim().is_empty()
                    && inline_flanking_wrapper(source, &wrapper.source))
                || change.old.start < wrapper.visual.start
                || wrapper.visual.end < change.old.end
            {
                // When the replacement crosses a fully selected inline span,
                // remove both delimiters rather than leaving half outside the
                // mapped text range. Exact in-span replacements keep the style.
                source_start = source_start.min(wrapper.source.start);
                source_end = source_end.max(wrapper.source.end);
            }
        }
        let mut image_closers = self
            .inline_wrappers
            .iter()
            .filter(|wrapper| {
                source[wrapper.source.clone()].starts_with("![")
                    && source_start <= wrapper.source.start
                    && wrapper.source.start < source_end
                    && source_end <= wrapper.content.end
                    && wrapper.content.end < wrapper.source.end
            })
            .map(|wrapper| wrapper.content.end..wrapper.source.end)
            .collect::<Vec<_>>();
        if replacement.is_empty()
            && !change.old.is_empty()
            && image_closers.is_empty()
            // The hidden bytes around a table cell are column pipes and
            // padding, not an inline wrapper to remove with its last letter.
            && !self.runs.iter().any(|run| {
                run.style.table
                    && !run.style.marker
                    && run.range.start <= change.old.start
                    && change.old.end <= run.range.end
            })
            && self.source_left_boundaries[change.old.start] < source_start
            && self.source_boundaries[change.old.end] > source_end
        {
            source_start = self.source_left_boundaries[change.old.start];
            source_end = self.source_boundaries[change.old.end];
            // Hidden syntax at a visual edge can belong to an untouched
            // adjacent span, including an image nested inside another image.
            // Do not consume that span's closer/opener with the selected text.
            for wrapper in &self.inline_wrappers {
                if wrapper.visual.end <= change.old.start {
                    source_start = source_start.max(wrapper.source.end);
                }
                if change.old.end <= wrapper.visual.start {
                    source_end = source_end.min(wrapper.source.start);
                }
            }
        }

        if !insertion {
            // A visual selection beside a span must not consume its hidden
            // edge. This matters when deleting the paragraph gap between two
            // formatted runs: neither run is part of the selected text.
            for wrapper in &self.inline_wrappers {
                if wrapper.visual.end <= change.old.start && wrapper.source.end <= source_end {
                    source_start = source_start.max(wrapper.source.end);
                }
                if change.old.end <= wrapper.visual.start && source_start <= wrapper.source.start {
                    source_end = source_end.min(wrapper.source.start);
                }
            }
        }
        if insertion && replacement == "\n" {
            // A paragraph break at an HTML format edge belongs outside the
            // wrapper. Splitting its empty edge would strand an opening tag
            // on a line of its own, turning it into an HTML block.
            for wrapper in &self.inline_wrappers {
                if !matches!(
                    source.get(wrapper.source.start..wrapper.content.start),
                    Some("<strong>" | "<em>" | "<del>")
                ) {
                    continue;
                }
                if change.old.start == wrapper.visual.start {
                    source_start = source_start.min(wrapper.source.start);
                    source_end = source_start;
                } else if change.old.start == wrapper.visual.end {
                    source_start = source_start.max(wrapper.source.end);
                    source_end = source_start;
                }
            }
        }
        let mut output = source.to_owned();
        let mut retained =
            self.retained_inline_syntax(source, &change.old, source_start..source_end);
        let mut retained_flanking_closers = Vec::new();
        let mut retained_flanking_openers = Vec::new();
        retained.retain(|delimiter| {
            let range = &delimiter.bytes;
            if unwrapped_inline
                .iter()
                .any(|wrapper| wrapper.start <= range.start && range.end <= wrapper.end)
            {
                return false;
            }
            // A closing delimiter after a line break cannot close emphasis,
            // and a paragraph boundary would also break links and inline code.
            // Finish the surviving left spans before inserting multiple lines.
            if multiline && delimiter.closing {
                let start = source_start + decoded_prefix.len();
                decoded_prefix.push_str(&source[range.clone()]);
                if delimiter.flanking && image_closers.is_empty() {
                    retained_flanking_closers.push((start, start + range.len()));
                }
                return false;
            }
            true
        });
        let encode_marker_space = table_divider_insertion.is_some()
            || table_separator_insertion.is_some()
            || container_marker_insertion.is_some();
        let mut encoded_replacement =
            encode_marker_space.then(|| replacement.replace(' ', "&#32;"));
        let mut encoded_link_boundaries = None;
        let insert_text = |replacement: &str| {
            let mut inserted = decoded_prefix.clone();
            inserted.push_str(replacement);
            for delimiter in &retained {
                inserted.push_str(&source[delimiter.bytes.clone()]);
            }
            // Retained openers surround the unselected entity remainder too.
            inserted.push_str(&decoded_suffix);
            inserted
        };
        let mut inserted = insert_text(encoded_replacement.as_deref().unwrap_or(replacement));
        output.replace_range(source_start..source_end, &inserted);
        let encode_link_punctuation = replacement.contains(['[', ']', '\\'])
            && self.hidden_link_syntax_lost_after_edit(
                source,
                &output,
                &change.old,
                &(source_start..source_end),
            );
        if encode_link_punctuation {
            // A hidden label is edited as text. Encode punctuation only when
            // its raw insertion would consume the enclosing link's syntax.
            // Valid Markdown input and revealed source keep their normal role.
            let references = self.references.with_local_definitions(source);
            let (mut encoded, mut boundaries) =
                encode_link_label_input(replacement, encode_marker_space, &references);
            if decoded_prefix.is_empty()
                && encoded
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_punctuation)
                && has_odd_backslash_prefix(source, source_start)
            {
                // An unselected literal backslash must not escape the new
                // entity's '&' or consume a newly typed Markdown escape.
                encoded.insert(0, '\\');
                for boundary in &mut boundaries {
                    *boundary += 1;
                }
            }
            encoded_replacement = Some(encoded);
            encoded_link_boundaries = Some(boundaries);
            let protected = insert_text(encoded_replacement.as_deref().unwrap());
            output.replace_range(source_start..source_start + inserted.len(), &protected);
            inserted = protected;
        }
        // Decoded entity content precedes the replacement in the rewritten source.
        let replacement_content_len =
            decoded_prefix.len() + encoded_replacement.as_deref().unwrap_or(replacement).len();
        let mut retained_offset = source_start + replacement_content_len;
        for delimiter in &retained {
            let start = retained_offset;
            retained_offset += delimiter.bytes.len();
            if delimiter.flanking && image_closers.is_empty() {
                if delimiter.closing {
                    retained_flanking_closers.push((start, retained_offset));
                } else {
                    retained_flanking_openers.push((start, retained_offset));
                }
            }
        }
        let mut delta = inserted.len() as isize - (source_end - source_start) as isize;
        let mut start_byte = self.edited_source_byte(
            edited,
            selection.start,
            &change,
            source_start,
            source_end,
            delta,
        );
        let mut end_byte = self.edited_source_byte(
            edited,
            selection.end,
            &change,
            source_start,
            source_end,
            delta,
        );
        if !decoded_prefix.is_empty() || !decoded_suffix.is_empty() {
            if (change.new.start..=change.new.end).contains(&selection.start) {
                start_byte = source_start
                    + decoded_prefix.len()
                    + char_to_byte(replacement, selection.start - change.new.start);
            }
            if (change.new.start..=change.new.end).contains(&selection.end) {
                end_byte = source_start
                    + decoded_prefix.len()
                    + char_to_byte(replacement, selection.end - change.new.start);
            }
        }
        if !retained.is_empty() {
            // Keep the insertion caret before the retained closing/opening
            // syntax, rather than counting hidden markers as inserted text.
            if selection.start == change.new.end {
                start_byte = source_start + replacement_content_len;
            }
            if selection.end == change.new.end {
                end_byte = source_start + replacement_content_len;
            }
        }
        if encode_marker_space || encode_link_punctuation {
            // Source mapping inside a transformed marker still points at its
            // syntax. After snapping the insertion into editable text, anchor
            // the selection to that text. Encode spaces so Markdown retains
            // them at the start of a cell or container body.
            let source_byte_for_replacement_char = |index: usize| {
                let prefix = &replacement[..char_to_byte(replacement, index)];
                source_start
                    + decoded_prefix.len()
                    + if let Some(boundaries) = &encoded_link_boundaries {
                        boundaries[index]
                    } else {
                        prefix.len() + prefix.bytes().filter(|byte| *byte == b' ').count() * 4
                    }
            };
            if (change.new.start..=change.new.end).contains(&selection.start) {
                start_byte = source_byte_for_replacement_char(selection.start - change.new.start);
            }
            if (change.new.start..=change.new.end).contains(&selection.end) {
                end_byte = source_byte_for_replacement_char(selection.end - change.new.start);
            }
        }
        // Removing an image's visual marker consumes its opening `![`.
        // Remove the matching destination too, while leaving the remaining
        // alt source (and any nested formatting or enclosing link) intact.
        let removed_image_closer = !image_closers.is_empty();
        image_closers.sort_by_key(|range| range.start);
        let mut removed_closer_bytes = 0usize;
        for closer in image_closers.into_iter().rev() {
            let removed = shift_index(closer.start, delta)..shift_index(closer.end, delta);
            output.replace_range(removed.clone(), "");
            for position in [&mut start_byte, &mut end_byte] {
                if *position >= removed.end {
                    *position -= removed.len();
                } else if *position > removed.start {
                    *position = removed.start;
                }
            }
            removed_closer_bytes += removed.len();
        }
        delta -= removed_closer_bytes as isize;
        let line_break_boundary = self.repair_closer_after_line_break(
            source,
            edited,
            &(source_start..source_end),
            delta,
            &mut output,
        );
        if let Some((position, length)) = line_break_boundary {
            for caret in [&mut start_byte, &mut end_byte] {
                if *caret >= position {
                    *caret += length;
                }
            }
            delta += length as isize;
        }
        // Shift+Enter supplies two Markdown spaces, but the projected
        // text only contains the break. Validate repairs against that text.
        let hard_break_visual = (replacement == "  \n"
            && (!retained_flanking_openers.is_empty() || !retained_flanking_closers.is_empty()))
        .then(|| {
            let mut visible = edited.to_owned();
            visible.replace_range(replacement_start..replacement_start + 2, "");
            visible
        });
        let (repair_bytes, repair_text, mut whitespace_repair) = self
            .repair_inline_flanking_boundaries(
                source,
                hard_break_visual.as_deref().unwrap_or(edited),
                &change.old,
                source_start,
                source_end,
                delta,
                &retained_flanking_closers,
                &retained_flanking_openers,
                &inserted[..replacement_content_len],
                &mut output,
            );
        if !repair_bytes.is_empty() {
            // An escape belongs to the following visible character. A caret
            // on its boundary stays before the escape, not inside `\_`.
            let precedes_caret = |repair: usize, caret: usize| {
                repair < caret || (repair == caret && repair_text != "\\")
            };
            start_byte += repair_bytes
                .iter()
                .filter(|repair| precedes_caret(**repair, start_byte))
                .count()
                * repair_text.len();
            end_byte += repair_bytes
                .iter()
                .filter(|repair| precedes_caret(**repair, end_byte))
                .count()
                * repair_text.len();
        }
        if !removed_image_closer {
            let adjusted_source_start = source_start
                + repair_bytes
                    .iter()
                    .filter(|repair| **repair <= source_start)
                    .count()
                    * repair_text.len();
            whitespace_repair = whitespace_repair.or_else(|| {
                self.repair_collapsed_structural_space(
                    edited,
                    &change.old,
                    adjusted_source_start,
                    &inserted[..replacement_content_len],
                    &mut output,
                )
            });
            if let Some((position, count)) = whitespace_repair {
                for caret in [&mut start_byte, &mut end_byte] {
                    if *caret > position {
                        *caret += (*caret - position).min(count) * ("&#32;".len() - 1);
                    }
                }
            }
        }

        if !change.old.is_empty()
            && selection.is_empty()
            && self.runs.iter().any(|run| {
                run.style.table
                    && !run.style.marker
                    && run.range.start <= change.old.start
                    && change.old.end <= run.range.end
            })
            && !self.text[char_to_byte(&self.text, change.old.start)
                ..char_to_byte(&self.text, change.old.end)]
                .contains('\n')
        {
            // Replacing the last character of a padded cell can leave the
            // source caret on hidden padding. With a following row, that byte
            // may project past the row break. Anchor the caret to the requested
            // visual boundary in the completed source.
            let reparsed = Self::from_markdown_with_context(&output, None, self.references.clone());
            if reparsed.text() == edited
                && reparsed.visual_char_for_source_byte(start_byte) != selection.start
            {
                start_byte = reparsed.source_boundaries[selection.start];
                end_byte = start_byte;
            }
        }

        if !unwrapped_inline.is_empty()
            || line_break_boundary.is_some()
            || whitespace_repair.is_some()
        {
            // Common-prefix/suffix shrinking can place a requested caret in
            // preserved text outside the minimal edit. Its old source offset
            // no longer applies after unwrapping/re-encoding that text or
            // adding an invisible line boundary. Anchor it in the completed
            // projection instead.
            let reparsed = Self::from_markdown_with_context(&output, None, self.references.clone());
            if reparsed.text() == edited {
                if reparsed.visual_char_for_source_byte(start_byte) != selection.start {
                    start_byte = reparsed.source_boundaries[selection.start];
                }
                if reparsed.visual_char_for_source_byte(end_byte) != selection.end {
                    end_byte = reparsed.source_boundaries[selection.end];
                }
            }
        }

        VisualSourceEdit {
            selection: output[..start_byte].chars().count()..output[..end_byte].chars().count(),
            source: output,
        }
    }

    fn hidden_link_syntax_lost_after_edit(
        &self,
        source: &str,
        output: &str,
        changed: &Range<usize>,
        removed: &Range<usize>,
    ) -> bool {
        let link_at = |text: &str, start| {
            crate::markdown::events_with_references(text, &self.references).find_map(
                |(event, range)| match event {
                    Event::Start(Tag::Link {
                        dest_url, title, ..
                    }) if range.start == start => {
                        Some((dest_url.into_string(), title.into_string(), range.end))
                    }
                    _ => None,
                },
            )
        };
        self.inline_wrappers.iter().any(|wrapper| {
            // Revealed syntax has no hidden wrapper. Cross-boundary edits,
            // images and autolinks retain their existing editing rules.
            wrapper.visual.start <= changed.start
                && changed.end <= wrapper.visual.end
                && wrapper.content.start <= removed.start
                && removed.end <= wrapper.content.end
                && source[wrapper.source.clone()].starts_with('[')
                && link_at(source, wrapper.source.start).is_some_and(|(destination, title, _)| {
                    if output
                        .as_bytes()
                        .get(removed.start)
                        .is_some_and(u8::is_ascii_punctuation)
                        && has_odd_backslash_prefix(source, removed.start)
                    {
                        // A preceding visible backslash would consume new
                        // punctuation, even if the remaining prefix looks equal.
                        return true;
                    }
                    let expected_end = shift_index(
                        wrapper.source.end,
                        output.len() as isize - source.len() as isize,
                    );
                    if link_at(output, wrapper.source.start)
                        != Some((destination, title, expected_end))
                    {
                        return true;
                    }
                    // Punctuation can consume an unselected inline delimiter
                    // while the outer link survives. Check only the unchanged
                    // visible prefix/suffix, allowing new Markdown to render.
                    let reparsed =
                        Self::from_markdown_with_context(output, None, self.references.clone());
                    if self.inline_wrappers.iter().any(|nested| {
                        wrapper.source.start < nested.source.start
                            && nested.source.end < wrapper.source.end
                            && nested.content.start <= removed.start
                            && removed.end <= nested.content.end
                            && !reparsed.inline_wrappers.iter().any(|retained| {
                                retained.source.start == nested.source.start
                                    && output[retained.source.start..retained.content.start]
                                        == source[nested.source.start..nested.content.start]
                            })
                    }) {
                        return true;
                    }
                    let prefix = &self.text[..char_to_byte(&self.text, changed.start)];
                    let suffix = &self.text[char_to_byte(&self.text, changed.end)..];
                    if !reparsed.text().starts_with(prefix) || !reparsed.text().ends_with(suffix) {
                        return true;
                    }
                    let old_styles = self.runs_for(&self.text);
                    let new_styles = reparsed.runs_for(reparsed.text());
                    let old_styles: Vec<_> = old_styles
                        .into_iter()
                        .flat_map(|run| std::iter::repeat_n(run.style, run.range.len()))
                        .collect();
                    let new_styles: Vec<_> = new_styles
                        .into_iter()
                        .flat_map(|run| std::iter::repeat_n(run.style, run.range.len()))
                        .collect();
                    let suffix_len = self.char_count() - changed.end;
                    new_styles.len() < changed.start + suffix_len
                        || new_styles[..changed.start] != old_styles[..changed.start]
                        || new_styles[new_styles.len() - suffix_len..] != old_styles[changed.end..]
                })
        })
    }

    fn retained_inline_syntax(
        &self,
        source: &str,
        changed: &Range<usize>,
        removed: Range<usize>,
    ) -> Vec<RetainedDelimiter> {
        let mut ranges = Vec::new();
        for wrapper in &self.inline_wrappers {
            let (syntax, closing) = if wrapper.visual.start < changed.start
                && changed.start < wrapper.visual.end
                && wrapper.visual.end <= changed.end
            {
                (wrapper.content.end..wrapper.source.end, true)
            } else if changed.start <= wrapper.visual.start
                && wrapper.visual.start < changed.end
                && changed.end < wrapper.visual.end
            {
                (wrapper.source.start..wrapper.content.start, false)
            } else {
                continue;
            };
            let intersection = syntax.start.max(removed.start)..syntax.end.min(removed.end);
            if !intersection.is_empty() {
                ranges.push(RetainedDelimiter {
                    flanking: intersection == syntax
                        && inline_flanking_wrapper(source, &wrapper.source),
                    bytes: intersection,
                    closing,
                });
            }
        }
        ranges.sort_by_key(|delimiter| delimiter.bytes.start);
        ranges
    }

    fn repair_closer_after_line_break(
        &self,
        original: &str,
        edited: &str,
        removed: &Range<usize>,
        delta: isize,
        output: &mut String,
    ) -> Option<(usize, usize)> {
        const BOUNDARY: &str = "<span></span>";
        if !edited.contains('\n') {
            return None;
        }
        for wrapper in self.inline_wrappers.iter().filter(|wrapper| {
            wrapper.content.start <= removed.start
                && removed.end <= wrapper.content.end
                && inline_flanking_wrapper(original, &wrapper.source)
        }) {
            let closer =
                shift_index(wrapper.content.end, delta)..shift_index(wrapper.source.end, delta);
            if output.get(closer.clone()) != original.get(wrapper.content.end..wrapper.source.end) {
                continue;
            }
            let Some(line_start) = output[..closer.start]
                .rfind(['\r', '\n'])
                .map(|index| index + 1)
            else {
                continue;
            };
            if !output[line_start..closer.start]
                .bytes()
                .all(|byte| matches!(byte, b' ' | b'\t' | b'>'))
            {
                continue;
            }
            if Self::from_markdown_with_context(output, None, self.references.clone()).text()
                == edited
            {
                return None;
            }
            // A line-start closer cannot close emphasis. A comment here would
            // start an HTML block; an empty inline span preserves the break,
            // container prefix and enclosing styles without adding text.
            let mut candidate = output.clone();
            candidate.insert_str(closer.start, BOUNDARY);
            if Self::from_markdown_with_context(&candidate, None, self.references.clone()).text()
                == edited
            {
                *output = candidate;
                return Some((closer.start, BOUNDARY.len()));
            }
        }
        None
    }
    fn repair_collapsed_structural_space(
        &self,
        edited_visual: &str,
        changed_visual: &Range<usize>,
        source_start: usize,
        replacement: &str,
        output: &mut String,
    ) -> Option<(usize, usize)> {
        let at_list_prefix_end = self
            .runs
            .iter()
            .any(|run| run.style.marker && run.range.end == changed_visual.start);
        let in_table_cell = self.runs.iter().any(|run| {
            run.style.table
                && !run.style.marker
                && run.range.start <= changed_visual.start
                && changed_visual.start <= run.range.end
        });
        let at_heading_content_start = self.runs.iter().any(|run| {
            run.style.heading > 0 && !run.style.marker && run.range.start == changed_visual.start
        });
        let whitespace_start = replacement.trim_end_matches([' ', '\t']).len();
        let at_line_end = changed_visual.end == self.char_count()
            || self.text.chars().nth(changed_visual.end) == Some('\n');
        let line_end_whitespace = at_line_end && whitespace_start < replacement.len();
        if !(at_list_prefix_end || in_table_cell || at_heading_content_start || line_end_whitespace)
        {
            return None;
        }
        let actual = Self::from_markdown_with_context(output, None, self.references.clone());
        if actual.text() == edited_visual {
            return None;
        }
        if line_end_whitespace {
            let whitespace = &replacement[whitespace_start..];
            let position = source_start + whitespace_start;
            let end = position + whitespace.len();
            if output.get(position..end) == Some(whitespace) {
                let mut candidate = output.clone();
                // Both entities occupy five bytes, so the shared caret
                // adjustment in the caller also applies to literal tabs.
                let encoded = whitespace
                    .bytes()
                    .map(|byte| if byte == b' ' { "&#32;" } else { "&#09;" })
                    .collect::<String>();
                candidate.replace_range(position..end, &encoded);
                if Self::from_markdown_with_context(&candidate, None, self.references.clone())
                    .text()
                    == edited_visual
                {
                    *output = candidate;
                    return Some((position, whitespace.len()));
                }
            }
        }
        let missing = edited_visual
            .chars()
            .count()
            .saturating_sub(actual.text().chars().count())
            .max(1);
        // A list or heading can consume the first surviving space as marker
        // whitespace; a table cell can trim inserted spaces as cell padding.
        // Encoding the missing visible spaces keeps them in editable content.
        // Replacing the last character in a cell can leave several spaces
        // immediately before the edit. The parser trims the entire suffix,
        // so include those preceding spaces when looking for an encoding.
        let backtrack = if in_table_cell { missing } else { 0 };
        for position in (0..=usize::from(at_heading_content_start))
            .filter_map(|offset| source_start.checked_add(offset))
            .chain((1..=backtrack).filter_map(|offset| source_start.checked_sub(offset)))
        {
            if output.get(position..).map_or(0, |tail| {
                tail.bytes().take_while(|byte| *byte == b' ').count()
            }) < missing
            {
                continue;
            }
            let mut candidate = output.clone();
            candidate.replace_range(position..position + missing, &"&#32;".repeat(missing));
            if Self::from_markdown_with_context(&candidate, None, self.references.clone()).text()
                == edited_visual
            {
                *output = candidate;
                return Some((position, missing));
            }
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn repair_inline_flanking_boundaries(
        &self,
        original_source: &str,
        edited_visual: &str,
        changed_visual: &Range<usize>,
        source_start: usize,
        source_end: usize,
        delta: isize,
        retained_flanking_closers: &[(usize, usize)],
        retained_flanking_openers: &[(usize, usize)],
        replacement: &str,
        output: &mut String,
    ) -> (Vec<usize>, &'static str, Option<(usize, usize)>) {
        const REPAIR: &str = "<!---->";
        let wrapper = self
            .inline_wrappers
            .iter()
            .filter(|wrapper| {
                wrapper.visual.start <= changed_visual.start
                    && changed_visual.end <= wrapper.visual.end
                    && source_start >= wrapper.source.start
                    && source_end <= wrapper.source.end
            })
            .filter(|wrapper| inline_flanking_wrapper(original_source, &wrapper.source))
            .min_by_key(|wrapper| wrapper.source.end - wrapper.source.start);
        let mut literal_underscores = Vec::new();
        if wrapper.is_some()
            && changed_visual.is_empty()
            && source_start == source_end
            && delta > 0
            && output
                .get(source_start..shift_index(source_end, delta))
                .is_some_and(|inserted| {
                    inserted
                        .chars()
                        .all(|ch| ch.is_whitespace() && !matches!(ch, '\r' | '\n'))
                })
        {
            // Whitespace can make an old intraword underscore become an
            // emphasis delimiter. Only preserve already-visible raw markers
            // next to this insertion; newly typed Markdown keeps its role.
            let byte = char_to_byte(&self.text, changed_visual.start);
            let before = self.text[..byte]
                .chars()
                .rev()
                .take_while(|&ch| ch == '_')
                .count();
            let after = self.text[byte..]
                .chars()
                .take_while(|&ch| ch == '_')
                .count();
            for index in changed_visual.start - before..changed_visual.end + after {
                let start = self.source_boundaries[index];
                let end = self.source_left_boundaries[index + 1];
                if original_source.get(start..end) != Some("_") {
                    continue;
                }
                let position = if start >= source_end {
                    shift_index(start, delta)
                } else {
                    start
                };
                if output.as_bytes().get(position) == Some(&b'_') {
                    literal_underscores.push(position);
                }
            }
        }
        let mut candidates = Vec::new();
        let mut preserve_surviving_styles = !literal_underscores.is_empty();
        if let Some(wrapper) = wrapper {
            let start = wrapper.source.start;
            let end = shift_index(wrapper.source.end, delta);
            if output.is_char_boundary(start) && output.is_char_boundary(end) {
                candidates.extend([vec![end], vec![start], vec![start, end]]);
            }
            if changed_visual.start == wrapper.visual.start
                && source_start == wrapper.content.start
                && output
                    .get(source_start..)
                    .and_then(|tail| tail.chars().next())
                    .is_some_and(char::is_whitespace)
            {
                // A leading replacement space can turn `* word*` into a
                // list item, or make an emphasis delimiter literal. An
                // invisible inline boundary lets the opening delimiter keep
                // its Markdown role while preserving the visible space.
                candidates.push(vec![source_start]);
                if source_start < end && output.is_char_boundary(end) {
                    // A nested opener beside whitespace can also change
                    // which delimiter closes at the opposite edge.
                    candidates.push(vec![source_start, end]);
                    preserve_surviving_styles = true;
                }
            }
            let closer_start = end.saturating_sub(wrapper.source.end - wrapper.content.end);
            if output.get(closer_start..end)
                == original_source.get(wrapper.content.end..wrapper.source.end)
            {
                candidates.push(vec![closer_start]);
                if start < closer_start
                    && output.is_char_boundary(start)
                    && output[..closer_start]
                        .chars()
                        .next_back()
                        .is_some_and(char::is_whitespace)
                {
                    candidates.push(vec![start, closer_start]);
                    preserve_surviving_styles = true;
                }
            }
        }
        for &(start, end) in retained_flanking_closers {
            // A replacement can join a closer to following text or leave
            // whitespace immediately before it. Try an invisible boundary on
            // either side and keep it only if the visual text round-trips.
            if output.is_char_boundary(end) {
                candidates.push(vec![end]);
            }
            if output.is_char_boundary(start) {
                candidates.push(vec![start]);
            }
            if output.is_char_boundary(start) && output.is_char_boundary(end) {
                // A closer left between a new space and the next word may
                // need both sides isolated for its parent wrapper to parse.
                candidates.push(vec![start, end]);
            }
        }
        for &(start, end) in retained_flanking_openers {
            // Replacing text across an opener can leave `_word_` next to a
            // letter, making the underscores literal. Restore a parsing
            // boundary before the retained opener.
            if output.is_char_boundary(start) {
                candidates.push(vec![start]);
            }
            if output.is_char_boundary(end) {
                candidates.push(vec![end]);
            }
            if output.is_char_boundary(start) && output.is_char_boundary(end) {
                // An opener left between a word and a retained space needs
                // both sides isolated to remain an opening delimiter.
                candidates.push(vec![start, end]);
            }
        }
        for retained in [retained_flanking_openers, retained_flanking_closers] {
            for (index, &(start, mut end)) in retained.iter().enumerate() {
                if index > 0 && retained[index - 1].1 == start {
                    continue;
                }
                let mut combined = false;
                for &(next_start, next_end) in &retained[index + 1..] {
                    if end != next_start {
                        break;
                    }
                    end = next_end;
                    combined = true;
                }
                if combined && output.is_char_boundary(start) && output.is_char_boundary(end) {
                    // Nested delimiters such as `***` form one retained run.
                    // Whitespace can invalidate the whole run, so also try
                    // its outer edges without splitting the nested syntax.
                    candidates.extend([vec![start], vec![end], vec![start, end]]);
                    preserve_surviving_styles = true;
                }
            }
        }
        // Both surviving spans can acquire invalid flanks at once, e.g.
        // replacing the middle of two _emphasized_ words with two lines.
        // Try only the outer edges of each run, independent of nesting depth.
        if replacement.contains('\n')
            && let (Some(&(left, _)), Some(&(_, right)), Some(&(next, _)), Some(&(_, last))) = (
                retained_flanking_closers.first(),
                retained_flanking_closers.last(),
                retained_flanking_openers.first(),
                retained_flanking_openers.last(),
            )
            && right < next
            && [left, right, next, last]
                .iter()
                .all(|&at| output.is_char_boundary(at))
        {
            for prefix in [&[right][..], &[left], &[left, right]] {
                for suffix in [&[next][..], &[last], &[next, last]] {
                    candidates.push([prefix, suffix].concat());
                }
            }
            preserve_surviving_styles = true;
        }
        let mut adjacent_flanking_boundaries = Vec::new();
        for adjacent in self
            .inline_wrappers
            .iter()
            .filter(|wrapper| inline_flanking_wrapper(original_source, &wrapper.source))
        {
            if adjacent.visual.start == changed_visual.end && adjacent.source.start >= source_end {
                // Replacing the separator before `_em_` can turn its opener
                // into an intraword underscore.
                let opener = shift_index(adjacent.source.start, delta);
                if output.is_char_boundary(opener) {
                    candidates.push(vec![opener]);
                    adjacent_flanking_boundaries.push(opener);
                }
            }
            if adjacent.visual.end == changed_visual.start
                && adjacent.source.end <= source_start
                && output.is_char_boundary(adjacent.source.end)
            {
                // Likewise, removing the separator after `_em_` can make
                // the closer literal beside the next word.
                candidates.push(vec![adjacent.source.end]);
                adjacent_flanking_boundaries.push(adjacent.source.end);
            }
        }
        let joins_formatted_spans = !changed_visual.is_empty()
            && self.inline_wrappers.iter().any(|wrapper| {
                wrapper.visual.end == changed_visual.start
                    && inline_flanking_wrapper(original_source, &wrapper.source)
            })
            && self.inline_wrappers.iter().any(|wrapper| {
                wrapper.visual.start == changed_visual.end
                    && inline_flanking_wrapper(original_source, &wrapper.source)
            })
            && edited_visual.chars().count() + changed_visual.len() == self.char_count();
        if joins_formatted_spans && output.is_char_boundary(source_start) {
            // Deleting a span can join two previously separate delimiter runs.
            // Keep both surrounding styles, with an invisible parsing boundary.
            candidates.push(vec![source_start]);
        }
        let paired_candidates_start = candidates.len();
        for wrapper in self
            .inline_wrappers
            .iter()
            .filter(|wrapper| inline_flanking_wrapper(original_source, &wrapper.source))
        {
            if changed_visual.start <= wrapper.visual.start
                && wrapper.visual.start < changed_visual.end
                && changed_visual.end < wrapper.visual.end
            {
                let closer =
                    shift_index(wrapper.content.end, delta)..shift_index(wrapper.source.end, delta);
                if output.get(closer.clone())
                    != original_source.get(wrapper.content.end..wrapper.source.end)
                {
                    continue;
                }
                for &(start, end) in retained_flanking_openers {
                    if end < closer.start
                        && output.is_char_boundary(start)
                        && output.is_char_boundary(end)
                    {
                        // The new opener flank and a nested closer run can
                        // both become ambiguous after the same edit.
                        candidates.extend([
                            vec![start, closer.start],
                            vec![end, closer.start],
                            vec![start, end, closer.start],
                        ]);
                    }
                }
            } else if wrapper.visual.start < changed_visual.start
                && changed_visual.start < wrapper.visual.end
                && wrapper.visual.end <= changed_visual.end
            {
                let opener = wrapper.source.start..wrapper.content.start;
                if output.get(opener.clone()) != original_source.get(opener.clone()) {
                    continue;
                }
                for &(start, end) in retained_flanking_closers {
                    if opener.end < start
                        && output.is_char_boundary(start)
                        && output.is_char_boundary(end)
                    {
                        candidates.extend([
                            vec![opener.end, end],
                            vec![opener.end, start],
                            vec![opener.end, start, end],
                        ]);
                    }
                }
            }
        }
        if !adjacent_flanking_boundaries.is_empty() {
            let combined: Vec<_> = candidates[paired_candidates_start..]
                .iter()
                .map(|positions| {
                    // The same replacement can also change the flank of an
                    // untouched child span bordering the edited text.
                    let mut positions = positions.clone();
                    positions.extend_from_slice(&adjacent_flanking_boundaries);
                    positions.sort_unstable();
                    positions.dedup();
                    positions
                })
                .collect();
            candidates.extend(combined);
        }
        if candidates.is_empty() && literal_underscores.is_empty() {
            return (Vec::new(), REPAIR, None);
        }
        preserve_surviving_styles |= candidates.len() > paired_candidates_start;
        let matches_edit = |candidate: &str| {
            let actual = Self::from_markdown_with_context(candidate, None, self.references.clone());
            if actual.text() != edited_visual {
                return false;
            }
            if !preserve_surviving_styles {
                return true;
            }
            let suffix_start = actual.char_count() - (self.char_count() - changed_visual.end);
            self.styles_in_visual_range(0..changed_visual.start)
                .eq(actual.styles_in_visual_range(0..changed_visual.start))
                && self
                    .styles_in_visual_range(changed_visual.end..self.char_count())
                    .eq(actual.styles_in_visual_range(suffix_start..actual.char_count()))
        };
        if matches_edit(output) {
            return (Vec::new(), REPAIR, None);
        }
        let repair_candidate_whitespace =
            |candidate: &mut String, positions: &[usize], syntax: &str| {
                // A single input can invalidate an adjacent delimiter and
                // lose its trailing whitespace. Validate both repairs together.
                if !replacement.ends_with([' ', '\t'])
                    || !(changed_visual.end == self.char_count()
                        || self.text.chars().nth(changed_visual.end) == Some('\n'))
                {
                    return None;
                }
                let adjusted_start = source_start
                    + positions
                        .iter()
                        .filter(|position| **position <= source_start)
                        .count()
                        * syntax.len();
                self.repair_collapsed_structural_space(
                    edited_visual,
                    changed_visual,
                    adjusted_start,
                    replacement,
                    candidate,
                )
            };
        if !literal_underscores.is_empty() {
            let mut candidate = String::with_capacity(output.len() + literal_underscores.len());
            let mut copied = 0;
            for &position in &literal_underscores {
                candidate.push_str(&output[copied..position]);
                candidate.push('\\');
                copied = position;
            }
            candidate.push_str(&output[copied..]);
            let whitespace =
                repair_candidate_whitespace(&mut candidate, &literal_underscores, "\\");
            if matches_edit(&candidate) {
                *output = candidate;
                return (literal_underscores, "\\", whitespace);
            }
        }
        for positions in candidates {
            let mut candidate = output.clone();
            for position in positions.iter().copied().rev() {
                candidate.insert_str(position, REPAIR);
            }
            let whitespace = repair_candidate_whitespace(&mut candidate, &positions, REPAIR);
            if matches_edit(&candidate) {
                *output = candidate;
                return (positions, REPAIR, whitespace);
            }
        }
        (Vec::new(), REPAIR, None)
    }

    fn styles_in_visual_range(
        &self,
        range: Range<usize>,
    ) -> impl Iterator<Item = VisualStyle> + '_ {
        self.runs.iter().flat_map(move |run| {
            let start = run.range.start.max(range.start);
            let end = run.range.end.min(range.end);
            std::iter::repeat_n(run.style, end.saturating_sub(start))
        })
    }

    pub(crate) fn link_at(&self, character: usize) -> bool {
        let at = self.runs.partition_point(|run| run.range.end <= character);
        self.runs
            .get(at)
            .is_some_and(|run| run.style.link && run.range.contains(&character))
    }

    pub fn runs_for(&self, edited: &str) -> Vec<VisualRun> {
        let Some(change) = text_change(&self.text, edited) else {
            return self.runs.clone();
        };
        let delta = change.new.len() as isize - change.old.len() as isize;
        let inserted_style = self.style_at(change.old.start);
        let mut runs = Vec::with_capacity(self.runs.len() + 1);

        for run in &self.runs {
            if run.range.start < change.old.start {
                push_run(
                    &mut runs,
                    run.range.start..run.range.end.min(change.old.start),
                    run.style,
                );
            }
        }
        push_run(&mut runs, change.new.clone(), inserted_style);
        for run in &self.runs {
            if run.range.end > change.old.end {
                let start = run.range.start.max(change.old.end);
                push_run(
                    &mut runs,
                    shift_index(start, delta)..shift_index(run.range.end, delta),
                    run.style,
                );
            }
        }

        runs
    }

    fn char_count(&self) -> usize {
        self.source_boundaries.len().saturating_sub(1)
    }

    fn anchor_source_cursor(&mut self, source_byte: usize) {
        let visual_index = self.visual_char_for_source_byte(source_byte);
        if let Some(boundary) = self.source_boundaries.get_mut(visual_index) {
            *boundary = source_byte;
        }
        if let Some(boundary) = self.source_left_boundaries.get_mut(visual_index) {
            // Insertion may be outside a hidden closer; deleting the visible
            // preceding character must still stop before that closer.
            *boundary = (*boundary).min(source_byte);
        }
    }

    fn collapse_source_range(
        &mut self,
        source_range: Range<usize>,
        source_anchor: usize,
        _style: VisualStyle,
    ) {
        let visual_start = self.visual_char_for_source_byte(source_range.start);
        let visual_end = self.visual_char_for_source_byte(source_range.end);
        if visual_start >= visual_end {
            return;
        }
        let start_byte = char_to_byte(&self.text, visual_start);
        let end_byte = char_to_byte(&self.text, visual_end);
        self.text.replace_range(start_byte..end_byte, "");
        let removed = visual_end - visual_start;
        self.source_left_boundaries
            .splice(visual_start..=visual_end, [source_anchor]);
        self.source_boundaries
            .splice(visual_start..=visual_end, [source_anchor]);
        self.runs = shift_or_split_runs(&self.runs, visual_start..visual_end, removed);
        self.atomic_ranges.retain_mut(|atomic| {
            if atomic.visual.end <= visual_start {
                true
            } else if atomic.visual.start >= visual_end {
                atomic.visual.start -= removed;
                atomic.visual.end -= removed;
                true
            } else {
                false
            }
        });
        self.inline_wrappers.retain_mut(|wrapper| {
            if wrapper.visual.end <= visual_start {
                true
            } else if wrapper.visual.start >= visual_end {
                wrapper.visual.start -= removed;
                wrapper.visual.end -= removed;
                true
            } else {
                false
            }
        });
    }

    fn style_at(&self, index: usize) -> VisualStyle {
        self.runs
            .iter()
            .find(|run| run.range.contains(&index))
            .or_else(|| self.runs.iter().rev().find(|run| run.range.end <= index))
            .or_else(|| self.runs.first())
            .map_or_else(VisualStyle::default, |run| run.style)
    }

    #[allow(clippy::too_many_arguments)]
    fn edited_source_byte(
        &self,
        edited: &str,
        visual_index: usize,
        change: &TextChange,
        source_start: usize,
        source_end: usize,
        delta: isize,
    ) -> usize {
        if change.old.is_empty() && (change.new.start..=change.new.end).contains(&visual_index) {
            // The insertion target may precede hidden line-end padding or
            // syntax. Both edges of the inserted text belong to that target,
            // not to the old boundary on the far side of hidden format tags.
            let replacement_start = char_to_byte(edited, change.new.start);
            return source_start
                + char_to_byte(
                    &edited[replacement_start..],
                    visual_index - change.new.start,
                );
        }
        if visual_index <= change.new.start {
            let old_byte = self.source_boundaries[visual_index.min(change.old.start)];
            return if source_start < source_end && (source_start..source_end).contains(&old_byte) {
                source_start
            } else {
                old_byte
            };
        }
        if visual_index >= change.new.end {
            let old_index = change.old.end + visual_index - change.new.end;
            let old_byte = self.source_boundaries[old_index.min(self.char_count())];
            return if source_start < source_end && (source_start..=source_end).contains(&old_byte) {
                shift_index(source_end, delta)
            } else if old_byte >= source_end {
                shift_index(old_byte, delta)
            } else {
                old_byte
            };
        }
        let replacement_start = char_to_byte(edited, change.new.start);
        let relative = char_to_byte(
            &edited[replacement_start..char_to_byte(edited, change.new.end)],
            visual_index - change.new.start,
        );
        source_start + relative
    }
}

fn has_odd_backslash_prefix(source: &str, boundary: usize) -> bool {
    source[..boundary]
        .bytes()
        .rev()
        .take_while(|byte| *byte == b'\\')
        .count()
        % 2
        == 1
}

fn encode_link_label_input(
    text: &str,
    encode_space: bool,
    references: &crate::markdown::ReferenceDefinitions,
) -> (String, Vec<usize>) {
    // Preserve complete new code, math, images and HTML. Entities are literal
    // text in code/math bodies, and reference images need the document context.
    let mut literal_ranges: Vec<_> = crate::markdown::events_with_references(text, references)
        .filter_map(|(event, range)| {
            matches!(
                event,
                Event::Code(_)
                    | Event::InlineMath(_)
                    | Event::DisplayMath(_)
                    | Event::InlineHtml(_)
                    | Event::Start(Tag::Image { .. })
            )
            .then_some(range)
        })
        .collect();
    // Start order lets one cursor cover the union of overlapping ranges, such
    // as code inside an image label, without rescanning every range per char.
    literal_ranges.sort_unstable_by_key(|range| range.start);
    let mut literal_range = 0;
    let mut encoded = String::with_capacity(text.len());
    let mut boundaries = Vec::with_capacity(text.chars().count() + 1);
    let mut input = text.char_indices().peekable();
    while let Some((byte, ch)) = input.next() {
        boundaries.push(encoded.len());
        while literal_ranges
            .get(literal_range)
            .is_some_and(|range| range.end <= byte)
        {
            literal_range += 1;
        }
        if literal_ranges
            .get(literal_range)
            .is_some_and(|range| range.contains(&byte))
        {
            encoded.push(ch);
            continue;
        }
        if ch == '\\'
            && input
                .peek()
                .is_some_and(|(_, next)| next.is_ascii_punctuation())
        {
            // Complete Markdown escapes keep their existing meaning even if
            // a later unmatched bracket requires protection of this input.
            encoded.push(ch);
            let (_, punctuation) = input.next().unwrap();
            boundaries.push(encoded.len());
            encoded.push(punctuation);
            continue;
        }
        match ch {
            '[' => encoded.push_str("&#91;"),
            ']' => encoded.push_str("&#93;"),
            '\\' => encoded.push_str("&#92;"),
            ' ' if encode_space => encoded.push_str("&#32;"),
            _ => encoded.push(ch),
        }
    }
    boundaries.push(encoded.len());
    (encoded, boundaries)
}

fn append_literal_inline_text(output: &mut String, text: &str) {
    for character in text.chars() {
        if character.is_ascii_punctuation() {
            output.push('\\');
        }
        output.push(character);
    }
}

fn trailing_reference_definition_tail(source: &str, last_event_end: usize) -> bool {
    let Some(tail) = source.get(last_event_end..) else {
        return false;
    };
    if tail.trim().is_empty() {
        return false;
    }
    let parser = Parser::new_ext(tail, parser_options());
    let has_definitions = parser.reference_definitions().iter().next().is_some();
    has_definitions && parser.into_offset_iter().next().is_none()
}

fn implicit_reference_expansion<'a>(
    source: &'a str,
    wrapper: &InlineWrapper,
) -> Option<(usize, &'a str, bool)> {
    if !wrapper.implicit_reference {
        return None;
    }
    let syntax = source.get(wrapper.source.clone())?;
    if !syntax.starts_with('[') || !syntax.ends_with(']') {
        return None;
    }
    if let Some(label) = syntax.strip_prefix('[')?.strip_suffix("][]") {
        return Some((wrapper.source.end - 1, label, false));
    }
    let label = syntax.strip_prefix('[')?.strip_suffix(']')?;
    if source.get(wrapper.source.end..)?.starts_with("[]") {
        Some((wrapper.source.end + 1, label, false))
    } else {
        Some((wrapper.source.end, label, true))
    }
}

fn autolink_content_stays_valid(content: &str) -> bool {
    let syntax = format!("<{content}>");
    // The parser is the authority on whether an edited angle span is still
    // an autolink. A partial link or HTML tag must not keep hidden brackets.
    Parser::new_ext(&syntax, parser_options())
        .into_offset_iter()
        .any(|(event, range)| {
            matches!(event, Event::Start(Tag::Link { .. })) && range == (0..syntax.len())
        })
}

fn inline_flanking_wrapper(source: &str, range: &Range<usize>) -> bool {
    source.get(range.clone()).is_some_and(|fragment| {
        ["***", "___", "**", "__", "~~", "*", "_"]
            .into_iter()
            .any(|delimiter| {
                fragment.len() >= delimiter.len() * 2
                    && fragment.starts_with(delimiter)
                    && fragment.ends_with(delimiter)
            })
    })
}

fn empty_inline_wrapper_at(
    source: &str,
    source_cursor: usize,
) -> Option<(Range<usize>, VisualStyle)> {
    for (delimiter, style) in [
        (
            "**",
            VisualStyle {
                strong: true,
                ..VisualStyle::default()
            },
        ),
        (
            "~~",
            VisualStyle {
                strikethrough: true,
                ..VisualStyle::default()
            },
        ),
        (
            "*",
            VisualStyle {
                emphasis: true,
                ..VisualStyle::default()
            },
        ),
        (
            "`",
            VisualStyle {
                code: true,
                ..VisualStyle::default()
            },
        ),
    ] {
        let Some(start) = source_cursor.checked_sub(delimiter.len()) else {
            continue;
        };
        let Some(end) = source_cursor.checked_add(delimiter.len()) else {
            continue;
        };
        if source.get(start..source_cursor) == Some(delimiter)
            && source.get(source_cursor..end) == Some(delimiter)
        {
            return Some((start..end, style));
        }
    }
    None
}

fn shift_or_split_runs(
    runs: &[VisualRun],
    removed: Range<usize>,
    removed_length: usize,
) -> Vec<VisualRun> {
    let mut output = Vec::with_capacity(runs.len());
    for run in runs {
        if run.range.end <= removed.start {
            push_run(&mut output, run.range.clone(), run.style);
        } else if run.range.start >= removed.end {
            push_run(
                &mut output,
                run.range.start - removed_length..run.range.end - removed_length,
                run.style,
            );
        } else {
            if run.range.start < removed.start {
                push_run(&mut output, run.range.start..removed.start, run.style);
            }
            if run.range.end > removed.end {
                push_run(
                    &mut output,
                    removed.start..run.range.end - removed_length,
                    run.style,
                );
            }
        }
    }
    output
}

fn inline_delimiters<'a>(syntax: &'a str, event: &Event<'_>) -> Option<(&'a str, &'a str)> {
    if let Event::Code(_) = event {
        let ticks = &syntax[..syntax.bytes().take_while(|b| *b == b'`').count()];
        Some((ticks, ticks))
    } else {
        crate::inline_format::InlineFormat::from_start(event).map(|kind| kind.delimiters(syntax))
    }
}

/// Coalesce matching inline spans when removing a paragraph boundary.
pub(crate) fn join_inline_paragraphs_range(source: &str, gap: Range<usize>) -> Range<usize> {
    fn edge_marker(source: &str, at_end: bool) -> String {
        let mut markers = Vec::new();
        for (event, range) in Parser::new_ext(source, parser_options()).into_offset_iter() {
            if (at_end && range.end != source.len()) || (!at_end && range.start != 0) {
                continue;
            }
            if let Some((open, close)) = inline_delimiters(&source[range.clone()], &event) {
                markers.push((range.start, if at_end { close } else { open }));
            }
        }
        markers.sort_by_key(|(at, _)| *at);
        if at_end {
            markers.reverse();
        }
        markers.into_iter().map(|(_, marker)| marker).collect()
    }
    let left_start = source[..gap.start].rfind("\n\n").map_or(0, |at| at + 2);
    let right_end = source[gap.end..]
        .find("\n\n")
        .map_or(source.len(), |at| gap.end + at);
    let left = edge_marker(&source[left_start..gap.start], true);
    let right = edge_marker(&source[gap.end..right_end], false);
    if !left.is_empty()
        && left == right
        && source[..gap.start].ends_with(&left)
        && source[gap.end..].starts_with(&right)
    {
        gap.start - left.len()..gap.end + right.len()
    } else {
        gap
    }
}

pub fn complete_visual_enter(
    source: &mut String,
    selection: Range<usize>,
    shift: bool,
) -> Range<usize> {
    let mut selection = selection;
    if shift {
        let inserted = ensure_hard_break_before_cursor(source, selection.end);
        selection =
            selection.start.saturating_add(inserted)..selection.end.saturating_add(inserted);
    }
    if shift || has_hard_break_before_cursor(source, selection.end) {
        selection
    } else if let Some(continued) = crate::editing::continue_markdown_line(source, selection.end) {
        continued
    } else {
        let byte = char_to_byte(source, selection.end);
        let newline = byte.saturating_sub(1);
        // Inline spans can cross a soft break, but Markdown cannot carry their
        // delimiters over a paragraph boundary. Close and reopen each span.
        let mut spans = Vec::new();
        for (event, range) in crate::inline_format::events(
            source,
            Parser::new_ext(source, parser_options()).into_offset_iter(),
        ) {
            if !(range.start < newline && byte < range.end) {
                continue;
            }
            if let Some((opening, closing)) = inline_delimiters(&source[range.clone()], &event) {
                let inner = range.start + opening.len()..range.end - closing.len();
                if inner.start < newline && byte < inner.end {
                    spans.push((range, opening, closing));
                }
            }
        }
        spans.sort_by_key(|(range, _, _)| (range.start, std::cmp::Reverse(range.end)));
        let opening = spans
            .iter()
            .map(|(_, opening, _)| *opening)
            .collect::<String>();
        let closing = spans
            .iter()
            .rev()
            .map(|(_, _, closing)| *closing)
            .collect::<String>();
        source.insert_str(byte, &format!("\n{opening}"));
        source.insert_str(newline, &closing);
        let added = 1 + opening.chars().count() + closing.chars().count();
        selection.start + added..selection.end + added
    }
}

/// Applies the same block semantics to batched input and widget input.
pub(crate) fn complete_block_enter(
    original: &str,
    source: &mut String,
    selection: Range<usize>,
    shift: bool,
) -> Range<usize> {
    if let Some(next) = complete_indented_code_on_enter(original, source, selection.clone()) {
        next
    } else if !shift
        && let Some(next) = complete_setext_heading_on_enter(original, source, selection.clone())
    {
        next
    } else if !shift && let Some(next) = complete_fenced_code_on_enter(source, selection.clone()) {
        next
    } else if is_fenced_code_block(original) {
        selection
    } else {
        complete_visual_enter(source, selection, shift)
    }
}

fn complete_indented_code_on_enter(
    original: &str,
    source: &mut String,
    selection: Range<usize>,
) -> Option<Range<usize>> {
    if !matches!(
        Parser::new_ext(original, parser_options()).next(),
        Some(Event::Start(Tag::CodeBlock(CodeBlockKind::Indented)))
    ) {
        return None;
    }
    let cursor = char_to_byte(source, selection.end);
    let newline = line_break_before(source, cursor)?.start;
    let line_start = source[..newline].rfind(['\r', '\n']).map_or(0, |at| at + 1);
    let indent = source[line_start..newline]
        .chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .collect::<String>();
    source.insert_str(cursor, &indent);
    let added = indent.chars().count();
    Some(selection.start + added..selection.end + added)
}

pub fn complete_fenced_code_on_enter(
    source: &mut String,
    selection: Range<usize>,
) -> Option<Range<usize>> {
    if !selection.is_empty() {
        return None;
    }
    let cursor_byte = char_to_byte(source, selection.end);
    if cursor_byte != source.len() {
        return None;
    }
    let before = source.get(..cursor_byte)?;
    let newline_start = line_break_before(source, cursor_byte)?.start;
    let line_start = before[..newline_start]
        .rfind(['\n', '\r'])
        .map_or(0, |index| index + 1);
    let line = &before[line_start..newline_start];
    let trimmed = line.trim_start_matches([' ', '\t']);
    let fence_character = trimmed.chars().next()?;
    if !matches!(fence_character, '`' | '~') {
        return None;
    }
    let fence_length = trimmed
        .chars()
        .take_while(|character| *character == fence_character)
        .count();
    if fence_length < 3 {
        return None;
    }
    let indentation = &line[..line.len() - trimmed.len()];
    let closing = fence_character.to_string().repeat(fence_length);
    source.insert_str(cursor_byte, &format!("\n{indentation}{closing}"));
    Some(selection)
}

fn complete_setext_heading_on_enter(
    original: &str,
    source: &mut String,
    selection: Range<usize>,
) -> Option<Range<usize>> {
    let (Event::Start(Tag::Heading { .. }), heading) = Parser::new_ext(original, parser_options())
        .into_offset_iter()
        .next()?
    else {
        return None;
    };
    let end = original[..heading.end].trim_end_matches(['\r', '\n']).len();
    let underline_start = original[..end].rfind(['\r', '\n'])? + 1;
    let underline = &original[underline_start..end];
    let marker = underline.trim();
    if underline_start <= heading.start
        || marker.is_empty()
        || !(marker.bytes().all(|byte| byte == b'-') || marker.bytes().all(|byte| byte == b'='))
    {
        return None;
    }
    let separator = line_break_before(original, underline_start)?;
    let tail = &original[separator.start..];
    // Only relocate an unchanged underline after an edit in the heading body.
    if !source.ends_with(tail) {
        return None;
    }
    let selection = complete_visual_enter(source, selection, false);
    let cursor = char_to_byte(source, selection.end);
    let Some(split) = source[..cursor].rfind("\n\n") else {
        return Some(selection);
    };
    let old_underline = source.len() - tail.len();
    if split >= old_underline || source[..split].trim().is_empty() {
        return Some(selection);
    }
    // Inline spans have now been closed/reopened around the paragraph break.
    // Keep the original underline with the preceding heading, not its tail.
    source.replace_range(old_underline..old_underline + end - separator.start, "");
    let suffix = format!("\n{underline}");
    source.insert_str(split, &suffix);
    let added = suffix.chars().count();
    Some(selection.start + added..selection.end + added)
}

/// Turns a freshly typed bare fence into an immediately editable code block.
///
/// A visual editor cannot leave the cursor on Markdown's hidden info-string
/// line: the next text would be accepted by the source parser but remain
/// invisible. Pairing the fence as soon as its third marker is typed places
/// the cursor on the first code line instead.
pub fn complete_bare_fenced_code_after_typing(
    source: &mut String,
    selection: Range<usize>,
) -> Option<Range<usize>> {
    if !selection.is_empty() {
        return None;
    }
    // egui can report the pre-reflow cursor for the frame in which the third
    // marker turns a plain TextEdit into a fenced-code TextEdit. The source is
    // authoritative here: a bare final fence is unambiguous even if that
    // transient cursor still points one character earlier.
    let cursor_byte = source.len();
    let line_start = source[..cursor_byte]
        .rfind(['\n', '\r'])
        .map_or(0, |index| index + 1);
    if has_unclosed_fenced_code(&source[..line_start]) {
        return None;
    }
    let line = &source[line_start..cursor_byte];
    let (indentation, fence_character, fence_length, info) = parse_fence_line(line)?;
    if fence_length < 3 || !info.is_empty() {
        return None;
    }

    let closing = fence_character.to_string().repeat(fence_length);
    source.insert_str(cursor_byte, &format!("\n\n{indentation}{closing}"));
    let body_cursor = source[..cursor_byte].chars().count() + 1;
    Some(body_cursor..body_cursor)
}

/// Consumes a closing fence typed in front of the hidden auto-paired fence and
/// leaves the caret in a normal paragraph after the code block.
pub fn consume_paired_fenced_code_closer(
    source: &mut String,
    _selection: Range<usize>,
) -> Option<Range<usize>> {
    // The third marker changes the parser's block structure in the same frame,
    // so egui may still report a cursor or selection from the previous
    // two-marker line. Detect the unambiguous pair of adjacent matching
    // closers at EOF from the source instead.
    let duplicate_end = source.trim_end_matches([' ', '\t']).len();
    let duplicate_start = source[..duplicate_end]
        .rfind(['\n', '\r'])
        .map_or(0, |index| index + 1);
    let duplicate_break = line_break_before(source, duplicate_start)?;
    let typed_end = duplicate_break.start;
    let typed_start = source[..typed_end]
        .rfind(['\n', '\r'])
        .map_or(0, |index| index + 1);

    let (_, typed_character, typed_length, typed_info) =
        parse_fence_line(&source[typed_start..typed_end])?;
    if !typed_info.is_empty() {
        return None;
    }
    let opening_end = source.find(['\n', '\r'])?;
    let (_, opening_character, opening_length, _) = parse_fence_line(&source[..opening_end])?;
    if typed_character != opening_character || typed_length < opening_length {
        return None;
    }

    let (_, duplicate_character, duplicate_length, duplicate_info) =
        parse_fence_line(&source[duplicate_start..duplicate_end])?;
    if duplicate_character != opening_character
        || duplicate_length < opening_length
        || !duplicate_info.is_empty()
        || !source[duplicate_end..].trim().is_empty()
    {
        return None;
    }

    source.replace_range(typed_end.., "\n\n");
    let cursor = source.chars().count();
    Some(cursor..cursor)
}

/// Makes the paragraph after a completed fenced block addressable by keyboard.
pub fn paragraph_after_fenced_code(source: &mut String) -> Option<Range<usize>> {
    let opening_end = source.find(['\n', '\r'])?;
    let (_, opening_character, opening_length, _) = parse_fence_line(&source[..opening_end])?;
    let mut line_start = skip_one_line_break(source, opening_end)?;
    while line_start <= source.len() {
        let line_end = source[line_start..]
            .find(['\n', '\r'])
            .map_or(source.len(), |offset| line_start + offset);
        if let Some((_, character, length, info)) = parse_fence_line(&source[line_start..line_end])
            && character == opening_character
            && length >= opening_length
            && info.is_empty()
            && source[line_end..].trim().is_empty()
        {
            let first_line_start = if let Some(start) = skip_one_line_break(source, line_end) {
                start
            } else {
                source.push_str("\n\n");
                let cursor = source.chars().count();
                return Some(cursor..cursor);
            };
            let paragraph_start = if let Some(start) = skip_one_line_break(source, first_line_start)
            {
                start
            } else {
                source.insert(first_line_start, '\n');
                first_line_start + 1
            };
            let cursor = source[..paragraph_start].chars().count();
            return Some(cursor..cursor);
        }
        if line_end == source.len() {
            break;
        }
        line_start = skip_one_line_break(source, line_end)?;
    }
    None
}

pub fn fenced_code_language(source: &str) -> Option<&str> {
    let opening_end = source.find(['\n', '\r']).unwrap_or(source.len());
    let (_, _, _, info) = parse_fence_line(&source[..opening_end])?;
    (!info.is_empty()).then_some(info)
}

pub(crate) fn is_fenced_code_block(source: &str) -> bool {
    parse_fence_line(source.lines().next().unwrap_or_default())
        .is_some_and(|(_, _, length, _)| length >= 3)
}

/// Returns only the editable body of a complete fenced code block.
///
/// The opening/closing markers and the structural line break immediately
/// before the closing marker are intentionally excluded. This is the text a
/// user expects the code-block copy button to place on the clipboard.
pub fn fenced_code_content(source: &str) -> Option<&str> {
    let opening_end = source.find(['\n', '\r'])?;
    let (_, opening_character, opening_length, _) = parse_fence_line(&source[..opening_end])?;
    if opening_length < 3 {
        return None;
    }
    let body_start = skip_one_line_break(source, opening_end)?;
    let mut line_start = body_start;
    while line_start <= source.len() {
        let line_end = source[line_start..]
            .find(['\n', '\r'])
            .map_or(source.len(), |offset| line_start + offset);
        if let Some((_, character, length, info)) = parse_fence_line(&source[line_start..line_end])
            && character == opening_character
            && length >= opening_length
            && info.is_empty()
        {
            let content_end = if line_start > body_start {
                line_break_before(source, line_start)
                    .filter(|line_break| line_break.start >= body_start)
                    .map_or(line_start, |line_break| line_break.start)
            } else {
                line_start
            };
            return source.get(body_start..content_end);
        }
        if line_end == source.len() {
            break;
        }
        line_start = skip_one_line_break(source, line_end)?;
    }
    None
}

pub fn move_across_hidden_inline_code_boundary(
    source: &str,
    selection: Range<usize>,
    move_left: bool,
    move_right: bool,
) -> Option<Range<usize>> {
    if !selection.is_empty() || move_left == move_right {
        return None;
    }
    let selection = clamp_range(selection, source.chars().count());
    let cursor_byte = char_to_byte(source, selection.start);

    Parser::new_ext(source, parser_options())
        .into_offset_iter()
        .find_map(|(event, syntax_range)| {
            if !matches!(event, Event::Code(_)) {
                return None;
            }
            let (syntax_range, content_range) =
                crate::markdown::inline_code_source_ranges(source, syntax_range)?;
            let target_byte = if move_left && cursor_byte == syntax_range.end {
                content_range.end
            } else if move_right && cursor_byte == syntax_range.start {
                content_range.start
            } else {
                return None;
            };
            let target = source[..target_byte].chars().count();
            Some(target..target)
        })
}

fn ensure_hard_break_before_cursor(source: &mut String, cursor: usize) -> usize {
    let cursor_byte = char_to_byte(source, cursor);
    let Some(newline) = line_break_before(source, cursor_byte) else {
        return 0;
    };
    let newline_start = newline.start;
    if source[..newline_start].ends_with('\\') {
        return 0;
    }
    let line_start = source[..newline_start].rfind('\n').map_or(0, |at| at + 1);
    if source[line_start..newline_start].trim().is_empty() {
        // A spaces-only Markdown line separates paragraphs even when it ends
        // in two spaces. A backslash keeps consecutive hard breaks in one block.
        source.insert(newline_start, '\\');
        return 1;
    }
    let spaces = source[..newline_start]
        .bytes()
        .rev()
        .take_while(|byte| *byte == b' ')
        .take(2)
        .count();
    let inserted = 2usize.saturating_sub(spaces);
    if inserted > 0 {
        source.insert_str(newline_start, &" ".repeat(inserted));
    }
    inserted
}

fn has_hard_break_before_cursor(source: &str, cursor: usize) -> bool {
    let cursor_byte = char_to_byte(source, cursor);
    let Some(newline) = line_break_before(source, cursor_byte) else {
        return false;
    };
    let newline_start = newline.start;
    let line_start = source[..newline_start].rfind('\n').map_or(0, |at| at + 1);
    !source[line_start..newline_start].trim().is_empty()
        && (source[..newline_start].ends_with("  ") || source[..newline_start].ends_with('\\'))
}

fn parse_fence_line(line: &str) -> Option<(&str, char, usize, &str)> {
    let indentation_length = line.bytes().take_while(|byte| *byte == b' ').count();
    if indentation_length > 3 || line.as_bytes().get(indentation_length) == Some(&b'\t') {
        return None;
    }
    let indentation = &line[..indentation_length];
    let marker_text = &line[indentation_length..];
    let fence_character = marker_text.chars().next()?;
    if !matches!(fence_character, '`' | '~') {
        return None;
    }
    let fence_length = marker_text
        .chars()
        .take_while(|character| *character == fence_character)
        .count();
    let marker_bytes = fence_character.len_utf8() * fence_length;
    let info = marker_text[marker_bytes..].trim();
    if fence_character == '`' && info.contains('`') {
        return None;
    }
    Some((indentation, fence_character, fence_length, info))
}

fn skip_one_line_break(source: &str, at: usize) -> Option<usize> {
    match source.as_bytes().get(at..) {
        Some([b'\r', b'\n', ..]) => Some(at + 2),
        Some([b'\r' | b'\n', ..]) => Some(at + 1),
        _ => None,
    }
}

/// A closing fence must use the same marker, be at least as long, and
/// carry no info string. Both source colors and writing-mode completion
/// follow this state, including for a fence outside the visible lines.
#[derive(Clone, Copy, Default)]
pub(crate) struct CodeFence(Option<(char, usize)>);

impl CodeFence {
    pub(crate) fn advance(&mut self, line: &str) {
        let Some((_, character, length, info)) = parse_fence_line(line) else {
            return;
        };
        if length < 3 {
            return;
        }
        match self.0 {
            None => self.0 = Some((character, length)),
            Some((opening_character, opening_length))
                if character == opening_character
                    && length >= opening_length
                    && info.is_empty() =>
            {
                self.0 = None
            }
            Some(_) => {}
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.0.is_some()
    }
}

fn has_unclosed_fenced_code(source: &str) -> bool {
    let mut fence = CodeFence::default();
    for line in source.lines() {
        fence.advance(line);
    }
    fence.is_open()
}

struct ProjectionBuilder {
    text: String,
    source_left_boundaries: Vec<usize>,
    source_boundaries: Vec<usize>,
    runs: Vec<VisualRun>,
    atomic_ranges: Vec<AtomicVisualRange>,
    inline_wrapper_stack: Vec<PendingInlineWrapper>,
    inline_wrappers: Vec<InlineWrapper>,
}

impl ProjectionBuilder {
    /// Every visible character appends one boundary. Reuse that count instead
    /// of scanning the growing UTF-8 text for each Markdown event.
    fn char_count(&self) -> usize {
        self.source_boundaries.len() - 1
    }

    fn new() -> Self {
        Self {
            text: String::new(),
            source_left_boundaries: vec![0],
            source_boundaries: vec![0],
            runs: Vec::new(),
            atomic_ranges: Vec::new(),
            inline_wrapper_stack: Vec::new(),
            inline_wrappers: Vec::new(),
        }
    }

    fn finish(
        mut self,
        source: &str,
        trailing_container_block: bool,
        trailing_fenced_code_block: bool,
        hidden_reference_tail: Option<usize>,
    ) -> VisualProjection {
        while self.text.ends_with('\n') {
            let newline = self.char_count() - 1;
            let start = self.source_boundaries[newline];
            let end = self.source_boundaries[newline + 1];
            let maps_source_line_break = source
                .get(start..end)
                .is_some_and(|mapped| mapped.bytes().any(|byte| matches!(byte, b'\n' | b'\r')));
            if maps_source_line_break {
                break;
            }
            self.text.pop();
            self.source_left_boundaries.pop();
            self.source_boundaries.pop();
        }

        if trailing_fenced_code_block && self.text.ends_with('\n') {
            // pulldown-cmark includes the mandatory line terminator before a
            // closing fence in the code text. It terminates the final code
            // line, but is not itself an editable blank line.
            self.text.pop();
            self.source_left_boundaries.pop();
            self.source_boundaries.pop();
        }

        let trailing_breaks = trailing_line_break_ranges(source);
        let collapsed_breaks = usize::from(trailing_container_block && trailing_breaks.len() >= 2);
        let mut represented_breaks = 0usize;
        let trailing_visual_start = self.char_count().saturating_sub(
            self.text
                .chars()
                .rev()
                .take_while(|character| *character == '\n')
                .count(),
        );
        for visual_index in trailing_visual_start..self.char_count() {
            let boundary = self.source_boundaries[visual_index + 1];
            if let Some(relative) = trailing_breaks[represented_breaks..]
                .iter()
                .position(|range| range.end == boundary)
            {
                represented_breaks += relative + 1;
            }
        }

        if collapsed_breaks == 1 && represented_breaks >= 1 {
            let collapsed_boundary = trailing_breaks[1].end;
            self.set_current_boundary(collapsed_boundary);
            represented_breaks = represented_breaks.max(2);
        }

        let trimmed_length = self.char_count();
        self.runs.retain_mut(|run| {
            run.range.end = run.range.end.min(trimmed_length);
            run.range.start < run.range.end
        });
        let first_unrepresented = represented_breaks.max(collapsed_breaks);
        for line_break in trailing_breaks.iter().skip(first_unrepresented) {
            let previous_boundary = self.source_boundaries.last().copied().unwrap_or_default();
            if line_break.end <= previous_boundary {
                // A bare CR can already be present in parser text rather than
                // a SoftBreak event. Do not project that source break twice.
                continue;
            }
            let visual_start = self.char_count();
            self.text.push('\n');
            let boundary = line_break.end;
            self.source_left_boundaries.push(boundary);
            self.source_boundaries.push(boundary);
            push_run(
                &mut self.runs,
                visual_start..visual_start + 1,
                VisualStyle::default(),
            );
        }
        self.append_trailing_editable_whitespace(source);
        if let Some(tail_start) = hidden_reference_tail {
            // The blank line before trailing reference definitions exists
            // only to keep their Markdown syntax separate. Showing it as an
            // editable final line lets Backspace merge the definition into
            // the paragraph and expose raw link syntax.
            while self
                .text
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace)
                && self.source_boundaries.last().copied().unwrap_or_default() >= tail_start
            {
                self.text.pop();
                self.source_left_boundaries.pop();
                self.source_boundaries.pop();
            }
        }
        let length = self.char_count();
        self.runs.retain_mut(|run| {
            run.range.end = run.range.end.min(length);
            run.range.start < run.range.end
        });
        self.atomic_ranges.retain_mut(|atomic| {
            atomic.visual.end = atomic.visual.end.min(length);
            atomic.visual.start < atomic.visual.end
        });
        VisualProjection {
            references: Default::default(),
            text: self.text,
            source_left_boundaries: self.source_left_boundaries,
            source_boundaries: self.source_boundaries,
            runs: self.runs,
            atomic_ranges: self.atomic_ranges,
            inline_wrappers: self.inline_wrappers,
        }
    }

    fn begin_inline_wrapper(&mut self, source_start: usize, implicit_reference: bool) {
        self.inline_wrapper_stack.push(PendingInlineWrapper {
            visual_start: self.char_count(),
            source_start,
            content: None,
            implicit_reference,
        });
    }

    fn record_inline_content(&mut self, range: Range<usize>) {
        if let Some(wrapper) = self.inline_wrapper_stack.last_mut() {
            if let Some(content) = &mut wrapper.content {
                content.start = content.start.min(range.start);
                content.end = content.end.max(range.end);
            } else {
                wrapper.content = Some(range);
            }
        }
    }

    fn append_source_line_breaks_until(
        &mut self,
        source: &str,
        source_end: usize,
        style: VisualStyle,
    ) {
        let mut cursor = self
            .source_boundaries
            .last()
            .copied()
            .unwrap_or_default()
            .min(source_end);
        while cursor < source_end {
            let line_break_end = match source.as_bytes().get(cursor..) {
                Some([b'\r', b'\n', ..]) => Some(cursor + 2),
                Some([b'\r' | b'\n', ..]) => Some(cursor + 1),
                Some(_) => None,
                None => break,
            };
            if let Some(line_break_end) = line_break_end {
                let visual_start = self.char_count();
                self.text.push('\n');
                self.source_left_boundaries.push(line_break_end);
                self.source_boundaries.push(line_break_end);
                push_run(&mut self.runs, visual_start..visual_start + 1, style);
                cursor = line_break_end;
            } else {
                cursor += source[cursor..].chars().next().map_or(1, char::len_utf8);
            }
        }
    }

    fn end_inline_wrapper(&mut self, source_end: usize) {
        let Some(PendingInlineWrapper {
            visual_start,
            source_start,
            content,
            implicit_reference,
        }) = self.inline_wrapper_stack.pop()
        else {
            return;
        };
        self.record_inline_content(source_start..source_end);
        let visual_end = self.char_count();
        if visual_start < visual_end
            && source_start < source_end
            && let Some(content) = content
        {
            self.inline_wrappers.push(InlineWrapper {
                visual: visual_start..visual_end,
                source: source_start..source_end,
                content,
                implicit_reference,
            });
        }
    }

    fn append_container_prefix(&mut self, source: &str, source_start: usize, format: FormatState) {
        // Indentation before a row's first pipe belongs to the table syntax.
        // Moving those spaces into the first value shifts every caret in it.
        if format.table > 0 && format.quote == 0 {
            return;
        }
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            return;
        }
        let line_start = source[..source_start]
            // CommonMark also treats a standalone CR as a line ending. Looking
            // past it would replay the previous line's indentation and map the
            // new visual line backwards into that earlier source prefix.
            .rfind(['\r', '\n'])
            .map_or(0, |index| index + 1);
        let raw = &source[line_start..source_start];
        let (mut consumed, _) = container_prefix(raw);
        if format.quote > 0 && format.code > 0 {
            // Indented code events already render the whitespace consumed
            // after the final quote marker, including tab expansion. Replaying
            // that source prefix here would display the indentation twice.
            if let Some(marker) = raw[..consumed].rfind('>') {
                consumed = marker + 2;
            }
        }
        if consumed > 0 {
            self.append_container_prefix_segments(
                source,
                line_start..line_start + consumed,
                marker_style(format),
            );
        }
    }

    fn append_container_prefix_at_line_start(
        &mut self,
        source: &str,
        line_start: usize,
        next_content_start: Option<usize>,
        format: FormatState,
    ) {
        if line_start >= source.len() || !self.text.ends_with('\n') {
            return;
        }
        let line_end = source[line_start..]
            .find('\n')
            .map_or(source.len(), |offset| line_start + offset);
        // Prefixes cannot consume source owned by the next parser event. In a
        // lazy paragraph continuation, an indented `>` may be literal text.
        let prefix_end =
            next_content_start.map_or(line_end, |start| start.clamp(line_start, line_end));
        let (consumed, _) = container_prefix(&source[line_start..prefix_end]);
        if consumed > 0 {
            self.append_container_prefix_segments(
                source,
                line_start..line_start + consumed,
                marker_style(format),
            );
        }
    }

    fn append_trailing_container_line(&mut self, source: &str) {
        let mut line_start = 0usize;
        let mut candidate = None;
        for line in source.split_inclusive(['\r', '\n']) {
            let content = line.trim_end_matches(['\r', '\n']);
            if !content.is_empty() {
                candidate = Some((line_start, content));
            }
            line_start += line.len();
        }
        if line_start < source.len() {
            let content = &source[line_start..];
            if !content.is_empty() {
                candidate = Some((line_start, content));
            }
        }
        let Some((line_start, content)) = candidate else {
            return;
        };
        let (consumed, visual) = container_prefix(content);
        let already_mapped = self
            .source_boundaries
            .last()
            .is_some_and(|boundary| *boundary >= line_start + consumed);
        if consumed == content.len() && visual.contains('│') && !already_mapped {
            let mut style = VisualStyle {
                quote: true,
                ..VisualStyle::default()
            };
            style.marker = true;
            self.ensure_line_break(line_start, style);
            self.append_container_prefix_segments(source, line_start..line_start + consumed, style);
        }
    }

    fn append_container_prefix_segments(
        &mut self,
        source: &str,
        range: Range<usize>,
        style: VisualStyle,
    ) {
        let raw = &source[range.clone()];
        let mut cursor = 0usize;
        while cursor < raw.len() {
            let whitespace = raw[cursor..]
                .bytes()
                .take_while(|byte| matches!(byte, b' ' | b'\t'))
                .count();
            if whitespace > 0 {
                let segment = range.start + cursor..range.start + cursor + whitespace;
                self.append_marker(source, &raw[cursor..cursor + whitespace], segment, style);
                cursor += whitespace;
            }
            if raw[cursor..].starts_with("> ") || raw[cursor..].starts_with(">\t") {
                let segment = range.start + cursor..range.start + cursor + 2;
                self.append_container_marker(source, "│ ", segment, style);
                cursor += 2;
            } else {
                break;
            }
        }
        debug_assert_eq!(cursor, raw.len());
    }

    fn append_trailing_editable_whitespace(&mut self, source: &str) {
        let trailing_start = source.trim_end_matches([' ', '\t']).len();
        if trailing_start == source.len() {
            return;
        }
        if !source[..trailing_start].is_empty() && self.text.is_empty() {
            return;
        }
        let source_whitespace = &source[trailing_start..];
        let visible_whitespace = self
            .text
            .bytes()
            .rev()
            .take_while(|byte| matches!(byte, b' ' | b'\t'))
            .count()
            .min(source_whitespace.len());
        if visible_whitespace == source_whitespace.len() {
            return;
        }
        // A parser event can consume leading tabs of the trailing whitespace,
        // for example when tabs complete a thematic break. Do not replay
        // characters that the preceding visual element already mapped.
        let unmapped_start = (trailing_start + visible_whitespace)
            .max(self.source_boundaries.last().copied().unwrap_or_default());
        if unmapped_start == source.len() {
            return;
        }

        self.append_mapped(
            source,
            &source[unmapped_start..],
            unmapped_start..source.len(),
            VisualStyle::default(),
        );
    }

    fn append_mapped(
        &mut self,
        source: &str,
        rendered: &str,
        range: Range<usize>,
        style: VisualStyle,
    ) {
        self.record_inline_content(range.clone());
        if rendered.is_empty() {
            return;
        }
        let fragment = &source[range.clone()];
        if let Some(relative_start) = fragment.find(rendered) {
            let source_start = range.start + relative_start;
            self.set_current_boundary(source_start);
            let visual_start = self.char_count();
            self.text.push_str(rendered);
            let mut consumed = 0usize;
            for character in rendered.chars() {
                consumed += character.len_utf8();
                let boundary = source_start + consumed;
                self.source_left_boundaries.push(boundary);
                self.source_boundaries.push(boundary);
            }
            let visual_end = self.char_count();
            push_run(&mut self.runs, visual_start..visual_end, style);
            return;
        }
        self.append_transformed(source, rendered, range, style);
    }

    fn append_inline_code_body(
        &mut self,
        source: &str,
        rendered: &str,
        range: Range<usize>,
        style: VisualStyle,
    ) {
        let raw = &source[range.clone()];
        if !raw
            .chars()
            .map(normalized_inline_code_char)
            .eq(rendered.chars())
        {
            // Keep the unselected visible characters even if a future parser
            // normalization cannot be mapped character by character.
            self.append_transformed_with_kind(
                source,
                rendered,
                range,
                style,
                AtomicVisualKind::InlineCodeBody,
            );
            return;
        }
        self.record_inline_content(range.clone());
        self.set_current_boundary(range.start);
        let visual_start = self.char_count();
        self.text.push_str(rendered);
        let mut source_byte = range.start;
        for character in raw.chars() {
            source_byte += character.len_utf8();
            self.source_left_boundaries.push(source_byte);
            self.source_boundaries.push(source_byte);
        }
        let visual_end = self.char_count();
        push_run(&mut self.runs, visual_start..visual_end, style);
    }

    fn append_text_with_footnote_references(
        &mut self,
        source: &str,
        mut rendered: &str,
        mut range: Range<usize>,
        style: VisualStyle,
        references: &[Range<usize>],
        source_selection: Option<&Range<usize>>,
    ) {
        // The parser omits a backslash escape from the Text event's range.
        // Map it with its punctuation so replacement cannot leave a stray
        // escape behind or let that escape consume the newly inserted text.
        // Already mapped backslashes belong to preceding escape pairs; only
        // an unconsumed byte in the gap can escape the current punctuation.
        if rendered
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_punctuation)
            && source[range.clone()].starts_with(&rendered[..1])
            && range.start > self.source_boundaries.last().copied().unwrap_or_default()
            && source.as_bytes().get(range.start - 1) == Some(&b'\\')
        {
            self.append_transformed(
                source,
                &rendered[..1],
                range.start - 1..range.start + 1,
                style,
            );
            range.start += 1;
            rendered = &rendered[1..];
        }
        let first = references.partition_point(|reference| reference.end <= range.start);
        let count = references[first..].partition_point(|reference| reference.start < range.end);
        let overlapping = &references[first..first + count];
        if overlapping.is_empty() {
            let syntax = &source[range.clone()];
            if syntax.starts_with('&') && syntax.ends_with(';') && syntax != rendered {
                // Even when the decoded text occurs inside the entity name
                // (e.g. &amp; or &fjlig;), it is not a literal source slice.
                self.append_transformed(source, rendered, range, style);
            } else {
                self.append_mapped(source, rendered, range, style);
            }
            return;
        }

        let mut cursor = range.start;
        for reference in overlapping {
            if cursor < reference.start {
                self.append_mapped(
                    source,
                    &source[cursor..reference.start],
                    cursor..reference.start,
                    style,
                );
            }
            if range.start <= reference.start {
                let label = &source[reference.start + 2..reference.end - 1];
                let mut reference_style = style;
                reference_style.link = true;
                reference_style.footnote = true;
                self.append_footnote_reference(
                    source,
                    label,
                    reference.clone(),
                    reference_style,
                    source_selection,
                );
            }
            cursor = cursor.max(reference.end);
        }
        if cursor < range.end {
            self.append_mapped(source, &source[cursor..range.end], cursor..range.end, style);
        }
    }

    fn append_revealed_inline_code(
        &mut self,
        source: &str,
        syntax_range: Range<usize>,
        content_range: Range<usize>,
        style: VisualStyle,
    ) {
        let mut marker_style = style;
        marker_style.marker = true;
        if syntax_range.start < content_range.start {
            self.append_mapped(
                source,
                &source[syntax_range.start..content_range.start],
                syntax_range.start..content_range.start,
                marker_style,
            );
        }
        if content_range.start < content_range.end {
            self.append_mapped(
                source,
                &source[content_range.clone()],
                content_range.clone(),
                style,
            );
        }
        if content_range.end < syntax_range.end {
            self.append_mapped(
                source,
                &source[content_range.end..syntax_range.end],
                content_range.end..syntax_range.end,
                marker_style,
            );
        }
    }

    fn append_footnote_reference(
        &mut self,
        source: &str,
        label: &str,
        source_range: Range<usize>,
        style: VisualStyle,
        source_selection: Option<&Range<usize>>,
    ) {
        if source_selection
            .is_some_and(|selection| selection_reveals_hidden_source(selection, &source_range))
        {
            let mut revealed_style = style;
            revealed_style.marker = true;
            self.append_mapped(
                source,
                &source[source_range.clone()],
                source_range,
                revealed_style,
            );
        } else {
            self.append_transformed(source, &format!("〔{label}〕"), source_range, style);
        }
    }

    fn append_html(
        &mut self,
        source: &str,
        source_range: Range<usize>,
        style: VisualStyle,
        source_selection: Option<&Range<usize>>,
    ) {
        let tags = html_tag_ranges(&source[source_range.clone()], source_range.start);
        let mut visible_cursor = source_range.start;
        let mut has_visible_text = false;
        for tag in &tags {
            has_visible_text |= !source[visible_cursor..tag.start].trim().is_empty();
            visible_cursor = tag.end;
        }
        has_visible_text |= !source[visible_cursor..source_range.end].trim().is_empty();
        let tag_only_block =
            !has_visible_text && source_range.start == 0 && source_range.end == source.len();
        if tag_only_block && source_selection.is_none() {
            self.append_marker(source, "◇ HTML", source_range, style);
            return;
        }
        let reveal_tag_only_html = source_selection.is_some() && tag_only_block;

        let mut cursor = source_range.start;
        for tag in tags {
            if cursor < tag.start {
                self.append_mapped(source, &source[cursor..tag.start], cursor..tag.start, style);
            }
            if reveal_tag_only_html
                || source_selection
                    .is_some_and(|selection| selection_reveals_hidden_source(selection, &tag))
            {
                let mut marker = style;
                marker.marker = true;
                self.append_mapped(source, &source[tag.clone()], tag.clone(), marker);
            } else {
                self.set_current_boundary(tag.end);
            }
            cursor = tag.end;
        }
        if cursor < source_range.end {
            self.append_mapped(
                source,
                &source[cursor..source_range.end],
                cursor..source_range.end,
                style,
            );
        }
    }

    fn append_transformed(
        &mut self,
        source: &str,
        rendered: &str,
        source_range: Range<usize>,
        style: VisualStyle,
    ) {
        self.append_transformed_with_kind(
            source,
            rendered,
            source_range,
            style,
            AtomicVisualKind::Generic,
        );
    }

    fn append_transformed_with_kind(
        &mut self,
        source: &str,
        rendered: &str,
        source_range: Range<usize>,
        style: VisualStyle,
        kind: AtomicVisualKind,
    ) {
        self.record_inline_content(source_range.clone());
        if rendered.is_empty() {
            self.set_current_boundary(source_range.end);
            return;
        }
        self.set_current_boundary(source_range.start);
        let rendered_chars = rendered.chars().count();
        let visual_start = self.char_count();
        self.text.push_str(rendered);
        let source_boundaries = source[source_range.clone()]
            .char_indices()
            .map(|(index, _)| source_range.start + index)
            .chain(std::iter::once(source_range.end))
            .collect::<Vec<_>>();
        for index in 1..=rendered_chars {
            let source_index = index * source_boundaries.len().saturating_sub(1) / rendered_chars;
            let boundary = source_boundaries[source_index];
            self.source_left_boundaries.push(boundary);
            self.source_boundaries.push(boundary);
        }
        let visual_end = self.char_count();
        // Identity-mapped text is editable character by character, even when
        // it is styled as a container marker (for example leading spaces).
        // Only genuinely transformed syntax needs atomic replacement.
        if !source_range.is_empty() && rendered != &source[source_range.clone()] {
            self.atomic_ranges.push(AtomicVisualRange {
                visual: visual_start..visual_end,
                source: source_range,
                kind,
            });
        }
        push_run(&mut self.runs, visual_start..visual_end, style);
    }

    fn append_marker(
        &mut self,
        source: &str,
        rendered: &str,
        source_range: Range<usize>,
        mut style: VisualStyle,
    ) {
        style.marker = true;
        self.append_transformed(source, rendered, source_range, style);
    }

    fn append_container_marker(
        &mut self,
        source: &str,
        rendered: &str,
        source_range: Range<usize>,
        mut style: VisualStyle,
    ) {
        style.marker = true;
        self.append_transformed_with_kind(
            source,
            rendered,
            source_range,
            style,
            AtomicVisualKind::ContainerMarker,
        );
    }

    fn append_virtual(&mut self, rendered: &str, source_byte: usize, style: VisualStyle) {
        if rendered.is_empty() {
            return;
        }
        self.set_current_boundary(source_byte);
        let visual_start = self.char_count();
        self.text.push_str(rendered);
        self.source_left_boundaries
            .extend(std::iter::repeat_n(source_byte, rendered.chars().count()));
        self.source_boundaries
            .extend(std::iter::repeat_n(source_byte, rendered.chars().count()));
        let visual_end = self.char_count();
        push_run(&mut self.runs, visual_start..visual_end, style);
    }

    fn ensure_line_break(&mut self, source_byte: usize, style: VisualStyle) {
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            let source_byte =
                source_byte.max(self.source_boundaries.last().copied().unwrap_or_default());
            let start = self.char_count();
            self.text.push('\n');
            self.source_left_boundaries.push(source_byte);
            self.source_boundaries.push(source_byte);
            push_run(&mut self.runs, start..start + 1, style);
        }
    }

    fn set_current_boundary(&mut self, source_byte: usize) {
        if let Some(boundary) = self.source_boundaries.last_mut() {
            *boundary = source_byte;
        }
    }
}

fn inline_code_content_range(
    source: &str,
    rendered: &str,
    syntax_range: Range<usize>,
) -> Range<usize> {
    let content = crate::markdown::inline_code_source_ranges(source, syntax_range.clone())
        .map_or(syntax_range, |(_, body)| body);
    let fragment = &source[content.clone()];
    if let (Some(first), Some(last)) = (fragment.chars().next(), fragment.chars().next_back())
        && normalized_inline_code_char(first) == ' '
        && normalized_inline_code_char(last) == ' '
        && fragment
            .chars()
            .any(|character| normalized_inline_code_char(character) != ' ')
    {
        let candidate = content.start + first.len_utf8()..content.end - last.len_utf8();
        if source[candidate.clone()]
            .chars()
            .map(normalized_inline_code_char)
            .eq(rendered.chars())
        {
            return candidate;
        }
    }
    fragment.find(rendered).map_or(content.clone(), |start| {
        content.start + start..content.start + start + rendered.len()
    })
}

fn normalized_inline_code_char(character: char) -> char {
    if matches!(character, '\r' | '\n') {
        ' '
    } else {
        character
    }
}

fn standalone_footnote_references(
    text: &str,
    definitions: &crate::markdown::ReferenceDefinitions,
) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut references = Vec::new();
    let mut cursor = 0usize;
    while cursor + 3 < bytes.len() {
        let Some(relative_start) = text[cursor..].find("[^") else {
            break;
        };
        let start = cursor + relative_start;
        let escaped = text[..start]
            .bytes()
            .rev()
            .take_while(|byte| *byte == b'\\')
            .count()
            % 2
            == 1;
        let label_start = start + 2;
        let Some(relative_end) = text[label_start..].find(']') else {
            break;
        };
        let end = label_start + relative_end + 1;
        let label = &text[label_start..end - 1];
        if !escaped && !label.is_empty() && label.len() <= 128 && !label.contains(['\r', '\n', '['])
        {
            references.push(start..end);
        }
        cursor = end;
    }
    if references.is_empty() {
        return references;
    }

    // Undefined footnotes are split into several Text events by the parser.
    // Only combine those events when they cover the entire candidate. A raw
    // [^...] scan can otherwise cross an inline-code or link event and project
    // that event's source twice, sending later visual cursors backwards.
    let mut covered_until = references
        .iter()
        .map(|reference| reference.start)
        .collect::<Vec<_>>();
    for (event, range) in crate::markdown::events_with_references(text, definitions) {
        if !matches!(event, Event::Text(_)) {
            continue;
        }
        let first = references.partition_point(|reference| reference.end <= range.start);
        for (reference, covered) in references[first..].iter().zip(&mut covered_until[first..]) {
            if reference.start >= range.end {
                break;
            }
            if range.start <= *covered {
                *covered = (*covered).max(range.end.min(reference.end));
            }
        }
    }
    references
        .into_iter()
        .zip(covered_until)
        .filter_map(|(reference, covered)| (covered >= reference.end).then_some(reference))
        .collect()
}

fn selection_reveals_inline_code(
    source_selection: &Range<usize>,
    content_range: &Range<usize>,
) -> bool {
    if source_selection.is_empty() {
        return content_range.start <= source_selection.start
            && source_selection.start <= content_range.end;
    }
    source_selection.start <= content_range.end && source_selection.end >= content_range.start
}

fn selection_reveals_hidden_source(
    source_selection: &Range<usize>,
    source_range: &Range<usize>,
) -> bool {
    if source_selection.is_empty() {
        return source_range.start < source_selection.start
            && source_selection.start < source_range.end;
    }
    source_selection.start <= source_range.end && source_selection.end >= source_range.start
}

fn visual_change_intersects(change: &Range<usize>, atomic: &Range<usize>) -> bool {
    if change.is_empty() {
        atomic.start < change.start && change.start < atomic.end
    } else {
        change.start < atomic.end && change.end > atomic.start
    }
}

fn html_tag_ranges(fragment: &str, source_offset: usize) -> Vec<Range<usize>> {
    let bytes = fragment.as_bytes();
    let mut ranges = Vec::new();
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        if bytes[cursor] != b'<' || !looks_like_html_tag_start(bytes.get(cursor + 1).copied()) {
            cursor += fragment[cursor..].chars().next().map_or(1, char::len_utf8);
            continue;
        }

        let start = cursor;
        if fragment[start..].starts_with("<!--") {
            cursor = fragment[start + 4..]
                .find("-->")
                .map_or(bytes.len(), |end| start + 4 + end + 3);
        } else {
            cursor += 1;
            let mut quote = None;
            while cursor < bytes.len() {
                match bytes[cursor] {
                    b'\'' | b'"' if quote.is_none() => quote = Some(bytes[cursor]),
                    byte if quote == Some(byte) => quote = None,
                    b'>' if quote.is_none() => {
                        cursor += 1;
                        break;
                    }
                    _ => {}
                }
                cursor += 1;
            }
        }
        ranges.push(source_offset + start..source_offset + cursor);
    }
    ranges
}

fn looks_like_html_tag_start(character: Option<u8>) -> bool {
    character.is_some_and(|character| {
        character.is_ascii_alphabetic() || matches!(character, b'/' | b'!' | b'?')
    })
}

fn table_separator_range(source: &str, cell_start: usize) -> Option<Range<usize>> {
    let line_start = source[..cell_start]
        .rfind(['\n', '\r'])
        .map_or(0, |index| index + 1);
    source[line_start..cell_start]
        .match_indices('|')
        .rev()
        .find_map(|(relative, _)| {
            let pipe = line_start + relative;
            let escaped = source[line_start..pipe]
                .bytes()
                .rev()
                .take_while(|byte| *byte == b'\\')
                .count()
                % 2
                == 1;
            (!escaped).then_some(pipe..pipe + 1)
        })
}

fn table_body_first_cell_start(source: &str, divider_start: usize) -> Option<usize> {
    let divider = source.get(divider_start..)?;
    let break_offset = divider.find(['\r', '\n'])?;
    let after_break = divider_start + break_offset;
    let row_start = after_break
        + if source[after_break..].starts_with("\r\n") {
            2
        } else {
            1
        };
    let row = source.get(row_start..)?.split(['\r', '\n']).next()?;
    let without_indent = row.trim_start_matches([' ', '\t']);
    let mut content_start = row_start + row.len() - without_indent.len();
    if let Some(after_pipe) = without_indent.strip_prefix('|') {
        content_start += 1;
        if after_pipe.starts_with([' ', '\t']) {
            content_start += 1;
        }
    }
    Some(content_start)
}

fn fenced_code_content_start(source: &str, block_start: usize) -> usize {
    source[block_start..]
        .find('\n')
        .map_or(source.len(), |offset| block_start + offset + 1)
}

#[derive(Clone, Debug)]
struct TextChange {
    old: Range<usize>,
    new: Range<usize>,
}

fn text_change(before: &str, after: &str) -> Option<TextChange> {
    if before == after {
        return None;
    }
    let before_length = before.chars().count();
    let after_length = after.chars().count();
    let prefix = before
        .chars()
        .zip(after.chars())
        .take_while(|(left, right)| left == right)
        .count();
    let maximum_suffix = before_length.min(after_length).saturating_sub(prefix);
    let suffix = before
        .chars()
        .rev()
        .zip(after.chars().rev())
        .take(maximum_suffix)
        .take_while(|(left, right)| left == right)
        .count();
    Some(TextChange {
        old: prefix..before_length - suffix,
        new: prefix..after_length - suffix,
    })
}

fn text_change_anchored_at_selection(
    before: &str,
    after: &str,
    after_selection: &Range<usize>,
) -> Option<TextChange> {
    let fallback = text_change(before, after)?;
    let old_length = fallback.old.len();
    let new_length = fallback.new.len();
    // Repeated characters make the minimal diff ambiguous even when the
    // inserted text remains selected. Anchor that selection to its actual
    // visual position only when it spans the complete replacement.
    if !after_selection.is_empty() && after_selection.len() != new_length {
        return Some(fallback);
    }
    let new_end = after_selection.end;
    let Some(new_start) = new_end.checked_sub(new_length) else {
        return Some(fallback);
    };
    let old_start = new_start;
    let Some(old_end) = old_start.checked_add(old_length) else {
        return Some(fallback);
    };
    let before_length = before.chars().count();
    let after_length = after.chars().count();
    if old_end > before_length || new_end > after_length {
        return Some(fallback);
    }
    let candidate = TextChange {
        old: old_start..old_end,
        new: new_start..new_end,
    };
    if text_change_ranges_match(before, after, &candidate) {
        Some(candidate)
    } else {
        Some(fallback)
    }
}

fn text_change_ranges_match(before: &str, after: &str, change: &TextChange) -> bool {
    let before_old_start = char_to_byte(before, change.old.start);
    let before_old_end = char_to_byte(before, change.old.end);
    let after_new_start = char_to_byte(after, change.new.start);
    let after_new_end = char_to_byte(after, change.new.end);
    before[..before_old_start] == after[..after_new_start]
        && before[before_old_end..] == after[after_new_end..]
}

fn item_prefix(
    source: &str,
    item_start: usize,
    mapped_until: usize,
    content_start: Option<usize>,
) -> Option<(Range<usize>, String)> {
    // The parser can include indentation or a quote prefix in an Item range,
    // particularly when a tab follows `>`. Skip that container syntax before
    // looking for the list marker itself.
    let item_start = item_start + container_prefix(&source[item_start..]).0;
    let unmapped_start = mapped_until.min(item_start);
    let prefix_start = source[unmapped_start..item_start]
        .rfind(['\r', '\n'])
        .map_or(unmapped_start, |index| unmapped_start + index + 1);
    let mut visual = container_prefix(&source[prefix_start..item_start]).1;
    // Marker scanning already stops at non-space/non-digit bytes, including
    // line endings; avoid scanning the whole remaining line for every child.
    let marker = &source[item_start..];
    let mut cursor;

    if marker.starts_with(['-', '+', '*']) {
        cursor = 1;
        cursor += marker[cursor..]
            .bytes()
            .take_while(|byte| matches!(byte, b' ' | b'\t'))
            .take(content_start.map_or(usize::MAX, |start| {
                start.saturating_sub(item_start + cursor)
            }))
            .count();
        if cursor == 1 {
            return None;
        }
        if marker[cursor..].starts_with("[ ]")
            || marker[cursor..].starts_with("[x]")
            || marker[cursor..].starts_with("[X]")
        {
            let checked =
                marker[cursor..].starts_with("[x]") || marker[cursor..].starts_with("[X]");
            cursor += 3;
            cursor += marker[cursor..]
                .bytes()
                .take_while(|byte| matches!(byte, b' ' | b'\t'))
                .count();
            visual.push_str(if checked { "☑ " } else { "☐ " });
        } else {
            visual.push_str("• ");
        }
    } else {
        let digits = marker.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 || !matches!(marker.as_bytes().get(digits), Some(b'.' | b')')) {
            return None;
        }
        cursor = digits + 1;
        let spaces = marker[cursor..]
            .bytes()
            .take_while(|byte| matches!(byte, b' ' | b'\t'))
            .take(content_start.map_or(usize::MAX, |start| {
                start.saturating_sub(item_start + cursor)
            }))
            .count();
        if spaces == 0 {
            return None;
        }
        cursor += spaces;
        visual.push_str(&marker[..digits]);
        visual.push_str(". ");
    }

    Some((prefix_start..item_start + cursor, visual))
}

fn container_prefix(raw: &str) -> (usize, String) {
    let mut cursor = 0usize;
    let mut visual = String::new();
    loop {
        let whitespace = raw[cursor..]
            .bytes()
            .take_while(|byte| matches!(byte, b' ' | b'\t'))
            .count();
        visual.push_str(&raw[cursor..cursor + whitespace]);
        cursor += whitespace;
        if raw[cursor..].starts_with("> ") || raw[cursor..].starts_with(">\t") {
            visual.push_str("│ ");
            cursor += 2;
        } else {
            break;
        }
    }
    (cursor, visual)
}

fn trailing_line_break_boundary(source: &str, range: &Range<usize>) -> usize {
    // Container ranges can include indentation after their final newline.
    // Anchor the visual break to that newline, leaving trailing spaces for
    // append_trailing_editable_whitespace instead of mapping past them.
    let fragment = &source[range.clone()];
    let content_end = fragment.trim_end_matches([' ', '\t', '\n', '\r']).len();
    let Some(relative) = fragment[content_end..].find(['\n', '\r']) else {
        return range.end;
    };
    let line_break = range.start + content_end + relative;
    if source.as_bytes().get(line_break) == Some(&b'\r')
        && source.as_bytes().get(line_break + 1) == Some(&b'\n')
    {
        (line_break + 2).min(range.end)
    } else {
        (line_break + 1).min(range.end)
    }
}

fn trailing_line_break_ranges(source: &str) -> Vec<Range<usize>> {
    let mut cursor = source.trim_end_matches([' ', '\t']).len();
    let bytes = source.as_bytes();
    let mut ranges = Vec::new();
    while cursor > 0 {
        let end = cursor;
        let mut start = cursor - 1;
        match bytes[start] {
            b'\n' => {
                if start > 0 && bytes[start - 1] == b'\r' {
                    start -= 1;
                }
            }
            b'\r' => {}
            _ => break,
        }
        ranges.push(start..end);
        cursor = start;
    }
    ranges.reverse();
    ranges
}

fn marker_style(format: FormatState) -> VisualStyle {
    let mut style = format.visual();
    style.marker = true;
    style
}

fn push_run(runs: &mut Vec<VisualRun>, range: Range<usize>, style: VisualStyle) {
    if range.is_empty() {
        return;
    }
    if let Some(previous) = runs.last_mut()
        && previous.range.end == range.start
        && previous.style == style
    {
        previous.range.end = range.end;
    } else {
        runs.push(VisualRun { range, style });
    }
}

fn clamp_range(range: Range<usize>, length: usize) -> Range<usize> {
    range.start.min(length).min(range.end)..range.start.max(range.end).min(length)
}

fn shift_index(index: usize, delta: isize) -> usize {
    if delta >= 0 {
        index.saturating_add(delta as usize)
    } else {
        index.saturating_sub(delta.unsigned_abs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_single_tilde_spans_at_multibyte_paragraph_edges() {
        for (first, last) in [("中", "🙂"), ("🙂", "甲"), ("é", "文")] {
            let source = format!("~{first}~\n\n~{last}~");
            let gap = source.find("\n\n").unwrap();
            let range = join_inline_paragraphs_range(&source, gap..gap + 2);
            assert_eq!(&source[range.clone()], "~\n\n~");
            let mut merged = source;
            merged.replace_range(range, "");
            assert_eq!(merged, format!("~{first}{last}~"));
        }
    }

    #[test]
    fn strikethrough_split_and_join_respect_actual_delimiters_and_utf8() {
        for (open, close) in [("~", "~"), ("~~", "~~"), ("<del>", "</del>")] {
            let original = format!("{open}中🙂{close}");
            let old = VisualProjection::from_markdown(&original);
            assert_eq!(old.text(), "中🙂", "{original}");
            let mut insert = old.apply_edit(&original, "中\n🙂", 2..2).unwrap();
            insert.selection = complete_visual_enter(&mut insert.source, insert.selection, false);
            let split = format!("{open}中{close}\n\n{open}🙂{close}");
            assert_eq!(insert.source, split);
            let after = VisualProjection::from_markdown(&split);
            assert_eq!(after.text(), "中\n\n🙂");
            assert_eq!(after.visual_char_range(&split, insert.selection), 3..3);
            assert!(after.style_at(0).strikethrough && after.style_at(3).strikethrough);
            let gap = split.find("\n\n").unwrap();
            let mut joined = split.clone();
            joined.replace_range(join_inline_paragraphs_range(&split, gap..gap + 2), "");
            let merged = VisualProjection::from_markdown(&joined);
            assert_eq!(merged.text(), "中🙂");
            assert!(merged.style_at(0).strikethrough && merged.style_at(1).strikethrough);
            if open != "<del>" {
                assert_eq!(joined, original);
            }
        }
    }

    #[test]
    fn cross_paragraph_multiline_edits_preserve_text_styles_and_caret_at_both_edges() {
        let left = [
            "**中文**",
            "*中文*",
            "_中文_",
            "__中文__",
            "***中文***",
            "~~中文~~",
            "[中文](a.md)",
            "[**中文**](b.md)",
            "<strong>中文</strong>",
            "<em>中文</em>",
            "<del>中文</del>",
            "`中文`",
            "**中 文**",
            "中文",
            "★ **中文**",
            "$中文$",
        ];
        let right = [
            "**甲乙**",
            "*甲乙*",
            "_甲乙_",
            "__甲乙__",
            "~~甲乙~~",
            "***甲乙***",
            "[甲乙](c.md)",
            "[**甲乙**](d.md)",
            "<strong>甲乙</strong>",
            "<del>甲乙</del>",
            "`甲乙`",
            "甲乙",
            "**甲 乙**",
            "$甲乙$",
        ];
        for first in left {
            for last in right {
                let source = format!("{first}\n\n{last}");
                let old = VisualProjection::from_markdown(&source);
                let start = source.find('文').unwrap();
                let end = source.find('甲').unwrap() + '甲'.len_utf8();
                let before = &old.text()[..old.text().find('文').unwrap()];
                let after = &old.text()[old.text().find('甲').unwrap() + '甲'.len_utf8()..];
                for replacement in ["\n\n", "  \n", "春\n\n秋", "春\n秋", "\n春", "秋\n"] {
                    let edit = old.replace_across_inline_spans(&source, start..end, replacement);
                    if first == "中文" && last == "甲乙" {
                        assert!(edit.is_none()); // ordinary text replacement
                        continue;
                    }
                    let edit = edit.unwrap();
                    let actual = VisualProjection::from_markdown(&edit.source);
                    let visible = if replacement == "  \n" {
                        "\n"
                    } else {
                        replacement
                    };
                    let caret = before.chars().count() + visible.chars().count();
                    assert_eq!(
                        actual.text(),
                        format!("{before}{visible}{after}"),
                        "{source:?} → {:?}",
                        edit.source
                    );
                    assert_eq!(
                        actual.visual_char_range(&edit.source, edit.selection),
                        caret..caret,
                        "{source:?} → {:?}",
                        edit.source
                    );
                    for ch in ['中', '乙'] {
                        let style = |p: &VisualProjection| {
                            p.style_at(p.text().chars().position(|c| c == ch).unwrap())
                        };
                        assert_eq!(
                            style(&actual),
                            style(&old),
                            "{source:?} → {:?} at {ch}",
                            edit.source
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn typing_inside_visual_container_markers_keeps_the_markdown_structure() {
        for (source, typed, expected_source, expected_visual, cursor) in [
            ("> hello", "X", "> Xhello", "│ Xhello", 3),
            ("- hello", "X", "- Xhello", "• Xhello", 3),
            ("- [ ] hello", "X", "- [ ] Xhello", "☐ Xhello", 3),
            ("1) hello", "X", "1) Xhello", "1. Xhello", 4),
            ("> - hello", "X", "> - Xhello", "│ • Xhello", 5),
            ("> hello", " ", "> &#32;hello", "│  hello", 3),
            ("- hello", " ", "- &#32;hello", "•  hello", 3),
            ("- [ ] hello", " ", "- [ ] &#32;hello", "☐  hello", 3),
            ("> hello", "🙂", "> 🙂hello", "│ 🙂hello", 3),
        ] {
            let projection = VisualProjection::from_markdown(source);
            let mut edited = projection.text().to_owned();
            edited.insert_str(char_to_byte(&edited, 1), typed);
            let edit = projection.apply_edit(source, &edited, 2..2).unwrap();
            assert_eq!(
                edit.source, expected_source,
                "source={source:?}, typed={typed:?}"
            );
            let reparsed = VisualProjection::from_markdown(&edit.source);
            assert_eq!(
                reparsed.text(),
                expected_visual,
                "source={source:?}, typed={typed:?}"
            );
            assert_eq!(
                reparsed.visual_char_range(&edit.source, edit.selection.clone()),
                cursor..cursor,
                "source={source:?}, typed={typed:?}"
            );
            let follow_up = type_visual_frame(&edit.source, edit.selection, "Y");
            assert_eq!(
                follow_up.source,
                expected_source.replacen("hello", "Yhello", 1),
                "source={source:?}, typed={typed:?}"
            );
        }
    }

    #[test]
    fn partial_inline_deletions_preserve_hidden_syntax_on_both_sides() {
        for (source, selected, expected) in [
            ("**中文🙂** XYZ", 2..4, "**中文**XYZ"),
            ("X**中🙂文**YZ", 0..2, "**🙂文**YZ"),
            ("*中文🙂* XYZ", 2..4, "*中文*XYZ"),
            ("~~中文🙂~~ XYZ", 2..4, "~~中文~~XYZ"),
            ("`中文🙂`XYZ", 2..4, "`中文`YZ"),
            ("[中文🙂](foo.md)XYZ", 2..4, "[中文](foo.md)YZ"),
            ("X[中文🙂](foo.md)YZ", 0..2, "[文🙂](foo.md)YZ"),
            ("**甲*乙丙***尾", 2..4, "**甲*乙***"),
            ("**甲*乙丙***尾", 1..4, "**甲**"),
            ("前**甲*乙丙***", 0..3, "***丙***"),
            ("**甲乙***丙丁*", 1..3, "**甲***丁*"),
        ] {
            let projection = VisualProjection::from_markdown(source);
            let mut text = projection.text().to_owned();
            text.replace_range(
                char_to_byte(&text, selected.start)..char_to_byte(&text, selected.end),
                "",
            );
            let edit = projection
                .apply_edit(source, &text, selected.start..selected.start)
                .unwrap();
            assert_eq!(
                edit.source, expected,
                "source={source:?}, projection={projection:?}, edited={text:?}"
            );
            assert_eq!(VisualProjection::from_markdown(&edit.source).text(), text);
        }
    }

    #[test]
    fn crossing_inline_replacements_keep_visible_text_and_caret() {
        for (source, selected) in [
            ("**甲乙**丙丁", 1..3),
            ("前[甲乙](foo.md)后", 0..2),
            ("**甲*乙丙***尾", 2..4),
            ("甲`乙丙`丁", 0..2),
        ] {
            let projection = VisualProjection::from_markdown(source);
            let mut text = projection.text().to_owned();
            text.replace_range(
                char_to_byte(&text, selected.start)..char_to_byte(&text, selected.end),
                "新🙂文",
            );
            let cursor = selected.start + 3;
            let edit = projection
                .apply_edit(source, &text, cursor..cursor)
                .unwrap();
            let reparsed = VisualProjection::from_markdown(&edit.source);
            assert_eq!(reparsed.text(), text, "source={source:?}, edit={edit:?}");
            assert_eq!(
                reparsed.visual_char_range(&edit.source, edit.selection),
                cursor..cursor
            );
        }
    }

    #[test]
    fn code_body_does_not_hide_literal_empty_format_markers_at_the_caret() {
        for (source, cursor, expected) in [
            ("```\n****\n```", 6, "****"),
            ("```\n~~~~\n```", 6, "~~~~"),
            ("`****`", 3, "`****`"),
        ] {
            let projection =
                VisualProjection::from_markdown_with_selection(source, Some(cursor..cursor));
            assert_eq!(projection.text(), expected, "source: {source:?}");
        }
    }

    #[test]
    fn literal_backtick_code_maps_to_its_body_instead_of_the_opening_fence() {
        let source = "`` ` ``";
        let projection = VisualProjection::from_markdown(source);
        assert_eq!(projection.text(), "`");
        assert_eq!(projection.source_char_range(source, 0..1), 3..4);
        let active = VisualProjection::from_markdown_with_selection(source, Some(3..4));
        let selected = active.visual_char_range(source, 3..4);
        assert_eq!(active.source_char_range(source, selected), 3..4);
        let updated = type_visual_frame(source, 3..4, "🙂");
        assert_eq!(updated.source, "`` 🙂 ``");
        assert_eq!(updated.selection, 4..4);
        assert_eq!(
            VisualProjection::from_markdown(&updated.source).text(),
            "🙂"
        );
    }

    #[test]
    fn editing_visual_space_in_multiline_inline_code_keeps_adjacent_text() {
        for (source, visual, edited, expected) in [
            ("`a\nb`", "a b", "aX b", "`aX\nb`"),
            ("` a\nb `", "a b", "aX b", "` aX\nb `"),
            ("`\na\nb\n`", "a b\n", "aX b\n", "`\naX\nb\n`"),
            ("`中\n🙂`", "中 🙂", "中X 🙂", "`中X\n🙂`"),
            ("`a\r\nb`", "a  b", "aX  b", "`aX\r\nb`"),
        ] {
            let projection = VisualProjection::from_markdown(source);
            assert_eq!(projection.text(), visual, "source={source:?}");
            let inserted = projection.apply_edit(source, edited, 2..2).unwrap();
            assert_eq!(inserted.source, expected, "source={source:?}");
            let reparsed = VisualProjection::from_markdown(&inserted.source);
            assert_eq!(reparsed.text(), edited, "source={source:?}");
            assert_eq!(
                reparsed.visual_char_range(&inserted.source, inserted.selection),
                2..2,
                "source={source:?}"
            );
        }

        let source = "`a\nb`";
        let projection = VisualProjection::from_markdown(source);
        let replaced = projection.apply_edit(source, "aYb", 2..2).unwrap();
        assert_eq!(replaced.source, "`aYb`");
        assert_eq!(
            VisualProjection::from_markdown(&replaced.source).text(),
            "aYb"
        );
    }

    #[test]
    fn source_audit_multiple_tables_do_not_inherit_previous_cell_count() {
        let table = "| A | B |\n| --- | --- |\n| C | D |";
        let single = VisualProjection::from_markdown(table);
        let source = format!("{table}\n\n{table}");
        let both = VisualProjection::from_markdown(&source);
        assert_eq!(
            both.text().matches("  │  ").count(),
            single.text().matches("  │  ").count() * 2
        );
    }
    use proptest::prelude::*;

    fn type_visual_frame(source: &str, selection: Range<usize>, typed: &str) -> VisualSourceEdit {
        let projection =
            VisualProjection::from_markdown_with_selection(source, Some(selection.clone()));
        let visual_selection = projection.visual_char_range(source, selection);
        let mut edited = projection.text().to_owned();
        let start = char_to_byte(&edited, visual_selection.start);
        let end = char_to_byte(&edited, visual_selection.end);
        edited.replace_range(start..end, typed);
        let cursor = visual_selection.start + typed.chars().count();
        projection
            .apply_edit(source, &edited, cursor..cursor)
            .expect("typed frame should update the source")
    }

    fn safe_inline_text(length: Range<usize>) -> impl Strategy<Value = String> {
        prop::collection::vec(
            prop_oneof![
                Just('a'),
                Just('b'),
                Just('Z'),
                Just('0'),
                Just('中'),
                Just('文'),
                Just('🙂'),
            ],
            length,
        )
        .prop_map(|characters| characters.into_iter().collect())
    }

    #[test]
    fn projects_common_markdown_without_exposing_source_markers() {
        let source = "# 标题 **粗体**\n\n- 第一项\n- [x] 第二项 *强调*\n  - 子项\n\n> 引用 `代码`";
        let projection = VisualProjection::from_markdown(source);

        assert_eq!(
            projection.text(),
            "标题 粗体\n• 第一项\n☑ 第二项 强调\n  • 子项\n│ 引用 代码"
        );
        assert!(!projection.text().contains("**"));
        assert!(projection.runs.iter().any(|run| run.style.heading == 1));
        assert!(projection.runs.iter().any(|run| run.style.strong));
        assert!(projection.runs.iter().any(|run| run.style.emphasis));
        assert!(projection.runs.iter().any(|run| run.style.code));
        assert!(projection.runs.iter().any(|run| run.style.marker));
    }

    #[test]
    fn staged_atx_heading_typing_keeps_the_marker_at_the_start() {
        let mut update = type_visual_frame("", 0..0, "#");
        assert_eq!(update.source, "#");
        update = type_visual_frame(&update.source, update.selection, " ");
        assert_eq!(update.source, "# ");
        update = type_visual_frame(&update.source, update.selection, "ATX 标题");
        assert_eq!(update.source, "# ATX 标题");

        update = type_visual_frame(&update.source, update.selection, "\n");
        update.selection = complete_visual_enter(&mut update.source, update.selection, false);
        assert_eq!(update.source, "# ATX 标题\n\n");
        update = type_visual_frame(&update.source, update.selection, "Setext 标题");
        assert_eq!(update.source, "# ATX 标题\n\nSetext 标题");
    }

    #[test]
    fn reveals_inline_code_delimiters_only_while_the_caret_is_inside() {
        let source = "a `code` z";
        let content_start = source.find("code").unwrap();
        let content_end = content_start + "code".len();

        let collapsed = VisualProjection::from_markdown(source);
        assert_eq!(collapsed.text(), "a code z");
        assert!(collapsed.runs.iter().any(|run| run.style.code));

        for cursor in content_start..=content_end {
            let revealed =
                VisualProjection::from_markdown_with_selection(source, Some(cursor..cursor));
            assert_eq!(revealed.text(), source, "cursor: {cursor}");
            assert!(revealed.runs.iter().any(|run| run.style.code));
            assert!(revealed.runs.iter().any(|run| run.style.marker));
        }

        for cursor in [content_start - 1, content_end + 1] {
            assert_eq!(
                VisualProjection::from_markdown_with_selection(source, Some(cursor..cursor)).text(),
                collapsed.text(),
                "cursor: {cursor}"
            );
        }
    }

    #[test]
    fn mixed_reference_image_input_uses_block_and_document_definitions() {
        let definitions = crate::markdown::reference_definitions("[p]: /external \"External\"");
        for (source, destination, title) in [
            ("[a](u)", "/external", "External"),
            ("[a](u)\n\n[p]: /local \"Local\"", "/local", "Local"),
        ] {
            let before =
                VisualProjection::from_markdown_with_context(source, None, definitions.clone());
            let typed = "![img][p] [";
            let caret = typed.chars().count();
            let update = before.apply_edit(source, typed, caret..caret).unwrap();
            let after = VisualProjection::from_markdown_with_context(
                &update.source,
                None,
                definitions.clone(),
            );
            assert_eq!(after.text(), "▧ img [", "{:?}", update.source);
            let images: Vec<_> =
                crate::markdown::events_with_references(&update.source, &definitions)
                    .filter_map(|(event, _)| match event {
                        Event::Start(Tag::Image {
                            dest_url, title, ..
                        }) => Some((dest_url.into_string(), title.into_string())),
                        _ => None,
                    })
                    .collect();
            assert_eq!(images, [(destination.to_owned(), title.to_owned())]);
            assert_eq!(
                after.visual_char_range(&update.source, update.selection),
                7..7
            );
        }
    }

    #[test]
    fn renders_footnote_references_even_when_the_definition_is_in_another_block() {
        let source = "脚注引用[^1] 与 [^说明]";
        let projection = VisualProjection::from_markdown(source);

        assert_eq!(projection.text(), "脚注引用〔1〕 与 〔说明〕");
        let footnotes = projection
            .runs_for(projection.text())
            .into_iter()
            .filter(|run| run.style.footnote)
            .collect::<Vec<_>>();
        assert_eq!(footnotes.len(), 2);
        assert!(footnotes.iter().all(|run| run.style.link));

        let escaped = VisualProjection::from_markdown(r"转义 \[^1]");
        assert_eq!(escaped.text(), "转义 [^1]");
        assert!(
            !escaped
                .runs_for(escaped.text())
                .iter()
                .any(|run| run.style.footnote)
        );

        let code = VisualProjection::from_markdown("```text\n[^1]\n```");
        assert_eq!(code.text(), "[^1]");
        assert!(
            !code
                .runs_for(code.text())
                .iter()
                .any(|run| run.style.footnote)
        );
    }

    #[test]
    fn footnote_references_reveal_for_exact_edits_and_fall_back_to_atomic_replacement() {
        let source = "脚注[^12]";
        let collapsed = VisualProjection::from_markdown(source);
        assert_eq!(collapsed.text(), "脚注〔12〕");

        let label_start = source[..source.find("12").unwrap()].chars().count();
        let revealed =
            VisualProjection::from_markdown_with_selection(source, Some(label_start..label_start));
        assert_eq!(revealed.text(), source);
        let edited = revealed.text().replacen('1', "9", 1);
        let update = revealed
            .apply_edit(source, &edited, label_start + 1..label_start + 1)
            .unwrap();
        assert_eq!(update.source, "脚注[^92]");

        let one = collapsed.text().find('1').unwrap();
        let visual_one = collapsed.text()[..one].chars().count();
        let mut edited = collapsed.text().to_owned();
        edited.replace_range(one..one + 1, "替换");
        let update = collapsed
            .apply_edit(source, &edited, visual_one + 2..visual_one + 2)
            .unwrap();
        assert_eq!(update.source, "脚注替换");
        assert_eq!(update.selection, 4..4);
    }

    #[test]
    fn html_projection_preserves_visible_text_and_quoted_angle_brackets() {
        let source = "before <span title=\"a > b\">重点</span> after";
        let projection = VisualProjection::from_markdown(source);
        assert_eq!(projection.text(), "before 重点 after");
        assert!(!projection.text().contains("title"));

        let content_byte = source.find("重点").unwrap();
        let content_start = source[..content_byte].chars().count();
        let update = type_visual_frame(source, content_start..content_start + 2, "关键");
        assert_eq!(
            update.source,
            "before <span title=\"a > b\">关键</span> after"
        );

        let tag_cursor = source[..source.find("a > b").unwrap() + 2].chars().count();
        let revealed =
            VisualProjection::from_markdown_with_selection(source, Some(tag_cursor..tag_cursor));
        assert_eq!(revealed.text(), "before <span title=\"a > b\">重点 after");
        assert!(revealed.runs.iter().any(|run| run.style.marker));

        let block = "<div data-value=\"a > b\">文字</div>";
        assert_eq!(VisualProjection::from_markdown(block).text(), "文字");

        let tag_only = "<img alt=\"diagram\" src=\"image.png\">";
        assert_eq!(VisualProjection::from_markdown(tag_only).text(), "◇ HTML");
        assert_eq!(
            VisualProjection::from_markdown_with_selection(tag_only, Some(0..0)).text(),
            tag_only
        );
    }

    #[test]
    fn links_and_images_reveal_editable_destinations_only_while_active() {
        let link = "before [文档](notes/old.md) after";
        let label_byte = link.find("文档").unwrap();
        let cursor = link[..label_byte].chars().count() + 1;
        let projection = VisualProjection::from_markdown_with_selection(link, Some(cursor..cursor));
        assert_eq!(projection.text(), link);
        let mut edited = projection.text().replace("old.md", "new.md");
        let cursor = edited.chars().count();
        let update = projection
            .apply_edit(link, &edited, cursor..cursor)
            .expect("link destination should be directly editable");
        assert_eq!(update.source, "before [文档](notes/new.md) after");

        let image = "![截图](assets/old.png)";
        let projection = VisualProjection::from_markdown_with_selection(image, Some(2..2));
        assert_eq!(projection.text(), image);
        edited = projection.text().replace("old.png", "new.png");
        let cursor = edited.chars().count();
        let update = projection
            .apply_edit(image, &edited, cursor..cursor)
            .expect("image destination should be directly editable");
        assert_eq!(update.source, "![截图](assets/new.png)");

        assert_eq!(
            VisualProjection::from_markdown(link).text(),
            "before 文档 after"
        );
        assert_eq!(VisualProjection::from_markdown(image).text(), "▧ 截图");
    }

    #[test]
    fn every_padding_caret_in_a_blank_final_cell_stays_before_the_row_break() {
        for (prefix, suffix) in [
            ("| 湖🙂 |", "|\r\n| --- | --- |\r\n| 河 | 口 |"),
            ("| 左 | 右 |\n| --- | --- |\n| 湖🙂 |", "|\n| 河 | 口 |"),
        ] {
            let source = format!("{prefix} \t  {suffix}");
            let first = prefix.chars().count();
            let ordinary = VisualProjection::from_markdown(&source);
            let start = ordinary.text().find("湖🙂  │  ").unwrap();
            let edge = ordinary.text()[..start].chars().count() + "湖🙂  │  ".chars().count();
            for caret in first..=first + 4 {
                let at = caret..caret;
                let active =
                    VisualProjection::from_markdown_with_selection(&source, Some(at.clone()));
                assert_eq!(active.visual_char_range(&source, at.clone()), edge..edge);
                assert_eq!(active.source_char_range(&source, edge..edge), at);
            }
        }
    }

    #[test]
    fn visual_cell_ends_skip_padding_without_crossing_the_pipe() {
        for value in ["湖🙂", r"河\|口", "红&#32;"] {
            for padding in ["", "   ", "\t", " \t "] {
                let left = format!("| a | b |\r\n| --- | --- |\r\n| {value}");
                let source = format!("{left}{padding}| 下游 |");
                let projection = VisualProjection::from_markdown(&source);
                let edge = projection
                    .text()
                    .rsplit_once("  │  ")
                    .unwrap()
                    .0
                    .chars()
                    .count();
                let at = left.chars().count();
                assert_eq!(
                    projection.source_char_range(&source, edge..edge),
                    at..at,
                    "{source:?}"
                );
                assert_eq!(projection.visual_char_for_source_byte(left.len()), edge);
            }
        }
    }

    #[test]
    fn table_separator_edits_modify_the_backing_pipe_instead_of_being_discarded() {
        let source = "| a | b |\n| --- | --- |\n| 1 | 2 |";
        let projection = VisualProjection::from_markdown(source);
        let runs = projection.runs_for(projection.text());
        assert!(runs.iter().any(|run| run.style.table_header));
        assert!(
            runs.iter()
                .any(|run| run.style.table && !run.style.table_header)
        );
        let separator_byte = projection.text().find('│').unwrap();
        let separator = projection.text()[..separator_byte].chars().count();
        let mut edited = projection.text().to_owned();
        edited.remove(separator_byte);
        let update = projection
            .apply_edit(source, &edited, separator..separator)
            .unwrap();

        assert_eq!(
            update.source.matches('|').count(),
            source.matches('|').count() - 1
        );
    }

    #[test]
    fn collapsed_inline_code_keeps_edits_on_the_caret_side() {
        let source = "`abc`";

        let before = VisualProjection::from_markdown_with_selection(source, Some(0..0));
        assert_eq!(before.text(), "abc");
        assert_eq!(before.source_char_range(source, 0..0), 0..0);
        let inserted_before = before.apply_edit(source, "Xabc", 1..1).unwrap();
        assert_eq!(inserted_before.source, "X`abc`");

        let after = VisualProjection::from_markdown_with_selection(source, Some(5..5));
        assert_eq!(after.text(), "abc");
        assert_eq!(after.source_char_range(source, 3..3), 5..5);
        let inserted_after = after.apply_edit(source, "abcX", 4..4).unwrap();
        assert_eq!(inserted_after.source, "`abc`X");
        assert_eq!(inserted_after.selection, 6..6);
    }

    #[test]
    fn a_space_typed_after_inline_code_stays_outside_the_code_style() {
        let source = "`无法访问是`";
        let cursor = source.chars().count();
        let projection =
            VisualProjection::from_markdown_with_selection(source, Some(cursor..cursor));
        let mut edited = projection.text().to_owned();
        edited.push(' ');
        let visual_cursor = edited.chars().count();
        let update = projection
            .apply_edit(source, &edited, visual_cursor..visual_cursor)
            .unwrap();

        assert_eq!(update.source, "`无法访问是` ");
        let reparsed = VisualProjection::from_markdown_with_selection(
            &update.source,
            Some(update.selection.clone()),
        );
        assert_eq!(reparsed.text(), "无法访问是 ");
        let trailing = reparsed
            .runs
            .iter()
            .find(|run| run.range.contains(&(reparsed.text().chars().count() - 1)))
            .unwrap();
        assert!(!trailing.style.code);
        assert!(!trailing.style.marker);
    }

    #[test]
    fn arrow_keys_stop_on_the_hidden_inline_code_delimiters() {
        let source = "`ab`";
        assert_eq!(
            move_across_hidden_inline_code_boundary(source, 4..4, true, false),
            Some(3..3)
        );
        assert_eq!(
            move_across_hidden_inline_code_boundary(source, 0..0, false, true),
            Some(1..1)
        );
        assert_eq!(
            move_across_hidden_inline_code_boundary(source, 3..3, true, false),
            None
        );
        assert_eq!(
            move_across_hidden_inline_code_boundary(source, 1..1, false, true),
            None
        );

        let multi = "``a ` b``";
        let after = multi.chars().count();
        assert_eq!(
            move_across_hidden_inline_code_boundary(multi, after..after, true, false),
            Some(after - 2..after - 2)
        );
        assert_eq!(
            move_across_hidden_inline_code_boundary(multi, 0..0, false, true),
            Some(2..2)
        );
    }

    #[test]
    fn edits_revealed_inline_code_without_losing_its_delimiters() {
        let source = "a `code` z";
        let projection = VisualProjection::from_markdown_with_selection(source, Some(4..4));
        let edited = "a `coder` z";
        let cursor = edited.find('r').unwrap() + 1;
        let update = projection
            .apply_edit(source, edited, cursor..cursor)
            .unwrap();

        assert_eq!(update.source, edited);
        assert_eq!(update.selection, cursor..cursor);
        assert_eq!(VisualProjection::from_markdown(edited).text(), "a coder z");
    }

    #[test]
    fn reveals_only_the_selected_unicode_inline_code_span() {
        let source = "前 `代码` 与 `second` 后";
        let second_byte = source.find("second").unwrap();
        let second_start = source[..second_byte].chars().count();
        let projection = VisualProjection::from_markdown_with_selection(
            source,
            Some(second_start + 2..second_start + 2),
        );

        assert_eq!(projection.text(), "前 代码 与 `second` 后");
        assert_eq!(projection.text().matches('`').count(), 2);
    }

    #[test]
    fn reveals_multi_backtick_delimiters_around_embedded_backticks() {
        let source = "before ``a ` b`` after";
        let content_byte = source.find("a ` b").unwrap();
        let content_start = source[..content_byte].chars().count();
        let projection = VisualProjection::from_markdown_with_selection(
            source,
            Some(content_start + 2..content_start + 2),
        );

        assert_eq!(projection.text(), source);
        assert_eq!(
            VisualProjection::from_markdown(source).text(),
            "before a ` b after"
        );
    }

    #[test]
    fn keeps_incomplete_backtick_sequences_visible_for_direct_typing() {
        assert_eq!(VisualProjection::from_markdown("`").text(), "`");
        assert_eq!(VisualProjection::from_markdown("``").text(), "``");
    }

    #[test]
    fn edits_formatted_text_without_destroying_its_markdown() {
        let source = "这里有 **粗体** 文本";
        let projection = VisualProjection::from_markdown(source);
        let edited = projection.text().replace("粗体", "醒目的粗体");
        let cursor = edited.chars().count();
        let update = projection
            .apply_edit(source, &edited, cursor..cursor)
            .unwrap();

        assert_eq!(update.source, "这里有 **醒目的粗体** 文本");
        assert_eq!(update.selection, 16..16);
    }

    #[test]
    fn deleting_a_complete_formatted_run_removes_both_hidden_delimiters() {
        for (source, edited, expected) in [
            ("**a**b", "b", "b"),
            ("*a*b", "b", "b"),
            ("~~a~~b", "b", "b"),
            ("**a**b", "", ""),
            ("a**b**", "", ""),
        ] {
            let projection = VisualProjection::from_markdown(source);
            let update = projection.apply_edit(source, edited, 0..0).unwrap();
            assert_eq!(update.source, expected, "source: {source:?}");
        }

        let source = "**ab**c";
        let projection = VisualProjection::from_markdown(source);
        let update = projection.apply_edit(source, "ac", 1..1).unwrap();
        assert_eq!(update.source, "**a**c");
    }

    #[test]
    fn empty_inline_format_pairs_are_editable_without_block_syntax_conflicts() {
        for (source, cursor, typed, expected) in [
            ("****", 2, "bold", "**bold**"),
            ("~~~~", 2, "gone", "~~gone~~"),
            ("**", 1, "em", "*em*"),
            ("``", 1, "code", "`code`"),
        ] {
            let projection =
                VisualProjection::from_markdown_with_selection(source, Some(cursor..cursor));
            assert_eq!(projection.text(), "", "source: {source:?}");
            let end = typed.chars().count();
            let update = projection.apply_edit(source, typed, end..end).unwrap();
            assert_eq!(update.source, expected, "source: {source:?}");
        }
    }

    #[test]
    fn maps_visual_list_content_back_to_source_characters() {
        let source = "- 第一项\n- [ ] 第二项";
        let projection = VisualProjection::from_markdown(source);
        let second = projection.text().find("第二项").unwrap();
        let visual_start = projection.text()[..second].chars().count();
        let source_range = projection.source_char_range(source, visual_start..visual_start + 3);

        assert_eq!(
            &source[char_to_byte(source, source_range.start)..],
            "第二项"
        );
    }

    #[test]
    fn inserted_text_inherits_the_surrounding_visual_style() {
        let projection = VisualProjection::from_markdown("**粗体**");
        let runs = projection.runs_for("粗体字");

        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].range, 0..3);
        assert!(runs[0].style.strong);
    }

    #[test]
    fn enter_continues_visual_lists_tasks_and_quotes_without_showing_markdown() {
        for (source, expected_source, expected_visual) in [
            ("- 项目", "- 项目\n- ", "• 项目\n• "),
            ("3. 项目", "3. 项目\n4. ", "3. 项目\n4. "),
            ("- [x] 完成", "- [x] 完成\n- [ ] ", "☑ 完成\n☐ "),
            ("- [X] 完成", "- [X] 完成\n- [ ] ", "☑ 完成\n☐ "),
            ("> 引用", "> 引用\n> ", "│ 引用\n│ "),
        ] {
            let projection = VisualProjection::from_markdown(source);
            let edited = format!("{}\n", projection.text());
            let cursor = edited.chars().count();
            let mut update = projection
                .apply_edit(source, &edited, cursor..cursor)
                .unwrap();
            update.selection = complete_visual_enter(&mut update.source, update.selection, false);

            assert_eq!(update.source, expected_source);
            let continued = VisualProjection::from_markdown(&update.source);
            assert_eq!(continued.text(), expected_visual);
            let source_cursor = char_to_byte(&update.source, update.selection.end);
            assert_eq!(
                continued.visual_char_for_source_byte(source_cursor),
                expected_visual.chars().count()
            );
        }
    }

    #[test]
    fn preserves_trailing_spaces_until_the_user_completes_a_hard_break() {
        for source in ["普通段落  ", "- 列表正文  ", "**粗体**  "] {
            let projection = VisualProjection::from_markdown(source);
            assert!(projection.text().ends_with("  "), "source: {source:?}");
            assert_eq!(
                projection.source_boundaries.last().copied(),
                Some(source.len()),
                "source: {source:?}"
            );
        }

        let source = "- 列表正文";
        let projection = VisualProjection::from_markdown(source);
        let edited = format!("{}  ", projection.text());
        let cursor = edited.chars().count();
        let update = projection
            .apply_edit(source, &edited, cursor..cursor)
            .unwrap();
        assert_eq!(update.source, "- 列表正文  ");
        assert_eq!(
            VisualProjection::from_markdown(&update.source).text(),
            edited
        );
    }

    #[test]
    fn two_spaces_then_enter_stays_inside_the_current_list_item() {
        let source = "- 列表正文  ";
        let projection = VisualProjection::from_markdown(source);
        let edited = format!("{}\n", projection.text());
        let cursor = edited.chars().count();
        let mut update = projection
            .apply_edit(source, &edited, cursor..cursor)
            .unwrap();
        update.selection = complete_visual_enter(&mut update.source, update.selection, false);

        assert_eq!(update.source, "- 列表正文  \n");
        assert_eq!(
            VisualProjection::from_markdown(&update.source).text(),
            "• 列表正文\n"
        );
    }

    #[test]
    fn shift_enter_inserts_a_hard_break_without_starting_a_new_list_item() {
        let source = "- 列表正文";
        let projection = VisualProjection::from_markdown(source);
        let edited = format!("{}\n", projection.text());
        let cursor = edited.chars().count();
        let mut update = projection
            .apply_edit(source, &edited, cursor..cursor)
            .unwrap();
        update.selection = complete_visual_enter(&mut update.source, update.selection, true);

        assert_eq!(update.source, "- 列表正文  \n");
        assert_eq!(
            update.selection,
            update.source.chars().count()..update.source.chars().count()
        );
    }

    #[test]
    fn repeated_space_frames_survive_until_enter_and_accept_continuation_text() {
        let mut source = "- 一行文字".to_owned();
        for spaces in 1..=3 {
            let projection = VisualProjection::from_markdown(&source);
            let mut edited = projection.text().to_owned();
            edited.push(' ');
            let cursor = edited.chars().count();
            let update = projection
                .apply_edit(&source, &edited, cursor..cursor)
                .unwrap();
            source = update.source;
            assert_eq!(source, format!("- 一行文字{}", " ".repeat(spaces)));
            assert_eq!(VisualProjection::from_markdown(&source).text(), edited);
        }

        let projection = VisualProjection::from_markdown(&source);
        let mut edited = projection.text().to_owned();
        edited.push('\n');
        let cursor = edited.chars().count();
        let mut update = projection
            .apply_edit(&source, &edited, cursor..cursor)
            .unwrap();
        update.selection = complete_visual_enter(&mut update.source, update.selection, false);
        assert_eq!(update.source, "- 一行文字   \n");
        assert!(!update.source.contains("\n- "));

        source = update.source;
        let projection = VisualProjection::from_markdown(&source);
        let mut edited = projection.text().to_owned();
        edited.push_str("继续输入");
        let cursor = edited.chars().count();
        let update = projection
            .apply_edit(&source, &edited, cursor..cursor)
            .unwrap();
        assert_eq!(update.source, "- 一行文字   \n继续输入");
        assert_eq!(
            VisualProjection::from_markdown(&update.source).text(),
            edited
        );
    }

    #[test]
    fn repeated_enter_frames_preserve_every_plain_blank_line() {
        let mut source = "第一段".to_owned();
        for line_breaks in 1..=4 {
            let projection = VisualProjection::from_markdown(&source);
            let mut edited = projection.text().to_owned();
            edited.push('\n');
            let cursor = edited.chars().count();
            let mut update = projection
                .apply_edit(&source, &edited, cursor..cursor)
                .unwrap();
            update.selection = complete_visual_enter(&mut update.source, update.selection, false);
            source = update.source;

            let expected = format!("第一段{}", "\n".repeat(line_breaks * 2));
            assert_eq!(source, expected);
            assert_eq!(VisualProjection::from_markdown(&source).text(), expected);
        }

        let projection = VisualProjection::from_markdown(&source);
        let mut edited = projection.text().to_owned();
        edited.push_str("第二段");
        let cursor = edited.chars().count();
        let update = projection
            .apply_edit(&source, &edited, cursor..cursor)
            .unwrap();
        assert_eq!(update.source, "第一段\n\n\n\n\n\n\n\n第二段");
    }

    #[test]
    fn container_internal_blank_lines_remain_visible_and_individually_editable() {
        for source in ["- a\n\n\n- b", "> a\n>\n>\n> b"] {
            let projection = VisualProjection::from_markdown(source);
            assert_eq!(
                projection.text().matches('\n').count(),
                source.matches('\n').count(),
                "source: {source:?}, visual: {:?}",
                projection.text()
            );

            let middle_newline = projection
                .text()
                .match_indices('\n')
                .nth(1)
                .map(|(byte, _)| projection.text()[..byte].chars().count())
                .unwrap();
            let mut edited = projection.text().to_owned();
            edited.remove(char_to_byte(&edited, middle_newline));
            let update = projection
                .apply_edit(source, &edited, middle_newline..middle_newline)
                .unwrap();
            assert_eq!(
                update.source.matches('\n').count(),
                source.matches('\n').count() - 1,
                "source: {source:?}, updated: {:?}",
                update.source
            );
        }
    }

    #[test]
    fn empty_formatted_and_crlf_documents_keep_trailing_blank_lines() {
        for (source, expected) in [
            ("\n\n\n", "\n\n\n"),
            ("**粗体**\n\n\n", "粗体\n\n\n"),
            ("段落\r\n\r\n\r\n", "段落\n\n\n"),
        ] {
            let projection = VisualProjection::from_markdown(source);
            assert_eq!(projection.text(), expected, "source: {source:?}");
            assert_eq!(
                projection.source_boundaries.last().copied(),
                Some(source.len()),
                "source: {source:?}"
            );
        }
    }

    #[test]
    fn clicked_inter_block_blank_line_projects_to_its_visual_row() {
        let source = "前置 `无法访问是`  后置\n\n\n\n";
        let cursor = "前置 `无法访问是`  后置\n\n".chars().count();
        let projection =
            VisualProjection::from_markdown_with_selection(source, Some(cursor..cursor));

        assert_eq!(projection.text(), "前置 无法访问是  后置\n\n\n\n");
        let visual_cursor = "前置 无法访问是  后置\n\n".chars().count();
        assert_eq!(
            projection.visual_char_range(source, cursor..cursor),
            visual_cursor..visual_cursor
        );
    }

    #[test]
    fn fenced_code_keeps_blank_content_without_exposing_the_closing_terminator() {
        for (source, expected) in [
            ("```text\n代码\n```", "代码"),
            ("```text\n代码\n\n```", "代码\n"),
            ("```text\n代码\n```\n\n", "代码\n\n"),
        ] {
            assert_eq!(
                VisualProjection::from_markdown(source).text(),
                expected,
                "source: {source:?}"
            );
        }
    }

    #[test]
    fn unfinished_fence_has_an_editable_anchor_and_enter_completes_the_block() {
        let source = "```";
        let projection = VisualProjection::from_markdown(source);
        assert_eq!(projection.text(), "");
        assert_eq!(projection.source_boundaries, vec![source.len()]);

        let mut update = projection.apply_edit(source, "\n", 1..1).unwrap();
        assert_eq!(update.source, "```\n");
        assert_eq!(update.selection, 4..4);
        update.selection =
            complete_fenced_code_on_enter(&mut update.source, update.selection.clone()).unwrap();
        assert_eq!(update.source, "```\n\n```");
        assert_eq!(update.selection, 4..4);

        let completed = VisualProjection::from_markdown(&update.source);
        assert_eq!(completed.text(), "");
        let code = completed.apply_edit(&update.source, "value", 5..5).unwrap();
        assert_eq!(code.source, "```\nvalue\n```");
    }

    #[test]
    fn third_fence_marker_immediately_places_the_cursor_in_the_code_body() {
        for (before, expected, cursor) in [
            ("```", "```\n\n```", 4),
            ("~~~", "~~~\n\n~~~", 4),
            ("  ```", "  ```\n\n  ```", 6),
            ("paragraph\n\n```", "paragraph\n\n```\n\n```", 15),
        ] {
            let mut source = before.to_owned();
            let end = source.chars().count();
            let selection = complete_bare_fenced_code_after_typing(&mut source, end..end).unwrap();
            assert_eq!(source, expected);
            assert_eq!(selection, cursor..cursor);
        }

        let mut language = "```rust".to_owned();
        let end = language.chars().count();
        assert!(
            complete_bare_fenced_code_after_typing(&mut language, end..end).is_none(),
            "a fence and info string delivered in one input event remains editable until Enter"
        );
        let mut nested = "```\ncode\n```".to_owned();
        let end = nested.chars().count();
        assert!(complete_bare_fenced_code_after_typing(&mut nested, end..end).is_none());

        let mut indented = "    ```".to_owned();
        let end = indented.chars().count();
        assert!(complete_bare_fenced_code_after_typing(&mut indented, end..end).is_none());
        assert_eq!(indented, "    ```");

        let mut stale_cursor = "```".to_owned();
        assert_eq!(
            complete_bare_fenced_code_after_typing(&mut stale_cursor, 2..2),
            Some(4..4)
        );
        assert_eq!(stale_cursor, "```\n\n```");
    }

    #[test]
    fn an_explicit_closer_consumes_the_hidden_paired_closer_and_exits() {
        for (before, expected) in [
            ("```\ncode\n```\n```", "```\ncode\n```\n\n"),
            ("~~~text\n中文\n~~~\n~~~", "~~~text\n中文\n~~~\n\n"),
        ] {
            let mut source = before.to_owned();
            let typed_end = source[..source.rfind('\n').unwrap()].chars().count();
            let selection =
                consume_paired_fenced_code_closer(&mut source, typed_end..typed_end).unwrap();
            assert_eq!(source, expected);
            assert_eq!(
                selection,
                expected.chars().count()..expected.chars().count()
            );
        }

        let mut longer_outer = "````\n```\n````".to_owned();
        let cursor = "````\n```".chars().count();
        assert!(consume_paired_fenced_code_closer(&mut longer_outer, cursor..cursor).is_none());

        let mut stale_cursor = "```\ncode\n```\n```".to_owned();
        assert_eq!(
            consume_paired_fenced_code_closer(&mut stale_cursor, 2..3),
            Some(14..14)
        );
        assert_eq!(stale_cursor, "```\ncode\n```\n\n");
    }

    #[test]
    fn arrow_exit_addresses_a_normal_paragraph_after_the_closing_fence() {
        for (before, expected, cursor) in [
            ("```\ncode\n```", "```\ncode\n```\n\n", 14),
            ("```rust\ncode\n```\n", "```rust\ncode\n```\n\n", 18),
            ("~~~\ncode\n~~~\n\n\n", "~~~\ncode\n~~~\n\n\n", 14),
        ] {
            let mut source = before.to_owned();
            let selection = paragraph_after_fenced_code(&mut source).unwrap();
            assert_eq!(source, expected);
            assert_eq!(selection, cursor..cursor);
        }
    }

    #[test]
    fn exposes_the_fenced_language_without_exposing_the_markers() {
        assert_eq!(
            fenced_code_language("```rust\nfn main() {}\n```"),
            Some("rust")
        );
        assert_eq!(
            fenced_code_language("~~~ text linenos\nvalue\n~~~"),
            Some("text linenos")
        );
        assert_eq!(fenced_code_language("```\nvalue\n```"), None);
    }

    #[test]
    fn exposes_only_complete_fenced_code_content_for_copying() {
        assert_eq!(
            fenced_code_content("```rust\nfn main() {}\nlet n = 1;\n```"),
            Some("fn main() {}\nlet n = 1;")
        );
        assert_eq!(fenced_code_content("~~~\r\n中文\r\n~~~\r\n"), Some("中文"));
        assert_eq!(fenced_code_content("```\n```"), Some(""));
        assert_eq!(fenced_code_content("```\n\n```"), Some(""));
        assert_eq!(fenced_code_content("```\nunclosed"), None);
    }

    #[test]
    fn completing_a_fence_preserves_language_length_and_indentation() {
        for (before, after) in [
            ("```rust\n", "```rust\n\n```"),
            ("  ~~~~text\n", "  ~~~~text\n\n  ~~~~"),
        ] {
            let mut source = before.to_owned();
            let cursor = source.chars().count();
            let selection = complete_fenced_code_on_enter(&mut source, cursor..cursor).unwrap();
            assert_eq!(source, after);
            assert_eq!(selection, cursor..cursor);
        }

        let mut plain = "ordinary\n".to_owned();
        let cursor = plain.chars().count();
        assert!(complete_fenced_code_on_enter(&mut plain, cursor..cursor).is_none());
    }

    #[test]
    fn list_exit_collapses_only_its_structural_separator() {
        let source = "- 项目\n\n";
        let projection = VisualProjection::from_markdown(source);
        assert_eq!(projection.text(), "• 项目\n");

        let edited = format!("{}\n", projection.text());
        let cursor = edited.chars().count();
        let mut update = projection
            .apply_edit(source, &edited, cursor..cursor)
            .unwrap();
        update.selection = complete_visual_enter(&mut update.source, update.selection, false);
        assert_eq!(update.source, "- 项目\n\n\n\n");
        assert_eq!(
            VisualProjection::from_markdown(&update.source).text(),
            "• 项目\n\n\n"
        );
    }

    #[test]
    fn backspace_removes_exactly_one_of_several_blank_lines() {
        let source = "段落\n\n\n";
        let projection = VisualProjection::from_markdown(source);
        let mut edited = projection.text().to_owned();
        edited.pop();
        let cursor = edited.chars().count();
        let update = projection
            .apply_edit(source, &edited, cursor..cursor)
            .unwrap();

        assert_eq!(update.source, "段落\n\n");
        assert_eq!(
            VisualProjection::from_markdown(&update.source).text(),
            edited
        );
        assert_eq!(update.selection, cursor..cursor);
    }

    #[test]
    fn backspace_removes_one_trailing_space_without_collapsing_the_cursor() {
        let source = "- 文本  ";
        let projection = VisualProjection::from_markdown(source);
        let mut edited = projection.text().to_owned();
        edited.pop();
        let cursor = edited.chars().count();
        let update = projection
            .apply_edit(source, &edited, cursor..cursor)
            .unwrap();

        assert_eq!(update.source, "- 文本 ");
        assert_eq!(
            VisualProjection::from_markdown(&update.source).text(),
            edited
        );
        assert_eq!(update.selection, cursor..cursor);
    }

    #[test]
    fn heading_enter_creates_a_plain_visual_paragraph() {
        let source = "# 标题";
        let projection = VisualProjection::from_markdown(source);
        let edited = "标题\n正文";
        let cursor = edited.chars().count();
        let update = projection
            .apply_edit(source, edited, cursor..cursor)
            .unwrap();

        assert_eq!(update.source, "# 标题\n正文");
        let updated = VisualProjection::from_markdown(&update.source);
        assert_eq!(updated.text(), edited);
        let runs = updated.runs_for(updated.text());
        assert!(runs.iter().any(|run| run.style.heading == 1));
        assert!(runs.iter().any(|run| run.style.heading == 0));
    }

    #[test]
    fn keeps_one_editable_blank_line_after_exiting_a_list() {
        let source = "- 第一项\n\n";
        let projection = VisualProjection::from_markdown(source);

        assert_eq!(projection.text(), "• 第一项\n");
        let source_cursor = source[..source.len() - 1].chars().count();
        assert_eq!(
            projection.visual_char_for_source_byte(char_to_byte(source, source_cursor)),
            projection.text().chars().count()
        );

        let edited = format!("{}列表后的普通段落", projection.text());
        let cursor = edited.chars().count();
        let update = projection
            .apply_edit(source, &edited, cursor..cursor)
            .unwrap();
        assert_eq!(update.source, "- 第一项\n\n列表后的普通段落");
    }

    #[test]
    fn keeps_the_visual_cursor_after_a_single_heading_newline() {
        let source = "# 标题\n";
        let projection = VisualProjection::from_markdown(source);

        assert_eq!(projection.text(), "标题\n");
        assert_eq!(
            projection.visual_char_for_source_byte(source.len()),
            projection.text().chars().count()
        );

        let mut edited = projection.text().to_owned();
        edited.push_str("正文");
        let cursor = edited.chars().count();
        let update = projection
            .apply_edit(source, &edited, cursor..cursor)
            .unwrap();
        assert_eq!(update.source, "# 标题\n正文");
    }

    proptest! {
        #[test]
        fn visible_inline_format_edits_round_trip_without_losing_hidden_syntax(
            prefix in safe_inline_text(0..8),
            content in safe_inline_text(1..20),
            suffix in safe_inline_text(0..8),
            delimiter_index in 0usize..4,
            raw_start in any::<usize>(),
            raw_end in any::<usize>(),
            delete in any::<bool>(),
        ) {
            let delimiter = ["*", "**", "~~", "`"][delimiter_index];
            let source = format!("{prefix}{delimiter}{content}{delimiter}{suffix}");
            let projection = VisualProjection::from_markdown(&source);
            let expected_visual = format!("{prefix}{content}{suffix}");
            prop_assume!(projection.text() == expected_visual);

            let content_len = content.chars().count();
            let mut local_start = raw_start % (content_len + 1);
            let mut local_end = raw_end % (content_len + 1);
            if local_start > local_end {
                std::mem::swap(&mut local_start, &mut local_end);
            }
            if local_start == local_end {
                local_end = (local_end + 1).min(content_len);
                if local_start == local_end {
                    local_start = local_start.saturating_sub(1);
                }
            }
            let visual_start = prefix.chars().count() + local_start;
            let visual_end = prefix.chars().count() + local_end;
            let replacement = if delete { "" } else { "中🙂" };
            let mut edited = expected_visual;
            edited.replace_range(
                char_to_byte(&edited, visual_start)..char_to_byte(&edited, visual_end),
                replacement,
            );
            prop_assume!(edited != projection.text());
            let cursor = visual_start + replacement.chars().count();
            let update = projection
                .apply_edit(&source, &edited, cursor..cursor)
                .expect("a visible inline edit must map back to Markdown");
            let reparsed = VisualProjection::from_markdown(&update.source);
            prop_assert_eq!(
                reparsed.text(),
                edited,
                "updated source: {:?}",
                update.source
            );
            prop_assert!(update.selection.end <= update.source.chars().count());
        }

        #[test]
        fn visual_boundaries_and_unicode_edits_stay_utf8_safe(source in any::<String>()) {
            let projection = VisualProjection::from_markdown(&source);
            prop_assert_eq!(
                projection.source_boundaries.len(),
                projection.text().chars().count() + 1
            );
            prop_assert!(
                projection
                    .source_boundaries
                    .windows(2)
                    .all(|pair| pair[0] <= pair[1])
            );
            let boundaries_are_valid = projection.source_boundaries.iter().all(|boundary| {
                *boundary <= source.len() && source.is_char_boundary(*boundary)
            });
            prop_assert!(boundaries_are_valid);

            let insertion = projection.text().chars().count() / 2;
            let mut edited = projection.text().to_owned();
            edited.insert(char_to_byte(&edited, insertion), '🙂');
            let selection = insertion + 1..insertion + 1;
            if let Some(update) = projection.apply_edit(&source, &edited, selection) {
                prop_assert!(update.selection.end <= update.source.chars().count());
                prop_assert!(update.selection.start <= update.selection.end);
            }
        }
    }
}
