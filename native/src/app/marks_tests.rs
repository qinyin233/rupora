use super::panel_input::*;
use super::*;

fn with_find(root: &Path, ctx: &Context, mode: ViewMode, source: &str, query: &str) -> RuporaApp {
    let mut app = isolated_app(root);
    app.state.show_sidebar = false;
    app.new_document();
    app.insert_text(source, EditKind::Other);
    app.state.view_mode = mode;
    app.queue_editor_selection(0..0);
    for _ in 0..3 {
        shortcut_editor_frame(&mut app, ctx, vec![]);
    }
    app.execute(AppCommand::Find);
    app.find_query = query.into();
    settled(&mut app, ctx);
    app
}

fn settled(app: &mut RuporaApp, ctx: &Context) -> egui::FullOutput {
    for _ in 0..4 {
        shortcut_editor_frame(app, ctx, vec![]);
    }
    shortcut_editor_frame(app, ctx, vec![])
}

pub(super) fn highlights(output: &egui::FullOutput, fill: egui::Color32) -> Vec<egui::Rect> {
    let mut rects = Vec::new();
    for item in &output.shapes {
        if let egui::Shape::Vec(shapes) = &item.shape {
            for shape in shapes {
                if let egui::Shape::Rect(r) = shape
                    && r.fill == fill
                {
                    let rect = r.rect.intersect(item.clip_rect);
                    if rect.is_positive() {
                        rects.push(rect);
                    }
                }
            }
        }
    }
    rects
}

fn marks(output: &egui::FullOutput) -> Vec<egui::Rect> {
    highlights(output, app_palette(false).match_fill)
}

#[test]
fn inactive_selection_and_marks_cover_the_complete_aligned_cell() {
    let source = "| 岸边 | 浅滩 | 河口 |\n| :--- | :---: | ---: |\n| 白鹭 | 白鹭 | 白鹭 |";
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let mut app = with_find(dir.path(), &ctx, ViewMode::Hybrid, source, "白鹭");
    for i in 1..=3 {
        app.find_match(true);
        let output = settled(&mut app, &ctx);
        let spans = marks(&output);
        let query = ctx.read_response(FindField::Query.id()).unwrap().rect;
        let mut bounds = vec![];
        let fill = ctx
            .global_style()
            .visuals
            .selection
            .stroke
            .color
            .gamma_multiply(0.25);
        let selected = highlights(&output, fill);
        for item in &output.shapes {
            if let egui::Shape::Text(text) = &item.shape
                && text.galley.job.text == "白鹭"
                && !query.contains(text.pos)
            {
                bounds.push(text.galley.rect.translate(text.pos.to_vec2()));
            }
        }
        assert_eq!(bounds.len(), 3);
        bounds.sort_by(|a, b| a.left().total_cmp(&b.left()));
        let covers = |r: &egui::Rect, t: &egui::Rect| r.expand(1.).contains_rect(*t);
        assert_eq!(spans.len(), 3);
        for t in &bounds {
            assert!(
                spans.iter().any(|r| covers(r, t)),
                "column {i} missing {t:?} in {spans:?}"
            );
        }
        assert!(
            selected.iter().any(|r| covers(r, &bounds[i - 1])),
            "column {i} selection {selected:?} text {bounds:?}"
        );
        assert_eq!(app.session[0].content, source);
    }
}

