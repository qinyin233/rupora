use std::{ops::Range, path::Path};

use eframe::egui::{
    self, Context, FontDefinitions, FontFamily,
    text::{CCursor, CCursorRange},
};

use crate::{
    document::{Document, EditKind},
    presentation::WYSIWYG_STRONG_FAMILY,
};

use super::{
    EditorBookmark, EditorOptions, EditorOutput, EditorSurface, ViewMode, directed_cursor,
};

mod large_source;

const WIDTH: f32 = 1200.0;

fn context() -> Context {
    let ctx = Context::default();
    let mut fonts = FontDefinitions::default();
    fonts.families.insert(
        FontFamily::Name(WYSIWYG_STRONG_FAMILY.into()),
        fonts.families[&FontFamily::Proportional].clone(),
    );
    ctx.set_fonts(fonts);
    ctx
}

fn document(source: &str) -> Document {
    // Deliberately reuse the untitled label: session state belongs to Document::id().
    let mut document = Document::untitled(1);
    document.content = source.to_owned();
    document.update_after_edit();
    document
}

fn bookmark(selection: Range<usize>) -> EditorBookmark {
    EditorBookmark {
        cursor: Some(CCursorRange::two(
            CCursor::new(selection.start),
            CCursor::new(selection.end),
        )),
        ..Default::default()
    }
}

fn frame(
    surface: &mut EditorSurface,
    document: &mut Document,
    ctx: &Context,
    mode: ViewMode,
    events: Vec<egui::Event>,
) -> (egui::FullOutput, EditorOutput) {
    frame_at_size(
        surface,
        document,
        ctx,
        mode,
        events,
        egui::vec2(WIDTH, 800.0),
    )
}

fn frame_at_size(
    surface: &mut EditorSurface,
    document: &mut Document,
    ctx: &Context,
    mode: ViewMode,
    events: Vec<egui::Event>,
    size: egui::Vec2,
) -> (egui::FullOutput, EditorOutput) {
    let mut effects = EditorOutput::default();
    let output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        },
        |ui| {
            effects = surface.show(
                ui,
                document,
                EditorOptions {
                    mode,
                    dark: false,
                    find: None,
                    keep_selection_visible: false,
                    base_path: Path::new("."),
                },
            );
        },
    );
    assert!(effects.destination.is_none());
    assert!(
        effects.commands.is_empty(),
        "editing and deferred history must complete inside the surface"
    );
    (output, effects)
}

fn painted_text(output: &egui::FullOutput, minimum_x: f32) -> String {
    fn collect(shape: &egui::Shape, minimum_x: f32, text: &mut String) {
        match shape {
            egui::Shape::Text(shape) if shape.pos.x >= minimum_x => {
                text.push_str(&shape.galley.job.text);
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, minimum_x, text);
                }
            }
            _ => {}
        }
    }
    let mut text = String::new();
    for shape in &output.shapes {
        collect(&shape.shape, minimum_x, &mut text);
    }
    text
}

fn assert_split_preview(output: &egui::FullOutput, expected: &str) {
    assert_eq!(
        painted_text(output, WIDTH / 2.0),
        expected,
        "the right pane must paint the document after this frame's history operation"
    );
}

#[test]
fn rendering_current_content_in_every_mode_preserves_deferred_statistics() {
    for mode in [
        ViewMode::Edit,
        ViewMode::Hybrid,
        ViewMode::Preview,
        ViewMode::Split,
    ] {
        let ctx = context();
        let mut surface = EditorSurface::default();
        let mut document = document("# Old");
        surface.bind_document(Some(&document), bookmark(0..0));
        frame(&mut surface, &mut document, &ctx, mode, vec![]);
        document.edit(EditKind::Replace, None, |text| {
            *text = "# Fresh".to_owned();
            None
        });
        let version = document.snapshot_token();
        let (output, _) = frame(&mut surface, &mut document, &ctx, mode, vec![]);
        assert!(painted_text(&output, 0.0).contains("Fresh"), "{mode:?}");
        assert_eq!(document.content, "# Fresh");
        assert_eq!(document.snapshot_token(), version);
        assert_eq!(document.analysis.headings[0].text, "Old", "{mode:?}");
        assert!(document.derived_state_is_stale(), "{mode:?}");
        assert!(document.refresh_derived_state_if_idle(std::time::Duration::ZERO));
        assert_eq!(document.analysis.headings[0].text, "Fresh");
    }
}

#[test]
fn full_audit_source_shift_tab_uses_the_key_event_modifiers() {
    let ctx = context();
    let mut surface = EditorSurface::default();
    let mut document = document("    item");
    surface.bind_document(Some(&document), bookmark(4..4));
    frame(&mut surface, &mut document, &ctx, ViewMode::Edit, vec![]);
    // Shift was released after Tab, before this frame was delivered. The key
    // event retains SHIFT while frame's RawInput.modifiers is NONE.
    frame(
        &mut surface,
        &mut document,
        &ctx,
        ViewMode::Edit,
        vec![egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: Some(egui::Key::Tab),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        }],
    );
    assert_eq!(document.content, "item");
    assert_eq!(surface.selection(&document), 0..0);
}

