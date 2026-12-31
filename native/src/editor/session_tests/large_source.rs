//! Exercise the production source widget through native input and paint output.
use super::*;

fn source_fixture(n: usize) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    for i in 0..n {
        let line = match i % 6 {
            0 => "prefix_123_foo**中文甲**\t ".repeat(7),
            1 => "跳转🦀 Rust and [references](notes.md) ".repeat(2),
            2 => "   \t  ".repeat(2),
            3 => "A\u{301}uäö and words spaced ".repeat(8),
            4 => "White Crane ".repeat(7),
            _ => "long_".repeat(62),
        };
        writeln!(result, "L{i:05}: {line}").unwrap();
        if i % 2 == 0 {
            result.push('\n');
        }
    }
    result
}

fn verify_source_rows(output: &egui::FullOutput, source: &str) -> usize {
    let mut found = false;
    let mut actual = 0;
    let mut checked = 0;
    for shape in &output.shapes {
        if let egui::Shape::Text(t) = &shape.shape
            && t.galley.job.text == source
        {
            found = true;
            let mut text = source.chars();
            for row in &t.galley.rows {
                let visible = shape
                    .clip_rect
                    .intersects(row.rect().translate(t.pos.to_vec2()));
                if !row.glyphs.is_empty() && row.size.x > 0. {
                    actual += 1;
                }
                if visible {
                    let expected = text.by_ref().take(row.glyphs.len()).collect::<String>();
                    let rendered = row.text();
                    assert_eq!(
                        rendered, expected,
                        "at y={} clip={:?} offset={:?}",
                        row.pos.y, shape.clip_rect, t.pos
                    );
                    if !expected.trim().is_empty() {
                        checked += 1;
                    }
                } else if !row.glyphs.is_empty() {
                    text.nth(row.glyphs.len() - 1).unwrap();
                }
                if row.ends_with_newline {
                    assert_eq!(text.next(), Some('\n'));
                }
            }
            assert_eq!(text.next(), None);
        }
    }
    assert!(found, "missing source galley");
    assert!(checked > 0, "no visible rows with content");
    actual
}

#[test]
fn sparse_layout_keeps_source_hits_and_visible_rows_after_jumps_resizes_and_scroll() {
    let source = source_fixture(1400);
    for mode in [ViewMode::Edit, ViewMode::Split] {
        let ctx = context();
        let mut doc = document(&source);
        let mut surface = EditorSurface::default();
        surface.bind_document(Some(&doc), bookmark(0..0));
        for (target, w) in [
            (1044, 920.),
            (130, 760.),
            (1387, 1280.),
            (714, 990.),
            (0, 840.),
        ] {
            let name = format!("L{target:05}:");
            let at = source[..source.find(&name).unwrap()].chars().count();
            surface.queue_editor_selection(at..at);
            for width in [w, 610., w] {
                let size = egui::vec2(width, 600.);
                let mut out = egui::FullOutput::default();
                for _ in 0..6 {
                    (out, _) = frame_at_size(&mut surface, &mut doc, &ctx, mode, vec![], size);
                }
                let x = 0.0..if mode == ViewMode::Split {
                    width * 0.5
                } else {
                    width
                };
                let point = visible_text_position(&out, &name, x)
                    .unwrap_or_else(|| panic!("no visible {name} in {mode:?} at {width}"));
                assert!(
                    verify_source_rows(&out, &source) < 1050,
                    "repainted the entire document"
                );
                assert!(point.y > 0.);
            }
            let size = egui::vec2(w, 600.);
            for delta in [-120., -462., -1370., 740., 0., 0., 0., 0., 0.] {
                let events = vec![
                    egui::Event::PointerMoved(egui::pos2(190., 320.)),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0., delta),
                        phase: egui::TouchPhase::Move,
                        modifiers: egui::Modifiers::NONE,
                    },
                ];
                let (out, _) = frame_at_size(&mut surface, &mut doc, &ctx, mode, events, size);
                verify_source_rows(&out, &source);
            }
        }
        assert!(doc.content == source);
    }
}

