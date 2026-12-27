//! A live source position belongs to the tab that created it. Only byte
//! offsets follow text patches. A dropped handle never retains document text.
use super::{Document, Range, SnapshotToken, TextPatch};
use crate::editing::char_to_byte;
use std::sync::{Arc, Weak};

#[derive(Debug)]
pub(crate) struct TextMark {
    token: SnapshotToken,
    original: Range<usize>,
    key: Arc<()>,
}

impl TextMark {
    pub(crate) fn document_id(&self) -> u64 {
        self.token.document_id()
    }

    pub(crate) fn resolve(&self, document: &Document) -> Option<Range<usize>> {
        if self.token == document.snapshot_token() {
            return Some(self.original.clone());
        }
        let at = document
            .marks
            .0
            .iter()
            .find(|entry| entry.owner.as_ptr() == Arc::as_ptr(&self.key))?;
        let start = document.content.get(..at.bytes.start)?.chars().count();
        let len = document.content.get(at.bytes.clone())?.chars().count();
        Some(start..start + len)
    }
}

#[derive(Default, Debug)]
pub(super) struct Marks(Vec<Entry>);

#[derive(Debug)]
struct Entry {
    owner: Weak<()>,
    bytes: Range<usize>,
    // A coalesced patch is always relative to the start of the typing burst.
    before_typing: Range<usize>,
}

impl Document {
    pub(crate) fn mark(&mut self, selection: Range<usize>) -> TextMark {
        self.finish_typing_group();
        let start = char_to_byte(&self.content, selection.start);
        let len = char_to_byte(&self.content[start..], selection.len());
        let bytes = start..start + len;
        let key = Arc::new(());
        self.marks.0.retain(|entry| entry.owner.strong_count() != 0);
        self.marks.0.push(Entry {
            owner: Arc::downgrade(&key),
            before_typing: bytes.clone(),
            bytes,
        });
        TextMark {
            token: self.snapshot_token(),
            original: selection,
            key,
        }
    }
}

impl Marks {
    pub(super) fn forward(&mut self, patch: &TextPatch, coalesced: bool) {
        self.apply(
            patch.start,
            patch.removed.len(),
            patch.inserted.len(),
            coalesced,
        );
    }

    pub(super) fn reverse(&mut self, patch: &TextPatch) {
        self.apply(
            patch.start,
            patch.inserted.len(),
            patch.removed.len(),
            false,
        );
    }

    fn apply(&mut self, at: usize, removed: usize, inserted: usize, coalesced: bool) {
        self.0.retain_mut(|entry| {
            if entry.owner.strong_count() == 0 {
                return false;
            }
            if !coalesced {
                entry.before_typing = entry.bytes.clone();
            }
            let old = &entry.before_typing;
            entry.bytes = if at + removed <= old.start {
                (old.start - removed + inserted)..(old.end - removed + inserted)
            } else if at >= old.end {
                old.clone()
            } else {
                // The selected text no longer exists intact. Return a caret,
                // never a selection that could overwrite unrelated content.
                let end = at + inserted;
                end..end
            };
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::EditKind;

    fn doc(text: &str) -> Document {
        let mut d = Document::untitled(1);
        d.content = text.into();
        d.update_after_edit();
        d
    }

    #[test]
    fn marks_follow_coalesced_unicode_edits_undo_and_redo() {
        let mut d = doc("甲段\n🦆a\u{301}尾");
        let selection = d.mark(3..6);
        let after = d.mark(7..7);
        for (i, c) in "水🙂位".chars().enumerate() {
            d.edit(EditKind::Typing, Some(i..i), |text| {
                text.insert(char_to_byte(text, i), c);
                Some(i + 1..i + 1)
            });
            assert_eq!(selection.resolve(&d), Some(4 + i..7 + i));
            assert_eq!(after.resolve(&d), Some(8 + i..8 + i));
        }
        d.undo().unwrap();
        assert_eq!(selection.resolve(&d), Some(3..6));
        assert_eq!(after.resolve(&d), Some(7..7));
        d.redo().unwrap();
        assert_eq!(selection.resolve(&d), Some(6..9));
        assert_eq!(after.resolve(&d), Some(10..10));
    }

    #[test]
    fn insertions_at_either_edge_keep_only_original_text_and_overlap_collapses() {
        let mut d = doc("北岸水位");
        let selection = d.mark(1..3);
        for (index, ch, expected) in [(1, '南', 2..4), (4, '浅', 2..4), (3, '🙂', 4..4)] {
            d.edit(EditKind::Other, None, |s| {
                s.insert(char_to_byte(s, index), ch);
                None
            });
            assert_eq!(selection.resolve(&d), Some(expected));
        }
        d.edit(EditKind::Other, None, |s| {
            *s = "新".into();
            None
        });
        assert_eq!(selection.resolve(&d), Some(1..1));
    }

    #[test]
    fn dropped_marks_are_pruned_and_foreign_or_replaced_buffers_cannot_resolve_them() {
        let mut first = doc("甲");
        let second = doc("乙");
        for _ in 0..1000 {
            drop(first.mark(1..1));
        }
        let mark = first.mark(0..1);
        assert_eq!(first.marks.0.len(), 1);
        assert_eq!(mark.document_id(), first.id());
        assert_eq!(mark.resolve(&second), None);
        first.install_reload(second);
        assert_eq!(mark.resolve(&first), None);
        let other = first.mark(0..1);
        first.content.clear();
        first.update_after_edit();
        assert_eq!(other.resolve(&first), None);
    }
}
