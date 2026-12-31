use super::panel_input::*;
use super::*;
use egui::accesskit::{Action, TreeUpdate};

fn send(app: &mut RuporaApp, ctx: &Context, events: Vec<egui::Event>) -> TreeUpdate {
    let output = editor_frame_at_size(app, ctx, events, egui::vec2(1120., 680.));
    drain_ordered_input(app, ctx);
    output.platform_output.accesskit_update.unwrap()
}

#[test]
fn line_jump_preserves_custom_bindings_when_both_new_defaults_are_taken() {
    let mut storage = TestAppStorage::default();
    let mut state = PersistedState::default();
    state.key_bindings.find = "Cmd+P".to_owned();
    state.key_bindings.replace = "Ctrl+G".to_owned();
    eframe::set_value(&mut storage, APP_STATE_KEY, &state);
    let mut keys = restore_persisted_state(Some(&storage)).key_bindings;
    assert_eq!(keys.find, "Cmd+P");
    assert_eq!(keys.replace, "Ctrl+G");
    assert_ne!(keys.quick_open, keys.go_to_line);
    assert_ne!(keys.go_to_line, "Ctrl+G");
    assert!(shortcuts::shortcut_error(&mut keys).is_none());
    keys.go_to_line = "Cmd+G".into();
    assert!(shortcuts::shortcut_error(&mut keys).is_some());
}

#[test]
fn line_jump_respects_text_before_and_after_the_command_in_each_editing_view() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        app.new_document();
        app.state.view_mode = mode;
        app.session[0].content = "文字\n\n甲🙂乙\n".into();
        app.session[0].update_after_edit();
        app.queue_editor_selection(0..0);
        let ctx = context();
        send(&mut app, &ctx, vec![]);
        send(
            &mut app,
            &ctx,
            vec![
                egui::Event::Text("新".into()),
                command_key(Key::G),
                egui::Event::Text("３：３".into()),
            ],
        );
        assert_eq!(app.session[0].content, "新文字\n\n甲🙂乙\n", "{mode:?}");
        assert_eq!(app.command_query, "３：３");
        assert_eq!(ctx.memory(|m| m.focused()), Some(location::query_id()));
        send(
            &mut app,
            &ctx,
            vec![pressed(Key::Enter), egui::Event::Text("中".into())],
        );
        assert_eq!(app.session[0].content, "新文字\n\n甲🙂中乙\n", "{mode:?}");
        assert!(!app.command_palette_open);
        assert_eq!(app.active_selection(0), 8..8);
    }
}

#[test]
fn paged_line_jump_previews_and_returns_to_the_exact_unicode_column() {
    for mode in [ViewMode::Edit, ViewMode::Split] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        app.new_document();
        app.state.view_mode = mode;
        app.state.show_outline = true;
        let prefix = format!(
            "# 开头\n\n{}\n## 末节\n\n",
            "河边的春天，水面倒映着天空。\n".repeat(512)
        );
        let original = format!("{prefix}甲🙂乙\n");
        let at = prefix.chars().count() + 2;
        app.session[0].content.clone_from(&original);
        app.session[0].update_after_edit();
        app.queue_editor_selection(0..0);

        // AccessKit requests the complete glyph stream. Exercise the paged
        // source path here, alongside the accessible jump cases below.
        let ctx = Context::default();
        install_fonts(&ctx);
        let draw = |app: &mut RuporaApp, events| {
            let out = editor_frame_at_size(app, &ctx, events, egui::vec2(980., 620.));
            drain_ordered_input(app, &ctx);
            out
        };
        draw(&mut app, vec![]);
        draw(&mut app, vec![command_key(Key::G)]);
        draw(&mut app, vec![egui::Event::Text("５１８：３".into())]);
        let preview = draw(&mut app, vec![]);
        assert!(shown_text(&preview).contains("第 518 行，第 3 列    甲🙂乙"));
        assert_eq!(app.active_selection(0), 0..0);
        draw(&mut app, vec![pressed(Key::Enter)]);
        assert_eq!(app.active_selection(0), at..at);
        draw(&mut app, vec![]);
        app.jump_to_line(516);
        let heading = prefix[..prefix.find("## 末节").unwrap()].chars().count();
        assert_eq!(app.active_selection(0), heading..heading);
        app.follow_history(false);
        assert_eq!(app.active_selection(0), at..at);
        draw(&mut app, vec![egui::Event::Text("新".into())]);
        assert_eq!(app.session[0].content, format!("{prefix}甲🙂新乙\n"));
        app.undo_active();
        assert_eq!(app.session[0].content, original);
        assert_eq!(app.state.view_mode, mode);
    }
}

