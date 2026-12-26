use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Alignment {
    #[default]
    None,
    Left,
    Center,
    Right,
}

impl From<pulldown_cmark::Alignment> for Alignment {
    fn from(value: pulldown_cmark::Alignment) -> Self {
        match value {
            pulldown_cmark::Alignment::None => Self::None,
            pulldown_cmark::Alignment::Left => Self::Left,
            pulldown_cmark::Alignment::Center => Self::Center,
            pulldown_cmark::Alignment::Right => Self::Right,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownTable {
    pub range: Range<usize>,
    /// Inline Markdown source; only table-specific pipe escaping is decoded.
    pub headers: Vec<String>,
    pub alignments: Vec<Alignment>,
    pub rows: Vec<Vec<String>>,
}

impl MarkdownTable {
    pub fn normalize(&mut self) {
        let columns = self.headers.len().max(1);
        self.headers.resize(columns, String::new());
        self.alignments.resize(columns, Alignment::None);
        self.alignments.truncate(columns);
        for row in &mut self.rows {
            row.resize(columns, String::new());
            row.truncate(columns);
        }
    }

    pub fn add_column(&mut self) {
        self.headers.push("列".to_owned());
        self.alignments.push(Alignment::None);
        for row in &mut self.rows {
            row.push(String::new());
        }
    }

    pub fn remove_column(&mut self) {
        if self.headers.len() <= 1 {
            return;
        }
        self.headers.pop();
        self.alignments.pop();
        for row in &mut self.rows {
            row.pop();
        }
    }

    pub fn add_row(&mut self) {
        self.rows.push(vec![String::new(); self.headers.len()]);
    }

    pub fn remove_row(&mut self) {
        self.rows.pop();
    }

    pub fn to_markdown(&self) -> String {
        // Keep ordinary tables aligned in source. A single long URL must not
        // add its length in spaces to every other row in the column.
        const MAX_PADDED_WIDTH: usize = 32;
        let mut widths = vec![3; self.headers.len().max(1)];
        for row in std::iter::once(&self.headers).chain(&self.rows) {
            for (width, cell) in widths.iter_mut().zip(row) {
                if *width <= MAX_PADDED_WIDTH {
                    *width = (*width).max(escaped_cell(cell).take(MAX_PADDED_WIDTH + 1).count());
                }
            }
        }
        for width in &mut widths {
            if *width > MAX_PADDED_WIDTH {
                *width = 3;
            }
        }

        let mut output = String::new();
        push_row(&mut output, &self.headers, &widths);
        output.push_str("\n|");
        for (index, &width) in widths.iter().enumerate() {
            let alignment = self.alignments.get(index).copied().unwrap_or_default();
            output.push(' ');
            if matches!(alignment, Alignment::Left | Alignment::Center) {
                output.push(':');
            }
            output.extend(std::iter::repeat_n('-', width));
            if matches!(alignment, Alignment::Right | Alignment::Center) {
                output.push(':');
            }
            output.push_str(" |");
        }
        for row in &self.rows {
            output.push('\n');
            push_row(&mut output, row, &widths);
        }
        output
    }
}

pub fn find_table(source: &str, cursor_byte: usize) -> Option<MarkdownTable> {
    let mut table = raw_table(source, cursor_byte)?;
    table.normalize();
    Some(table)
}

/// GFM renders only the declared columns, but applying an edit must not
/// silently erase source values beyond a short header. Expose these as
/// unnamed columns in the draft and leave the original source untouched.
pub(crate) fn editor_table(
    source: &str,
    cursor_byte: usize,
) -> Result<(MarkdownTable, usize), &'static str> {
    let Some(mut table) = raw_table(source, cursor_byte) else {
        return Ok((new_table(cursor_byte), 0));
    };
    let declared = table.headers.len();
    let columns = table
        .rows
        .iter()
        .filter(|row| row.len() > declared)
        .filter_map(|row| row.iter().rposition(|value| !value.is_empty()))
        .map(|index| index + 1)
        .max()
        .unwrap_or(declared)
        .max(declared);
    let extra = columns - declared;
    // One exceptionally wide row should not allocate a document's worth
    // of empty strings in every other row.
    let extra_bytes = extra
        .saturating_mul(table.rows.len())
        .saturating_mul(size_of::<String>());
    if extra_bytes as u64 > crate::document::MAX_DOCUMENT_BYTES {
        return Err("超出表头的列过多，请先在源码视图整理不规则的行。");
    }
    table.headers.resize(columns, String::new());
    table.normalize();
    Ok((table, extra))
}

/// A cheap filter before asking the parser about an isolated display block.
pub(crate) fn possible_table(source: &str) -> bool {
    let Some((header, rest)) = source.split_once(['\r', '\n']) else {
        return false;
    };
    let delimiter = rest
        .trim_start_matches('\n')
        .lines()
        .next()
        .unwrap_or_default()
        .trim_start();
    (header.contains('|') || delimiter.contains('|')) && delimiter.starts_with(['|', ':', '-'])
}

pub(crate) fn starts_with_table(source: &str) -> bool {
    possible_table(source)
        && matches!(
            pulldown_cmark::Parser::new_ext(source, crate::markdown::parser_options()).next(),
            Some(pulldown_cmark::Event::Start(pulldown_cmark::Tag::Table(_)))
        )
}

fn raw_table(source: &str, cursor_byte: usize) -> Option<MarkdownTable> {
    // The Markdown parser owns block boundaries. A line scanner also mistakes
    // fenced examples and Setext headings for tables, and swallows later blocks.
    let body_start =
        crate::markdown::parse_front_matter(source).map_or(0, |front| front.body_start);
    let mut depth = 0usize;
    for (event, range) in
        pulldown_cmark::Parser::new_ext(&source[body_start..], crate::markdown::parser_options())
            .into_offset_iter()
    {
        match event {
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Table(alignments)) if depth == 0 => {
                let start = body_start + range.start;
                let text = source[start..body_start + range.end].trim_end_matches(['\r', '\n']);
                let range = start..start + text.len();
                if range.contains(&cursor_byte) || cursor_byte == range.end {
                    let mut lines = text.lines();
                    let headers = parse_row(lines.next()?);
                    lines.next()?; // delimiter row
                    return Some(MarkdownTable {
                        range,
                        headers,
                        alignments: alignments.into_iter().map(Alignment::from).collect(),
                        rows: lines.map(parse_row).collect(),
                    });
                }
                depth += 1;
            }
            pulldown_cmark::Event::Start(_) => depth += 1,
            pulldown_cmark::Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    None
}

/// Header and delimiter map to row zero. Count only actual column
/// separators, including in compact tables without outer border pipes.
pub(crate) fn cell_at(source: &str, table: &MarkdownTable, cursor: usize) -> (usize, usize) {
    let start = table.range.start;
    let end = source.floor_char_boundary(cursor.clamp(start, table.range.end));
    let prefix = &source[start..end];
    let row = prefix
        .bytes()
        .filter(|&b| b == b'\n')
        .count()
        .saturating_sub(1);
    let current = prefix.rsplit('\n').next().unwrap_or_default().trim_start();
    let current = current.strip_prefix('|').unwrap_or(current);
    let mut escaped = false;
    let mut column = 0;
    for byte in current.bytes() {
        if byte == b'|' && !escaped {
            column += 1;
        }
        escaped = byte == b'\\' && !escaped;
    }
    (
        row.min(table.rows.len()),
        column.min(table.headers.len().saturating_sub(1)),
    )
}

pub fn new_table(insert_at: usize) -> MarkdownTable {
    MarkdownTable {
        range: insert_at..insert_at,
        headers: vec!["列 1".to_owned(), "列 2".to_owned()],
        alignments: vec![Alignment::None; 2],
        rows: vec![vec![String::new(); 2], vec![String::new(); 2]],
    }
}

fn parse_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let content = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let content = if let Some(prefix) = content.strip_suffix('|')
        && prefix
            .bytes()
            .rev()
            .take_while(|byte| *byte == b'\\')
            .count()
            .is_multiple_of(2)
    {
        prefix
    } else {
        content
    };
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut characters = content.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\\' && characters.peek() == Some(&'|') {
            current.push(characters.next().expect("peeked escaped pipe"));
        } else if character == '\\' && characters.peek() == Some(&'\\') {
            // Preserve inline Markdown escapes, including paired backslashes;
            // consume the pair so a following pipe remains a column boundary.
            current.push(character);
            current.push(characters.next().expect("peeked backslash"));
        } else if character == '|' {
            cells.push(current.trim().to_owned());
            current.clear();
        } else {
            current.push(character);
        }
    }
    cells.push(current.trim().to_owned());
    cells
}