#[test]
fn full_audit_source_tab_preserves_reverse_selection_for_shift_end() {
    let ctx = context();
    let mut surface = EditorSurface::default();
    let mut document = document("one\ntwo");
    surface.bind_document(Some(&document), bookmark(0..7));
    surface.select_cursor(CCursorRange::two(CCursor::new(7), CCursor::new(0)));
    frame(&mut surface, &mut document, &ctx, ViewMode::Edit, vec![]);
    frame(
        &mut surface,
        &mut document,
        &ctx,
        ViewMode::Edit,
        vec![egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: Some(egui::Key::Tab),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert_eq!(document.content, "    one\n    two");
    frame(
        &mut surface,
        &mut document,
        &ctx,
        ViewMode::Edit,
        vec![egui::Event::Key {
            key: egui::Key::End,
            physical_key: Some(egui::Key::End),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        }],
    );
    frame(
        &mut surface,
        &mut document,
        &ctx,
        ViewMode::Edit,
        vec![egui::Event::Text("X".to_owned())],
    );
    assert_eq!(
        document.content, "    oneX",
        "Shift+End must move the reverse selection's first-line endpoint, not its last-line anchor"
    );
}

#[test]
fn full_audit_source_click_updates_the_surface_cursor_in_the_same_frame() {
    fn find_text(shape: &egui::Shape) -> Option<&egui::epaint::TextShape> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == "alpha beta" => Some(text),
            egui::Shape::Vec(shapes) => shapes.iter().find_map(find_text),
            _ => None,
        }
    }
    let ctx = context();
    let mut surface = EditorSurface::default();
    let mut document = document("alpha beta");
    surface.bind_document(Some(&document), bookmark(10..10));
    let (output, _) = frame(&mut surface, &mut document, &ctx, ViewMode::Edit, vec![]);
    let text = output
        .shapes
        .iter()
        .find_map(|shape| find_text(&shape.shape))
        .unwrap();
    let position = text.pos
        + text
            .galley
            .pos_from_cursor(CCursor::new(2))
            .center()
            .to_vec2();
    frame(
        &mut surface,
        &mut document,
        &ctx,
        ViewMode::Edit,
        vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert_eq!(surface.selection(&document), 2..2);
}

fn assert_tab_batch_matches_separate_frames(mode: ViewMode, outdent: bool) {
    let source = if outdent {
        "        one\n        two"
    } else {
        "one\ntwo"
    };
    let event = egui::Event::Key {
        key: egui::Key::Tab,
        physical_key: Some(egui::Key::Tab),
        pressed: true,
        repeat: false,
        modifiers: if outdent {
            egui::Modifiers::SHIFT
        } else {
            egui::Modifiers::NONE
        },
    };
    let run = |batched| {
        let ctx = context();
        let mut surface = EditorSurface::default();
        let mut document = document(source);
        surface.bind_document(Some(&document), bookmark(0..source.chars().count()));
        frame(&mut surface, &mut document, &ctx, mode, vec![]);
        if batched {
            frame(
                &mut surface,
                &mut document,
                &ctx,
                mode,
                vec![event.clone(), event.clone()],
            );
        } else {
            frame(&mut surface, &mut document, &ctx, mode, vec![event.clone()]);
            frame(&mut surface, &mut document, &ctx, mode, vec![event.clone()]);
        }
        let selection = surface.selection(&document);
        (document.content.clone(), selection)
    };
    let separate = run(false);
    let batched = run(true);
    assert_eq!(
        batched, separate,
        "{mode:?}, outdent={outdent}: event batching must not change text or selection"
    );
    assert_eq!(
        separate.0,
        if outdent {
            "one\ntwo"
        } else {
            "        one\n        two"
        },
        "Tab indentation must retain both selected lines"
    );
}

#[test]
fn full_audit_source_repeated_tabs_match_separate_frames() {
    assert_tab_batch_matches_separate_frames(ViewMode::Edit, false);
}

#[test]
fn full_audit_source_repeated_shift_tabs_match_separate_frames() {
    assert_tab_batch_matches_separate_frames(ViewMode::Edit, true);
}

#[test]
fn full_audit_hybrid_repeated_tabs_match_separate_frames() {
    assert_tab_batch_matches_separate_frames(ViewMode::Hybrid, false);
}

#[test]
fn full_audit_hybrid_repeated_shift_tabs_match_separate_frames() {
    assert_tab_batch_matches_separate_frames(ViewMode::Hybrid, true);
}

#[test]
fn full_audit_leading_tabs_leave_following_text_and_ime_events_in_order() {
    for barrier in [
        egui::Event::Text("X".to_owned()),
        egui::Event::Ime(egui::ImeEvent::Commit("中".to_owned())),
    ] {
        let ctx = context();
        let mut surface = EditorSurface::default();
        let mut document = document("line");
        surface.bind_document(Some(&document), bookmark(4..4));
        frame(&mut surface, &mut document, &ctx, ViewMode::Edit, vec![]);
        let tab = egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: Some(egui::Key::Tab),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let mut remaining = Vec::new();
        let mut expected_remaining = Vec::new();
        let _ = ctx.run_ui(
            egui::RawInput {
                events: vec![tab.clone(), tab.clone(), barrier.clone(), tab.clone()],
                ..Default::default()
            },
            |ui| {
                // egui normalizes repeated key presses before exposing input to widgets.
                expected_remaining = ui.input(|input| input.events[2..].to_vec());
                assert!(surface.apply_leading_tab_input(ui, &mut document));
                remaining = ui.input(|input| input.events.clone());
            },
        );
        assert_eq!(document.content, "        line");
        assert_eq!(surface.selection(&document), 12..12);
        assert_eq!(remaining, expected_remaining);
    }
}

#[test]
fn binding_another_document_discards_deferred_undo_and_redo() {
    for redo in [false, true] {
        let ctx = context();
        let mut surface = EditorSurface::default();
        let mut first = document("first");
        let mut second = document("target");
        let before = second.content.clone();
        second.content.push('!');
        second.record_edit(before, Some(6..6), Some(7..7), EditKind::Other);
        if redo {
            second.undo().expect("prepare a real redo entry");
        }
        let expected = second.content.clone();
        surface.bind_document(Some(&first), bookmark(5..5));
        frame(&mut surface, &mut first, &ctx, ViewMode::Split, vec![]);
        surface.defer_history(redo);
        surface.bind_document(Some(&second), bookmark(0..0));

        let (output, _) = frame(&mut surface, &mut second, &ctx, ViewMode::Split, vec![]);
        assert_eq!(second.content, expected, "redo={redo}");
        assert_eq!(first.content, "first");
        assert_split_preview(&output, &expected);

        // The new document's history is intact; only the previous pending action was lost.
        surface.defer_history(redo);
        let (output, effects) = frame(&mut surface, &mut second, &ctx, ViewMode::Split, vec![]);
        let expected = if redo { "target!" } else { "target" };
        assert_eq!(second.content, expected);
        assert_eq!(effects.notice, if redo { "已重做" } else { "已撤销" });
        assert_split_preview(&output, expected);
    }
}

#[test]
fn switching_during_ime_does_not_commit_or_restore_the_old_composition() {
    let ctx = context();
    let mut surface = EditorSurface::default();
    let mut first = document("AB");
    let mut second = document("CD");
    surface.bind_document(Some(&first), bookmark(1..1));
    frame(&mut surface, &mut first, &ctx, ViewMode::Hybrid, vec![]);
    let (preedit, _) = frame(
        &mut surface,
        &mut first,
        &ctx,
        ViewMode::Hybrid,
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "ni".to_owned(),
            active_range_chars: Some(0..2),
        })],
    );
    assert_eq!(first.content, "AB");
    assert!(painted_text(&preedit, 0.0).contains("ni"));

    surface.bind_document(Some(&second), bookmark(1..1));
    frame(&mut surface, &mut second, &ctx, ViewMode::Hybrid, vec![]);
    frame(
        &mut surface,
        &mut second,
        &ctx,
        ViewMode::Hybrid,
        vec![egui::Event::Text("X".to_owned())],
    );
    assert_eq!(second.content, "CXD");
    assert_eq!(first.content, "AB");

    surface.bind_document(Some(&first), bookmark(1..1));
    let (returned, _) = frame(&mut surface, &mut first, &ctx, ViewMode::Hybrid, vec![]);
    assert!(!painted_text(&returned, 0.0).contains("ni"));
    frame(
        &mut surface,
        &mut first,
        &ctx,
        ViewMode::Hybrid,
        vec![egui::Event::Text("🙂".to_owned())],
    );
    assert_eq!(first.content, "A🙂B");
    assert_eq!(second.content, "CXD");
}