#[test]
fn visible_marks_follow_case_replacement_undo_and_close_in_every_view() {
    let source = "🙂 **Bird** and BIRD.\n\n[bird](bird.md) and the last bird.";
    for mode in [
        ViewMode::Edit,
        ViewMode::Hybrid,
        ViewMode::Preview,
        ViewMode::Split,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let mut app = with_find(dir.path(), &ctx, mode, source, "bird");
        let shown = |app: &mut RuporaApp| marks(&settled(app, &ctx)).len();
        let expected = match mode {
            ViewMode::Edit => 5,
            ViewMode::Split => 9,
            _ => 4,
        };
        assert_eq!(shown(&mut app), expected, "{mode:?}");
        app.find_match_case = true;
        assert_eq!(
            shown(&mut app),
            match mode {
                ViewMode::Edit => 3,
                ViewMode::Split => 5,
                _ => 2,
            },
            "{mode:?}"
        );
        app.find_match_case = false;
        app.replace_query = "Egret".into();
        app.replace_all_matches();
        assert_eq!(shown(&mut app), 0);
        app.undo_active();
        assert_eq!(app.session[0].content, source);
        assert_eq!(shown(&mut app), expected, "{mode:?}");
        app.close_find();
        assert_eq!(shown(&mut app), 0);
    }
}

#[test]
fn match_ordinal_wraps_and_reveals_the_source_after_emoji() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let mut app = with_find(
        dir.path(),
        &ctx,
        ViewMode::Edit,
        "甲🙂雨中\n\n甲🙂雨中",
        "🙂雨",
    );
    let token = app.session[0].snapshot_token();
    for (forward, want, selected) in [
        (false, "2 / 2", 7..9),
        (true, "1 / 2", 1..3),
        (true, "2 / 2", 7..9),
    ] {
        app.find_match(forward);
        let output = settled(&mut app, &ctx);
        assert_eq!(app.active_selection(0), selected);
        let label = format!("匹配结果：{want}");
        assert!(
            output
                .platform_output
                .accesskit_update
                .unwrap()
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some(label.as_str()))
        );
        assert_eq!(app.session[0].snapshot_token(), token);
        assert_eq!(ctx.memory(|m| m.focused()), Some(FindField::Query.id()));
    }
}

#[test]
fn changing_find_viewport_keeps_the_chosen_match_in_sight() {
    let source = format!(
        "{}一只白鹭经过。\n\n{}",
        "面向湖面，等待日出。\n\n".repeat(64),
        "返程的脚步。\n\n".repeat(8)
    );
    for mode in [
        ViewMode::Hybrid,
        ViewMode::Edit,
        ViewMode::Split,
        ViewMode::Preview,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let mut app = with_find(dir.path(), &ctx, mode, &source, "白鹭");
        shortcut_editor_frame(&mut app, &ctx, vec![pressed(Key::Enter)]);
        let expected = if mode == ViewMode::Split { 2 } else { 1 };
        assert_eq!(
            marks(&settled(&mut app, &ctx)).len(),
            expected,
            "{mode:?} initial"
        );
        let selection = app.active_selection(0);
        let token = app.session[0].snapshot_token();
        ctx.set_zoom_factor(1.7);
        let size = egui::vec2(590., 350.);
        for expanded in [false, true] {
            if expanded {
                app.open_find(FindField::Replacement);
            }
            for _ in 0..6 {
                editor_frame_at_size(&mut app, &ctx, vec![], size);
            }
            let output = editor_frame_at_size(&mut app, &ctx, vec![], size);
            let field = if expanded {
                FindField::Replacement
            } else {
                FindField::Query
            };
            assert!(ctx.memory(|m| m.has_focus(field.id())));
            assert_eq!(app.session[0].snapshot_token(), token);
            assert_eq!(app.active_selection(0), selection, "{mode:?}");
            assert_eq!(
                marks(&output).len(),
                expected,
                "{mode:?} expanded={expanded}"
            );
        }
    }
}

