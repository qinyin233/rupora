//! Capture cell boundaries from the same event stream that supplies styles
//! and source offsets. A cell is inline Markdown, not a separate document.
use super::*;
use crate::table::Alignment;
use std::sync::Arc;

pub(crate) struct ProjectedTable {
    pub(crate) projection: VisualProjection,
    pub(crate) columns: Vec<Alignment>,
    pub(crate) cells: Vec<ProjectedCell>,
}

#[derive(Debug)]
pub(crate) struct ProjectedCell {
    /// Byte offsets within the original block.
    pub(crate) source: Range<usize>,
    /// Character and UTF-8 offsets within the visual projection.
    pub(crate) visual: Range<usize>,
    pub(crate) bytes: Range<usize>,
    pub(crate) omitted: bool,
    padded_blank: bool,
}

#[derive(Default)]
pub(super) struct TableCapture {
    pub(super) columns: Vec<Alignment>,
    pub(super) cells: Vec<ProjectedCell>,
}

impl TableCapture {
    pub(super) fn start_cell(&mut self, source: Range<usize>, builder: &ProjectionBuilder) {
        let visual = builder.char_count();
        let byte = builder.text.len();
        self.cells.push(ProjectedCell {
            source,
            visual: visual..visual,
            bytes: byte..byte,
            omitted: false,
            padded_blank: false,
        });
    }

    pub(super) fn finish_cell(&mut self, builder: &ProjectionBuilder, padded_blank: bool) {
        if let Some(cell) = self.cells.last_mut() {
            cell.visual.end = builder.char_count();
            cell.bytes.end = builder.text.len();
            cell.padded_blank = padded_blank;
        }
    }
}

impl ProjectedTable {
    pub(crate) fn parse(
        source: &str,
        references: Arc<crate::markdown::ReferenceDefinitions>,
    ) -> Option<Self> {
        // Avoid a second projection of ordinary paragraphs, especially in long documents.
        if !crate::table::possible_table(source) {
            return None;
        }
        let mut capture = TableCapture::default();
        let mut projection =
            VisualProjection::project(source, None, references, Some(&mut capture));
        let TableCapture { columns, mut cells } = capture;
        if columns.is_empty()
            || cells.is_empty()
            || !cells.len().is_multiple_of(columns.len())
            || cells.last()?.bytes.end > projection.text.len()
        {
            return None;
        }
        // pulldown-cmark assigns all missing cells the empty range
        // after the row terminator. Anchor them before it. An explicit
        // empty cell bounded by two pipes keeps its original position.
        for cell in &mut cells {
            if cell.source.is_empty()
                && (cell.source.start == source.len()
                    || source[..cell.source.start].ends_with('\n'))
            {
                let prefix = &source[..cell.source.start];
                let at = prefix.trim_end_matches(['\r', '\n']).len();
                cell.source = at..at;
                cell.omitted = true;
            }
        }
        // The ordinary projection makes trailing whitespace editable. On
        // the grid, spaces after a closing pipe must not move the insertion
        // point outside the final cell. Preserve the parsed row and padding.
        let last = cells.last()?;
        if !last.visual.is_empty() {
            let boundary = &mut projection.source_boundaries[last.visual.end];
            *boundary = (*boundary).min(last.source.end);
        }
        Some(Self {
            projection,
            columns,
            cells,
        })
    }