#[test]
fn source_coordinates_follow_the_document_even_before_relayout() {
    use crate::editing::location::Position;
    let ctx = context();
    let body = source_fixture(210);
    let mut doc = document(&format!("甲🙂\n乙\t丙\n{body}"));
    let other = document(&format!("甲\n🙂乙\t丙\n{body}"));
    assert_eq!(doc.content.len(), other.content.len());
    let mut surface = EditorSurface::default();
    surface.bind_document(Some(&doc), bookmark(0..0));
    let check = |view: &EditorSurface, d: &Document| {
        let at = 2;
        let target = Position { line: 2, column: 2 };
        assert_eq!(view.source_position_at(d, at), Position::at(&d.content, at));
        assert_eq!(
            view.resolve_source_position(d, target),
            target.resolve(&d.content)
        );
        for line in [0, 1, 2, 3, 315, usize::MAX] {
            assert_eq!(
                view.source_line_start(d, line),
                crate::editing::char_index_for_line(&d.content, line)
            );
        }
    };
    for _ in 0..2 {
        frame(&mut surface, &mut doc, &ctx, ViewMode::Edit, vec![]);
    }
    assert!(surface.source_layout.is_active() && surface.source_position.is_some());
    check(&surface, &doc);
    check(&surface, &other);

    doc.content.clone_from(&other.content);
    doc.update_after_edit();
    check(&surface, &doc);
    frame(&mut surface, &mut doc, &ctx, ViewMode::Edit, vec![]);
    check(&surface, &doc);

    let before = doc.snapshot_token();
    frame(
        &mut surface,
        &mut doc,
        &ctx,
        ViewMode::Edit,
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "ming".into(),
            active_range_chars: Some(0..4),
        })],
    );
    assert!(surface.composing());
    assert_eq!(doc.snapshot_token(), before);
    check(&surface, &doc);
    frame(
        &mut surface,
        &mut doc,
        &ctx,
        ViewMode::Edit,
        vec![egui::Event::Ime(egui::ImeEvent::Commit("明".into()))],
    );
    assert!(doc.content.starts_with("明甲\n🙂乙"));
    check(&surface, &doc);
    surface.apply_history(&mut doc, false);
    check(&surface, &doc);
    assert_eq!(doc.content, other.content);
}

#[test]
fn sparse_layout_copies_complete_selections_and_keeps_composition_out_of_history() {
    let source = source_fixture(1200);
    let ctx = context();
    let mut doc = document(&source);
    let start = source[..source.find("L00010:").unwrap()].chars().count();
    let end = source[..source.find("L00940:").unwrap()].chars().count();
    let mut surface = EditorSurface::default();
    surface.bind_document(Some(&doc), bookmark(start..end));
    let draw = |s: &mut EditorSurface, d: &mut Document, e| frame(s, d, &ctx, ViewMode::Edit, e).0;
    for _ in 0..4 {
        draw(&mut surface, &mut doc, vec![]);
    }
    let output = draw(&mut surface, &mut doc, vec![egui::Event::Copy]);
    let expected = &source[source.find("L00010:").unwrap()..source.find("L00940:").unwrap()];
    assert!(
        output
            .platform_output
            .commands
            .iter()
            .any(|command| matches!(command,egui::OutputCommand::CopyText(text) if text==expected))
    );
    draw(
        &mut surface,
        &mut doc,
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "que".into(),
            active_range_chars: Some(0..3),
        })],
    );
    assert!(doc.content == source);
    draw(
        &mut surface,
        &mut doc,
        vec![egui::Event::Ime(egui::ImeEvent::Commit("鹊🙂".into()))],
    );
    assert!(doc.content == source.replacen(expected, "鹊🙂", 1));
    assert_eq!(surface.selection(&doc), start + 2..start + 2);
    surface.apply_history(&mut doc, false);
    assert!(doc.content == source);
    assert_eq!(surface.selection(&doc), start..end);
}