#[test]
fn scrolling_away_from_a_match_stops_resize_following_until_the_next_jump() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let source = format!("白鹭在湖边。\n\n{}", "微风拂过芦苇。\n\n".repeat(100));
    let mut app = with_find(dir.path(), &ctx, ViewMode::Edit, &source, "白鹭");
    shortcut_editor_frame(&mut app, &ctx, vec![pressed(Key::Enter)]);
    let current = settled(&mut app, &ctx);
    let point = marks(&current)[0].center();
    let mut wheel = wheel_event();
    if let egui::Event::MouseWheel { delta, .. } = &mut wheel {
        delta.y = -500.;
    }
    shortcut_editor_frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(point), wheel],
    );
    assert!(marks(&settled(&mut app, &ctx)).is_empty());
    let size = egui::vec2(700., 480.);
    for _ in 0..8 {
        editor_frame_at_size(&mut app, &ctx, vec![], size);
    }
    assert!(marks(&editor_frame_at_size(&mut app, &ctx, vec![], size)).is_empty());
    assert!(ctx.memory(|m| m.has_focus(FindField::Query.id())));
    editor_frame_at_size(&mut app, &ctx, vec![pressed(Key::Enter)], size);
    for _ in 0..5 {
        editor_frame_at_size(&mut app, &ctx, vec![], size);
    }
    assert_eq!(
        marks(&editor_frame_at_size(&mut app, &ctx, vec![], size)).len(),
        1
    );
}

#[test]
fn hovering_plain_writing_text_leaves_the_following_lines_readable() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    ctx.global_style_mut(|s| s.interaction.tooltip_delay = 0.);
    let mut app = with_find(
        dir.path(),
        &ctx,
        ViewMode::Hybrid,
        "# 湖面\n\n清晨的芦苇\n\n白鹭在远处。",
        "",
    );
    let point = at(&settled(&mut app, &ctx), "清晨的芦苇", 2);
    shortcut_editor_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(point)]);
    let frame = settled(&mut app, &ctx);
    assert!(!shown_text(&frame).contains("点击编辑第"));
    assert_eq!(frame.platform_output.cursor_icon, egui::CursorIcon::Text);
    assert!(ctx.memory(|m| m.has_focus(FindField::Query.id())));
}

#[test]
fn only_hovering_link_text_suggests_opening_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    ctx.global_style_mut(|s| s.interaction.tooltip_delay = 0.);
    let mut app = with_find(
        dir.path(),
        &ctx,
        ViewMode::Hybrid,
        "# 湖面\n\n访问[调查记录](bird.md)的附件",
        "",
    );
    for (character, is_link) in [(1, false), (3, true), (7, false)] {
        let point = at(&settled(&mut app, &ctx), "访问调查记录的附件", character);
        shortcut_editor_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(point)]);
        // Let the pointer velocity settle before checking the tooltip.
        for _ in 0..10 {
            shortcut_editor_frame(&mut app, &ctx, vec![]);
        }
        let frame = settled(&mut app, &ctx);
        assert_eq!(
            shown_text(&frame).contains("点击打开链接"),
            is_link,
            "character {character}"
        );
        assert_eq!(
            frame.platform_output.cursor_icon,
            if is_link {
                egui::CursorIcon::PointingHand
            } else {
                egui::CursorIcon::Text
            }
        );
    }
}

#[test]
fn reading_jumps_keep_visible_content_and_reveal_only_hidden_syntax() {
    for source in [
        "# 在北岸\n\n**白鹭**",
        "清晨 [白鹭](bird.md)。",
        "| 岸边 | 浅滩 |\n| :--- | :---: |\n| 野鸭 | 白鹭 |",
        "## 鸟类\n\n```rust\nlet name = \"白鹭\";\n```",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let mut app = with_find(dir.path(), &ctx, ViewMode::Preview, source, "白鹭");
        shortcut_editor_frame(&mut app, &ctx, vec![pressed(Key::Enter)]);
        let output = settled(&mut app, &ctx);
        assert_eq!(app.state.view_mode, ViewMode::Preview, "{source}");
        let at = source[..source.find("白鹭").unwrap()].chars().count();
        assert_eq!(app.active_selection(0), at..at + 2);
        assert_eq!(marks(&output).len(), 1, "{source}");
        assert_eq!(ctx.memory(|m| m.focused()), Some(FindField::Query.id()));
    }
}

