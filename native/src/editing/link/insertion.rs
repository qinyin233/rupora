//! Insert an inline link without turning surrounding formatting into literal
//! punctuation. All offsets here are UTF-8 bytes in the source.
use super::super::protect_link_prefix;
use crate::inline_format::{FormatSpan, style_spans};
use std::ops::Range;

pub(in crate::editing) struct PlacedLink {
    pub(in crate::editing) link: Range<usize>,
    pub(in crate::editing) label: Range<usize>,
}

pub(in crate::editing) fn insert(
    text: &mut String,
    selected: Range<usize>,
    label: &str,
    destination: &str,
) -> PlacedLink {
    let mut source = format!("[{label}]({destination})");
    let mut target = selected.clone();
    let mut label_offset = 1;

    if text[..selected.start].ends_with(['*', '_', '~'])
        || text[selected.end..].starts_with(['*', '_', '~'])
    {
        let mut enclosing = styles(text, &selected);
        if !enclosing.is_empty() && loses_style(text, &selected, &source, &enclosing) {
            // Keep exact wrappers together inside the link. For example
            // A**[word](url)**B has literal stars; A[**word**](url)B does not.
            while let Some(span) = enclosing.last()
                && span.body == target
            {
                target = span.syntax.clone();
                enclosing.pop();
            }
            let opening = &text[target.start..selected.start];
            let closing = &text[selected.end..target.end];
            source.insert_str(1 + label.len(), closing);
            source.insert_str(1, opening);
            label_offset += opening.len();

            // Only contiguous delimiters can lose their flanking boundary.
            // Do not rewrite unrelated formatting outside the edited phrase.
            let mut first = enclosing.len();
            let mut edge = target.clone();
            for span in enclosing.iter().rev() {
                if span.body.start != edge.start && span.body.end != edge.end {
                    break;
                }
                first -= 1;
                edge = span.syntax.clone();
            }
            if first < enclosing.len() {
                target = protect_partial_styles(text, &enclosing[first..], target);
            }
        }
    }
    let extra = protect_link_prefix(text, target.start, false);
    let start = target.start + extra;
    text.replace_range(start..target.end + extra, &source);
    let name = start + label_offset;
    PlacedLink {
        link: start..start + source.len(),
        label: name..name + label.len(),
    }
}

fn styles(text: &str, selected: &Range<usize>) -> Vec<FormatSpan> {
    style_spans(text)
        .take_while(|span| span.syntax.start <= selected.start)
        .filter(|span| {
            !span.html && span.body.start <= selected.start && selected.end <= span.body.end
        })
        .collect()
}

fn loses_style(text: &str, selected: &Range<usize>, source: &str, old: &[FormatSpan]) -> bool {
    // A standalone **[word](url)** still parses correctly. Leave its
    // surrounding source untouched, including the user's delimiter choice.
    let mut candidate = text.to_owned();
    candidate.replace_range(selected.clone(), source);
    let link = selected.start..selected.start + source.len();
    let new = styles(&candidate, &link);
    old.len() != new.len()
        || old.iter().zip(new).any(|(a, b)| {
            a.kind != b.kind
                || a.syntax.start != b.syntax.start
                || a.syntax.end - selected.end != b.syntax.end - link.end
        })
}

fn protect_partial_styles(
    text: &mut String,
    styles: &[FormatSpan],
    selected: Range<usize>,
) -> Range<usize> {
    // Only part of a styled phrase is being linked. Retain styling on
    // both sides with balanced HTML, rewriting nested spans in one pass.
    let mut result = String::with_capacity(text.len());
    let mut at = 0;
    for span in styles {
        result.push_str(&text[at..span.syntax.start]);
        result.push_str(span.kind.html().0);
        at = span.body.start;
    }
    let extra = result.len() - at;
    for span in styles.iter().rev() {
        result.push_str(&text[at..span.body.end]);
        result.push_str(span.kind.html().1);
        at = span.syntax.end;
    }
    result.push_str(&text[at..]);
    *text = result;
    selected.start + extra..selected.end + extra
}
