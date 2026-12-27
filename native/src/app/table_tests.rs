//! Table layout must keep interactive positions anchored in the original Markdown.
use super::panel_input::{at, mouse};
use super::*;
use egui::Modifiers;

fn document(app: &mut RuporaApp, source: &str, mode: ViewMode) -> Context {
    app.new_document();
    app.session[0].content = source.to_owned();
    app.session[0].update_after_edit();
    app.state.view_mode = mode;
    app.editor_surface.clear_selection();
    app.editor_surface.invalidate_content();
    let ctx = Context::default();
    install_fonts(&ctx);
    apply_theme(&ctx, false);
    ctx
}

#[test]
fn click_into_a_styled_cell_edits_the_correct_unicode_character_and_undo_restores_the_table() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let source = "前言🙂\n\n| 名称 | 数据 |\n| --- | ---: |\n| 甲\\|乙 | **白鹭🙂** |\n\n后文";
    let ctx = document(&mut app, source, ViewMode::Hybrid);
    let output = hybrid_test_frame(&mut app, &ctx, vec![], Modifiers::NONE);
    let point = at(&output, "白鹭🙂", 1);
    for pressed in [true, false] {
        hybrid_test_frame(&mut app, &ctx, mouse(point, pressed), Modifiers::NONE);
    }
    let cursor = source[..source.find("鹭").unwrap()].chars().count();
    assert_eq!(app.active_selection(0), cursor..cursor);
    hybrid_test_frame(&mut app, &ctx, vec![], Modifiers::NONE);
    hybrid_test_frame(
        &mut app,
        &ctx,
        vec![egui::Event::Text("色".into())],
        Modifiers::NONE,
    );
    assert_eq!(app.session[0].content, source.replace("白鹭", "白色鹭"));
    app.undo_active();
    assert_eq!(app.session[0].content, source);
}

#[test]
fn reading_clicks_follow_references_in_table_cells_without_changing_mode() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let source = "开头🙂\n\n| 位置 | 链接 |\n| --- | :---: |\n| 河边 | [详情][go] |\n\n# Details\n\n[go]: #details";
    let ctx = document(&mut app, source, ViewMode::Preview);
    let draw = |app: &mut RuporaApp, events| {
        editor_frame_at_size(app, &ctx, events, egui::vec2(960., 680.))
    };
    draw(&mut app, vec![]);
    let output = draw(&mut app, vec![]);
    let point = at(&output, "详情", 1);
    for pressed in [true, false] {
        draw(&mut app, mouse(point, pressed));
    }
    let cursor = source[..source.find("# Details").unwrap()].chars().count();
    assert_eq!(app.active_selection(0), cursor..cursor);
    assert_eq!(app.state.view_mode, ViewMode::Preview);
    assert_eq!(app.session[0].content, source);
}

#[test]
fn dragging_from_a_paragraph_into_a_cell_copies_the_original_markdown() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let source = "开头说明\n\n| 名称 | 备注 |\n| --- | --- |\n| 鸟类 | 目标字段 |\n\n尾声";
    let ctx = document(&mut app, source, ViewMode::Hybrid);
    let draw = |app: &mut RuporaApp, events| hybrid_test_frame(app, &ctx, events, Modifiers::NONE);
    let output = draw(&mut app, vec![]);
    let start = at(&output, "开头说明", 2);
    let end = at(&output, "目标字段", 2);
    draw(&mut app, mouse(start, true));
    draw(&mut app, vec![egui::Event::PointerMoved(end)]);
    draw(&mut app, mouse(end, false));
    let end = source.find("字段").unwrap();
    assert_eq!(app.active_selection(0), 2..source[..end].chars().count());
    let copied = draw(&mut app, vec![egui::Event::Copy]);
    assert!(copied.platform_output.commands.iter().any(
        |c| matches!(c,egui::OutputCommand::CopyText(text) if text==&source["开头".len()..end])
    ));
    assert_eq!(app.session[0].content, source);
}

#[test]
fn a_distant_jump_reveals_the_last_column_and_last_row_on_a_narrow_page() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let mut source = String::from("前文\n\n|a|b|c|d|e|f|g|h|i|j|k|l|\n|-|-|-|-|-|-|-|-|-|-|-|-|\n");
    source.push_str(&"|1|2|3|4|5|6|7|8|9|0|1|2|\n".repeat(300));
    source.push_str("|末|2|3|4|5|6|7|8|9|0|1|最后一格|\n\n结束");
    let ctx = document(&mut app, &source, ViewMode::Preview);
    let draw =
        |app: &mut RuporaApp| editor_frame_at_size(app, &ctx, vec![], egui::vec2(820., 560.));
    draw(&mut app);
    let cursor = source[..source.find("一格").unwrap()].chars().count();
    app.queue_editor_selection(cursor..cursor);
    for _ in 0..8 {
        draw(&mut app);
    }
    let position = at(&draw(&mut app), "最后一格", 2);
    assert!(
        position.x > 260. && position.x < 820. && position.y > 40. && position.y < 525.,
        "{position:?}"
    );
    assert_eq!(app.session[0].content, source);
}