#[test]
fn a_committed_command_cancels_old_composition_before_following_input() {
    let ctx = context();
    let mut surface = EditorSurface::default();
    let mut document = document("AB");
    surface.bind_document(Some(&document), bookmark(1..1));
    frame(&mut surface, &mut document, &ctx, ViewMode::Hybrid, vec![]);
    frame(
        &mut surface,
        &mut document,
        &ctx,
        ViewMode::Hybrid,
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "ni".to_owned(),
            active_range_chars: Some(0..2),
        })],
    );
    document.edit(EditKind::Format, None, |text| {
        *text = "新文🦀".to_owned();
        Some(3..3)
    });
    surface.document_edited(&document, Some(3..3));
    let (painted, _) = frame(&mut surface, &mut document, &ctx, ViewMode::Hybrid, vec![]);
    assert!(!painted_text(&painted, 0.0).contains("ni"));
    frame(
        &mut surface,
        &mut document,
        &ctx,
        ViewMode::Hybrid,
        vec![egui::Event::Text("🙂".to_owned())],
    );
    assert_eq!(document.content, "新文🦀🙂");
    document.undo().unwrap();
    assert_eq!(document.content, "新文🦀");
    document.undo().unwrap();
    assert_eq!(document.content, "AB");
}

#[test]
fn undoing_a_cross_block_edit_preserves_the_original_moving_end() {
    let ctx = context();
    let mut surface = EditorSurface::default();
    let source = "甲🙂\n\n乙丙";
    let mut document = document(source);
    surface.bind_document(Some(&document), EditorBookmark::default());
    let original = CCursorRange::two(CCursor::new(5), CCursor::new(1));
    surface.select_cursor(original);
    let show = |surface: &mut EditorSurface, document: &mut Document, events| {
        frame(surface, document, &ctx, ViewMode::Hybrid, events);
    };
    show(&mut surface, &mut document, vec![]);
    show(
        &mut surface,
        &mut document,
        vec![egui::Event::Text("新".into())],
    );
    assert_eq!(document.content, "甲新丙");
    surface.apply_history(&mut document, false);
    show(&mut surface, &mut document, vec![]);
    assert_eq!(document.content, source);
    assert_eq!(surface.cursor(), Some(original));
}