#[test]
fn sparse_layout_handles_long_wrapped_lines_and_scaled_fonts() {
    let source = (0..192)
        .map(|i| format!("行{i:03} {}", "常用字a 🙂\t".repeat(128 + i)))
        .collect::<Vec<_>>()
        .join("\n");
    let ctx = context();
    let mut doc = document(&source);
    let mut surface = EditorSurface::default();
    surface.bind_document(Some(&doc), bookmark(0..0));
    for (target, scale) in [(117, 1.0), (41, 1.25), (189, 1.5), (0, 1.0)] {
        let token = format!("行{target:03}");
        let at = source[..source.find(&token).unwrap()].chars().count();
        surface.queue_editor_selection(at..at);
        ctx.set_zoom_factor(scale);
        let mut out = egui::FullOutput::default();
        for _ in 0..5 {
            (out, _) = frame(&mut surface, &mut doc, &ctx, ViewMode::Edit, vec![]);
        }
        assert!(
            visible_text_position(&out, &token, 0.0..WIDTH).is_some(),
            "lost {target} at {scale}"
        );
        assert!(
            verify_source_rows(&out, &source) < 1200,
            "painted too many rows"
        );
        assert_eq!(surface.selection(&doc), at..at);
    }
}

#[test]
fn sparse_layout_respects_the_scroll_distance_between_measured_windows() {
    let source = source_fixture(1000);
    let ctx = context();
    let start = source[..source.find("L00642:").unwrap()].chars().count();
    let mut doc = document(&source);
    let mut surface = EditorSurface::default();
    surface.bind_document(Some(&doc), bookmark(start..start));
    let size = egui::vec2(704., 570.);
    let draw = |s: &mut EditorSurface, d: &mut Document, e| {
        frame_at_size(s, d, &ctx, ViewMode::Edit, e, size).0
    };
    for _ in 0..5 {
        draw(&mut surface, &mut doc, vec![]);
    }
    let wheel = |phase, dy| egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0., dy),
        phase,
        modifiers: egui::Modifiers::NONE,
    };
    draw(
        &mut surface,
        &mut doc,
        vec![
            egui::Event::PointerMoved(egui::pos2(210., 235.)),
            wheel(egui::TouchPhase::Start, 0.),
        ],
    );
    let mut previous: Option<(CCursor, f32)> = None;
    let mut worst = 0f32;
    for step in 0..108 {
        let delta = if step < 63 { 97. } else { -103. };
        let out = draw(
            &mut surface,
            &mut doc,
            vec![wheel(egui::TouchPhase::Move, delta)],
        );
        let text = out
            .shapes
            .iter()
            .find_map(|s| {
                if let egui::Shape::Text(t) = &s.shape
                    && t.galley.job.text == source
                {
                    Some(t)
                } else {
                    None
                }
            })
            .unwrap();
        let y = |cursor| text.galley.pos_from_cursor(cursor).center().y + text.pos.y;
        if let Some((cursor, expected)) = previous {
            let drift = (y(cursor) - expected).abs();
            worst = worst.max(drift);
        }
        let c = text
            .galley
            .cursor_from_pos(egui::vec2(48., 280. - text.pos.y));
        previous = Some((c, y(c) + delta));
    }
    assert!(worst <= 1.5, "scroll jumps by {worst}");
}

#[test]
fn sparse_layout_yields_to_accesskit_and_releases_the_old_document() {
    let source = source_fixture(910);
    let ctx = context();
    let mut doc = document(&source);
    let mut surface = EditorSurface::default();
    surface.bind_document(Some(&doc), bookmark(0..0));
    let draw =
        |s: &mut EditorSurface, d: &mut Document| frame(s, d, &ctx, ViewMode::Edit, vec![]).0;
    let out = draw(&mut surface, &mut doc);
    assert!(verify_source_rows(&out, &source) < 660);
    assert!(surface.source_layout.is_active());
    surface.change_mode(ViewMode::Hybrid);
    assert!(!surface.source_layout.is_active());
    surface.change_mode(ViewMode::Edit);
    draw(&mut surface, &mut doc);
    assert!(surface.source_layout.is_active());
    let mut other = document("只留一行");
    surface.bind_document(Some(&other), bookmark(0..0));
    assert!(!surface.source_layout.is_active());
    draw(&mut surface, &mut other);
    let target = "L00718: White Crane";
    let at = source[..source.find(target).unwrap()].chars().count();
    surface.bind_document(Some(&doc), bookmark(at..at));
    let visible = |s: &mut EditorSurface, d: &mut Document| {
        let mut out = egui::FullOutput::default();
        for _ in 0..3 {
            out = draw(s, d);
        }
        let point = visible_text_position(&out, target, 0.0..WIDTH).expect("lost reading position");
        (point.y, out)
    };
    let (before, _) = visible(&mut surface, &mut doc);
    assert!(surface.source_layout.is_active());
    ctx.set_visuals(egui::Visuals::light());
    let (after, _) = visible(&mut surface, &mut doc);
    assert!((before - after).abs() <= 2.);
    ctx.enable_accesskit();
    let (accessible, out) = visible(&mut surface, &mut doc);
    assert!((before - accessible).abs() <= 2.);
    assert!(!surface.source_layout.is_active());
    let tree = out.platform_output.accesskit_update.unwrap();
    let runs = tree
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == egui::accesskit::Role::TextRun)
        .filter_map(|(_, node)| node.value())
        .collect::<String>();
    assert!(runs.contains("L00718: White Crane"));
    assert!(runs.contains("L00909: A\u{301}uäö"));
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Markdown 源码编辑区"))
    );
}