#[test]
fn inserting_a_table_at_an_existing_newline_keeps_both_adjacent_paragraphs_outside() {
    for (left, right) in [
        ("前文", "\n后文"),
        ("前文\n", "后文"),
        ("前文\n", "\n后文"),
        ("前文\n\n", "\n\n后文"),
        ("前文", "后文"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        let original = format!("{left}{right}");
        let _ = document(&mut app, &original, ViewMode::Edit);
        let cursor = left.chars().count();
        app.queue_editor_selection(cursor..cursor);
        app.open_table_editor();
        let inserted = app.table_editor.as_ref().unwrap().table.to_markdown();
        app.apply_table_editor();
        let after = &app.session[0].content;
        let table = table::find_table(after, after.find("列 1").unwrap()).unwrap();
        assert_eq!(table.rows.len(), 2, "{after}");
        assert_eq!(after, &format!("前文\n\n{inserted}\n\n后文"));
        assert_eq!(
            app.active_selection(0).start,
            "前文\n\n".chars().count() + inserted.chars().count()
        );
        app.undo_active();
        assert_eq!(app.session[0].content, original);
        assert_eq!(app.active_selection(0), cursor..cursor);
    }
}

#[test]
fn blank_cells_distinguish_source_carets_from_tab_navigation() {
    let dir = tempfile::tempdir().unwrap();
    let prefix = "湖🙂\n\n| 一 | 二 |\n| --- | --- |\n| 甲 |";
    let source = format!("{prefix}    |\n| 乙 | 丙 |");
    let start = prefix.chars().count();
    for offset in [None, Some(0), Some(1), Some(3), Some(4)] {
        let mut app = isolated_app(dir.path());
        let ctx = document(&mut app, &source, ViewMode::Split);
        let draw = |app: &mut RuporaApp, events| {
            shortcut_editor_frame(app, &ctx, events);
            drain_ordered_input(app, &ctx);
        };
        let at = offset.map_or(start - 2, |n| start + n);
        app.queue_editor_selection(at..at);
        draw(&mut app, vec![]);
        app.execute(AppCommand::SetView(ViewMode::Hybrid));
        draw(&mut app, vec![]);
        if offset.is_none() {
            draw(&mut app, vec![key(Key::Tab, Modifiers::NONE)]);
        }
        draw(&mut app, vec![]);
        let mut expected = source.clone();
        expected.insert_str(prefix.len() + offset.unwrap_or(2), "新\\|🙂");
        draw(&mut app, vec![egui::Event::Text("新|🙂".into())]);
        assert_eq!(app.session[0].content, expected, "{offset:?}");
        app.undo_active();
        assert_eq!(app.session[0].content, source);
        app.redo_active();
        assert_eq!(app.session[0].content, expected);
    }
}

#[test]
fn retyping_a_cleared_cell_preserves_its_original_markdown_padding() {
    let dir = tempfile::tempdir().unwrap();
    for table in [
        "| 6   | 7   |\n| --- | --- |\n| 甲 | 乙 |",
        "| 甲 | 乙 |\n| --- | --- |\n| 6   | 7   |",
        "| 甲 | 乙 |\n| --- | --- |\n| 7  |    6 |",
        "| 甲 | 乙 |\n| --- | --- |\n| 7  |\t6   |\n| 8 | 9 |",
        "| 甲 | 乙 |\n| --- | --- |\n|6   | 7 |",
        "| 甲 | 乙 |\n| --- | --- |\n| 7 |   6|",
    ] {
        let source = format!("湖岸🙂\n\n{table}\n\n下文");
        let empty = source.replace('6', "");
        let mut app = isolated_app(dir.path());
        let ctx = document(&mut app, &source, ViewMode::Hybrid);
        let draw = |app: &mut RuporaApp, events| {
            shortcut_editor_frame(app, &ctx, events);
            drain_ordered_input(app, &ctx);
        };
        let at = source[..source.find('6').unwrap()].chars().count();
        app.queue_editor_selection(at + 1..at + 1);
        draw(&mut app, vec![]);
        draw(&mut app, vec![key(Key::Backspace, Modifiers::NONE)]);
        draw(&mut app, vec![]);
        assert_eq!(app.session[0].content, empty, "{table:?}");
        assert_eq!(app.active_selection(0), at..at, "{table:?}");
        // Simulate a pause between deletion and choosing the candidate.
        app.session[0].finish_typing_group();
        draw(
            &mut app,
            vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                text: "xin".into(),
                active_range_chars: Some(0..3),
            })],
        );
        assert_eq!(app.session[0].content, empty);
        draw(
            &mut app,
            vec![egui::Event::Ime(egui::ImeEvent::Commit("新".into()))],
        );
        let updated = source.replace('6', "新");
        assert_eq!(app.session[0].content, updated, "{table:?}");
        app.undo_active();
        assert_eq!(app.session[0].content, empty);
        app.redo_active();
        assert_eq!(app.session[0].content, updated);
        app.execute(AppCommand::SetView(ViewMode::Split));
        draw(&mut app, vec![]);
        draw(&mut app, vec![egui::Event::Text("9".into())]);
        assert_eq!(app.session[0].content, source.replace('6', "新9"));
    }
}