    // A source cursor may be on padding or just outside a row delimiter,
    // e.g. after applying the table dialog. Keep these positions in the
    // visible cell. Never redirect a selection or skip over extra GFM data.
    pub(crate) fn active_cell_index(
        &self,
        source: &str,
        bytes: Range<usize>,
        omitted_column: Option<usize>,
    ) -> Option<usize> {
        let at = bytes.start;
        let index = self.cells.partition_point(|c| c.source.end < at);
        let columns = self.columns.len();
        if let Some(column) = omitted_column {
            let target = index / columns * columns + column;
            if let Some(cell) = self.cells.get(target)
                && cell.omitted
                && cell.source == bytes
            {
                return Some(target);
            }
        }
        if let Some(cell) = self.cells.get(index)
            && !cell.omitted
            && at >= cell.source.start
            && bytes.end <= cell.source.end
        {
            return (bytes.is_empty()
                || self.projection.visual_char_for_source_byte(at) >= cell.visual.start
                    && self.projection.visual_char_for_source_byte(bytes.end) <= cell.visual.end)
                .then_some(index);
        }
        if !bytes.is_empty() {
            return None;
        }
        if let Some(cell) = self.cells.get(index) {
            if cell.omitted && cell.source.start == at && source.get(..at)?.ends_with('|') {
                return Some(index);
            }
            if index.is_multiple_of(columns) && source.get(at..cell.source.start) == Some("|") {
                return Some(index);
            }
        }
        if !index.is_multiple_of(columns) || index == 0 {
            return None;
        }
        let previous = &self.cells[index - 1];
        let padding = source.get(previous.source.end..at)?.strip_prefix('|')?;
        let rest = source.get(at..)?.trim_start_matches([' ', '\t']);
        (!previous.omitted
            && padding.bytes().all(|b| matches!(b, b' ' | b'\t'))
            && (rest.is_empty() || rest.starts_with(['\r', '\n'])))
        .then_some(index - 1)
    }

    pub(crate) fn text(&self, cell: &ProjectedCell) -> &str {
        &self.projection.text[cell.bytes.clone()]
    }

    pub(crate) fn runs(&self, cell: &ProjectedCell) -> impl Iterator<Item = VisualRun> + '_ {
        let runs = &self.projection.runs;
        let first = runs.partition_point(|run| run.range.end <= cell.visual.start);
        let span = cell.visual.clone();
        runs[first..]
            .iter()
            .take_while(move |run| run.range.start < span.end)
            .map(move |run| VisualRun {
                range: run.range.start.saturating_sub(span.start)
                    ..run.range.end.min(span.end) - span.start,
                style: run.style,
            })
    }

    /// Keep a cell's own delimiters out of the surrounding table syntax.
    pub(crate) fn edit(
        &self,
        index: usize,
        source: &str,
        caret: Option<usize>,
        edited: &str,
        selection: Range<usize>,
    ) -> Option<VisualSourceEdit> {
        let cell = self.cells.get(index)?;
        let original = &source[cell.source.clone()];
        if cell.visual.is_empty() && original.trim().is_empty() {
            let text = self.cell_value(cell, edited)?;
            if text.is_empty() {
                return None;
            }
            let mut prefix = String::new();
            let at = if cell.omitted {
                let at = cell.source.start;
                let first = self.cells[..index].iter().rposition(|c| !c.omitted)? + 1;
                let previous = &self.cells[first - 1];
                if !source.get(previous.source.end..at)?.contains('|') {
                    prefix.push_str(" |");
                }
                for _ in first..index {
                    prefix.push_str("  |");
                }
                prefix.push(' ');
                at
            } else {
                // An empty cell has only one visual position. Keep the exact byte
                // left by deletion or chosen in source, including asymmetric padding.
                caret
                    .filter(|&at| {
                        cell.source.start <= at
                            && at <= cell.source.end
                            && source.is_char_boundary(at)
                    })
                    .unwrap_or_else(|| self.source_byte(cell, 0))
            };
            let offset = source[..at].chars().count() + prefix.len();
            let mut replacement = prefix;
            let mut selection = selection.start.saturating_sub(cell.visual.start)
                ..selection.end.saturating_sub(cell.visual.start);
            let value = escape_input(text, 0, &mut selection, true);
            replacement.push_str(&value);
            if cell.omitted {
                replacement.push_str(" |");
            }
            let mut updated = source.to_owned();
            updated.insert_str(at, &replacement);
            return Some(VisualSourceEdit {
                source: updated,
                selection: offset + selection.start..offset + selection.end,
            });
        }
        // Do not interpret literal pipes and pasted newlines as extra cells
        // or rows. Only encode newly inserted text, never existing Markdown.
        if self
            .cell_value(cell, edited)
            .is_some_and(|s| s.contains(['|', '\\', '\n', '\r']))
        {
            let change =
                text_change_anchored_at_selection(self.projection.text(), edited, &selection)?;
            let bytes =
                char_to_byte(edited, change.new.start)..char_to_byte(edited, change.new.end);
            let value = &edited[bytes.clone()];
            if value.contains(['|', '\\', '\n', '\r']) {
                let mut selection = selection;
                let replacement = escape_input(value, change.new.start, &mut selection, false);
                let mut encoded = edited.to_owned();
                encoded.replace_range(bytes, &replacement);
                return self.projection.apply_edit(source, &encoded, selection);
            }
        }
        self.projection.apply_edit(source, edited, selection)
    }

    pub(crate) fn cell_value<'a>(&self, cell: &ProjectedCell, visual: &'a str) -> Option<&'a str> {
        let text = self.projection.text();
        visual
            .strip_prefix(&text[..cell.bytes.start])?
            .strip_suffix(&text[cell.bytes.end..])
    }

    pub(crate) fn source_byte(&self, cell: &ProjectedCell, character: usize) -> usize {
        // Click and keyboard navigation share a default position. The shared
        // projection still maps every separator to its original source pipe.
        if cell.padded_blank {
            return cell.source.start + cell.source.len() / 2;
        }
        let index = cell.visual.start + character.min(cell.visual.len());
        self.projection.source_boundaries[index].clamp(cell.source.start, cell.source.end)
    }
}