#[test]
fn line_jump_ime_and_invalid_coordinates_preserve_the_selection_and_history() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    app.session[0].content = "春天\n\n鸟鸣".into();
    app.session[0].update_after_edit();
    app.queue_editor_selection(0..2);
    let ctx = context();
    let first = send(&mut app, &ctx, vec![]);
    let show = target(&first, "转到行", Action::Click);
    send(&mut app, &ctx, vec![show]);
    let opened = send(&mut app, &ctx, vec![]);
    node(&opened, "输入行号和列号");
    send(
        &mut app,
        &ctx,
        vec![
            egui::Event::Ime(egui::ImeEvent::Commit("３：２".into())),
            pressed(Key::Enter),
        ],
    );
    assert!(app.line_jump.is_some());
    assert_eq!(app.command_query, "３：２");
    assert_eq!(app.active_selection(0), 0..2);
    for invalid in [
        "0",
        "2:2",
        "4",
        "3:0",
        "1:2:3",
        "12.5",
        "-2",
        "184467440737095516160",
    ] {
        send(
            &mut app,
            &ctx,
            vec![
                command_key(Key::A),
                egui::Event::Text(invalid.into()),
                pressed(Key::Enter),
            ],
        );
        assert_eq!(app.command_query, invalid);
        assert!(app.line_jump.is_some());
        assert_eq!(app.active_selection(0), 0..2);
    }
    send(&mut app, &ctx, vec![pressed(Key::Escape)]);
    assert!(!app.command_palette_open);
    assert_eq!(app.session[0].content, "春天\n\n鸟鸣");
    assert_eq!(app.active_selection(0), 0..2);
    assert!(!app.session[0].can_undo());
    send(&mut app, &ctx, vec![egui::Event::Text("秋".into())]);
    assert_eq!(app.session[0].content, "秋\n\n鸟鸣");
}

#[test]
fn line_jump_explains_the_only_available_line_or_column() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    for (source, query, hint) in [
        ("春", "2", "文稿只有 1 行，请输入行号 1"),
        ("", "1:2", "第 1 行是空行，只能转到第 1 列"),
        ("春\n\n秋", "２：２", "第 2 行是空行，只能转到第 1 列"),
        ("春\n", "2:0", "第 2 行是空行，只能转到第 1 列"),
        ("春🙂", "1:4", "第 1 行的列号应在 1 到 3 之间"),
    ] {
        app.session[0].content = source.to_owned();
        app.session[0].update_after_edit();
        send(&mut app, &ctx, vec![]);
        send(&mut app, &ctx, vec![command_key(Key::G)]);
        send(&mut app, &ctx, vec![egui::Event::Text(query.into())]);
        let tree = send(&mut app, &ctx, vec![pressed(Key::Enter)]);
        assert!(
            tree.nodes.iter().any(|(_, n)| {
                n.role() == egui::accesskit::Role::Status && n.label() == Some(hint)
            }),
            "{query}: {hint}"
        );
        assert!(app.line_jump.is_some());
        assert_eq!(ctx.memory(|m| m.focused()), Some(location::query_id()));
        send(&mut app, &ctx, vec![pressed(Key::Escape)]);
        assert_eq!(app.session[0].content, source);
    }
}