#[test]
fn row_edges_can_navigate_and_keep_paragraphs_outside_the_grid() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let source = "前言\n\n| 左 | 右 |\n| --- | --- |\n| 甲 | 乙 |\n| 丙 | 丁 |\n\n后文";
    let ctx = document(&mut app, source, ViewMode::Hybrid);
    let draw = |app: &mut RuporaApp, events| {
        shortcut_editor_frame(app, &ctx, events);
        drain_ordered_input(app, &ctx);
    };
    for (boundary, movement, original, expected) in [
        ("| 甲", Key::ArrowRight, "甲", "甲6"),
        ("\n| 丙", Key::Tab, "丙", "6丙"),
        ("\n\n后文", Key::Enter, "后文", "6后文"),
    ] {
        let at = source[..source.find(boundary).unwrap()].chars().count();
        app.queue_editor_selection(at..at);
        draw(&mut app, vec![]);
        draw(
            &mut app,
            vec![
                key(movement, Modifiers::NONE),
                egui::Event::Text("6".into()),
            ],
        );
        assert_eq!(
            app.session[0].content,
            source.replace(original, expected),
            "{boundary:?}"
        );
        app.undo_active();
        assert_eq!(app.session[0].content, source);
    }
}

#[test]
fn applying_an_untouched_table_preserves_original_whitespace_revision_and_history() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let source = "前文\n\n A | B  \n :-:|---: \n 甲 | 123\n\n后文";
    let _ = document(&mut app, source, ViewMode::Hybrid);
    let at = source[..source.find("123").unwrap()].chars().count();
    app.queue_editor_selection(at..at);
    let token = app.session[0].snapshot_token();
    app.open_table_editor();
    assert!(!app.table_editor.as_ref().unwrap().table.range.is_empty());
    app.apply_table_editor();
    assert!(app.table_editor.is_none());
    assert_eq!(app.session[0].content, source);
    assert_eq!(app.session[0].snapshot_token(), token);
    assert_eq!(app.active_selection(0), at..at);
}

#[test]
fn switching_tables_never_discards_an_unapplied_draft_or_hidden_columns() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let source = "| 名称 | 物种 |\n| - | - |\n| 开始 | 白鹭 | 笔记🙂 |\n\n正文";
    let _ = document(&mut app, source, ViewMode::Hybrid);
    let original = CCursorRange::two(CCursor::new(4), CCursor::new(2));
    app.editor_surface.select_cursor(original);
    app.open_table_editor();
    app.table_editor.as_mut().unwrap().table.headers[0] = "更新".into();
    let end = source.chars().count();
    app.queue_editor_selection(end..end);
    app.open_table_editor();
    assert_eq!(app.table_editor.as_ref().unwrap().table.headers[0], "更新");
    app.apply_table_editor();
    let result = &app.session[0].content;
    assert!(result.contains("笔记🙂"), "{result}");
    assert!(result.ends_with("\n\n正文"));
    app.undo_active();
    assert_eq!(app.session[0].content, source);
    assert_eq!(app.editor_surface.cursor(), Some(original));
}

fn dialog_frame(
    app: &mut RuporaApp,
    ctx: &Context,
    events: Vec<egui::Event>,
) -> egui::accesskit::TreeUpdate {
    editor_frame_at_size(app, ctx, events, egui::vec2(820., 560.))
        .platform_output
        .accesskit_update
        .unwrap()
}

fn focused_cell(update: &egui::accesskit::TreeUpdate) -> &str {
    let focus = &update
        .nodes
        .iter()
        .find(|(id, _)| *id == update.focus)
        .unwrap_or_else(|| {
            panic!(
                "no focus, labels: {:?}",
                update
                    .nodes
                    .iter()
                    .filter_map(|(_, node)| node.label())
                    .take(30)
                    .collect::<Vec<_>>()
            )
        })
        .1;
    let bounds = focus.bounds().unwrap_or_else(|| {
        panic!(
            "focus outside sheet: {:?} {:?}",
            focus.role(),
            focus.label()
        )
    });
    assert!(
        bounds.x0 >= 0. && bounds.y0 >= 0. && bounds.x1 <= 820. && bounds.y1 <= 560.,
        "{:?} {bounds:?}",
        focus.label()
    );
    focus.label().unwrap()
}