#[test]
fn a_committed_command_replaces_a_cross_block_selection_with_its_new_cursor() {
    let ctx = context();
    let mut surface = EditorSurface::default();
    let mut document = document("FIRST\n\nSECOND");
    surface.bind_document(Some(&document), bookmark(1..10));
    frame(&mut surface, &mut document, &ctx, ViewMode::Hybrid, vec![]);
    document.edit(EditKind::Other, None, |text| {
        *text = "新正文".to_owned();
        Some(1..1)
    });
    surface.document_edited(&document, Some(1..1));
    frame(
        &mut surface,
        &mut document,
        &ctx,
        ViewMode::Hybrid,
        vec![egui::Event::Text("🙂".to_owned())],
    );
    assert_eq!(document.content, "新🙂正文");
}

#[test]
fn switching_after_a_cross_block_selection_types_at_the_new_document_cursor() {
    let ctx = context();
    let mut surface = EditorSurface::default();
    let mut first = document("FIRST\n\nSECOND");
    let mut second = document("target");
    surface.bind_document(Some(&first), bookmark(1..10));
    frame(&mut surface, &mut first, &ctx, ViewMode::Hybrid, vec![]);
    let (copied, _) = frame(
        &mut surface,
        &mut first,
        &ctx,
        ViewMode::Hybrid,
        vec![egui::Event::Copy],
    );
    assert!(copied.platform_output.commands.iter().any(|command| {
        matches!(command, egui::OutputCommand::CopyText(text) if text == "IRST\n\nSEC")
    }));

    surface.bind_document(Some(&second), bookmark(2..2));
    frame(
        &mut surface,
        &mut second,
        &ctx,
        ViewMode::Hybrid,
        vec![egui::Event::Text("X".to_owned())],
    );
    assert_eq!(second.content, "taXrget");
    assert_eq!(first.content, "FIRST\n\nSECOND");

    surface.bind_document(Some(&first), bookmark(1..1));
    frame(
        &mut surface,
        &mut first,
        &ctx,
        ViewMode::Hybrid,
        vec![egui::Event::Text("Z".to_owned())],
    );
    assert_eq!(first.content, "FZIRST\n\nSECOND");
}

#[test]
fn remembered_views_follow_identity_and_clamp_to_unicode_characters_after_shrinking() {
    let ctx = context();
    let mut surface = EditorSurface::default();
    let mut first = document("中🙂abcdef");
    let mut second = document("β🙂末");
    assert_eq!(first.title(), second.title());
    surface.bind_document(Some(&first), bookmark(4..8));
    frame(&mut surface, &mut first, &ctx, ViewMode::Edit, vec![]);
    surface.remember(first.id(), ViewMode::Edit);
    surface.bind_document(Some(&second), bookmark(1..2));
    frame(&mut surface, &mut second, &ctx, ViewMode::Edit, vec![]);
    surface.remember(second.id(), ViewMode::Edit);

    first.content = "中🙂文".to_owned();
    first.update_after_edit();
    surface.bind_document(Some(&first), bookmark(0..0));
    frame(
        &mut surface,
        &mut first,
        &ctx,
        ViewMode::Edit,
        vec![egui::Event::Text("X".to_owned())],
    );
    assert_eq!(first.content, "中🙂文X");

    surface.bind_document(Some(&second), bookmark(0..0));
    frame(
        &mut surface,
        &mut second,
        &ctx,
        ViewMode::Edit,
        vec![egui::Event::Text("R".to_owned())],
    );
    assert_eq!(second.content, "βR末");
}

#[test]
fn forgetting_a_view_restores_the_supplied_bookmark_instead_of_its_saved_selection() {
    let ctx = context();
    let mut surface = EditorSurface::default();
    let mut document = document("中🙂tail");
    surface.bind_document(Some(&document), bookmark(2..6));
    frame(&mut surface, &mut document, &ctx, ViewMode::Edit, vec![]);
    surface.remember(document.id(), ViewMode::Edit);
    surface.queue_editor_selection(1..2);
    frame(&mut surface, &mut document, &ctx, ViewMode::Edit, vec![]);
    let fallback = surface.bookmark();
    surface.bind_document(None, EditorBookmark::default());
    surface.forget(document.id());
    surface.bind_document(Some(&document), fallback);
    frame(
        &mut surface,
        &mut document,
        &ctx,
        ViewMode::Edit,
        vec![egui::Event::Text("新".to_owned())],
    );
    assert_eq!(document.content, "中新tail");
}

#[test]
fn split_preview_observes_same_frame_input_and_deferred_history_in_order() {
    let ctx = context();
    let mut surface = EditorSurface::default();
    let mut document = document("BASE");
    surface.bind_document(Some(&document), bookmark(4..4));
    frame(&mut surface, &mut document, &ctx, ViewMode::Split, vec![]);

    surface.defer_history(false);
    let (output, effects) = frame(
        &mut surface,
        &mut document,
        &ctx,
        ViewMode::Split,
        vec![egui::Event::Text("X".to_owned())],
    );
    assert_eq!(document.content, "BASE");
    assert_eq!(effects.notice, "已撤销");
    assert_split_preview(&output, "BASE");

    surface.defer_history(true);
    let (output, effects) = frame(&mut surface, &mut document, &ctx, ViewMode::Split, vec![]);
    assert_eq!(document.content, "BASEX");
    assert_eq!(effects.notice, "已重做");
    assert_split_preview(&output, "BASEX");

    surface.defer_history(false);
    frame(&mut surface, &mut document, &ctx, ViewMode::Split, vec![]);
    assert_eq!(document.content, "BASE");
    surface.defer_history(true);
    let (output, effects) = frame(
        &mut surface,
        &mut document,
        &ctx,
        ViewMode::Split,
        vec![egui::Event::Text("Y".to_owned())],
    );
    assert_eq!(document.content, "BASEY");
    assert_eq!(effects.notice, "没有可重做的操作");
    assert_split_preview(&output, "BASEY");
}

