//! Document-level selection across separate writing-mode widgets.
use super::*;

#[test]
fn cross_paragraph_shift_after_reverse_delete_and_undo() {
    let directory = tempfile::tempdir().unwrap();
    let source = "山🙂雪\n\n新的一天。\n";
    let mut app = app_at(directory.path(), source, 1..7);
    app.editor_surface
        .select_cursor(egui::text::CCursorRange::two(
            CCursor::new(7),
            CCursor::new(1),
        ));
    let ctx = Context::default();
    frame(&mut app, &ctx, true, vec![]);
    frame(
        &mut app,
        &ctx,
        true,
        vec![key(Key::Backspace, egui::Modifiers::NONE)],
    );
    assert_eq!(app.session[0].content, "山一天。\n");
    app.undo_active();
    frame(&mut app, &ctx, true, vec![]);
    assert_eq!(app.session[0].content, source);
    assert_eq!(app.active_selection(0), 1..7);
    for (arrow, range) in [(Key::ArrowLeft, 0..7), (Key::ArrowRight, 1..7)] {
        frame(
            &mut app,
            &ctx,
            true,
            vec![key(arrow, egui::Modifiers::SHIFT)],
        );
        assert_eq!(app.active_selection(0), range);
    }
}

#[test]
fn cross_paragraph_shift_moves_both_ways_and_returns_to_anchor() {
    use Key::{ArrowLeft as L, ArrowRight as R};
    let source = "山🙂雪\n\n新的一天。\n";
    assert_shift_path(
        source,
        7,
        &[
            (L, 6),
            (L, 5),
            (L, 3),
            (L, 2),
            (L, 1),
            (L, 0),
            (R, 1),
            (R, 2),
            (R, 3),
            (R, 5),
            (R, 6),
            (R, 7),
        ],
    );
    assert_shift_path(
        source,
        1,
        &[
            (R, 2),
            (R, 3),
            (R, 5),
            (R, 6),
            (R, 7),
            (R, 8),
            (L, 7),
            (L, 6),
            (L, 5),
            (L, 3),
            (L, 2),
            (L, 1),
        ],
    );
}

#[test]
fn cross_paragraph_shift_ime_commit_is_one_edit_and_cancel_preserves_text() {
    for anchor in [1, 7] {
        for commit in [true, false] {
            let directory = tempfile::tempdir().unwrap();
            let source = "山🙂雪\n\n新的一天。\n";
            let mut app = app_at(directory.path(), source, anchor..anchor);
            let ctx = Context::default();
            frame(&mut app, &ctx, true, vec![]);
            let arrow = if anchor == 1 {
                Key::ArrowRight
            } else {
                Key::ArrowLeft
            };
            frame(
                &mut app,
                &ctx,
                true,
                vec![key(arrow, egui::Modifiers::SHIFT); 5],
            );
            assert_eq!(app.active_selection(0), 1..7);
            for text in ["x", "xi", "xin"] {
                frame(
                    &mut app,
                    &ctx,
                    true,
                    vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                        text: text.to_owned(),
                        active_range_chars: Some(0..text.len()),
                    })],
                );
                assert_eq!(app.session[0].content, source);
                assert!(!app.session[0].can_undo());
            }
            let clear = egui::Event::Ime(egui::ImeEvent::Preedit {
                text: String::new(),
                active_range_chars: None,
            });
            if commit {
                frame(
                    &mut app,
                    &ctx,
                    true,
                    vec![clear, egui::Event::Ime(egui::ImeEvent::Commit("新".into()))],
                );
                assert_eq!(app.session[0].content, "山新一天。\n");
                app.undo_active();
                frame(&mut app, &ctx, true, vec![]);
                assert_eq!(app.active_selection(0), 1..7);
                frame(
                    &mut app,
                    &ctx,
                    true,
                    vec![key(arrow, egui::Modifiers::SHIFT)],
                );
                assert_eq!(
                    app.active_selection(0),
                    if anchor == 1 { 1..8 } else { 0..7 }
                );
            } else {
                frame(&mut app, &ctx, true, vec![clear]);
            }
            assert_eq!(app.session[0].content, source);
            assert!(!app.session[0].can_undo());
        }
    }
}

