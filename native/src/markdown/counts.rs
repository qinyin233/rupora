//! Characters exclude Unicode whitespace. Each maximal non-whitespace run
//! contributes one word. Every newline starts a line, including at EOF.
use super::MarkdownAnalysis;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TextCounts {
    pub characters: usize,
    pub words: usize,
    pub lines: usize,
}

impl From<&MarkdownAnalysis> for TextCounts {
    fn from(a: &MarkdownAnalysis) -> Self {
        Self {
            characters: a.characters,
            words: a.words,
            lines: a.lines,
        }
    }
}

impl TextCounts {
    pub(super) fn measure(text: &str) -> Self {
        Self::span(text, false, false)
    }

    fn span(text: &str, mut in_word: bool, right_in_word: bool) -> Self {
        let mut counts = Self {
            lines: 1,
            ..Self::default()
        };
        for ch in text.chars() {
            let member = !ch.is_whitespace();
            counts.characters += usize::from(member);
            counts.words += usize::from(member && !in_word);
            counts.lines += usize::from(ch == '\n');
            in_word = member;
        }
        // The first character after the edit can gain or lose a word start.
        counts.words += usize::from(right_in_word && !in_word);
        counts
    }

    /// The text already contains the replacement. Only two neighboring
    /// scalars can affect word boundaries beyond the changed slice.
    pub(crate) fn replaced(
        self,
        text: &str,
        start: usize,
        removed: &str,
        inserted: &str,
    ) -> Option<Self> {
        // Defer a whole-document paste or a distant coalesced edit to the
        // existing idle refresh instead of scanning it on the input frame.
        if removed.len().saturating_add(inserted.len()) > 64 * 1024 {
            return None;
        }
        let word = |c: char| !c.is_whitespace();
        let left = text.get(..start)?.chars().next_back().is_some_and(word);
        let right = text
            .get(start.checked_add(inserted.len())?..)?
            .chars()
            .next()
            .is_some_and(word);
        let old = Self::span(removed, left, right);
        let new = Self::span(inserted, left, right);
        Some(Self {
            characters: self.characters.checked_sub(old.characters)? + new.characters,
            words: self.words.checked_sub(old.words)? + new.words,
            lines: self.lines.checked_sub(old.lines)? + new.lines,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(text: &str) -> TextCounts {
        TextCounts {
            characters: text.chars().filter(|c| !c.is_whitespace()).count(),
            words: text.split_whitespace().count(),
            lines: text.split('\n').count(),
        }
    }

    #[test]
    fn replacement_counts_include_word_breaks_on_both_edges() {
        let parts = [
            "",
            "a",
            " ",
            "\r\n",
            "\u{3000}",
            "秋风",
            "🦆\n🌙",
            "i\u{301}",
            "\ta\u{a0}b ",
        ];
        for left in parts {
            for right in parts {
                for removed in parts {
                    let old = reference(&format!("{left}{removed}{right}"));
                    for added in parts {
                        let current = format!("{left}{added}{right}");
                        let value = old.replaced(&current, left.len(), removed, added);
                        assert_eq!(
                            value,
                            Some(reference(&current)),
                            "left={left:?} removed={removed:?} added={added:?} right={right:?}"
                        );
                    }
                }
            }
        }
    }
}