fn key(key: Key, modifiers: Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn table_editor_scrolls_to_the_source_cell_and_keeps_footer_controls_on_screen() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let mut source =
        String::from("前文🙂\n\n|a|b|c|d|e|f|g|h|i|j|k|l|\n|-|-|-|-|-|-|-|-|-|-|-|-|\n");
    source.push_str(&"|1|2|3|4|5|6|7|8|9|0|1|2|\n".repeat(116));
    source.push_str("|3|河\\|口|4|5|6|7|8|9|目标🙂|1|2|3|\n");
    source.push_str(&"|1|2|3|4|5|6|7|8|9|0|1|2|\n".repeat(1500));
    let ctx = document(&mut app, &source, ViewMode::Preview);
    ctx.enable_accesskit();
    let cursor = source[..source.find("标🙂").unwrap()].chars().count();
    app.queue_editor_selection(cursor..cursor);
    app.open_table_editor();
    for _ in 0..5 {
        dialog_frame(&mut app, &ctx, vec![]);
    }
    let initial = dialog_frame(&mut app, &ctx, vec![]);
    assert_eq!(focused_cell(&initial), "第 117 行，第 9 列");
    let cells = initial
        .nodes
        .iter()
        .filter(|(_, node)| node.label().is_some_and(|s| s.contains("行，第")))
        .count();
    assert!(cells < 130, "{cells} visible input fields");
    for label in ["取消", "应用到正文"] {
        let bounds = initial
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label))
            .expect("missing action")
            .1
            .bounds()
            .unwrap();
        assert!(bounds.y1 <= 560. && bounds.x1 <= 820., "{label} {bounds:?}");
    }
    for (event, expected) in [
        (key(Key::End, Modifiers::COMMAND), "第 1617 行，第 12 列"),
        (key(Key::Home, Modifiers::COMMAND), "表头，第 1 列"),
        (key(Key::Tab, Modifiers::NONE), "表头，第 2 列"),
        (key(Key::Enter, Modifiers::NONE), "第 1 行，第 2 列"),
        (key(Key::Tab, Modifiers::SHIFT), "第 1 行，第 1 列"),
        (key(Key::Enter, Modifiers::SHIFT), "表头，第 1 列"),
    ] {
        dialog_frame(&mut app, &ctx, vec![event]);
        for _ in 0..2 {
            dialog_frame(&mut app, &ctx, vec![]);
        }
        assert_eq!(
            focused_cell(&dialog_frame(&mut app, &ctx, vec![])),
            expected
        );
    }
    assert_eq!(app.session[0].content, source);
}

#[test]
fn table_navigation_keeps_text_before_tab_and_ime_confirmation_in_the_original_cell() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let source = "| 名称 | 值 |\n| --- | ---: |\n|  |  |\n|  |  |";
    let ctx = document(&mut app, source, ViewMode::Hybrid);
    ctx.enable_accesskit();
    let cursor = source[..source.find("|  |").unwrap()].chars().count() + 2;
    app.queue_editor_selection(cursor..cursor);
    app.open_table_editor();
    let draw = |app: &mut RuporaApp, events| {
        let output = dialog_frame(app, &ctx, events);
        drain_ordered_input(app, &ctx);
        output
    };
    for _ in 0..5 {
        draw(&mut app, vec![]);
    }
    assert_eq!(focused_cell(&draw(&mut app, vec![])), "第 1 行，第 1 列");
    draw(
        &mut app,
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "niao".into(),
            active_range_chars: Some(0..4),
        })],
    );
    draw(
        &mut app,
        vec![
            egui::Event::Ime(egui::ImeEvent::Commit("鸟".into())),
            key(Key::Enter, Modifiers::NONE),
        ],
    );
    assert_eq!(focused_cell(&draw(&mut app, vec![])), "第 1 行，第 1 列");
    draw(
        &mut app,
        vec![
            egui::Event::Text("类".into()),
            key(Key::Tab, Modifiers::NONE),
        ],
    );
    assert_eq!(focused_cell(&draw(&mut app, vec![])), "第 1 行，第 2 列");
    draw(
        &mut app,
        vec![
            egui::Event::Text("42".into()),
            key(Key::Enter, Modifiers::COMMAND),
        ],
    );
    assert!(app.table_editor.is_none());
    let result = table::find_table(&app.session[0].content, 0).unwrap();
    assert_eq!(result.rows[0], vec!["鸟类", "42"]);
    assert_eq!(result.rows[1], vec!["", ""]);
    app.undo_active();
    assert_eq!(app.session[0].content, source);
}

