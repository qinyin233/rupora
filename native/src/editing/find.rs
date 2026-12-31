//! Sparse, non-overlapping matches on the original Markdown. A group
//! remembers just its first match and byte extent. Replaying one group
//! bounds both long gaps and the cost of dense one-character searches.
use super::{Range, byte_matches};
use crate::document::{Document, SnapshotToken};
use std::task::Poll;

const COUNT_STEP: usize = 256 * 1024;
pub(crate) const MAX_LIVE_QUERY: usize = COUNT_STEP / 4;
const GROUP_HITS: usize = 512;
const GROUP_SPAN: usize = 16 * 1024;

#[derive(Default)]
pub(crate) struct FindIndex {
    token: Option<SnapshotToken>,
    query: String,
    match_case: bool,
    width: usize,
    next: usize,
    scanned_chars: usize,
    total: usize,
    groups: Vec<Group>,
    selected: Option<(usize, usize)>,
}

struct Group {
    start: usize,
    end: usize,
    character: usize,
    ordinal: usize,
}

impl Group {
    fn bytes<'a>(
        &self,
        index: &'a FindIndex,
        text: &'a str,
    ) -> impl Iterator<Item = Range<usize>> + 'a {
        let start = self.start;
        byte_matches(&text[start..self.end], &index.query, index.match_case)
            .map(move |hit| start + hit.start..start + hit.end)
    }

    fn chars<'a>(
        &self,
        index: &'a FindIndex,
        text: &'a str,
    ) -> impl Iterator<Item = Range<usize>> + 'a {
        let mut byte = self.start;
        let mut at = self.character;
        self.bytes(index, text).map(move |hit| {
            at += text[byte..hit.start].chars().count();
            let start = at;
            at += index.width;
            byte = hit.end;
            start..at
        })
    }
}

// Long terms skip the live index. Searching a suffix starting at the
// caret could invent an overlapping hit that Replace All never visits.
fn unindexed_match(
    text: &str,
    query: &str,
    match_case: bool,
    from: usize,
    forward: bool,
) -> Option<Range<usize>> {
    if query.len() > text.len() {
        return None;
    }
    if !forward {
        return super::find_previous(text, query, from, match_case);
    }
    let start = super::char_to_byte(text, from);
    let mut hits = byte_matches(text, query, match_case);
    let first = hits.next()?;
    let hit = if first.start >= start {
        first
    } else {
        hits.find(|hit| hit.start >= start).unwrap_or(first)
    };
    Some(super::byte_range_to_char_range(text, hit))
}

impl FindIndex {
    pub(crate) fn valid_for(&self, doc: &Document, query: &str, match_case: bool) -> bool {
        self.token == Some(doc.snapshot_token())
            && self.match_case == match_case
            && self.query == query
    }

    pub(crate) fn current(&self, token: SnapshotToken) -> bool {
        self.token == Some(token)
    }

    // Keep the end of the last complete match. The next step rechecks
    // only possible starts in the overlap, including split UTF-8 scalars.
    pub(crate) fn advance(
        &mut self,
        doc: &Document,
        query: &str,
        match_case: bool,
    ) -> Option<usize> {
        debug_assert!((1..=MAX_LIVE_QUERY).contains(&query.len()));
        if !self.valid_for(doc, query, match_case) {
            *self = Self {
                token: Some(doc.snapshot_token()),
                query: query.to_owned(),
                match_case,
                width: query.chars().count(),
                ..Self::default()
            };
        }
        let text = &doc.content;
        if self.next == text.len() {
            return Some(self.total);
        }
        let start = self.next;
        let end = text.floor_char_boundary(start + COUNT_STEP);
        let mut measured = start;
        for hit in byte_matches(&text[start..end], query, match_case) {
            let byte = start + hit.start;
            self.next = start + hit.end;
            if let Some(group) = self.groups.last_mut()
                && self.total - group.ordinal < GROUP_HITS
                && byte - group.start < GROUP_SPAN
            {
                group.end = self.next;
            } else {
                self.scanned_chars += text[measured..byte].chars().count();
                measured = byte;
                self.groups.push(Group {
                    start: byte,
                    end: self.next,
                    character: self.scanned_chars,
                    ordinal: self.total,
                });
            }
            self.total += 1;
        }
        self.next = if end == text.len() {
            end
        } else {
            self.next
                .max(text.ceil_char_boundary(end + 1 - query.len()))
        };
        self.scanned_chars += text[measured..self.next].chars().count();
        (self.next == text.len()).then_some(self.total)
    }

    pub(crate) fn selected_byte(&self) -> Option<usize> {
        self.selected.map(|pair| pair.0)
    }
    pub(crate) fn selected_bytes(&self) -> Option<(Range<usize>, usize)> {
        self.selected_byte()
            .map(|byte| (byte..byte + self.query.len(), self.width))
    }