#[test]
fn line_jump_switches_to_source_only_for_gaps_that_writing_cannot_show() {
    for mode in [
        ViewMode::Edit,
        ViewMode::Split,
        ViewMode::Hybrid,
        ViewMode::Preview,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        app.new_document();
        app.state.view_mode = mode;
        let source = "甲乙\n\n夜鹭🙂\n";
        app.session[0].content = source.into();
        app.session[0].update_after_edit();
        app.queue_editor_selection(0..0);
        let ctx = context();
        send(&mut app, &ctx, vec![]);
        for (query, at) in [("3:2", 5), ("2", 3), ("4", 8), ("1:3", 2)] {
            app.execute(AppCommand::SetView(mode));
            send(&mut app, &ctx, vec![]);
            send(&mut app, &ctx, vec![command_key(Key::G)]);
            send(&mut app, &ctx, vec![egui::Event::Text(query.into())]);
            send(&mut app, &ctx, vec![pressed(Key::Enter)]);
            assert_eq!(app.active_selection(0), at..at, "{mode:?} {query}");
            assert!(!app.command_palette_open);
            let expected = if mode == ViewMode::Hybrid && matches!(query, "2" | "4") {
                ViewMode::Edit
            } else {
                mode
            };
            assert_eq!(app.state.view_mode, expected, "{mode:?} {query}");
            assert_eq!(app.session[0].content, source);
            assert!(!app.session[0].can_undo());
        }
    }
}

#[test]
fn line_jump_never_uses_a_previous_documents_destination() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    app.session[0].content = "旧文\n\n尾巴".into();
    app.session[0].update_after_edit();
    app.queue_editor_selection(0..0);
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(&mut app, &ctx, vec![command_key(Key::G)]);
    send(&mut app, &ctx, vec![egui::Event::Text("3:2".into())]);
    app.new_document();
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    assert!(app.line_jump.is_none());
    assert!(app.session.active().unwrap().content.is_empty());
    assert_eq!(app.active_selection(1), 0..0);
    assert_eq!(app.session[0].content, "旧文\n\n尾巴");
}

#[test]
fn line_jump_can_type_at_markdown_boundaries_without_capturing_the_wrong_line() {
    let source = "\n\n# 雨\n\n光**明**\n\n\n晨\n\n```rs\nx\n```\n\n尾\n\n";
    for query in [
        "1", "2", "3", "3:2", "3:3", "4", "5:2", "5:3", "5:4", "5:5", "5:6", "5:7", "6", "7", "8",
        "9", "10:3", "11", "12", "13", "14:2", "15", "16",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        app.new_document();
        app.state.view_mode = ViewMode::Hybrid;
        app.session[0].content = source.into();
        app.session[0].update_after_edit();
        app.queue_editor_selection(2..2);
        let ctx = context();
        send(&mut app, &ctx, vec![]);
        send(&mut app, &ctx, vec![command_key(Key::G)]);
        send(
            &mut app,
            &ctx,
            vec![egui::Event::Text(query.into()), pressed(Key::Enter)],
        );
        let (line, col) = query.split_once(':').unwrap_or((query, "1"));
        let at = source
            .split_inclusive('\n')
            .take(line.parse::<usize>().unwrap() - 1)
            .map(|line| line.chars().count())
            .sum::<usize>()
            + col.parse::<usize>().unwrap()
            - 1;
        send(&mut app, &ctx, vec![]);
        assert_eq!(app.active_selection(0), at..at, "{query}");
        let mut expected = source.to_string();
        expected.insert(char_to_byte(source, at), '字');
        send(&mut app, &ctx, vec![egui::Event::Text("字".into())]);
        assert_eq!(app.session[0].content, expected, "{query}");
        send(&mut app, &ctx, vec![command_key(Key::Z)]);
        assert_eq!(app.session[0].content, source, "undo {query}");
    }
}