#[test]
fn jumping_to_a_link_destination_selects_the_exact_source_and_keeps_find_focused() {
    let source = "🙂 [记录](bird.md) and bird";
    let at = source[..source.find("bird").unwrap()].chars().count();
    for mode in [ViewMode::Preview, ViewMode::Hybrid, ViewMode::Split] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let mut app = with_find(dir.path(), &ctx, mode, source, "bird");
        shortcut_editor_frame(&mut app, &ctx, vec![pressed(Key::Enter)]);
        let output = settled(&mut app, &ctx);
        assert_eq!(app.active_selection(0), at..at + 4, "{mode:?}");
        assert_eq!(
            marks(&output).len(),
            if mode == ViewMode::Split { 3 } else { 2 },
            "{mode:?}"
        );
        if mode != ViewMode::Hybrid {
            assert_eq!(
                app.state.view_mode,
                if mode == ViewMode::Split {
                    mode
                } else {
                    ViewMode::Edit
                }
            );
        }
        assert_eq!(ctx.memory(|m| m.focused()), Some(FindField::Query.id()));
        app.replace_query = "egret".into();
        app.replace_current();
        settled(&mut app, &ctx);
        assert_eq!(app.session[0].content, "🙂 [记录](egret.md) and bird");
        app.undo_active();
        settled(&mut app, &ctx);
        assert_eq!(app.session[0].content, source);
    }
}

#[test]
fn oversized_find_keeps_the_same_matches_as_replace_all_and_undo() {
    use crate::editing::find::MAX_LIVE_QUERY;

    let root = tempfile::tempdir().unwrap();
    for (unit, query, case) in [("A", "A", true), ("甲🙂A", "甲🙂a", false)] {
        for extra in [0, 1] {
            let n = MAX_LIVE_QUERY / unit.len() + extra;
            let piece = unit.repeat(n);
            let width = piece.chars().count();
            let source = format!("中🙂{piece}{piece}{unit}。");
            let mut app = isolated_app(root.path());
            app.new_document();
            app.state.view_mode = ViewMode::Edit;
            app.insert_text(&source, EditKind::Other);
            app.execute(AppCommand::Find);
            app.find_query = query.repeat(n);
            app.find_match_case = case;
            let inside = 2 + unit.chars().count();
            app.queue_editor_selection(inside..inside);
            app.find_match(true);
            let first = 2..2 + width;
            let second = first.end..first.end + width;
            assert_eq!(app.active_selection(0), second);
            app.find_match(true);
            assert_eq!(app.active_selection(0), first);
            app.find_match(false);
            assert_eq!(app.active_selection(0), second);
            assert_eq!(
                app.find_index.current(app.session[0].snapshot_token()),
                extra == 0
            );

            app.replace_query = "好".into();
            app.replace_current();
            assert_eq!(app.session[0].content, format!("中🙂{piece}好{unit}。"));
            app.undo_active();
            assert_eq!(app.session[0].content, source);
            assert_eq!(app.active_selection(0), second);
            app.replace_all_matches();
            assert_eq!(app.session[0].content, format!("中🙂好好{unit}。"));
            app.undo_active();
            assert_eq!(app.session[0].content, source);
        }
    }
}