#[test]
fn cross_paragraph_shift_then_text_preserves_history_in_one_or_many_frames() {
    for (anchor, arrow, range, edited) in [
        (7, Key::ArrowLeft, 2..7, "山🙂替一天。\n"),
        (1, Key::ArrowRight, 1..6, "山替的一天。\n"),
    ] {
        for batched in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let source = "山🙂雪\n\n新的一天。\n";
            let mut app = app_at(directory.path(), source, anchor..anchor);
            let ctx = Context::default();
            frame(&mut app, &ctx, true, vec![]);
            let mut events = vec![key(arrow, egui::Modifiers::SHIFT); 4];
            events.push(egui::Event::Text("替".into()));
            if batched {
                frame(&mut app, &ctx, true, events);
            } else {
                for event in events {
                    frame(&mut app, &ctx, true, vec![event]);
                }
            }
            assert_eq!(
                app.session[0].content, edited,
                "anchor={anchor} batched={batched}"
            );
            app.undo_active();
            frame(&mut app, &ctx, true, vec![]);
            assert_eq!(app.session[0].content, source);
            assert_eq!(app.active_selection(0), range);
            app.redo_active();
            assert_eq!(app.session[0].content, edited);
        }
    }
}

fn assert_shift_path(source: &str, anchor: usize, steps: &[(Key, usize)]) {
    let directory = tempfile::tempdir().unwrap();
    let mut app = app_at(directory.path(), source, anchor..anchor);
    let ctx = Context::default();
    frame(&mut app, &ctx, true, vec![]);
    for &(arrow, focus) in steps {
        frame(
            &mut app,
            &ctx,
            true,
            vec![key(arrow, egui::Modifiers::SHIFT)],
        );
        assert_eq!(
            app.active_selection(0),
            anchor.min(focus)..anchor.max(focus),
            "source={source:?} anchor={anchor} focus={focus} key={arrow:?}"
        );
    }
    assert_eq!(app.session[0].content, source);
    assert!(!app.session[0].can_undo());
}

#[test]
fn cross_paragraph_shift_vertical_recovers_the_column_after_a_short_row() {
    use Key::{ArrowDown as Down, ArrowUp as Up};
    let source = "abcd\n\nx\n\nabcd";
    assert_shift_path(source, 3, &[(Down, 7), (Down, 12), (Up, 7), (Up, 3)]);
    assert_shift_path(source, 12, &[(Up, 7), (Up, 3), (Down, 7), (Down, 12)]);
    let directory = tempfile::tempdir().unwrap();
    let mut app = app_at(directory.path(), source, 3..3);
    let ctx = Context::default();
    frame(&mut app, &ctx, true, vec![]);
    for (arrow, at) in [(Down, 7), (Down, 12), (Up, 7), (Up, 3)] {
        frame(
            &mut app,
            &ctx,
            true,
            vec![key(arrow, egui::Modifiers::NONE)],
        );
        assert_eq!(app.active_selection(0), at..at);
    }
}

#[test]
fn cross_paragraph_shift_does_not_skip_wrapped_lines() {
    let directory = tempfile::tempdir().unwrap();
    let source = format!("abc\n\n{}\n\ndef", "wrapped words ".repeat(96));
    let mut app = app_at(directory.path(), &source, 2..2);
    let ctx = Context::default();
    frame(&mut app, &ctx, true, vec![]);
    let mut stops = vec![2];
    for _ in 0..3 {
        frame(
            &mut app,
            &ctx,
            true,
            vec![key(Key::ArrowDown, egui::Modifiers::SHIFT)],
        );
        let r = app.active_selection(0);
        assert_eq!(r.start, 2);
        assert!(r.end > *stops.last().unwrap());
        assert!(r.end < source.len() - 5);
        stops.push(r.end);
    }
    for stop in stops.into_iter().rev().skip(1) {
        frame(
            &mut app,
            &ctx,
            true,
            vec![key(Key::ArrowUp, egui::Modifiers::SHIFT)],
        );
        assert_eq!(app.active_selection(0), 2..stop);
    }
}