fn escaped_cell(cell: &str) -> impl Iterator<Item = char> {
    let mut escaped = false;
    cell.chars().flat_map(move |ch| {
        let escape_pipe = ch == '|' && !escaped;
        escaped = ch == '\\' && !escaped;
        let ch = if matches!(ch, '\r' | '\n') { ' ' } else { ch };
        escape_pipe
            .then_some('\\')
            .into_iter()
            .chain(std::iter::once(ch))
    })
}

fn push_row(output: &mut String, cells: &[String], widths: &[usize]) {
    output.push('|');
    for (index, &width) in widths.iter().enumerate() {
        let cell = cells.get(index).map_or("", String::as_str);
        output.push(' ');
        let mut used = 0;
        for ch in escaped_cell(cell) {
            output.push(ch);
            used += 1;
        }
        output.extend(std::iter::repeat_n(' ', width.saturating_sub(used)));
        output.push_str(" |");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_cell_does_not_pad_an_entire_column_to_its_length() {
        let mut table = new_table(0);
        table.alignments = vec![Alignment::Right, Alignment::Center];
        table.rows = vec![vec!["短".into(), r"a|b".into()]; 1_000];
        table.rows[100][0] = "长🙂".repeat(2_048);

        let text = table.to_markdown();
        assert!(text.len() < 80_000, "{} bytes", text.len());
        let parsed = find_table(&text, 0).unwrap();
        assert_eq!(parsed.headers, table.headers);
        assert_eq!(parsed.alignments, table.alignments);
        assert_eq!(parsed.rows, table.rows);
    }

    #[test]
    fn formatting_borrows_ragged_rows_without_changing_ordinary_output() {
        let table = MarkdownTable {
            range: 0..0,
            headers: vec!["姓名".into(), "备注".into()],
            alignments: vec![Alignment::Left],
            rows: vec![
                vec!["甲".into()],
                vec!["乙".into(), "a|b".into(), "extra".into()],
            ],
        };
        let mut normalized = table.clone();
        normalized.normalize();
        assert_eq!(table.to_markdown(), normalized.to_markdown());
        assert_eq!(
            table.to_markdown(),
            "| 姓名  | 备注   |\n| :--- | ---- |\n| 甲   |      |\n| 乙   | a\\|b |"
        );
        assert_eq!(table.rows[0].len(), 1);
    }

    #[test]
    fn source_audit_table_editor_roundtrip_preserves_markdown_escapes() {
        for cell in [
            r"\*literal\*",
            r"\\*emphasis*",
            r"`a\*b`",
            r"a\|b",
            r"a\\\|b",
        ] {
            let source = format!("| Header |\n| --- |\n| {cell} |");
            let table = find_table(&source, source.find(cell).unwrap()).unwrap();
            assert_eq!(
                crate::markdown::render_html_fragment(&table.to_markdown()),
                crate::markdown::render_html_fragment(&source),
                "cell={cell:?}"
            );
        }
    }

    #[test]
    fn parses_and_serializes_alignment_unicode_and_escaped_pipes() {
        let source = "before\n\n| 名称 | Value |\n| :--- | ---: |\n| 甲\\|乙 | 42 |\n\nafter";
        let cursor = source.find("42").unwrap();
        let table = find_table(source, cursor).unwrap();

        assert_eq!(table.headers, vec!["名称", "Value"]);
        assert_eq!(table.alignments, vec![Alignment::Left, Alignment::Right]);
        assert_eq!(table.rows[0], vec!["甲|乙", "42"]);
        assert!(table.to_markdown().contains("甲\\|乙"));
    }

    #[test]
    fn preserves_literal_backslashes_and_accepts_compact_gfm_separators() {
        let source = "| Path | Literal |\n| - | :-: |\n| C:\\Temp | a\\\\b |";
        let table = find_table(source, source.find("Temp").unwrap()).unwrap();

        assert_eq!(table.rows[0], vec![r"C:\Temp", r"a\\b"]);
        let serialized = table.to_markdown();
        assert!(serialized.contains(r"C:\Temp"));
        assert!(serialized.contains(r"a\\b"));
        assert_eq!(
            find_table(&serialized, 0).unwrap().rows,
            table.rows,
            "opening and applying the table editor must be lossless"
        );
    }

    #[test]
    fn chooses_the_table_containing_the_cursor() {
        let source = "| a |\n| --- |\n| 1 |\n\ntext\n\n| b |\n| --- |\n| second |\n";
        let table = find_table(source, source.find("second").unwrap()).unwrap();
        assert_eq!(table.headers, vec!["b"]);
    }

    #[test]
    fn keeps_every_row_rectangular_when_columns_change() {
        let mut table = new_table(0);
        table.add_column();
        assert!(table.rows.iter().all(|row| row.len() == 3));
        table.remove_column();
        table.remove_column();
        table.remove_column();
        assert_eq!(table.headers.len(), 1);
        assert!(table.rows.iter().all(|row| row.len() == 1));
    }

    #[test]
    fn serializes_empty_centered_headers_as_a_parseable_table() {
        let table = MarkdownTable {
            range: 0..0,
            headers: vec![String::new(); 3],
            alignments: vec![Alignment::Center; 3],
            rows: Vec::new(),
        };
        let markdown = table.to_markdown();
        let reparsed = find_table(&markdown, 0).unwrap();
        assert_eq!(reparsed.headers.len(), 3);
        assert_eq!(reparsed.alignments, vec![Alignment::Center; 3]);
    }
}