#[test]
fn paged_source_reveals_a_distant_hit_and_drops_stale_jumps() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    install_fonts(&ctx);
    apply_theme(&ctx, false);
    let prefix = "清晨，芦苇荡里升起了雾。🙂 岸边的野鸭拍动翅膀。\n\n".repeat(5300);
    let source = format!("{prefix}出发前看到了白鹭，还有一只白鹭。");
    let mut app = with_find(dir.path(), &ctx, ViewMode::Edit, &source, "");
    let start = source[..source.find("白鹭").unwrap()].chars().count();
    let reset = |app: &mut RuporaApp| {
        app.find_index = Default::default();
        app.find_query = "白鹭".into();
        app.find_match(true);
        assert!(app.pending_find.is_some());
    };
    reset(&mut app);
    app.find_query = "河口".into();
    settled(&mut app, &ctx);
    assert!(app.pending_find.is_none());
    assert_eq!(app.active_selection(0), 0..0);
    reset(&mut app);
    app.queue_editor_selection(8..8);
    settled(&mut app, &ctx);
    assert_eq!(app.active_selection(0), 8..8);
    reset(&mut app);
    app.new_document();
    app.insert_text("白鹭", EditKind::Typing);
    settled(&mut app, &ctx);
    assert_eq!(app.active_selection(1), 2..2);
    app.activate_document(0);
    app.open_find(FindField::Query);
    settled(&mut app, &ctx);
    reset(&mut app);
    let output = settled(&mut app, &ctx);
    assert!(app.pending_find.is_none());
    assert_eq!(app.active_selection(0), start..start + 2);
    assert_eq!(marks(&output).len(), 2);
    assert_eq!(app.session[0].content, source);
    assert_eq!(ctx.memory(|m| m.focused()), Some(FindField::Query.id()));

    // F3 from the document is an input barrier even with a visible bar.
    // The next keystroke belongs at the match, not the previous caret.
    app.queue_editor_selection(0..0);
    ctx.memory_mut(|m| m.request_focus(app.editor_surface.widget_id().unwrap()));
    settled(&mut app, &ctx);
    app.find_index = Default::default();
    shortcut_editor_frame(
        &mut app,
        &ctx,
        vec![pressed(Key::F3), egui::Event::Text("夜鹭".into())],
    );
    drain_ordered_input(&mut app, &ctx);
    assert_eq!(app.session[0].content, source.replacen("白鹭", "夜鹭", 1));
    assert!(app.pending_find.is_none());
}

#[test]
fn preedit_hides_marks_for_the_composing_editor_until_the_candidate_is_committed() {
    for mode in [ViewMode::Edit, ViewMode::Hybrid] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let mut app = with_find(dir.path(), &ctx, mode, "一只白鹭", "白鹭");
        app.queue_editor_selection(2..4);
        app.refocus_editor();
        ctx.memory_mut(|m| m.request_focus(app.editor_surface.widget_id().unwrap()));
        settled(&mut app, &ctx);
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                text: "bai".into(),
                active_range_chars: Some(0..3),
            })],
        );
        assert!(app.editor_surface.composing(), "{mode:?}");
        assert!(marks(&settled(&mut app, &ctx)).is_empty(), "{mode:?}");
        assert_eq!(app.session[0].content, "一只白鹭");
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![egui::Event::Ime(egui::ImeEvent::Commit(
                "大白鹭和一只白鹭".into(),
            ))],
        );
        assert_eq!(marks(&settled(&mut app, &ctx)).len(), 2, "{mode:?}");
        assert_eq!(app.session[0].content, "一只大白鹭和一只白鹭");
        app.undo_active();
        assert_eq!(marks(&settled(&mut app, &ctx)).len(), 1);
        assert_eq!(app.session[0].content, "一只白鹭");
    }
}

#[test]
fn wrapped_hit_is_painted_on_each_visible_row_without_reflowing_the_document() {
    let query = "沿着石桥向东，穿过芦苇荡。".repeat(6);
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Preview] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let mut app = with_find(dir.path(), &ctx, mode, &query, &query);
        for dark in [false, true] {
            apply_theme(&ctx, dark);
            app.state.dark = dark;
            let frame = |app: &mut RuporaApp| {
                editor_frame_at_size(app, &ctx, vec![], egui::vec2(820., 560.))
            };
            for _ in 0..3 {
                frame(&mut app);
            }
            let output = frame(&mut app);
            let spans = highlights(&output, app_palette(dark).match_fill);
            assert!(spans.len() >= 2, "{mode:?} {spans:?}");
            assert!(
                spans
                    .windows(2)
                    .all(|pair| pair[0].bottom() <= pair[1].top() + 1.0)
            );
            let body = output
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    egui::Shape::Text(text)
                        if text.galley.job.text == query && text.galley.rows.len() > 1 =>
                    {
                        Some(text)
                    }
                    _ => None,
                })
                .unwrap();
            assert_eq!(spans.len(), body.galley.rows.len(), "{mode:?}");
            for (span, row) in spans.iter().zip(&body.galley.rows) {
                let rect = row.rect().translate(body.pos.to_vec2());
                assert!(
                    span.expand(1.).contains_rect(rect),
                    "{mode:?} {span:?} {rect:?}"
                );
            }
            assert_eq!(app.session[0].content, query);
        }
    }
}