/// Inspect the actual line inside the clip. The source widget paints one
/// galley containing the entire document, including all offscreen text.
fn visible_text_position(
    output: &egui::FullOutput,
    target: &str,
    x: Range<f32>,
) -> Option<egui::Pos2> {
    fn position(
        shape: &egui::Shape,
        clip: egui::Rect,
        target: &str,
        x: &Range<f32>,
    ) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(text) => {
                let source = &text.galley.job.text;
                let offset = source[..source.find(target)?].chars().count();
                let rect = text
                    .galley
                    .pos_from_cursor(CCursor::new(offset))
                    .translate(text.pos.to_vec2());
                (x.contains(&rect.center().x) && clip.contains(rect.center()))
                    .then_some(rect.center())
            }
            egui::Shape::Vec(shapes) => shapes
                .iter()
                .find_map(|item| position(item, clip, target, x)),
            _ => None,
        }
    }
    output
        .shapes
        .iter()
        .find_map(|shape| position(&shape.shape, shape.clip_rect, target, &x))
}

#[test]
fn long_previews_reach_the_requested_paragraph_without_painting_the_whole_document() {
    let source = (0..1200)
        .map(|i| match i % 5 {
            0 if i > 0 => format!("## Section {i}"),
            1 => format!("{}\n\n~~~rust\nlet item = {i};\n~~~", "中文段落".repeat(70)),
            2 => format!("| key | value |\n| --- | --- |\n| row | {i} |"),
            _ => format!("Paragraph {i:04} and some **strong** text."),
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut document = document(&source);
    let mut surface = EditorSurface::default();
    surface.bind_document(Some(&document), bookmark(0..0));
    let ctx = context();
    ctx.enable_accesskit();
    for target in [
        "Paragraph 0000",
        "Paragraph 0789",
        "Paragraph 1199",
        "Paragraph 0003",
    ] {
        let at = source[..source.find(target).unwrap()].chars().count();
        surface.queue_editor_selection(at..at);
        for _ in 0..4 {
            frame(&mut surface, &mut document, &ctx, ViewMode::Preview, vec![]);
        }
        let (output, _) = frame(&mut surface, &mut document, &ctx, ViewMode::Preview, vec![]);
        let nodes = output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .len();
        assert!(
            surface.pending_editor_cursor.is_none(),
            "scroll kept following {target}"
        );
        assert!(nodes < 240, "built {nodes} nodes for a single screen");
        assert!(output.shapes.len() < 240);
        assert!(
            visible_text_position(&output, target, 0.0..WIDTH).is_some(),
            "missing {target} after navigation"
        );
    }
    assert_eq!(document.content, source);
}

fn accessible_selection(output: egui::FullOutput) -> (String, usize, usize) {
    let tree = output.platform_output.accesskit_update.unwrap();
    let node = |id| &tree.nodes.iter().find(|(key, _)| *key == id).unwrap().1;
    let editor = node(tree.focus);
    let selection = editor.text_selection().unwrap();
    let mut text = String::new();
    let mut anchor = None;
    let mut focus = None;
    let mut offset = 0;
    for &id in editor.children() {
        let run = node(id);
        assert_eq!(run.role(), egui::accesskit::Role::TextRun);
        let value = run.value().unwrap();
        let length = value.chars().count();
        for (position, dest) in [
            (&selection.anchor, &mut anchor),
            (&selection.focus, &mut focus),
        ] {
            if position.node == id {
                assert!(position.character_index <= length);
                *dest = Some(offset + position.character_index);
            }
        }
        text.push_str(value);
        offset += length;
    }
    (text, anchor.unwrap(), focus.unwrap())
}

#[test]
fn writing_accessibility_keeps_the_whole_table_when_changing_cells() {
    let prefix = "山".repeat(260);
    let source = format!(
        "序言🙂\n\n| 区域 | 名称 |\n| --- | --- |\n| {prefix} | **白鹭**🙂 |\n| 末行 |  |\n\n尾声"
    );
    let expected = format!("序言🙂\n区域  │  名称\n\n{prefix}  │  白鹭🙂\n末行  │  \n尾声");
    let mut document = document(&source);
    let mut surface = EditorSurface::default();
    let ctx = context();
    ctx.enable_accesskit();
    surface.bind_document(Some(&document), bookmark(0..0));
    for (needle, reverse) in [
        ("名称", false),
        ("白鹭", true),
        ("末行", false),
        ("尾声", false),
    ] {
        let start = source[..source.find(needle).unwrap()].chars().count();
        surface.select_cursor(directed_cursor(start..start + 2, reverse));
        for _ in 0..2 {
            let (out, _) = frame(&mut surface, &mut document, &ctx, ViewMode::Hybrid, vec![]);
            let (text, anchor, focus) = accessible_selection(out);
            assert_eq!(text, expected, "{needle}");
            let at = expected[..expected.find(needle).unwrap()].chars().count();
            assert_eq!(anchor.min(focus), at);
            assert_eq!(anchor.max(focus), at + 2);
            assert_eq!(focus < anchor, reverse);
        }
    }
    assert_eq!(document.content, source);
}

#[test]
fn writing_accessibility_reports_table_preedit_once_and_restores_after_cancel() {
    let source = "前文\n\n| 左 | 右 |\n| --- | --- |\n| 中 | 7 |\n|  | 5 |\n\n后文";
    let before = "前文\n左  │  右\n\n中  │  7\n  │  ";
    let mut document = document(source);
    let mut surface = EditorSurface::default();
    let ctx = context();
    ctx.enable_accesskit();
    let at = source[..source.find('5').unwrap()].chars().count();
    surface.bind_document(Some(&document), bookmark(at..at + 1));
    let _ = frame(&mut surface, &mut document, &ctx, ViewMode::Hybrid, vec![]);
    for (composition, visible) in [("xin", "xin"), ("", "5")] {
        let event = egui::Event::Ime(egui::ImeEvent::Preedit {
            text: composition.into(),
            active_range_chars: Some(0..composition.len()),
        });
        let (out, _) = frame(
            &mut surface,
            &mut document,
            &ctx,
            ViewMode::Hybrid,
            vec![event],
        );
        let (text, _, _) = accessible_selection(out);
        assert_eq!(text, format!("{before}{visible}\n后文"));
        assert_eq!(document.content, source);
    }
}

#[test]
fn writing_accessibility_reports_both_cross_paragraph_endpoints() {
    for padding in [0, 253, 254, 255, 520] {
        let prefix = "湖".repeat(padding);
        let source = format!("{prefix}山🙂雪\n\n新的一天。\n");
        let expected = format!("{prefix}山🙂雪\n新的一天。");
        let mut document = document(&source);
        let mut surface = EditorSurface::default();
        let ctx = context();
        ctx.enable_accesskit();
        surface.bind_document(Some(&document), bookmark(0..0));
        for reverse in [true, false] {
            let cursor = directed_cursor(padding + 1..padding + 7, reverse);
            surface.select_cursor(cursor);
            for _ in 0..2 {
                let (out, _) = frame(&mut surface, &mut document, &ctx, ViewMode::Hybrid, vec![]);
                let (text, anchor, focus) = accessible_selection(out);
                assert_eq!(text, expected);
                let selected = text
                    .chars()
                    .skip(anchor.min(focus))
                    .take(anchor.abs_diff(focus))
                    .collect::<String>();
                assert_eq!(
                    selected, "🙂雪\n新的",
                    "padding={padding} reverse={reverse}"
                );
                assert_eq!(focus < anchor, reverse);
            }
        }
    }
}

#[test]
fn writing_accessibility_maps_cross_paragraph_markdown_and_multiple_runs() {
    let middle = "雨".repeat(270);
    let source = format!("山 **🙂雪**\n\n{middle}\n\n新&amp;月");
    let mut document = document(&source);
    let mut surface = EditorSurface::default();
    let ctx = context();
    ctx.enable_accesskit();
    surface.bind_document(Some(&document), bookmark(0..0));
    for reverse in [true, false] {
        let cursor = directed_cursor(4..source.chars().count() - 1, reverse);
        surface.select_cursor(cursor);
        let (out, _) = frame(&mut surface, &mut document, &ctx, ViewMode::Hybrid, vec![]);
        let (text, anchor, focus) = accessible_selection(out);
        assert_eq!(text, format!("山 🙂雪\n{middle}\n新&月"));
        assert_eq!(anchor.min(focus), 2);
        assert_eq!(anchor.max(focus), text.chars().count() - 1);
        assert_eq!(focus < anchor, reverse);
    }
}

#[test]
fn writing_accessibility_keeps_the_reading_order_when_the_active_paragraph_moves() {
    for prefix in ["甲🙂".to_owned(), "🙂".repeat(254), "🙂山".repeat(276)] {
        let source = format!("{prefix}\n\n湖心\n\n乙");
        let expected = format!("{prefix}\n湖心\n乙");
        let mut document = document(&source);
        let mut surface = EditorSurface::default();
        let ctx = context();
        ctx.enable_accesskit();
        surface.bind_document(Some(&document), bookmark(0..0));
        let end = source.chars().count();
        for at in [end - 1, end - 5, 0] {
            surface.queue_editor_selection(at..at + 1);
            let (output, _) = frame(&mut surface, &mut document, &ctx, ViewMode::Hybrid, vec![]);
            let tree = output.platform_output.accesskit_update.unwrap();
            let node = |id| &tree.nodes.iter().find(|(key, _)| *key == id).unwrap().1;
            let editor = node(tree.focus);
            let mut text = String::new();
            for &id in editor.children() {
                let run = node(id);
                assert_eq!(run.role(), egui::accesskit::Role::TextRun);
                text.push_str(run.value().unwrap());
            }
            assert_eq!(text, expected, "caret at {at}");
            let selection = editor.text_selection().unwrap();
            let selected = node(selection.anchor.node)
                .value()
                .unwrap()
                .chars()
                .nth(selection.anchor.character_index);
            assert_eq!(selected, source.chars().nth(at));
            assert_eq!(selection.focus.node, selection.anchor.node);
            assert_eq!(
                selection.focus.character_index,
                selection.anchor.character_index + 1
            );
            assert_eq!(document.content, source);
        }
    }
}

#[test]
fn writing_accessibility_follows_focus_and_offscreen_edits_when_enabled_mid_session() {
    let source = format!("First\n\n{}Last **paragraph**", "Middle\n\n".repeat(200));
    let mut document = document(&source);
    let mut surface = EditorSurface::default();
    surface.bind_document(Some(&document), bookmark(0..0));
    let ctx = context();
    let (out, _) = frame(&mut surface, &mut document, &ctx, ViewMode::Hybrid, vec![]);
    assert!(out.platform_output.accesskit_update.is_none());
    ctx.enable_accesskit();
    let read = |surface: &mut EditorSurface, document: &mut Document| {
        let (out, _) = frame(surface, document, &ctx, ViewMode::Hybrid, vec![]);
        let tree = out.platform_output.accesskit_update.unwrap();
        tree.nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::TextRun)
            .filter_map(|(_, node)| node.value())
            .collect::<String>()
    };
    assert!(read(&mut surface, &mut document).contains("Last paragraph"));
    document.edit(EditKind::Replace, None, |source| {
        source.push_str(" with an update");
        None
    });
    let text = read(&mut surface, &mut document);
    assert!(text.contains("Last paragraph with an update"));
    let end = document.content.chars().count();
    surface.queue_editor_selection(end..end);
    assert!(read(&mut surface, &mut document).contains("First"));
}

#[test]
fn preview_checkbox_after_a_distant_jump_changes_only_the_target_and_undo_restores_it() {
    let source = format!(
        "- [ ] First\n\n{}- [ ] Last task",
        "Text paragraph\n\n".repeat(700)
    );
    let mut document = document(&source);
    let mut surface = EditorSurface::default();
    let at = source.chars().count();
    surface.bind_document(Some(&document), bookmark(at..at));
    let ctx = context();
    for _ in 0..4 {
        frame(&mut surface, &mut document, &ctx, ViewMode::Preview, vec![]);
    }
    let (out, _) = frame(&mut surface, &mut document, &ctx, ViewMode::Preview, vec![]);
    let pos = out
        .shapes
        .iter()
        .find_map(|shape| {
            let egui::Shape::Text(text) = &shape.shape else {
                return None;
            };
            if !text.galley.job.text.contains("Last task") {
                return None;
            }
            let pos = text.pos
                + text
                    .galley
                    .pos_from_cursor(CCursor::new(0))
                    .center()
                    .to_vec2()
                + egui::vec2(3., 0.);
            shape.clip_rect.contains(pos).then_some(pos)
        })
        .expect("last checkbox in the visible viewport");
    for pressed in [true, false] {
        frame(
            &mut surface,
            &mut document,
            &ctx,
            ViewMode::Preview,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    assert_eq!(document.content, source.replace("[ ] Last", "[x] Last"));
    document.undo().unwrap();
    assert_eq!(document.content, source);
}

#[test]
fn split_panes_follow_keyboard_jumps_with_the_pointer_parked_in_either_pane() {
    let source = (0..440)
        .map(|i| format!("Section {i:03} and some **long words** to wrap in a narrow view."))
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut doc = document(&source);
    let mut surface = EditorSurface::default();
    surface.bind_document(Some(&doc), bookmark(0..0));
    let ctx = context();
    let size = egui::vec2(820., 560.);
    for (target, x) in [
        ("Section 387", 720.),
        ("Section 020", 150.),
        ("Section 439", 720.),
    ] {
        let at = source.find(target).unwrap();
        surface.queue_editor_selection(at..at);
        let mut output = egui::FullOutput::default();
        for _ in 0..6 {
            (output, _) = frame_at_size(
                &mut surface,
                &mut doc,
                &ctx,
                ViewMode::Split,
                vec![egui::Event::PointerMoved(egui::pos2(x, 140.))],
                size,
            );
        }
        for side in [0.0..410.0, 410.0..820.0] {
            assert!(
                visible_text_position(&output, target, side.clone()).is_some(),
                "missed {target} on {side:?}"
            );
        }
        assert!(surface.split_preview_cursor.is_none());
    }
    assert_eq!(source, doc.content);
}

#[test]
fn resizing_a_pane_keeps_the_same_wrapped_passage_on_screen() {
    let source = (0..420)
        .map(|i| {
            format!(
                "Passage {i:03} {}",
                "A line of prose with **emphasis**. ".repeat(4)
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    for mode in [
        ViewMode::Preview,
        ViewMode::Hybrid,
        ViewMode::Edit,
        ViewMode::Split,
    ] {
        let mut doc = document(&source);
        let mut surface = EditorSurface::default();
        let ctx = context();
        surface.bind_document(Some(&doc), bookmark(0..0));
        let target = "Passage 340";
        let at = source.find(target).unwrap();
        surface.queue_editor_selection(at..at);
        for width in [1000., 510., 940., 420., 1050.] {
            if width == 510. && mode != ViewMode::Split {
                // Resize while the previous gesture is still decaying.
                frame_at_size(
                    &mut surface,
                    &mut doc,
                    &ctx,
                    mode,
                    wheel_at(190., 26.),
                    egui::vec2(1000., 640.),
                );
            }
            let mut output = egui::FullOutput::default();
            for _ in 0..7 {
                (output, _) = frame_at_size(
                    &mut surface,
                    &mut doc,
                    &ctx,
                    mode,
                    vec![],
                    egui::vec2(width, 640.),
                );
            }
            if mode == ViewMode::Split {
                assert!(
                    visible_text_position(&output, target, width / 2.0..width).is_some(),
                    "lost split preview at {width}"
                );
            }
            let right = if mode == ViewMode::Split {
                width / 2.0
            } else {
                width
            };
            assert!(
                visible_text_position(&output, target, 0.0..right).is_some(),
                "lost {target} in {mode:?} at width {width}"
            );
        }
        assert_eq!(doc.content, source);
    }
}

#[test]
fn split_wheel_scrolls_in_both_directions_then_yields_to_the_keyboard() {
    let source = (0..200)
        .map(|i| format!("Record {i:03}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut doc = document(&source);
    let mut surface = EditorSurface::default();
    surface.bind_document(Some(&doc), bookmark(0..0));
    let ctx = context();
    for _ in 0..3 {
        frame(&mut surface, &mut doc, &ctx, ViewMode::Split, vec![]);
    }
    for (x, delta, driver) in [
        (200., -84., super::SplitScrollDriver::Editor),
        (920., -74., super::SplitScrollDriver::Preview),
    ] {
        let from = surface.split_scroll_ratio;
        let pos = egui::pos2(x, 240.);
        frame(
            &mut surface,
            &mut doc,
            &ctx,
            ViewMode::Split,
            vec![egui::Event::PointerMoved(pos)],
        );
        for _ in 0..9 {
            frame(
                &mut surface,
                &mut doc,
                &ctx,
                ViewMode::Split,
                vec![egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0., delta),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        for _ in 0..30 {
            frame(&mut surface, &mut doc, &ctx, ViewMode::Split, vec![]);
        }
        assert_eq!(surface.split_scroll_driver, driver);
        assert!(surface.split_scroll_ratio > from + 0.04);
    }
    let at = source.find("Record 183").unwrap();
    surface.queue_editor_selection(at..at);
    let mut output = egui::FullOutput::default();
    for _ in 0..7 {
        (output, _) = frame(&mut surface, &mut doc, &ctx, ViewMode::Split, vec![]);
    }
    for side in [0.0..WIDTH / 2., WIDTH / 2.0..WIDTH] {
        assert!(visible_text_position(&output, "Record 183", side).is_some());
    }
    assert_eq!(doc.content, source);
}

#[test]
fn preview_reveals_the_requested_line_of_a_code_block_taller_than_the_window() {
    let mut source = String::from("开头 🙂\n\n~~~text\n");
    for i in 0..320 {
        source.push_str(&format!("Line {i:03}\n"));
    }
    source.push_str("~~~\n\nend");
    for mode in [ViewMode::Split, ViewMode::Preview] {
        let mut doc = document(&source);
        let mut surface = EditorSurface::default();
        let ctx = context();
        surface.bind_document(Some(&doc), bookmark(0..0));
        for target in ["Line 230", "Line 012", "Line 319"] {
            let at = source[..source.find(target).unwrap()].chars().count();
            surface.queue_editor_selection(at..at);
            let mut output = egui::FullOutput::default();
            for _ in 0..5 {
                (output, _) = frame(&mut surface, &mut doc, &ctx, mode, vec![]);
            }
            let start = if mode == ViewMode::Split {
                WIDTH / 2.0
            } else {
                0.0
            };
            assert!(
                visible_text_position(&output, target, start..WIDTH).is_some(),
                "lost {target} in {mode:?}"
            );
            assert!(
                surface.pending_editor_cursor.is_none() && surface.split_preview_cursor.is_none()
            );
        }
    }
}

fn wheel_at(x: f32, dy: f32) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(egui::pos2(x, 240.)),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., dy),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

#[test]
fn navigation_supersedes_wheel_inertia_until_the_next_gesture() {
    let source = (0..360)
        .map(|i| format!("Passage {i:03} {}", "A line of **text**. ".repeat(5)))
        .collect::<Vec<_>>()
        .join("\n\n");
    for (mode, x) in [
        (ViewMode::Split, 220.),
        (ViewMode::Split, 950.),
        (ViewMode::Edit, 220.),
        (ViewMode::Preview, 220.),
        (ViewMode::Hybrid, 220.),
    ] {
        let ctx = context();
        let mut doc = document(&source);
        let mut surface = EditorSurface::default();
        surface.bind_document(Some(&doc), bookmark(0..0));
        for _ in 0..4 {
            frame(&mut surface, &mut doc, &ctx, mode, vec![]);
        }
        frame(&mut surface, &mut doc, &ctx, mode, wheel_at(x, -2100.));
        let at = source.find("Passage 240").unwrap();
        surface.queue_editor_selection(at..at);
        for w in [WIDTH, 710., WIDTH] {
            let mut output = egui::FullOutput::default();
            // Allow the jump and one correction for newly measured neighbors.
            for _ in 0..3 {
                (output, _) = frame_at_size(
                    &mut surface,
                    &mut doc,
                    &ctx,
                    mode,
                    vec![],
                    egui::vec2(w, 800.),
                );
            }
            let right = if mode == ViewMode::Split { w * 0.5 } else { w };
            assert!(
                visible_text_position(&output, "Passage 240", 0.0..right).is_some(),
                "{mode:?} lost target at {w} after scroll at {x}"
            );
            if mode == ViewMode::Split {
                assert!(
                    visible_text_position(&output, "Passage 240", right..w).is_some(),
                    "preview lost target at {w} after scroll at {x}"
                );
                assert_eq!(surface.split_scroll_driver, super::SplitScrollDriver::Caret);
            }
        }
        if mode == ViewMode::Split {
            frame(&mut surface, &mut doc, &ctx, mode, wheel_at(x, -64.));
            let expected = if x < WIDTH / 2. {
                super::SplitScrollDriver::Editor
            } else {
                super::SplitScrollDriver::Preview
            };
            assert_eq!(surface.split_scroll_driver, expected);
        }
    }
}