#[test]
fn an_unapplied_table_blocks_exit_even_when_the_document_is_clean() {
    use super::panel_input::target;
    use egui::accesskit::Action;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("check.md");
    let source = "| 标题 |\n| --- |\n|  |";
    fs::write(&path, source).unwrap();
    let mut app = isolated_app(dir.path());
    app.open_paths([path.clone()]);
    app.state.view_mode = ViewMode::Preview;
    let ctx = super::panel_input::context();
    let at = source.chars().count() - 2;
    app.queue_editor_selection(at..at);
    app.open_table_editor();
    for _ in 0..5 {
        dialog_frame(&mut app, &ctx, vec![]);
    }
    dialog_frame(&mut app, &ctx, vec![egui::Event::Text("未应用".into())]);
    assert!(!app.session[0].dirty);
    let close = |app: &mut RuporaApp| {
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .events
            .push(egui::ViewportEvent::Close);
        let output = shortcut_raw_frame(app, &ctx, input, true);
        assert!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&ViewportCommand::CancelClose)
        );
        assert!(!app.allow_close);
        assert_eq!(
            app.table_editor.as_ref().unwrap().table.rows[0][0],
            "未应用"
        );
        dialog_frame(app, &ctx, vec![])
    };
    let prompt = close(&mut app);
    dialog_frame(
        &mut app,
        &ctx,
        vec![target(&prompt, "继续编辑", Action::Click)],
    );
    assert!(!app.allow_close);
    dialog_frame(&mut app, &ctx, vec![]);
    let prompt = close(&mut app);
    let output = editor_frame_at_size(
        &mut app,
        &ctx,
        vec![target(&prompt, "放弃草稿后退出", Action::Click)],
        egui::vec2(820., 560.),
    );
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .contains(&ViewportCommand::Close)
    );
    assert!(app.allow_close);
    assert!(app.table_editor.is_none());
    assert_eq!(fs::read_to_string(path).unwrap(), source);
}

#[test]
fn a_stale_table_can_be_copied_and_cancelled_without_overwriting_the_document() {
    use super::panel_input::target;
    use egui::accesskit::Action;
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let source = "| 时间 | 数据 |\n|---|---|\n|  |  |";
    let ctx = document(&mut app, source, ViewMode::Preview);
    ctx.enable_accesskit();
    let at = source[..source.find("|  |").unwrap()].chars().count() + 2;
    app.queue_editor_selection(at..at);
    app.open_table_editor();
    for _ in 0..5 {
        dialog_frame(&mut app, &ctx, vec![]);
    }
    dialog_frame(&mut app, &ctx, vec![egui::Event::Text("甲|乙".into())]);
    app.session[0].edit(EditKind::Typing, None, |text| {
        text.push_str("\n\n另一项修改");
        None
    });
    let tree = dialog_frame(&mut app, &ctx, vec![]);
    let apply = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("应用到正文"))
        .unwrap();
    assert!(apply.1.is_disabled());
    let output = editor_frame_at_size(
        &mut app,
        &ctx,
        vec![target(&tree, "复制 Markdown", Action::Click)],
        egui::vec2(820., 560.),
    );
    assert!(
        output
            .platform_output
            .commands
            .iter()
            .any(|c| matches!(c,egui::OutputCommand::CopyText(text) if text.contains("甲\\|乙")))
    );
    dialog_frame(&mut app, &ctx, vec![target(&tree, "取消", Action::Click)]);
    let prompt = dialog_frame(&mut app, &ctx, vec![]);
    assert!(app.table_editor.is_some());
    dialog_frame(
        &mut app,
        &ctx,
        vec![target(&prompt, "放弃草稿", Action::Click)],
    );
    assert!(app.table_editor.is_none());
    assert!(!app.allow_close);
    assert_eq!(app.session[0].content, format!("{source}\n\n另一项修改"));
}

#[test]
fn double_clicking_a_preview_cell_opens_the_corresponding_draft_without_switching_views() {
    for mode in [ViewMode::Preview, ViewMode::Split] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        let source = "前文🙂\n\n| 名称 | 说明 |\n| --- | ---: |\n| 甲\\|乙 | 内容 |\n| 已知 | 目标单元格 |\n\n后文";
        let ctx = document(&mut app, source, mode);
        ctx.enable_accesskit();
        let draw = |app: &mut RuporaApp, events| {
            editor_frame_at_size(app, &ctx, events, egui::vec2(1200., 720.))
        };
        for _ in 0..4 {
            draw(&mut app, vec![]);
        }
        let position = at(&draw(&mut app, vec![]), "目标单元格", 2);
        for pressed in [true, false, true, false] {
            draw(&mut app, mouse(position, pressed));
        }
        assert!(app.table_editor.is_some(), "{mode:?}");
        assert_eq!(app.state.view_mode, mode);
        assert_eq!(
            app.table_editor.as_ref().unwrap().table.rows[1][1],
            "目标单元格"
        );
        for _ in 0..5 {
            draw(&mut app, vec![]);
        }
        let output = draw(&mut app, vec![]);
        let tree = output.platform_output.accesskit_update.unwrap();
        assert_eq!(
            tree.nodes
                .iter()
                .find(|(id, _)| *id == tree.focus)
                .unwrap()
                .1
                .label(),
            Some("第 2 行，第 2 列")
        );
        assert_eq!(app.session[0].content, source);
    }
}

#[test]
fn clicking_padding_in_a_link_cell_does_not_open_the_link() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let source = "| 地点 | 数量 |\n| --- | ---: |\n| [链接](#jump) | 1 |\n\n# Jump";
    let ctx = document(&mut app, source, ViewMode::Preview);
    let draw = |app: &mut RuporaApp, events| {
        editor_frame_at_size(app, &ctx, events, egui::vec2(1200., 720.))
    };
    draw(&mut app, vec![]);
    let position = at(&draw(&mut app, vec![]), "链接", 2) + egui::vec2(60., 0.);
    for pressed in [true, false] {
        draw(&mut app, mouse(position, pressed));
    }
    assert!(
        app.active_selection(0).start < source[..source.find("# Jump").unwrap()].chars().count()
    );
    assert_eq!(app.state.view_mode, ViewMode::Preview);
}