#[test]
fn bulk_replace_keeps_the_selected_span_and_moving_end_across_history() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        for reversed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let ctx = context();
            let mut app = isolated_app(dir.path());
            app.new_document();
            app.state.view_mode = mode;
            app.insert_text("A**中文**🙂B", EditKind::Other);
            let cursor = |end| {
                let (anchor, head) = if reversed { (end, 3) } else { (3, end) };
                CCursorRange::two(CCursor::new(anchor), CCursor::new(head))
            };
            app.editor_surface.select_cursor(cursor(5));
            send(&mut app, &ctx, vec![]);
            app.find_query = "中".into();
            app.replace_query = "新56".into();
            app.open_find(FindField::Replacement);
            send(&mut app, &ctx, vec![]);
            let tree = send(&mut app, &ctx, vec![]);
            let click = target(&tree, "全部替换", egui::accesskit::Action::Click);
            send(&mut app, &ctx, vec![click]);
            let tree = send(&mut app, &ctx, vec![]);
            assert_eq!(
                tree.focus,
                node(&tree, "替换为"),
                "{mode:?} reversed={reversed}"
            );
            send(&mut app, &ctx, vec![pressed(Key::Escape)]);
            let check = |app: &RuporaApp, end| {
                let actual = app.editor_surface.cursor().unwrap();
                assert_eq!(
                    (actual.secondary.index, actual.primary.index),
                    (cursor(end).secondary.index, cursor(end).primary.index),
                    "{mode:?} reversed={reversed}"
                );
            };
            assert_eq!(app.session[0].content, "A**新56文**🙂B");
            check(&app, 7);
            send(&mut app, &ctx, vec![command_key(Key::Z)]);
            assert_eq!(app.session[0].content, "A**中文**🙂B");
            check(&app, 5);
            app.redo_active();
            send(&mut app, &ctx, vec![]);
            check(&app, 7);
            send(&mut app, &ctx, vec![egui::Event::Text("雨".into())]);
            assert_eq!(app.session[0].content, "A**雨**🙂B");
        }
    }
}

#[test]
fn bulk_replace_maps_carets_and_partial_matches_without_selecting_unrelated_text() {
    // Replacing both case-insensitive matches shrinks their width from
    // two characters to one, while increasing the UTF-8 byte count.
    for (range, expected) in [
        (0..0, 0..0),
        (1..1, 1..1),
        (2..2, 2..2),
        (3..3, 2..2),
        (3..4, 2..3),
        (1..3, 1..2),
        (2..5, 1..4),
        (4..6, 3..4),
        (6..7, 4..5),
        (7..7, 5..5),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        app.new_document();
        app.insert_text("甲aA🙂AA尾", EditKind::Other);
        app.queue_editor_selection(range.clone());
        app.find_match_case = false;
        app.find_query = "aa".into();
        app.replace_query = "猫".into();
        app.replace_all_matches();
        assert_eq!(app.session[0].content, "甲猫🙂猫尾");
        assert_eq!(app.active_selection(0), expected, "before {range:?}");
        app.undo_active();
        assert_eq!(app.active_selection(0), range);
        app.redo_active();
        assert_eq!(app.active_selection(0), expected);
    }
}
