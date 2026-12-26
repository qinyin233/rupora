use rupora::{
    editing::{MarkdownCommand, apply_markdown_command},
    wysiwyg::VisualProjection,
};

#[test]
fn partial_italic_across_paragraphs_preserves_surrounding_style() {
    let original = "a\n\n*b c*d";
    let mut text = original.to_owned();
    let next = apply_markdown_command(&mut text, 0..5, MarkdownCommand::Italic);
    assert_eq!(text, original);
    assert_eq!(next, 0..5);
    assert_eq!(
        rupora::markdown::render_html_fragment(&text),
        "<p>a</p>\n<p><em>b c</em>d</p>\n"
    );
}

#[test]
fn multiline_strikethrough_does_not_promote_literal_stars() {
    let original = "a*b\nc**";
    let mut text = original.to_owned();
    let next = apply_markdown_command(&mut text, 0..6, MarkdownCommand::Strikethrough);
    assert_eq!(text, original);
    assert_eq!(next, 0..6);
    assert_eq!(
        rupora::markdown::render_html_fragment(&text),
        "<p>a*b\nc**</p>\n"
    );
}

#[test]
fn paragraph_formatting_preserves_unselected_literal_markers() {
    let original = "a\n\nx_b_.";
    let mut text = original.to_owned();
    let next = apply_markdown_command(&mut text, 0..4, MarkdownCommand::Italic);
    assert_eq!(text, original);
    assert_eq!(next, 0..4);
    assert_eq!(
        rupora::markdown::render_html_fragment(&text),
        "<p>a</p>\n<p>x_b_.</p>\n"
    );
}

#[test]
fn paragraph_formatting_preserves_inline_content() {
    for (original, end) in [
        ("a\n\n![b](url)", 4),
        ("a\n\n[b]\n\n[b]: /url", 5),
        ("a\n\n&amp;", 5),
        ("a\n\n<strong>b</strong>", 12),
    ] {
        let mut text = original.to_owned();
        let next = apply_markdown_command(&mut text, 0..end, MarkdownCommand::Italic);
        assert_eq!(
            rupora::markdown::render_html_fragment(&text),
            rupora::markdown::render_html_fragment(original),
            "{original:?} -> {text:?}"
        );
        assert_eq!(text, original);
        assert_eq!(next, 0..end);
    }
}

#[test]
fn entire_inline_objects_can_still_be_formatted() {
    for object in ["![b](url)", "[中🙂](url)", "&amp;", "<strong>b</strong>"] {
        let original = format!("a\n\n{object}");
        for (command, marker) in [
            (MarkdownCommand::Bold, "**"),
            (MarkdownCommand::Italic, "*"),
            (MarkdownCommand::Strikethrough, "~~"),
        ] {
            let mut text = original.clone();
            let selection = 0..original.chars().count();
            let next = apply_markdown_command(&mut text, selection.clone(), command);
            assert_eq!(
                text,
                format!("{marker}a{marker}\n\n{marker}{object}{marker}")
            );
            assert_eq!(
                VisualProjection::from_markdown(&text).text(),
                VisualProjection::from_markdown(&original).text()
            );
            assert_eq!(apply_markdown_command(&mut text, next, command), selection);
            assert_eq!(text, original);
        }
    }
}

#[test]
fn adjacent_literal_stars_do_not_block_reapplying_an_existing_style() {
    for (original, selected, expected, next) in [
        ("a\n\n*b**", 0..5, "*a*\n\nb*", 1..6),
        ("**b*\n\na", 2..7, "*b\n\n*a*", 1..6),
        ("a\n\n***b* c**", 0..7, "*a*\n\n**b c**", 1..8),
        ("*\\*a*\n\na", 3..8, "*\\**a**\n\n*a*", 4..11),
    ] {
        let mut text = original.to_owned();
        let actual = apply_markdown_command(&mut text, selected, MarkdownCommand::Italic);
        assert_eq!(text, expected);
        assert_eq!(actual, next);
        apply_markdown_command(&mut text, actual, MarkdownCommand::Italic);
        assert_eq!(text, original);
    }
}

#[test]
fn escaped_openers_and_ambiguous_repeated_layers_keep_the_selection() {
    for (original, selected) in [
        ("\\*a*\n\na", 1..7),
        ("a\n\n****b***x*", 0..9),
        ("\n****b***x*", 0..7),
    ] {
        let mut text = original.to_owned();
        let next = apply_markdown_command(&mut text, selected.clone(), MarkdownCommand::Italic);
        assert_eq!(text, original);
        assert_eq!(next, selected);
    }
}

#[test]
fn trimming_a_multiline_selection_must_not_make_the_next_toggle_remove_literal_stars() {
    let original = "**\\****b****\n\n·";
    let mut text = original.to_owned();
    let next = apply_markdown_command(&mut text, 6..14, MarkdownCommand::Bold);
    assert_eq!(text, original);
    assert_eq!(next, 6..14);
}

#[test]
fn partial_multi_paragraph_emphasis_round_trips_existing_wrappers() {
    for newline in ["\n", "\r", "\r\n"] {
        for body in [
            "*b c*",
            "*b c*d",
            "*b! c*!d",
            "*b¡ c*¡d",
            "**b c**",
            "~~b c~~",
            "*b! c*d*e*f",
            "*b\r c*d*e*f",
            "*中🙂 后*尾",
            "**中🙂 后**尾",
            "~~中🙂 后~~尾",
            "***中🙂 后***尾",
            "****b****",
            "****b***x*",
            "*b**",
            "***b* c**",
            "**中🙂***",
            "_b_",
            "__b__",
            "\\*a*",
            "x_b_.",
        ] {
            let original = format!("a{newline}{newline}{body}");
            for command in [
                MarkdownCommand::Bold,
                MarkdownCommand::Italic,
                MarkdownCommand::Strikethrough,
            ] {
                for start in 0..=original.chars().count() {
                    for end in start..=original.chars().count() {
                        // This regression exercises the paragraph path. A
                        // single-line style removal may use an equivalent
                        // HTML encoding when toggled back.
                        if !original
                            .chars()
                            .skip(start)
                            .take(end - start)
                            .any(|ch| matches!(ch, '\r' | '\n'))
                        {
                            continue;
                        }
                        let mut text = original.to_owned();
                        let next = apply_markdown_command(&mut text, start..end, command);
                        let formatted = text.clone();
                        apply_markdown_command(&mut text, next.clone(), command);
                        assert_eq!(
                            text, original,
                            "{command:?} {start}..{end} -> {formatted:?} {next:?}"
                        );
                    }
                }
            }
        }
    }
}