    pub(crate) fn selected_char(&self) -> Option<usize> {
        self.selected.map(|pair| pair.1)
    }

    pub(crate) fn ordinal(&mut self, text: &str, selection: Range<usize>) -> Option<usize> {
        self.selected = None;
        if selection.len() != self.width {
            return None;
        }
        let last = self
            .groups
            .partition_point(|g| g.character <= selection.start);
        let group = self.groups.get(last.checked_sub(1)?)?;
        let offset = group
            .chars(self, text)
            .take_while(|hit| hit.start <= selection.start)
            .position(|hit| hit == selection)?;
        let byte = group.start
            + super::char_to_byte(
                &text[group.start..group.end],
                selection.start - group.character,
            );
        self.selected = Some((byte, selection.start));
        Some(group.ordinal + offset + 1)
    }

    // Navigation reuses the forward partition of Replace All. A query may
    // arrive in the same input packet as Enter, before the first live count.
    pub(crate) fn navigate(
        &mut self,
        doc: &Document,
        query: &str,
        match_case: bool,
        from: usize,
        forward: bool,
    ) -> Poll<Option<Range<usize>>> {
        let text = &doc.content;
        if query.len() > MAX_LIVE_QUERY {
            *self = Self::default();
            return Poll::Ready(unindexed_match(text, query, match_case, from, forward));
        }
        let done = self.advance(doc, query, match_case).is_some();
        if done && self.groups.is_empty() {
            return Poll::Ready(None);
        }
        if forward {
            let start = self
                .groups
                .partition_point(|g| g.character < from)
                .saturating_sub(1);
            if let Some(hit) = self.groups[start..]
                .iter()
                .flat_map(|g| g.chars(self, text))
                .find(|h| h.start >= from)
            {
                return Poll::Ready(Some(hit));
            }
            if done {
                let first = self.groups[0].character;
                return Poll::Ready(Some(first..first + self.width));
            }
        } else if done || self.scanned_chars >= from {
            let past = self
                .groups
                .partition_point(|g| g.character + self.width <= from);
            if past > 0 {
                return Poll::Ready(
                    self.groups[past - 1]
                        .chars(self, text)
                        .take_while(|h| h.end <= from)
                        .last(),
                );
            }
            if done {
                return Poll::Ready(
                    self.groups
                        .last()
                        .and_then(|group| group.chars(self, text).last()),
                );
            }
        }
        Poll::Pending
    }