#[test]
fn structural_table_carets_keep_ime_and_literal_pipes_inside_the_visible_row() {
    for (row, expected, suffix) in [
        ("| 湖 | 尾 |", "| 湖 | 尾中\\| |", "\n| 旁 | 行 |"),
        ("| 湖 | **尾🙂** |", "| 湖 | **尾🙂中\\|** |", ""),
        ("| 湖 | 尾 |   ", "| 湖 | 尾中\\| |   ", ""),
        ("| 湖 ||", "| 湖 |中\\||", "\n| 旁 | 行 |"),
        ("| 湖 |  |", "| 湖 | 中\\| |", ""),
    ] {
        let prefix = "前文🙂\n\n| 左 | 右 |\n| --- | --- |\n";
        let source = format!("{prefix}{row}{suffix}");
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        let ctx = document(&mut app, &source, ViewMode::Hybrid);
        let draw = |app: &mut RuporaApp, events| {
            shortcut_editor_frame(app, &ctx, events);
            drain_ordered_input(app, &ctx);
        };
        let at = prefix.chars().count() + row.chars().count();
        app.queue_editor_selection(at..at);
        draw(&mut app, vec![]);
        draw(
            &mut app,
            vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                text: "zhong".into(),
                active_range_chars: Some(0..5),
            })],
        );
        assert_eq!(app.session[0].content, source);
        draw(
            &mut app,
            vec![
                egui::Event::Ime(egui::ImeEvent::Commit("中".into())),
                egui::Event::Text("|".into()),
            ],
        );
        assert_eq!(
            app.session[0].content,
            format!("{prefix}{expected}{suffix}"),
            "{row:?}"
        );
    }
}

#[test]
fn newly_inserted_table_accepts_typing_in_the_last_visible_cell_after_switch_and_redo() {
    for redo in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        let source = "湖岸🙂\n";
        let ctx = document(&mut app, source, ViewMode::Split);
        let draw = |app: &mut RuporaApp, events| {
            shortcut_editor_frame(app, &ctx, events);
            drain_ordered_input(app, &ctx);
        };
        let end = source.chars().count();
        app.queue_editor_selection(end..end);
        draw(&mut app, vec![]);
        app.open_table_editor();
        app.table_editor.as_mut().unwrap().table.rows[0][0] = "中".into();
        app.apply_table_editor();
        let inserted = app.session[0].content.clone();
        assert_eq!(app.active_selection(0).end, inserted.chars().count());
        app.execute(AppCommand::SetView(ViewMode::Hybrid));
        draw(&mut app, vec![]);
        if redo {
            app.undo_active();
            draw(&mut app, vec![]);
            assert_eq!(app.session[0].content, source);
            app.redo_active();
            draw(&mut app, vec![]);
        }
        draw(&mut app, vec![egui::Event::Text("5".into())]);
        let result = &app.session[0].content;
        let table = table::find_table(result, result.find("列 1").unwrap()).unwrap();
        assert_eq!(table.rows[1], ["", "5"], "{redo} {result:?}");
        app.undo_active();
        assert_eq!(app.session[0].content, inserted);
    }
}

#[test]
fn continuing_a_cell_replacement_in_source_stays_before_alignment_padding() {
    for mode in [ViewMode::Edit, ViewMode::Split] {
        for (value, replacement) in [("中", "6"), ("旧值", "新🙂"), ("多词组", "雨"), ("A", "B")]
        {
            let dir = tempfile::tempdir().unwrap();
            let mut app = isolated_app(dir.path());
            let prefix = "前文\n\n| 名称 | 次数 |\n| --- | --- |\n| ";
            let suffix = "   | 7   |\n|     |  5  |";
            let source = format!("{prefix}{value}{suffix}");
            let ctx = document(&mut app, &source, ViewMode::Hybrid);
            let draw = |app: &mut RuporaApp, events| {
                shortcut_editor_frame(app, &ctx, events);
                drain_ordered_input(app, &ctx);
            };
            let start = prefix.chars().count();
            app.queue_editor_selection(start..start + value.chars().count());
            draw(&mut app, vec![]);
            draw(&mut app, vec![egui::Event::Text(replacement.into())]);
            let after = format!("{prefix}{replacement}{suffix}");
            assert_eq!(app.session[0].content, after);
            app.execute(AppCommand::SetView(mode));
            draw(&mut app, vec![]);
            draw(&mut app, vec![egui::Event::Text("8".into())]);
            assert_eq!(
                app.session[0].content,
                format!("{prefix}{replacement}8{suffix}"),
                "{mode:?} {value}"
            );
        }
    }
}