#[test]
fn line_jump_rejects_the_event_batch_after_an_external_reload() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    app.session[0].content = "first\n\nlast".into();
    app.session[0].update_after_edit();
    app.queue_editor_selection(0..0);
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![command_key(Key::G), egui::Event::Text("3".into())],
    );
    app.session[0].content = "second".into();
    app.session[0].update_after_edit();
    send(
        &mut app,
        &ctx,
        vec![
            egui::Event::Paste("4".into()),
            egui::Event::Text("5".into()),
            pressed(Key::Enter),
        ],
    );
    assert!(app.line_jump.is_none());
    assert_eq!(app.session[0].content, "second");
    send(&mut app, &ctx, vec![egui::Event::Text("a".into())]);
    assert_eq!(app.session[0].content, "asecond");
}

#[test]
fn line_jump_from_find_and_palette_restores_focus_and_never_reuses_the_last_query() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.state.view_mode = ViewMode::Split;
    app.session[0].content = "初夏\n\n鹭鸟".into();
    app.session[0].update_after_edit();
    app.queue_editor_selection(0..0);
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![command_key(Key::F), egui::Event::Text("初夏".into())],
    );
    send(
        &mut app,
        &ctx,
        vec![command_key(Key::G), egui::Event::Text("3:2".into())],
    );
    assert_eq!(app.find_query, "初夏");
    assert_eq!(app.command_query, "3:2");
    let opened = send(&mut app, &ctx, vec![]);
    let action = target(&opened, "转到", Action::Click);
    send(&mut app, &ctx, vec![action]);
    send(&mut app, &ctx, vec![egui::Event::Text("与".into())]);
    assert_eq!(app.session[0].content, "初夏\n\n鹭与鸟");
    let status = send(&mut app, &ctx, vec![]);
    let id = node(&status, "转到行");
    assert!(
        status
            .nodes
            .iter()
            .any(|(node_id, n)| *node_id == id && n.description() == Some("当前第 3 行，第 3 列"))
    );
    let mut palette = command_key(Key::P);
    if let egui::Event::Key { modifiers, .. } = &mut palette {
        modifiers.shift = true;
    }
    send(
        &mut app,
        &ctx,
        vec![palette, egui::Event::Text("转到行".into())],
    );
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    send(&mut app, &ctx, vec![]);
    assert!(app.line_jump.is_some());
    assert!(app.command_query.is_empty());
    send(
        &mut app,
        &ctx,
        vec![egui::Event::Text("42".into()), command_key(Key::P)],
    );
    assert!(app.line_jump.is_none());
    assert!(app.quick_open.is_some());
    assert!(app.command_query.is_empty());
    send(
        &mut app,
        &ctx,
        vec![command_key(Key::G), egui::Event::Text("１".into())],
    );
    assert!(app.quick_open.is_none());
    assert_eq!(app.command_query, "１");
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    assert_eq!(app.active_selection(0), 0..0);
    assert_eq!(app.session[0].content, "初夏\n\n鹭与鸟");
}

#[test]
fn line_jump_announces_an_exact_source_target_before_leaving_the_grid() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.state.view_mode = ViewMode::Hybrid;
    let source = "标题\n\n| 天气 | 温度 |\n| --- | --- |\n| 晴 | 23 |";
    app.session[0].content = source.into();
    app.session[0].update_after_edit();
    app.queue_editor_selection(0..0);
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    for cancel in [true, false] {
        send(
            &mut app,
            &ctx,
            vec![command_key(Key::G), egui::Event::Text("4:3".into())],
        );
        let opened = send(&mut app, &ctx, vec![]);
        node(&opened, "转到源码");
        assert_eq!(app.state.view_mode, ViewMode::Hybrid);
        if cancel {
            send(&mut app, &ctx, vec![pressed(Key::Escape)]);
            assert_eq!(app.state.view_mode, ViewMode::Hybrid);
            assert_eq!(app.active_selection(0), 0..0);
        } else {
            let go = target(&opened, "转到源码", Action::Click);
            send(&mut app, &ctx, vec![go]);
            assert_eq!(app.state.view_mode, ViewMode::Edit);
            let at = source[..source.find("---").unwrap()].chars().count();
            assert_eq!(app.active_selection(0), at..at);
        }
    }
    assert_eq!(app.session[0].content, source);
    assert!(!app.session[0].can_undo());
}