fn escape_input(
    value: &str,
    offset: usize,
    selection: &mut Range<usize>,
    empty_cell: bool,
) -> String {
    let leading = value.len() - value.trim_start_matches(' ').len();
    let end = value.trim_end_matches(' ').chars().count();
    let mut result = String::with_capacity(value.len());
    let initial = selection.clone();
    for (n, ch) in value.chars().enumerate() {
        let escaped = match ch {
            ' ' if empty_cell && (n < leading || n >= end) => "&#32;",
            '|' => "\\|",
            '\\' => "&#92;",
            '\n' | '\r' => "&#10;",
            _ => {
                result.push(ch);
                continue;
            }
        };
        if offset + n < initial.start {
            selection.start += escaped.len() - 1;
        }
        if offset + n < initial.end {
            selection.end += escaped.len() - 1;
        }
        result.push_str(escaped);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown;

    #[test]
    fn cells_share_the_inline_projection_with_the_editor() {
        let source = "| 位置 | 鸟种 | 次数 |\r\n| :--- | :---: | ---: |\r\n| # 湖边 | **白鹭🙂** | 12 |\r\n| 河\\|口 | [燕子][id] |  |";
        let definitions = markdown::BlockIndex::new("[id]: https://example.org/").references();
        let table = ProjectedTable::parse(source, definitions.clone()).unwrap();
        let ordinary = VisualProjection::from_markdown_with_context(source, None, definitions);
        assert_eq!(table.projection, ordinary);
        assert_eq!(
            table.columns,
            vec![Alignment::Left, Alignment::Center, Alignment::Right]
        );
        let result = table
            .cells
            .iter()
            .map(|cell| table.text(cell))
            .collect::<Vec<_>>();
        assert_eq!(
            result,
            [
                "位置",
                "鸟种",
                "次数",
                "# 湖边",
                "白鹭🙂",
                "12",
                "河|口",
                "燕子",
                ""
            ]
        );
        assert!(
            table
                .runs(&table.cells[0])
                .all(|run| run.style.table_header)
        );
        assert!(table.runs(&table.cells[4]).any(|run| run.style.strong));
        assert!(table.runs(&table.cells[7]).any(|run| run.style.link));
        let at = table.source_byte(&table.cells[4], 2);
        assert!(source[at..].starts_with("🙂"));
        for cell in &table.cells {
            for index in 0..=cell.visual.len() {
                let at = table.source_byte(cell, index);
                assert!(source.is_char_boundary(at));
                assert!(at >= cell.source.start && at <= cell.source.end);
            }
        }
    }

    #[test]
    fn compact_rows_and_missing_cells_stay_rectangular() {
        let source = "a | b | c\n-- | -- | --\n1 | 2\n3 | | 4\n5 | 6 | 7 | extra";
        let table = ProjectedTable::parse(source, Default::default()).unwrap();
        let result = table
            .cells
            .iter()
            .map(|cell| table.text(cell))
            .collect::<Vec<_>>();
        assert_eq!(
            result,
            ["a", "b", "c", "1", "2", "", "3", "", "4", "5", "6", "7"]
        );
    }

    #[test]
    fn editing_empty_padded_and_missing_cells_preserves_other_values_and_caret() {
        let mut failures = vec![];
        for row in [
            "| a |",
            "a|b",
            "a |",
            "|a||",
            "|a||b|",
            "|a|  |",
            "|a|  ",
            "|a|b|",
            "a | b ",
            "|a|b",
            "a\\|b",
            "abc",
            " |  |",
            "| a \\|",
            "|a|b |    ",
            "|a|b|c|",
            "a| |",
            "| | | |",
            "|||",
            "|a|b|c|extra|",
        ] {
            for tail in ["", "\r\n|x|y|z|"] {
                let source = format!("|名称|类型|数量|\r\n|---|---|---|\r\n{row}{tail}");
                let model = ProjectedTable::parse(&source, Default::default())
                    .unwrap_or_else(|| panic!("bad grid {source:?}"));
                assert!(model.cells.len() >= 6, "{source:?}");
                let values = |table: &ProjectedTable| {
                    table
                        .cells
                        .iter()
                        .map(|c| table.text(c).to_owned())
                        .collect::<Vec<_>>()
                };
                for (i, cell) in model.cells.iter().enumerate().skip(3).take(3) {
                    for inserted in ["新", "a|b", " "] {
                        let mut visual = model.projection.text().to_owned();
                        visual.insert_str(cell.bytes.end, inserted);
                        let at = cell.visual.end + inserted.chars().count();
                        let Some(result) = model.edit(i, &source, None, &visual, at..at) else {
                            failures.push(format!("ignored {row:?} {i} {inserted:?}"));
                            continue;
                        };
                        let mut expected = values(&model);
                        expected[i].push_str(inserted);
                        let after = ProjectedTable::parse(&result.source, Default::default());
                        let pos = char_to_byte(&result.source, result.selection.end);
                        if !after.as_ref().is_some_and(|table| {
                            values(table) == expected
                                && (table.cells[i].source.contains(&pos)
                                    || pos == table.cells[i].source.end)
                        }) {
                            failures.push(format!(
                                "{row:?} {i} {inserted:?} -> {:?} caret {pos} -> {:?}",
                                result.source,
                                after.as_ref().map(values)
                            ));
                        }
                    }
                }
            }
        }
        let count = failures.len();
        failures.truncate(12);
        assert_eq!(count, 0, "{}", failures.join("\n"));
    }

    #[test]
    fn grid_edges_do_not_capture_selections_dividers_or_ignored_columns() {
        let source =
            "| 甲 | 乙 |\r\n| --- | --- |\r\n| 中 | 字 |  \r\n| 一 |\r\n| 多 | 列 | 隐藏 |";
        let model = ProjectedTable::parse(source, Default::default()).unwrap();
        let at = |pos| model.active_cell_index(source, pos..pos, None);
        assert_eq!(at(0), Some(0));
        assert_eq!(at(source.find('\r').unwrap()), Some(1));
        assert_eq!(at(source.find("---").unwrap()), None);
        let row = source.find("| 中").unwrap();
        assert_eq!(at(row), Some(2));
        let end = source.find("  \r\n").unwrap();
        for offset in 0..=2 {
            assert_eq!(at(end + offset), Some(3));
        }
        assert_eq!(model.active_cell_index(source, row..end, None), None);
        assert_eq!(at(source.find("\r\n| 多").unwrap()), Some(5));
        assert_eq!(at(source.find(" 隐藏").unwrap()), None);
        assert_eq!(at(source.len()), None);
    }

    #[test]
    fn only_a_standalone_table_can_become_a_grid() {
        for source in [
            "# a | b\n---",
            "| a |\n| --- |\n\nother",
            "a | b\nline two",
            "> | a |\n> | --- |",
            "\x60\x60\x60\n| a |\n| --- |\n\x60\x60\x60",
        ] {
            assert!(
                ProjectedTable::parse(source, Default::default()).is_none(),
                "{source:?}"
            );
        }
    }
}