#[test]
fn writing_clicks_and_end_land_after_the_visible_value_not_after_cell_padding() {
    let source = "前文\n\n| 名称 | 数量 |\n| --- | --- |\n| 鹭🙂   | 7   |\n| 下一行 | 8  |";
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let ctx = document(&mut app, source, ViewMode::Hybrid);
    let draw = |app: &mut RuporaApp, events| hybrid_test_frame(app, &ctx, events, Modifiers::NONE);
    let click = at(&draw(&mut app, vec![]), "鹭🙂", 2);
    let end = source[..source.find("   | 7").unwrap()].chars().count();
    for pressed in [true, false] {
        draw(&mut app, mouse(click, pressed));
    }
    draw(&mut app, vec![]);
    assert_eq!(app.active_selection(0), end..end);
    app.queue_editor_selection(end - 2..end - 2);
    draw(&mut app, vec![]);
    draw(&mut app, vec![key(Key::End, Modifiers::NONE)]);
    assert_eq!(app.active_selection(0), end..end);
    assert_eq!(app.session[0].content, source);
}

#[test]
fn focused_cells_keep_their_layout_and_ime_replacement_stays_in_the_selected_cell() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let source = "前言\n\n| 左侧 | 中间 | 右侧 |\n| --- | :---: | ---: |\n| 湖岸 | 白鹭🙂 | 1234 |\n\n下一段";
    let ctx = document(&mut app, source, ViewMode::Hybrid);
    let draw = |app: &mut RuporaApp, events| hybrid_test_frame(app, &ctx, events, Modifiers::NONE);
    let before = draw(&mut app, vec![]);
    for name in ["左侧", "湖岸", "中间", "右侧", "1234", "白鹭🙂"] {
        let point = at(&before, name, 1);
        draw(&mut app, mouse(point, true));
        draw(&mut app, mouse(point, false));
        let after = draw(&mut app, vec![]);
        let start = source[..source.find(name).unwrap()].chars().count() + 1;
        assert_eq!(app.active_selection(0), start..start, "{name}");
        for label in ["左侧", "湖岸", "中间", "右侧", "1234", "白鹭🙂", "下一段"] {
            let shift = at(&after, label, 1) - at(&before, label, 1);
            assert!(
                shift.length() <= 1.,
                "focus={name} shifted {label} by {shift:?}"
            );
        }
    }

    let start = source[..source.find("白鹭").unwrap()].chars().count();
    app.queue_editor_selection(start..start + 2);
    draw(&mut app, vec![]);
    draw(
        &mut app,
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "cui".into(),
            active_range_chars: Some(0..3),
        })],
    );
    draw(
        &mut app,
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "cuiniao".into(),
            active_range_chars: Some(0..7),
        })],
    );
    assert_eq!(app.session[0].content, source);
    draw(
        &mut app,
        vec![egui::Event::Ime(egui::ImeEvent::Commit("翠鸟".into()))],
    );
    assert_eq!(app.session[0].content, source.replace("白鹭", "翠鸟"));
    app.undo_active();
    assert_eq!(app.session[0].content, source);
}

#[test]
fn typing_in_a_blank_inline_cell_never_replaces_an_adjacent_value_or_pipe() {
    let dir = tempfile::tempdir().unwrap();
    for row in ["|  | 旧 |", "| 旧 |  |"] {
        let source = format!("| 第一 | 第二 |\n| --- | --- |\n{row}\n\n下一段");
        let mut app = isolated_app(dir.path());
        let ctx = document(&mut app, &source, ViewMode::Hybrid);
        let draw =
            |app: &mut RuporaApp, events| hybrid_test_frame(app, &ctx, events, Modifiers::NONE);
        let before = draw(&mut app, vec![]);
        let x = at(
            &before,
            if row.starts_with("|  |") {
                "第一"
            } else {
                "第二"
            },
            1,
        )
        .x;
        let point = egui::pos2(x, at(&before, "旧", 0).y);
        draw(&mut app, mouse(point, true));
        draw(&mut app, mouse(point, false));
        draw(&mut app, vec![]);
        draw(&mut app, vec![egui::Event::Text("新".into())]);
        let result = &app.session[0].content;
        let parsed =
            table::find_table(result, 0).unwrap_or_else(|| panic!("table was broken: {result:?}"));
        let expected = if row.starts_with("|  |") {
            vec!["新", "旧"]
        } else {
            vec!["旧", "新"]
        };
        assert_eq!(parsed.rows, vec![expected], "{result:?}");
        assert_eq!(*result, source.replace("|  |", "| 新 |"));
        app.undo_active();
        assert_eq!(app.session[0].content, source);
    }
}