    pub(crate) fn in_bytes<'a>(
        &'a self,
        text: &'a str,
        visible: Range<usize>,
    ) -> impl Iterator<Item = Range<usize>> + 'a {
        let start = self.groups.partition_point(|g| g.end <= visible.start);
        self.groups[start..]
            .iter()
            .take_while(move |g| g.start < visible.end)
            .flat_map(move |g| g.bytes(self, text))
            .skip_while(move |hit| hit.end <= visible.start)
            .take_while(move |hit| hit.start < visible.end)
    }

    pub(crate) fn in_chars<'a>(
        &'a self,
        text: &'a str,
        visible: Range<usize>,
    ) -> impl Iterator<Item = Range<usize>> + 'a {
        let start = self
            .groups
            .partition_point(|g| g.character <= visible.start)
            .saturating_sub(1);
        self.groups[start..]
            .iter()
            .take_while(move |g| g.character < visible.end)
            .flat_map(move |g| g.chars(self, text))
            .skip_while(move |hit| hit.end <= visible.start)
            .take_while(move |hit| hit.start < visible.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::EditKind;
    use crate::editing;

    #[test]
    fn match_count_preserves_utf8_and_non_overlapping_matches_at_step_boundaries() {
        for (query, body) in [
            ("aaa", "aAaAaAAa"),
            ("文a🙂", "文A🙂文a🙂文a"),
            ("Aa中🙂Z", "AA中🙂zaa中🙂Z"),
        ] {
            for cut in 0..=body.len() {
                let mut doc = Document::untitled(1);
                doc.content = format!("{}{body}!", ".".repeat(COUNT_STEP - cut));
                for case in [true, false] {
                    let mut progress = FindIndex::default();
                    let expected =
                        editing::replace_all(&mut doc.content.to_string(), query, "x", case);
                    assert_eq!(progress.advance(&doc, query, case), None);
                    assert!(doc.content.is_char_boundary(progress.next));
                    assert_eq!(
                        progress.advance(&doc, query, case),
                        Some(expected),
                        "{query} {cut}"
                    );
                    assert_eq!(progress.advance(&doc, query, case), Some(expected));
                }
            }
        }
    }

    #[test]
    fn match_count_restarts_on_edits_document_switches_or_changed_terms() {
        let mut doc = Document::untitled(1);
        doc.content = "a".repeat(COUNT_STEP * 2) + "A";
        let mut other = Document::untitled(2);
        other.content = "Aa文".into();
        let mut progress = FindIndex::default();
        assert_eq!(progress.advance(&doc, "aa", false), None);
        assert_eq!(progress.total, COUNT_STEP / 2);
        assert_eq!(progress.advance(&other, "aa", false), Some(1));
        assert_eq!(progress.advance(&other, "aa", true), Some(0));
        assert_eq!(progress.advance(&other, "文", true), Some(1));
        assert_eq!(progress.advance(&doc, "a", false), None);
        assert_eq!(progress.advance(&doc, "a", false), None);
        assert_eq!(progress.advance(&doc, "a", false), Some(COUNT_STEP * 2 + 1));
        doc.edit(EditKind::Typing, None, |text| {
            *text = "aA".into();
            None
        });
        assert_eq!(progress.advance(&doc, "a", false), Some(2));
        doc.undo().unwrap();
        assert_eq!(progress.advance(&doc, "a", false), None);
    }

    #[test]
    fn sparse_index_visits_visible_hits_in_the_same_order_as_replace_all() {
        for (term, body) in [
            ("aa", "aAaAaAA"),
            ("中🙂", "A中🙂中🙂B"),
            ("ABCdefGHij", "aBCDefghIj与abcdEFGhij"),
            ("Δ", "δΔ"),
        ] {
            let mut doc = Document::untitled(1);
            doc.content = format!(
                "{}{}{}{}",
                body.repeat(542),
                "　".repeat(10_000),
                body.repeat(211),
                "…".repeat(999)
            );
            let text = &doc.content;
            for case in [false, true] {
                let mut index = FindIndex::default();
                let bytes = byte_matches(text, term, case).collect::<Vec<_>>();
                let mut pos = 0;
                let mut at = 0;
                let chars = bytes
                    .iter()
                    .map(|r| {
                        at += text[pos..r.start].chars().count();
                        let start = at;
                        at += term.chars().count();
                        pos = r.end;
                        start..at
                    })
                    .collect::<Vec<_>>();
                assert_eq!(index.advance(&doc, term, case), Some(chars.len()));
                for hit in chars.iter().step_by(31) {
                    let i = chars.partition_point(|r| r.start < hit.start);
                    assert_eq!(index.ordinal(text, hit.clone()), Some(i + 1));
                    assert_eq!(
                        index.navigate(&doc, term, case, hit.end, true),
                        Poll::Ready(Some(chars[(i + 1) % chars.len()].clone()))
                    );
                    assert_eq!(
                        index.navigate(&doc, term, case, hit.start, false),
                        Poll::Ready(Some(chars[(i + chars.len() - 1) % chars.len()].clone()))
                    );
                    for cut in 0..=term.chars().count() {
                        let start = hit.start + cut;
                        let end = start + 13;
                        let visible = start..end;
                        let bytes_visible = crate::editing::char_to_byte(text, start)
                            ..crate::editing::char_to_byte(text, end);
                        let expected = chars
                            .iter()
                            .filter(|r| r.start < end && r.end > start)
                            .cloned()
                            .collect::<Vec<_>>();
                        let expected_bytes = bytes
                            .iter()
                            .filter(|r| r.start < bytes_visible.end && r.end > bytes_visible.start)
                            .cloned()
                            .collect::<Vec<_>>();
                        assert_eq!(index.in_chars(text, visible).collect::<Vec<_>>(), expected);
                        assert_eq!(
                            index.in_bytes(text, bytes_visible).collect::<Vec<_>>(),
                            expected_bytes
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn dense_matches_use_bounded_groups_and_wrap_across_count_steps() {
        let mut doc = Document::untitled(1);
        let n = COUNT_STEP * 3 + 1;
        doc.content = "a".repeat(n);
        let mut index = FindIndex::default();
        assert_eq!(
            index.navigate(&doc, "aa", true, 1, true),
            Poll::Ready(Some(2..4))
        );
        assert_eq!(index.navigate(&doc, "aa", true, 0, false), Poll::Pending);
        let last = loop {
            if let Poll::Ready(result) = index.navigate(&doc, "aa", true, 0, false) {
                break result;
            }
        };
        assert_eq!(last, Some(n - 3..n - 1));
        assert_eq!(index.groups.len(), (n / 2).div_ceil(GROUP_HITS));
        assert_eq!(index.total, n / 2);
        assert_eq!(index.ordinal(&doc.content, n - 3..n - 1), Some(n / 2));
        assert_eq!(
            index.navigate(&doc, "aa", true, n, true),
            Poll::Ready(Some(0..2))
        );
        assert_eq!(
            index
                .in_chars(&doc.content, COUNT_STEP - 1..COUNT_STEP + 1)
                .collect::<Vec<_>>(),
            [COUNT_STEP - 2..COUNT_STEP, COUNT_STEP..COUNT_STEP + 2]
        );
        assert!(index.current(doc.snapshot_token()));
    }
}
