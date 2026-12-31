//! Line and column positions in the editor's normalized UTF-8 source.
use super::char_to_byte;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Position {
    pub line: usize,
    pub column: usize,
}

pub(super) fn line_start_byte(text: &str, line: usize) -> Option<usize> {
    match line {
        0 => None,
        1 => Some(0),
        n => text.match_indices('\n').nth(n - 2).map(|(at, _)| at + 1),
    }
}

impl Position {
    /// egui addresses Unicode scalar values, including combining marks.
    /// A trailing newline adds an empty line with an insertion point at 1.
    pub fn at(text: &str, cursor: usize) -> Self {
        let prefix = &text[..char_to_byte(text, cursor)];
        let last = prefix.rsplit_once('\n').map_or(prefix, |(_, tail)| tail);
        Self {
            line: line_count(prefix),
            column: last.chars().count() + 1,
        }
    }

    /// Return the absolute character offset and the unwrapped source line.
    pub fn resolve(self, text: &str) -> Result<(usize, &str), RangeError> {
        let start = line_start_byte(text, self.line).ok_or(RangeError::Line)?;
        let tail = &text[start..];
        let line = tail.split_once('\n').map_or(tail, |(head, _)| head);
        let offset = self.offset_in_line(line.chars().count())?;
        Ok((text[..start].chars().count() + offset, line))
    }

    pub(crate) fn offset_in_line(self, chars: usize) -> Result<usize, RangeError> {
        if (1..=chars + 1).contains(&self.column) {
            Ok(self.column - 1)
        } else {
            Err(RangeError::Column(chars + 1))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RangeError {
    Line,
    Column(usize),
}

pub(crate) fn line_count(text: &str) -> usize {
    1 + text
        .as_bytes()
        .iter()
        .filter(|&&byte| byte == b'\n')
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_round_trip_newlines_tabs_combining_marks_and_end_of_file() {
        for text in [
            "",
            "\n",
            "\n\n",
            "甲🦀\n\ncafe\u{301}\t尾\n",
            "每一行\nnext",
            "a\tb",
        ] {
            for cursor in 0..=text.chars().count() {
                let position = Position::at(text, cursor);
                let (resolved, row) = position.resolve(text).unwrap();
                assert_eq!(resolved, cursor);
                assert_eq!(row, text.split('\n').nth(position.line - 1).unwrap());
            }
        }
        assert_eq!(Position::at("甲🙂\n", 99), Position { line: 2, column: 1 });
        assert_eq!(
            Position { line: 2, column: 2 }.resolve("甲🙂\n"),
            Err(RangeError::Column(1))
        );
        assert_eq!(
            Position { line: 1, column: 3 }.resolve("甲🙂\n"),
            Ok((2, "甲🙂"))
        );
        assert_eq!(
            Position { line: 0, column: 1 }.resolve(""),
            Err(RangeError::Line)
        );
        assert_eq!(
            Position {
                line: usize::MAX,
                column: 1
            }
            .resolve("只有一行"),
            Err(RangeError::Line)
        );
    }
}
