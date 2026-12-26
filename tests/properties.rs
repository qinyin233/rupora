use proptest::prelude::*;
use rupora::{
    editing::{MarkdownCommand, apply_markdown_command, find_next, find_previous, replace_all},
    markdown::{BlockIndex, MAX_GENERATED_DOCUMENT_BYTES, analyze, render_html_fragment},
    merge,
    table::{self, Alignment, MarkdownTable},
};

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 96,
        failure_persistence: Some(Box::new(
            proptest::test_runner::FileFailurePersistence::Direct("tests/properties.proptest-regressions")
        )),
        ..ProptestConfig::default()
    })]

    #[test]
    fn streaming_search_agrees_with_literal_utf8_matches(
        prefix in ".{0,24}",
        query in "[aAbBé中🙂]{1,24}",
        middle in "[aAbBé中🙂]{0,40}",
        replacement in ".{0,16}",
        offset in 0usize..96,
        match_case in any::<bool>(),
    ) {
        let source = format!("{prefix}{}{middle}{query}", query.to_ascii_uppercase());
        let fold = |s: &str| if match_case { s.to_owned() } else { s.to_ascii_lowercase() };
        let haystack = fold(&source);
        let needle = fold(&query);
        let hits = haystack.match_indices(&needle).map(|(i, _)| i..i + needle.len()).collect::<Vec<_>>();
        let caret = source.char_indices().nth(offset).map_or(source.len(), |(byte, _)| byte);
        let as_chars = |start: usize| {
            let first = source[..start].chars().count();
            first..first + query.chars().count()
        };
        let previous = hits.iter().rev().find(|hit| hit.end <= caret).or_else(|| hits.last());
        let next = haystack[caret..].find(&needle).map(|i| caret + i).or_else(|| haystack.find(&needle));
        prop_assert_eq!(find_previous(&source, &query, offset, match_case), previous.map(|hit| as_chars(hit.start)));
        prop_assert_eq!(find_next(&source, &query, offset, match_case), next.map(as_chars));

        let mut expected = source.clone();
        for range in hits.iter().rev() {
            expected.replace_range(range.clone(), &replacement);
        }
        let mut result = source;
        prop_assert_eq!(replace_all(&mut result, &query, &replacement, match_case), hits.len());
        prop_assert_eq!(result, expected);
    }

    #[test]
    fn fixed_marker_formatting_round_trips_arbitrary_unicode(
        characters in prop::collection::vec(any::<char>(), 0..200),
        left in any::<usize>(),
        right in any::<usize>(),
    ) {
        let original = characters.into_iter().collect::<String>();
        let length = original.chars().count();
        let left = left % (length + 1);
        let right = right % (length + 1);
        let selection = left.min(right)..left.max(right);

        for command in [
            MarkdownCommand::Bold,
            MarkdownCommand::Italic,
            MarkdownCommand::Strikethrough,
        ] {
            let mut text = original.clone();
            let next = apply_markdown_command(&mut text, selection.clone(), command);
            apply_markdown_command(&mut text, next, command);
            if text != original {
                // Literal backslashes at either inserted HTML boundary need
                // escaping. Removing the style may retain those equivalent
                // encodings; Undo owns byte-exact restoration. Only these
                // at-most-two additions are allowed, with identical HTML.
                let start = original.char_indices().nth(selection.start).map_or(original.len(), |(byte, _)| byte);
                let end = original.char_indices().nth(selection.end).map_or(original.len(), |(byte, _)| byte);
                let body = &original[start..end];
                let trimmed_start = start + body.len() - body.trim_start().len();
                let trimmed_end = trimmed_start + body.trim().len();
                let odd_slashes = |before: &str| before.bytes().rev().take_while(|byte| *byte == b'\\').count() % 2 == 1;
                let prefix = trimmed_start < trimmed_end
                    && odd_slashes(&original[..trimmed_start])
                    && !original[trimmed_start..].starts_with(|ch: char| ch.is_ascii_punctuation());
                let suffix = trimmed_start < trimmed_end && odd_slashes(&original[trimmed_start..trimmed_end]);
                let equivalent = [(true, false), (false, true), (true, true)].into_iter().any(|(left, right)| {
                    if (left && !prefix) || (right && !suffix) { return false; }
                    let mut escaped = original.clone();
                    if right { escaped.insert(trimmed_end, '\\'); }
                    if left { escaped.insert(trimmed_start, '\\'); }
                    escaped == text
                });
                prop_assert!(equivalent, "command={:?} selection={:?}: {:?} => {:?}", command, selection, original, text);
                prop_assert_eq!(render_html_fragment(&text), render_html_fragment(&original));
            }
        }
    }

    #[test]
    fn inline_code_additions_round_trip_and_removals_preserve_content(
        characters in prop::collection::vec(prop_oneof![
            4 => any::<char>(),
            2 => Just('`'),
            1 => Just(' '),
            1 => Just('\n'),
        ], 0..200),
        left in any::<usize>(),
        right in any::<usize>(),
    ) {
        let original = characters.into_iter().collect::<String>();
        let length = original.chars().count();
        let left = left % (length + 1);
        let right = right % (length + 1);
        let selection = left.min(right)..left.max(right);
        let mut text = original.clone();
        let next = apply_markdown_command(&mut text, selection.clone(), MarkdownCommand::InlineCode);

        if text.len() > original.len() {
            apply_markdown_command(&mut text, next, MarkdownCommand::InlineCode);
            prop_assert_eq!(text, original);
        } else {
            // Removing existing code preserves its selected content. Reapplying
            // uses a minimal fence, so nonminimal original fences need not return
            // byte for byte: ``foo`` -> foo -> `foo` is a valid toggle sequence.
            let original_content = original.chars()
                .skip(selection.start).take(selection.len()).collect::<String>();
            let remaining_content = text.chars()
                .skip(next.start).take(next.len()).collect::<String>();
            prop_assert_eq!(remaining_content, original_content);
        }
    }

    #[test]
    fn markdown_analysis_and_block_index_accept_arbitrary_utf8(
        characters in prop::collection::vec(any::<char>(), 0..2_000),
    ) {
        let source = characters.into_iter().collect::<String>();
        let analysis = analyze(&source);
        prop_assert!(analysis.lines >= 1);
        prop_assert!(analysis.characters <= source.chars().count());

        let mut index = BlockIndex::new(&source);
        let updated = format!("prefix\n\n{source}\n\nsuffix");
        index.update(&updated);
        prop_assert!(!index.blocks().is_empty());
        let html = render_html_fragment(&source);
        // Embedded SVG glyph outlines are governed by the generated-document
        // budget, not a fixed expansion ratio relative to a short formula.
        let generated_budget = if html.contains("<svg") { MAX_GENERATED_DOCUMENT_BYTES } else { 0 };
        prop_assert!(html.len() <= source.len().saturating_mul(128).saturating_add(4096).saturating_add(generated_budget));
    }

    #[test]
    fn table_round_trip_preserves_rectangular_cells(
        headers in prop::collection::vec("[a-zA-Z0-9\u{4e00}-\u{9fa5}]{0,16}", 1..8),
        flat_cells in prop::collection::vec("[a-zA-Z0-9\u{4e00}-\u{9fa5}]{0,16}", 0..48),
    ) {
        let columns = headers.len();
        let rows = flat_cells
            .chunks(columns)
            .map(|chunk| {
                let mut row = chunk.to_vec();
                row.resize(columns, String::new());
                row
            })
            .collect::<Vec<_>>();
        let table = MarkdownTable {
            range: 0..0,
            headers: headers.clone(),
            alignments: vec![Alignment::Center; columns],
            rows,
        };
        let markdown = table.to_markdown();
        let reparsed = table::find_table(&markdown, 0).expect("serialized table");
        prop_assert_eq!(reparsed.headers, headers);
        prop_assert!(reparsed.rows.iter().all(|row| row.len() == columns));
    }

    #[test]
    fn three_way_merge_always_keeps_non_conflicting_single_side_changes(
        base in "([a-z]{0,20}\n){0,20}",
        local_suffix in "[a-z]{0,20}",
        external_suffix in "[a-z]{0,20}",
    ) {
        let local = format!("{base}{local_suffix}");
        let unchanged_external = merge::three_way_merge(&base, &local, &base);
        prop_assert_eq!(unchanged_external.content, local);
        prop_assert_eq!(unchanged_external.conflicts, 0);

        let external = format!("{base}{external_suffix}");
        let unchanged_local = merge::three_way_merge(&base, &base, &external);
        prop_assert_eq!(unchanged_local.content, external);
        prop_assert_eq!(unchanged_local.conflicts, 0);
    }
}

#[test]
fn source_audit_math_output_budget_accounts_for_embedded_glyphs() {
    // Minimized by the full-suite property run on 2026-09-10. Its valid SVG
    // exceeded the old source-length ratio when the installed CJK font was used.
    let source = " ¡ $¡¡0 A00𠀀!!$ ";
    let html = render_html_fragment(source);
    assert!(html.contains("class=\"math-inline\""));
    assert!(html.contains("<svg"));
    assert!(html.len() <= source.len() * 128 + 4096 + MAX_GENERATED_DOCUMENT_BYTES);
}

#[test]
fn inline_code_toggle_handles_unicode_after_backslash_cr() {
    let original = "# a 00a¡  A¡\\\r ¡A¡¡";
    let mut text = original.to_owned();
    let selection = 2..12;
    let next = apply_markdown_command(&mut text, selection, MarkdownCommand::InlineCode);
    assert_eq!(text, "# `a 00a¡  A¡`\\\r ¡A¡¡");
    apply_markdown_command(&mut text, next, MarkdownCommand::InlineCode);
    assert_eq!(text, original);
}