#[test]
fn sparse_layout_preserves_native_cursor_navigation_and_replacement() {
    use egui::{Key, Modifiers};
    let source = source_fixture(910);
    let start = source[..source.find("L00620:").unwrap()].chars().count() + 4;
    let make = |screen_reader| {
        let ctx = context();
        ctx.options_mut(|o| o.screen_reader = screen_reader);
        let doc = document(&source);
        let mut surface = EditorSurface::default();
        surface.bind_document(Some(&doc), bookmark(start..start));
        (ctx, doc, surface)
    };
    let (ctx, mut doc, mut surface) = make(false);
    let (native_ctx, mut native_doc, mut native) = make(true);
    let key = |key: Key, modifiers: Modifiers| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    };
    let command = Modifiers::CTRL | Modifiers::COMMAND;
    let mut actions = vec![vec![]; 3];
    for (k, m) in [
        (Key::ArrowDown, Modifiers::NONE),
        (Key::End, Modifiers::NONE),
        (Key::ArrowRight, Modifiers::SHIFT),
        (Key::ArrowUp, Modifiers::SHIFT),
        (Key::ArrowLeft, command),
        (Key::PageUp, Modifiers::NONE),
        (Key::PageDown, Modifiers::NONE),
        (Key::Home, command),
        (Key::End, command),
        (Key::ArrowUp, Modifiers::NONE),
        (Key::ArrowUp, Modifiers::SHIFT),
        (Key::Home, Modifiers::SHIFT),
    ] {
        actions.push(vec![key(k, m)]);
        actions.push(vec![]);
    }
    actions.push(vec![egui::Event::Text("寄".into())]);
    actions.push(vec![egui::Event::Paste("鹊\n来\n".into())]);
    actions.push(vec![
        key(Key::A, command),
        egui::Event::Text("新的开头".into()),
    ]);
    for (i, events) in actions.into_iter().enumerate() {
        let out = frame(&mut surface, &mut doc, &ctx, ViewMode::Edit, events.clone()).0;
        frame(
            &mut native,
            &mut native_doc,
            &native_ctx,
            ViewMode::Edit,
            events,
        );
        assert!(
            doc.content == native_doc.content,
            "content changed at step {i}"
        );
        assert_eq!(
            surface.cursor(),
            native.cursor(),
            "cursor mismatch at step {i}"
        );
        verify_source_rows(&out, &doc.content);
    }
    assert_eq!(doc.content, "新的开头");
    surface.apply_history(&mut doc, false);
    native.apply_history(&mut native_doc, false);
    assert!(doc.content == native_doc.content);
    assert_eq!(surface.cursor(), native.cursor());
}