#[test]
fn inline_navigation_respects_typing_order_and_preserves_the_table_at_both_edges() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let source = "前言\n\n| 名称 | 次数 |\n| --- | ---: |\n| 鸟 | 12 |\n| 蝶 | 34 |";
    let ctx = document(&mut app, source, ViewMode::Hybrid);
    let at = source[..source.find("鸟").unwrap()].chars().count() + 1;
    app.queue_editor_selection(at..at);
    let draw = |app: &mut RuporaApp, events| {
        shortcut_editor_frame(app, &ctx, events);
        drain_ordered_input(app, &ctx);
    };
    for _ in 0..3 {
        draw(&mut app, vec![]);
    }
    draw(
        &mut app,
        vec![
            egui::Event::Text("类".into()),
            key(Key::Tab, Modifiers::NONE),
            egui::Event::Text("5".into()),
            key(Key::Enter, Modifiers::NONE),
            egui::Event::Text("6".into()),
        ],
    );
    let expected = source
        .replace("鸟", "鸟类")
        .replace("12", "512")
        .replace("34", "634");
    assert_eq!(app.session[0].content, expected);
    draw(
        &mut app,
        vec![
            key(Key::Tab, Modifiers::SHIFT),
            egui::Event::Ime(egui::ImeEvent::Commit("蝴".into())),
            key(Key::Enter, Modifiers::NONE),
            egui::Event::Text("小".into()),
        ],
    );
    let expected = expected.replace("蝶", "蝴小蝶");
    assert_eq!(app.session[0].content, expected);
    draw(
        &mut app,
        vec![
            key(Key::ArrowUp, Modifiers::NONE),
            egui::Event::Text("目".into()),
        ],
    );
    let expected = expected.replace("鸟类", "鸟类目");
    assert_eq!(app.session[0].content, expected);
    let at = source[..source.find("名称").unwrap()].chars().count();
    app.queue_editor_selection(at..at);
    draw(&mut app, vec![]);
    draw(&mut app, vec![key(Key::Backspace, Modifiers::NONE)]);
    assert_eq!(app.session[0].content, expected);
    assert_eq!(app.active_selection(0), 2..2);
    let at = expected[..expected.find("634").unwrap()].chars().count();
    app.queue_editor_selection(at..at);
    draw(&mut app, vec![]);
    draw(
        &mut app,
        vec![
            key(Key::Enter, Modifiers::NONE),
            egui::Event::Text("尾声".into()),
        ],
    );
    assert_eq!(app.session[0].content, format!("{expected}\n\n尾声"));
    assert_eq!(
        table::find_table(&app.session[0].content, at)
            .unwrap()
            .rows
            .len(),
        2
    );
}

#[test]
fn inline_paste_keeps_literal_pipes_and_multiline_values_inside_one_cell() {
    use crate::wysiwyg::ProjectedTable;
    let dir = tempfile::tempdir().unwrap();
    let source = "| left | right |\n| --- | --- |\n|ab|cd|\n|wx|yz|";
    let mut errors = vec![];
    for (pos, value, expected) in [
        (1, "|", "a|b"),
        (1, "甲|乙", "a甲|乙b"),
        (1, "甲\n乙", "a甲\n乙b"),
        (2, "\\", "ab\\"),
        (1, "|\\|", "a|\\|b"),
    ] {
        let mut app = isolated_app(dir.path());
        let ctx = document(&mut app, source, ViewMode::Hybrid);
        let cursor = source.find("ab").unwrap() + pos;
        app.queue_editor_selection(cursor..cursor);
        let draw =
            |app: &mut RuporaApp, events| hybrid_test_frame(app, &ctx, events, Modifiers::NONE);
        draw(&mut app, vec![]);
        draw(&mut app, vec![egui::Event::Paste(value.into())]);
        let content = &app.session[0].content;
        let actual = ProjectedTable::parse(content, Default::default()).map(|m| {
            m.cells
                .iter()
                .map(|cell| m.text(cell).to_owned())
                .collect::<Vec<_>>()
        });
        if actual.as_deref()
            != Some(&["left", "right", expected, "cd", "wx", "yz"].map(String::from)[..])
        {
            errors.push(format!("{value:?} -> {content:?} -> {actual:?}"));
        }
        app.undo_active();
        assert_eq!(app.session[0].content, source);
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn clicking_an_omitted_gfm_cell_cannot_edit_the_row_below_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let source = "| 名称 | 备注 | 数量 |\n| --- | --- | --- |\n| 白鹭 |\n| 燕子 | 留鸟 | 3 |";
    let ctx = document(&mut app, source, ViewMode::Hybrid);
    let draw = |app: &mut RuporaApp, events| hybrid_test_frame(app, &ctx, events, Modifiers::NONE);
    let before = draw(&mut app, vec![]);
    let point = egui::pos2(at(&before, "数量", 1).x, at(&before, "白鹭", 1).y);
    draw(&mut app, mouse(point, true));
    draw(&mut app, mouse(point, false));
    draw(&mut app, vec![]);
    assert_eq!(app.session[0].content, source);
    draw(&mut app, vec![egui::Event::Text("12".into())]);
    let updated = &app.session[0].content;
    let matrix = table::find_table(updated, 0).unwrap();
    assert_eq!(
        matrix.rows,
        [["白鹭", "", "12"], ["燕子", "留鸟", "3"]],
        "{updated:?}"
    );
    app.undo_active();
    assert_eq!(app.session[0].content, source);
}