#[test]
fn cross_paragraph_shift_uses_visible_entities_in_both_directions() {
    use Key::{ArrowLeft as L, ArrowRight as R};
    assert_shift_path("A&amp;\n\nB", 8, &[(L, 6), (L, 1), (R, 6), (R, 8)]);
    assert_shift_path("B\n\n&amp;A", 1, &[(R, 3), (R, 8), (L, 3), (L, 1)]);
}

#[test]
fn cross_paragraph_shift_treats_both_fence_markers_as_one_unit() {
    use Key::{ArrowLeft as L, ArrowRight as R};
    let source = "top\n\n```rs\n🙂\n```\n\nend";
    assert_shift_path(
        source,
        2,
        &[(R, 3), (R, 16), (R, 18), (L, 16), (L, 3), (L, 2)],
    );
    assert_shift_path(
        source,
        19,
        &[(L, 18), (L, 5), (L, 3), (R, 5), (R, 18), (R, 19)],
    );
}

#[test]
fn cross_paragraph_shift_replacement_keeps_unselected_inline_content() {
    use crate::wysiwyg::VisualProjection;

    let mut failures = Vec::new();
    for (left, right) in [
        ("**甲乙**", "丙丁"),
        ("甲乙", "*丙丁*"),
        ("**甲乙**", "*丙丁*"),
        ("**甲乙**", "**丙丁**"),
        ("*甲乙*", "*丙丁*"),
        ("**甲乙**", "~~丙丁~~"),
        ("[甲乙](notes.md)", "[丙丁](next.md)"),
        ("[甲乙](notes.md)", "丙丁"),
        ("甲乙", "[丙丁](notes.md)"),
        ("`甲乙`", "**丙丁**"),
        ("**甲乙**", "`丙丁`"),
    ] {
        let source = format!("首段\n\n{left}\n\n{right}\n\n末段");
        let from = source[..source.find('乙').unwrap()].chars().count();
        let to = source[..source.find('丁').unwrap()].chars().count();
        for replacement in ["", "新🙂"] {
            let directory = tempfile::tempdir().unwrap();
            let mut app = app_at(directory.path(), &source, from..to);
            let ctx = Context::default();
            install_fonts(&ctx);
            frame(&mut app, &ctx, true, vec![]);
            let event = if replacement.is_empty() {
                key(Key::Backspace, egui::Modifiers::NONE)
            } else {
                egui::Event::Text(replacement.to_owned())
            };
            frame(&mut app, &ctx, true, vec![event]);
            let edited = app.session[0].content.clone();
            let selected = app.active_selection(0);
            let body = edited
                .strip_prefix("首段\n\n")
                .and_then(|s| s.strip_suffix("\n\n末段"))
                .unwrap();
            let projection = VisualProjection::from_markdown(body);
            let caret = selected.start.saturating_sub(4);
            let expected = 1 + replacement.chars().count();
            let html = markdown::render_html_fragment(body);
            if projection.text() != format!("甲{replacement}丁")
                || source.contains("**") && !html.contains("<strong>")
                || source.contains('`') && !html.contains("<code>")
                || source.contains("next.md") && !html.contains("next.md")
                || !selected.is_empty()
                || projection.visual_char_range(body, caret..caret) != (expected..expected)
                || source.contains("notes.md") && !edited.contains("notes.md")
            {
                failures.push(format!("source={source:?} replacement={replacement:?} result={edited:?} selected={selected:?}"));
            }
            app.undo_active();
            assert_eq!(app.session[0].content, source);
            assert_eq!(app.active_selection(0), from..to);
            app.redo_active();
            assert_eq!(app.session[0].content, edited);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn cross_paragraph_breaks_close_the_left_style_before_the_newline() {
    let source = "# 湖岸记\n\nA**中文**🙂B\n\n甲🙂\n乙\n";
    for (event, br) in [
        (key(Key::Enter, egui::Modifiers::NONE), "\n\n"),
        (key(Key::Enter, egui::Modifiers::SHIFT), "  \n"),
        (egui::Event::Paste("春\r\n\r\n秋".into()), "春\n\n秋"),
    ] {
        for reversed in [false, true] {
            let (mut app, ctx, _directory, original) = across(source, reversed);
            frame(&mut app, &ctx, true, vec![event.clone()]);
            let prefix = format!("# 湖岸记\n\nA**中**{br}");
            let expected = format!("{prefix}🙂\n乙\n");
            assert_eq!(
                app.session[0].content, expected,
                "{event:?} reversed={reversed}"
            );
            let at = prefix.chars().count();
            assert_eq!(app.active_selection(0), at..at);
            assert!(markdown::render_html_fragment(&expected).contains("A<strong>中</strong>"));
            app.undo_active();
            frame(&mut app, &ctx, true, vec![]);
            assert_eq!(app.session[0].content, source);
            assert_eq!(app.active_selection(0), original);
            app.redo_active();
            frame(&mut app, &ctx, true, vec![]);
            assert_eq!(app.session[0].content, expected);
            assert_eq!(app.active_selection(0), at..at);
            frame(&mut app, &ctx, true, vec![egui::Event::Text("新".into())]);
            assert_eq!(app.session[0].content, format!("{prefix}新🙂\n乙\n"));
        }
    }
}

#[test]
fn cross_paragraph_multiline_paste_keeps_both_styles_and_destinations() {
    for (source, expected) in [
        ("**中文**\n\n甲乙", "**中**春\n\n秋乙"),
        ("**中文**\n\n*甲乙*", "**中**春\n\n秋*乙*"),
        ("***中文***\n\n~~甲乙~~", "***中***春\n\n秋~~乙~~"),
        (
            "[中文](left.md)\n\n[甲乙](right.md)",
            "[中](left.md)春\n\n秋[乙](right.md)",
        ),
        (
            "[**中文**](left.md)\n\n*甲乙*",
            "[**中**](left.md)春\n\n秋*乙*",
        ),
        (
            "<strong>中文</strong>\n\n甲乙",
            "<strong>中</strong>春\n\n秋乙",
        ),
        ("**中文**\n\n过渡\n\n甲乙", "**中**春\n\n秋乙"),
        ("中文\n\n*甲乙*", "中春\n\n秋*乙*"),
    ] {
        let (mut app, ctx, _directory, _) = across(source, false);
        frame(
            &mut app,
            &ctx,
            true,
            vec![egui::Event::Paste("春\n\n秋".into())],
        );
        assert_eq!(app.session[0].content, expected, "{source:?}");
        let end = expected[..expected.find('秋').unwrap()].chars().count() + 1;
        assert_eq!(app.active_selection(0), end..end, "{source:?}");
    }
}

fn across(
    source: &str,
    reversed: bool,
) -> (
    RuporaApp,
    Context,
    tempfile::TempDir,
    std::ops::Range<usize>,
) {
    let directory = tempfile::tempdir().unwrap();
    let from = source[..source.find('文').unwrap()].chars().count();
    let to = source[..source.find('甲').unwrap()].chars().count() + 1;
    let mut app = app_at(directory.path(), source, from..to);
    if reversed {
        app.editor_surface
            .select_cursor(egui::text::CCursorRange::two(
                CCursor::new(to),
                CCursor::new(from),
            ));
    }
    let ctx = Context::default();
    install_fonts(&ctx);
    frame(&mut app, &ctx, true, vec![]);
    assert_eq!(app.active_selection(0), from..to);
    (app, ctx, directory, from..to)
}

#[test]
fn cross_paragraph_paste_preserves_markers_even_when_visible_text_matches() {
    let source = "**中文**\n\n甲乙";
    for text in ["文\n甲", "文\n\n甲"] {
        let (mut app, ctx, _directory, _) = across(source, false);
        frame(&mut app, &ctx, true, vec![egui::Event::Paste(text.into())]);
        let prefix = format!("**中**{text}");
        assert_eq!(app.session[0].content, format!("{prefix}乙"));
        let at = prefix.chars().count();
        assert_eq!(app.active_selection(0), at..at);
    }
}