#[test]
fn sparse_layout_pointer_hits_and_select_all_use_global_character_indices() {
    let source = source_fixture(910);
    let ctx = context();
    let mut doc = document(&source);
    let at = source[..source.find("L00616:").unwrap()].chars().count();
    let mut surface = EditorSurface::default();
    surface.bind_document(Some(&doc), bookmark(at..at));
    let draw = |s: &mut EditorSurface, d: &mut Document, e| frame(s, d, &ctx, ViewMode::Edit, e).0;
    for _ in 0..4 {
        draw(&mut surface, &mut doc, vec![]);
    }
    let out = draw(&mut surface, &mut doc, vec![]);
    let pos = visible_text_position(&out, "L00619:", 0.0..WIDTH).unwrap() + egui::vec2(1., 0.);
    let dest = source[..source.find("L00619:").unwrap()].chars().count();
    for pressed in [true, false] {
        draw(
            &mut surface,
            &mut doc,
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
    assert_eq!(surface.selection(&doc), dest..dest);
    draw(
        &mut surface,
        &mut doc,
        vec![egui::Event::Text("插入".into())],
    );
    assert!(doc.content == source.replace("L00619:", "插入L00619:"));
    let select = egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
    };
    let out = draw(&mut surface, &mut doc, vec![select, egui::Event::Copy]);
    assert!(
        out.platform_output
            .commands
            .iter()
            .any(|c| matches!(c,egui::OutputCommand::CopyText(text) if text==&doc.content))
    );
    assert_eq!(surface.selection(&doc), 0..doc.content.chars().count());
    let primitives = ctx.tessellate(out.shapes, out.pixels_per_point);
    assert!(!primitives.is_empty());
}

#[test]
fn line_numbers_track_logical_lines_and_leave_wraps_and_narrow_panes_alone() {
    let source = format!("开头\n{}\n\n末行\n", "many words 你好 ".repeat(22));
    let ctx = context();
    let mut doc = document(&source);
    let mut surface = EditorSurface::default();
    surface.bind_document(Some(&doc), bookmark(0..0));
    let draw = |s: &mut EditorSurface, d: &mut Document, width: f32, events| {
        let (out, _) = frame_at_size(s, d, &ctx, ViewMode::Edit, events, egui::vec2(width, 800.));
        out.shapes
            .iter()
            .filter_map(|shape| {
                let egui::Shape::Text(t) = &shape.shape else {
                    return None;
                };
                let number = t.galley.job.text.parse::<usize>().ok()?;
                assert!(shape.clip_rect.contains(t.pos));
                Some((number, t.pos.y))
            })
            .collect::<Vec<_>>()
    };
    let numbers = draw(&mut surface, &mut doc, 960., vec![]);
    assert_eq!(
        numbers.iter().map(|&(n, _)| n).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5]
    );
    assert!(numbers[2].1 - numbers[1].1 > (numbers[1].1 - numbers[0].1) * 2.);
    assert!(draw(&mut surface, &mut doc, 220., vec![]).is_empty());
    assert_eq!(doc.content, source);
    draw(
        &mut surface,
        &mut doc,
        960.,
        vec![egui::Event::Paste("另起一行\n".into())],
    );
    let numbers = draw(&mut surface, &mut doc, 960., vec![]);
    assert_eq!(
        numbers.iter().map(|&(n, _)| n).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5, 6]
    );
    assert_eq!(doc.content, format!("另起一行\n{source}"));
}

#[test]
fn large_paste_and_short_replacement_switch_layout_during_the_edit() {
    let ctx = context();
    let mut doc = document("原文");
    let mut surface = EditorSurface::default();
    surface.bind_document(Some(&doc), bookmark(2..2));
    let draw = |s: &mut EditorSurface, d: &mut Document, e| frame(s, d, &ctx, ViewMode::Edit, e).0;
    draw(&mut surface, &mut doc, vec![]);
    let pasted = source_fixture(940);
    let out = draw(
        &mut surface,
        &mut doc,
        vec![egui::Event::Paste(pasted.clone())],
    );
    assert!(surface.source_layout.is_active());
    assert!(doc.content == format!("原文{pasted}"));
    assert!(verify_source_rows(&out, &doc.content) < 850);
    let end = doc.content.chars().count();
    assert_eq!(surface.selection(&doc), end..end);
    for _ in 0..3 {
        draw(&mut surface, &mut doc, vec![]);
    }
    surface.queue_editor_selection(0..end);
    let out = draw(
        &mut surface,
        &mut doc,
        vec![egui::Event::Text("归来".into())],
    );
    assert!(!surface.source_layout.is_active());
    assert_eq!(doc.content, "归来");
    assert!(visible_text_position(&out, "归来", 0.0..WIDTH).is_some());
    surface.apply_history(&mut doc, false);
    assert!(doc.content == format!("原文{pasted}"));
}
