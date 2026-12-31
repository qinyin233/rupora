use super::panel_input::*;
use super::*;
use egui::accesskit::{Action, TreeUpdate};

fn release_enter() -> egui::Event {
    let mut event = pressed(Key::Enter);
    if let egui::Event::Key { pressed, .. } = &mut event {
        *pressed = false;
    }
    event
}

fn shortcut() -> egui::Event {
    let mut key = command_key(Key::K);
    if let egui::Event::Key { modifiers, .. } = &mut key {
        modifiers.shift = true;
    }
    key
}

fn send(app: &mut RuporaApp, ctx: &Context, events: Vec<egui::Event>) -> TreeUpdate {
    let size = egui::vec2(980., 620.);
    let mut frame = editor_frame_at_size(app, ctx, events, size);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !app.ordered_raw_input.is_empty()
        || app.ordered_shell_pending
        || app.ordered_input_pass.is_some()
    {
        frame = editor_frame_at_size(app, ctx, vec![], size);
        assert!(Instant::now() < deadline, "link input did not settle");
    }
    frame.platform_output.accesskit_update.unwrap()
}

fn setup(
    root: &Path,
    ctx: &Context,
    mode: ViewMode,
    source: &str,
    selection: std::ops::Range<usize>,
) -> RuporaApp {
    let mut app = isolated_app(root);
    app.state.view_mode = mode;
    app.new_document();
    app.insert_text(source, EditKind::Other);
    app.queue_editor_selection(selection);
    send(&mut app, ctx, vec![]);
    send(&mut app, ctx, vec![]);
    app
}

#[test]
fn quick_link_on_a_selected_label_edits_its_address_instead_of_nesting() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        for (before, selected, linked, after) in [
            ("A**中文**🙂B", 3..5, "A[**中文**](https://)🙂B", 4..6),
            ("A中文🙂B", 1..3, "A[中文](https://)🙂B", 2..4),
            ("A🙂B", 1..1, "A[](https://)🙂B", 2..2),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let ctx = context();
            let mut app = setup(dir.path(), &ctx, mode, before, selected.clone());
            send(&mut app, &ctx, vec![command_key(Key::K)]);
            assert_eq!(app.session[0].content, linked, "{mode:?}");
            assert_eq!(app.active_selection(0), after);
            let token = app.session[0].snapshot_token();
            send(&mut app, &ctx, vec![command_key(Key::K)]);
            let tree = send(&mut app, &ctx, vec![]);
            assert_eq!(app.session[0].content, linked, "{mode:?}");
            assert_eq!(tree.focus, node(&tree, "链接地址"));
            let draft = &app.link_editor.as_ref().unwrap().draft;
            assert!(draft.existing());
            assert_eq!(draft.destination, "https://");
            send(&mut app, &ctx, vec![pressed(Key::Escape)]);
            assert!(app.link_editor.is_none());
            assert_eq!(app.session[0].snapshot_token(), token);
            assert_eq!(app.active_selection(0), after);
            send(&mut app, &ctx, vec![command_key(Key::Z)]);
            assert_eq!(app.session[0].content, before);
            assert_eq!(app.active_selection(0), selected);
        }
    }
}

#[test]
fn quick_link_keeps_batched_typing_in_the_address_until_apply() {
    for mode in [ViewMode::Split, ViewMode::Edit, ViewMode::Hybrid] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let mut app = setup(dir.path(), &ctx, mode, "A**中文**🙂B", 3..5);
        send(
            &mut app,
            &ctx,
            vec![
                command_key(Key::K),
                command_key(Key::K),
                egui::Event::Text("桥.md".into()),
                pressed(Key::Enter),
                egui::Event::Text("！".into()),
            ],
        );
        assert!(app.link_editor.is_none());
        assert_eq!(
            app.session[0].content, "A[**中文**](桥.md)！🙂B",
            "{mode:?}"
        );
        app.undo_active();
        assert_eq!(app.session[0].content, "A[**中文**](桥.md)🙂B");
        app.undo_active();
        assert_eq!(app.session[0].content, "A[**中文**](https://)🙂B");
        app.undo_active();
        assert_eq!(app.session[0].content, "A**中文**🙂B");
        assert_eq!(app.active_selection(0), 3..5);
    }
}

#[test]
fn quick_link_respects_existing_titles_and_refuses_ambiguous_selections() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let text = r#"[甲](a)[乙](b "说明")🙂"#;
    let mut app = setup(dir.path(), &ctx, ViewMode::Edit, text, 6..6);
    send(&mut app, &ctx, vec![command_key(Key::K)]);
    let draft = &app.link_editor.as_ref().unwrap().draft;
    assert_eq!(draft.label, "乙");
    assert_eq!(draft.title, "说明");
    send(
        &mut app,
        &ctx,
        vec![egui::Event::Text("新.md".into()), pressed(Key::Enter)],
    );
    assert_eq!(app.session[0].content, r#"[甲](a)[乙](新.md "说明")🙂"#);
    app.undo_active();
    app.queue_editor_selection(1..8);
    send(&mut app, &ctx, vec![]);
    send(&mut app, &ctx, vec![command_key(Key::K)]);
    assert!(app.link_editor.is_none());
    assert_eq!(app.session[0].content, text);
    assert_eq!(app.active_selection(0), 1..8);
    assert!(app.session[0].can_redo());
}

#[test]
fn url_paste_retargets_a_complete_formatted_label_as_one_edit() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        for (source, selection) in [
            (r#"A[**中文**](old.md "保留")🙂B"#, 4..6),
            (r#"A[***中文***](old.md "保留")🙂B"#, 5..7),
            (r#"A[~~中文~~](old.md "保留")🙂B"#, 4..6),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let ctx = context();
            let mut app = setup(dir.path(), &ctx, mode, source, selection.clone());
            let url = "https://example.org/path";
            let after = source.replace("old.md", url);
            send(&mut app, &ctx, vec![egui::Event::Paste(url.into())]);
            assert_eq!(app.session[0].content, after, "{mode:?}");
            let caret = after.chars().count() - 2;
            assert_eq!(app.active_selection(0), caret..caret, "{mode:?}");
            app.undo_active();
            assert_eq!(app.session[0].content, source);
            assert_eq!(app.active_selection(0), selection);
            app.redo_active();
            assert_eq!(app.session[0].content, after);
            send(&mut app, &ctx, vec![egui::Event::Text("好".into())]);
            assert_eq!(
                app.session[0].content,
                after.replace("🙂", "好🙂"),
                "{mode:?}"
            );
        }
    }
}

#[test]
fn quick_link_preserves_a_backwards_selection_after_escape() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let text = "A[**中文**](岸.md)🙂B";
        let mut app = setup(dir.path(), &ctx, mode, text, 6..6);
        let mut back = pressed(Key::ArrowLeft);
        if let egui::Event::Key { modifiers, .. } = &mut back {
            modifiers.shift = true;
        }
        send(&mut app, &ctx, vec![back.clone()]);
        assert_eq!(app.active_selection(0), 5..6, "{mode:?}");
        let token = app.session[0].snapshot_token();
        send(&mut app, &ctx, vec![command_key(Key::K)]);
        assert!(app.link_editor.is_some());
        send(&mut app, &ctx, vec![pressed(Key::Escape)]);
        send(&mut app, &ctx, vec![back]);
        assert_eq!(app.active_selection(0), 4..6, "{mode:?}");
        assert_eq!(app.session[0].snapshot_token(), token);
    }
}

#[test]
fn link_shortcut_opens_on_selection_and_replays_text_after_apply() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let mut app = setup(dir.path(), &ctx, mode, "序🙂白鹭尾", 2..4);
        send(
            &mut app,
            &ctx,
            vec![
                shortcut(),
                egui::Event::Paste("https://example.org".into()),
                pressed(Key::Enter),
                egui::Event::Text("！".into()),
            ],
        );
        assert!(app.link_editor.is_none(), "{mode:?}");
        assert_eq!(
            app.session[0].content, "序🙂[白鹭](https://example.org)！尾",
            "{mode:?}"
        );
        app.undo_active();
        assert_eq!(app.session[0].content, "序🙂[白鹭](https://example.org)尾");
        app.undo_active();
        assert_eq!(app.session[0].content, "序🙂白鹭尾");
        assert_eq!(app.active_selection(0), 2..4);
    }
}

#[test]
fn editing_an_address_keeps_ime_acceptance_inside_the_modal() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let source = "位置 [北岸](notes.md) 详情";
    let mut app = setup(dir.path(), &ctx, ViewMode::Edit, source, 5..5);
    let token = app.session[0].snapshot_token();
    send(&mut app, &ctx, vec![shortcut()]);
    let tree = send(&mut app, &ctx, vec![]);
    for name in ["链接地址", "显示文字", "链接说明", "移除链接", "应用"] {
        node(&tree, name);
    }
    send(
        &mut app,
        &ctx,
        vec![
            egui::Event::Ime(egui::ImeEvent::Commit("北岸.md".into())),
            pressed(Key::Enter),
        ],
    );
    assert_eq!(
        app.link_editor.as_ref().unwrap().draft.destination,
        "北岸.md"
    );
    assert_eq!(app.session[0].snapshot_token(), token);
    send(&mut app, &ctx, vec![pressed(Key::Escape)]);
    assert!(app.link_editor.is_none());
    assert_eq!(app.active_selection(0), 5..5);
    assert_eq!(app.session[0].snapshot_token(), token);
    send(&mut app, &ctx, vec![shortcut()]);
    let tree = send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "移除链接", Action::Click)],
    );
    assert_eq!(app.session[0].content, "位置 北岸 详情");
    assert_eq!(app.active_selection(0), 3..5);
    app.undo_active();
    assert_eq!(app.session[0].content, source);
}

#[test]
fn a_custom_binding_wins_over_the_new_edit_link_default() {
    let mut keys = KeyBindings {
        save: "Cmd+Shift+K".into(),
        ..Default::default()
    };
    shortcuts::preserve_existing_bindings(&mut keys);
    assert_eq!(keys.save, "Cmd+Shift+K");
    assert_ne!(keys.edit_link, "Ctrl+Shift+K");
    assert!(shortcuts::shortcut_error(&mut keys).is_none());
}

#[test]
fn link_fields_isolate_shortcuts_and_apply_tabs_once() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let mut app = setup(dir.path(), &ctx, ViewMode::Edit, "原文", 0..2);
    let token = app.session[0].snapshot_token();
    send(
        &mut app,
        &ctx,
        vec![
            shortcut(),
            egui::Event::Paste("#初冬".into()),
            pressed(Key::Tab),
            command_key(Key::A),
            egui::Event::Text("北岸".into()),
            pressed(Key::Tab),
            egui::Event::Text("今天".into()),
        ],
    );
    let draft = &app.link_editor.as_ref().unwrap().draft;
    assert_eq!(
        (&draft.destination[..], &draft.label[..], &draft.title[..]),
        ("#初冬", "北岸", "今天")
    );
    send(&mut app, &ctx, vec![command_key(Key::Z)]);
    assert_eq!(app.session[0].snapshot_token(), token);
    assert_eq!(app.link_editor.as_ref().unwrap().draft.title, "");
    send(
        &mut app,
        &ctx,
        vec![
            command_key(Key::N),
            command_key(Key::W),
            command_key(Key::P),
        ],
    );
    assert_eq!(app.session[0].snapshot_token(), token);
    assert!(!app.command_palette_open);
    assert!(app.link_editor.is_some());
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    assert!(app.link_editor.is_none());
    assert_eq!(app.session[0].content, "[北岸](#初冬)");
    send(&mut app, &ctx, vec![command_key(Key::Z)]);
    assert_eq!(app.session[0].content, "原文");
    assert_eq!(app.active_selection(0), 0..2);
}

#[test]
fn toolbar_and_palette_use_the_current_selection_and_refuse_a_stale_document() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let mut app = setup(dir.path(), &ctx, ViewMode::Edit, "标题 [旧](old.md)", 6..6);
    let tree = send(&mut app, &ctx, vec![]);
    send(&mut app, &ctx, vec![target(&tree, "链接", Action::Click)]);
    assert!(app.link_editor.as_ref().unwrap().draft.existing());
    send(&mut app, &ctx, vec![pressed(Key::Escape)]);
    app.execute(AppCommand::Palette);
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![egui::Event::Text("编辑链接".into()), pressed(Key::Enter)],
    );
    assert_eq!(app.link_editor.as_ref().unwrap().draft.label, "旧");
    app.session[0].edit(EditKind::Other, None, |s| {
        s.push_str("更新");
        None
    });
    send(
        &mut app,
        &ctx,
        vec![egui::Event::Text("another.md".into()), pressed(Key::Enter)],
    );
    assert!(app.link_editor.is_some());
    assert_eq!(app.session[0].content, "标题 [旧](old.md)更新");
}

#[test]
fn invalid_address_can_be_corrected_and_quick_insert_still_works() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let mut app = setup(dir.path(), &ctx, ViewMode::Edit, "", 0..0);
    send(&mut app, &ctx, vec![command_key(Key::K)]);
    assert_eq!(app.session[0].content, "[](https://)");
    send(&mut app, &ctx, vec![shortcut(), pressed(Key::Enter)]);
    assert!(app.link_editor.is_some());
    send(
        &mut app,
        &ctx,
        vec![
            command_key(Key::A),
            release_enter(),
            egui::Event::Text("north.md".into()),
            pressed(Key::Enter),
        ],
    );
    assert_eq!(app.session[0].content, "[north.md](north.md)");
    send(&mut app, &ctx, vec![command_key(Key::Z)]);
    assert_eq!(app.session[0].content, "[](https://)");
}

#[test]
fn choosing_a_duplicate_heading_keeps_the_selection_until_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let source = "跳到这里。\n\n# 北岸\n\n## 北岸\n\n### 终点 {#北岸-1}";
    let mut app = setup(dir.path(), &ctx, ViewMode::Edit, source, 2..4);
    let token = app.session[0].snapshot_token();
    send(&mut app, &ctx, vec![shortcut()]);
    let tree = send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "本篇标题", Action::Click)],
    );
    send(
        &mut app,
        &ctx,
        vec![
            egui::Event::Text("北岸".into()),
            pressed(Key::ArrowDown),
            pressed(Key::Enter),
        ],
    );
    let draft = &app.link_editor.as_ref().unwrap().draft;
    assert_eq!(draft.destination, "#北岸-2");
    assert_eq!(draft.label, "这里");
    assert_eq!(app.session[0].snapshot_token(), token);
    // A native key repeat from the picker is not a second confirmation.
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    assert!(app.link_editor.is_some());
    send(&mut app, &ctx, vec![release_enter(), pressed(Key::Enter)]);
    assert_eq!(
        app.session[0].content,
        source.replace("这里", "[这里](#北岸-2)")
    );
    app.open_preview_destination(0, "#北岸-2");
    assert_eq!(
        app.active_selection(0).start,
        app.session[0]
            .content
            .split_once("##")
            .unwrap()
            .0
            .chars()
            .count()
    );
    app.undo_active();
    assert_eq!(app.session[0].content, source);
}

#[test]
fn heading_picker_handles_explicit_fragment_ids_and_escape_returns_to_fields() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let source = "前文\n\n## 北岸 [1] {#岸%23a}\n";
    let mut app = setup(dir.path(), &ctx, ViewMode::Hybrid, source, 2..2);
    app.open_heading_picker();
    send(&mut app, &ctx, vec![]);
    send(&mut app, &ctx, vec![pressed(Key::Escape)]);
    assert!(app.link_editor.is_some());
    send(&mut app, &ctx, vec![pressed(Key::Escape)]);
    assert!(app.link_editor.is_none());
    app.open_heading_picker();
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![pressed(Key::Enter), release_enter(), pressed(Key::Enter)],
    );
    assert_eq!(
        app.session[0].content,
        source.replace("前文", r"前文[北岸 \[1\]](#岸%2523a)")
    );
    app.open_preview_destination(0, "#岸%2523a");
    assert_eq!(app.status, "已定位到：北岸 [1]");
}

#[test]
fn single_filtered_heading_keeps_its_match_visible_and_inserts_full_text() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let title = format!("{}·南岸·跟踪笔记", "候鸟栖息地与环境调查记录".repeat(5));
    let source = format!("{}## {title} {{#shore}}\n", "详情\n\n".repeat(40));
    let mut app = setup(dir.path(), &ctx, ViewMode::Edit, &source, 2..2);
    app.open_heading_picker();
    send(&mut app, &ctx, vec![]);
    send(&mut app, &ctx, vec![egui::Event::Text("南".into())]);
    let frame = editor_frame_at_size(&mut app, &ctx, vec![], egui::vec2(820., 560.));
    let shown = picker_text(&frame);
    assert!(shown.contains("南岸"), "{shown}");
    send(
        &mut app,
        &ctx,
        vec![pressed(Key::Enter), release_enter(), pressed(Key::Enter)],
    );
    assert_eq!(
        app.session[0].content,
        source.replacen("详情", &format!("详情[{title}](#shore)"), 1)
    );
}

#[test]
fn abbreviated_heading_choices_insert_the_full_label_and_chosen_anchor() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let common = "春季候鸟栖息地调查与周边环境变化记录".repeat(3);
    let source = format!(
        "{}## {common}·南岸 {{#south}}\n\n## {common}·北岸 {{#north}}\n",
        "详情\n\n".repeat(40)
    );
    let mut app = setup(dir.path(), &ctx, ViewMode::Edit, &source, 2..2);
    app.open_heading_picker();
    send(&mut app, &ctx, vec![]);
    let frame = editor_frame_at_size(&mut app, &ctx, vec![], egui::vec2(820., 560.));
    let shown = picker_text(&frame);
    assert!(shown.contains("南岸") && shown.contains("北岸"), "{shown}");
    let list = frame.platform_output.accesskit_update.as_ref().unwrap();
    node(list, &format!("{common}·北岸"));
    send(
        &mut app,
        &ctx,
        vec![
            pressed(Key::ArrowDown),
            pressed(Key::Enter),
            release_enter(),
            pressed(Key::Enter),
        ],
    );
    assert_eq!(
        app.session[0].content,
        source.replacen("详情", &format!("详情[{common}·北岸](#north)"), 1)
    );
}

#[test]
fn picker_links_to_the_chosen_workspace_file_with_literal_path_characters() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("湿地");
    fs::create_dir_all(root.join("照片")).unwrap();
    fs::create_dir_all(root.join("笔记")).unwrap();
    let current = root.join("笔记").join("周报.md");
    let target_file = root.join("照片").join("北岸 #1 (50%).md");
    fs::write(&current, "详情").unwrap();
    fs::write(&target_file, "# 影像\n\n## 北岸\n\n说明").unwrap();
    let ctx = context();
    let mut app = isolated_app(dir.path());
    app.state.view_mode = ViewMode::Split;
    assert!(app.open_paths_now([current]));
    app.open_workspace(root);
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.library.loader.target().is_some() {
        app.poll_workspace();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    app.queue_editor_selection(0..2);
    send(&mut app, &ctx, vec![]);
    send(&mut app, &ctx, vec![shortcut()]);
    let tree = send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "工作区文稿", Action::Click)],
    );
    let tree = send(&mut app, &ctx, vec![]);
    node(&tree, "北岸 #1 (50%)");
    assert!(!tree.nodes.iter().any(|(_, n)| n.label() == Some("周报")));
    send(
        &mut app,
        &ctx,
        vec![egui::Event::Text("北岸".into()), pressed(Key::Enter)],
    );
    let url = "../照片/北岸%20%231%20%2850%25%29.md";
    assert_eq!(app.link_editor.as_ref().unwrap().draft.destination, url);
    send(&mut app, &ctx, vec![release_enter(), pressed(Key::Enter)]);
    assert_eq!(app.session[0].content, format!("[详情]({url})"));
    app.open_preview_destination(0, &format!("{url}#北岸"));
    assert_eq!(app.session.active().unwrap().title(), "北岸 #1 (50%).md");
    assert_eq!(app.status, "已定位到：北岸");
}

#[test]
fn heading_picker_exposes_only_visible_results_and_keeps_the_last_target_selectable() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let source = format!("开头\n\n{}# 终点\n", "# 清晨\n\n".repeat(45));
    let mut app = setup(dir.path(), &ctx, ViewMode::Edit, &source, 0..0);
    app.open_heading_picker();
    send(&mut app, &ctx, vec![]);
    send(&mut app, &ctx, vec![pressed(Key::ArrowUp)]);
    let tree = send(&mut app, &ctx, vec![]);
    let rows: Vec<_> = tree
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == egui::accesskit::Role::ListBoxOption)
        .collect();
    assert!(
        !rows.is_empty() && rows.len() <= 6,
        "{} exposed",
        rows.len()
    );
    let last = rows
        .iter()
        .max_by(|a, b| {
            a.1.bounds()
                .unwrap()
                .y0
                .total_cmp(&b.1.bounds().unwrap().y0)
        })
        .unwrap();
    assert_eq!(last.1.label(), Some("终点"));
    assert_eq!(last.1.position_in_set(), Some(46));
    assert_eq!(last.1.is_selected(), Some(true));
    assert_eq!(tree.focus, node(&tree, "搜索标题或锚点"));
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    assert_eq!(app.link_editor.as_ref().unwrap().draft.destination, "#终点");
    assert_eq!(app.session[0].content, source);
}

#[test]
fn filtering_targets_keeps_the_query_in_place_for_one_or_zero_results() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let source = format!("文稿\n\n{}# 鸟类记录\n", "# 早晨\n\n".repeat(45));
    let mut app = setup(dir.path(), &ctx, ViewMode::Edit, &source, 0..0);
    app.open_heading_picker();
    let bounds = |app: &mut RuporaApp| {
        for _ in 0..4 {
            send(app, &ctx, vec![]);
        }
        let tree = send(app, &ctx, vec![]);
        let id = node(&tree, "搜索标题或锚点");
        assert_eq!(tree.focus, id);
        tree.nodes
            .iter()
            .find(|(nid, _)| *nid == id)
            .unwrap()
            .1
            .bounds()
            .unwrap()
    };
    let all = bounds(&mut app);
    for text in ["鸟类", "另一个"] {
        send(&mut app, &ctx, vec![egui::Event::Text(text.into())]);
        let rect = bounds(&mut app);
        assert!((all.y0 - rect.y0).abs() < 2., "{all:?} {rect:?}");
    }
}

#[test]
fn closing_the_window_keeps_unapplied_fields_even_for_a_clean_document() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let mut app = setup(dir.path(), &ctx, ViewMode::Edit, "", 0..0);
    send(
        &mut app,
        &ctx,
        vec![shortcut(), egui::Event::Text("notes.md".into())],
    );
    assert!(!app.session[0].dirty);
    let mut raw = egui::RawInput::default();
    raw.viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    let output = shortcut_raw_frame(&mut app, &ctx, raw, true);
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .contains(&ViewportCommand::CancelClose)
    );
    assert!(!app.allow_close);
    assert_eq!(
        app.link_editor.as_ref().unwrap().draft.destination,
        "notes.md"
    );
    assert!(!app.session[0].dirty);
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    assert_eq!(app.session[0].content, "[notes.md](notes.md)");
}

#[test]
fn link_routing_only_gives_explicit_web_and_mail_addresses_to_system_handlers() {
    use editing::link::{Destination, destination};
    for (raw, scheme) in [
        ("HTTPS://example.org/水位?a=1#片段", "https"),
        ("http://localhost:8042/", "http"),
        ("mailto:team@example.org?subject=记录", "mailto"),
    ] {
        let Ok(Destination::External(url)) = destination(raw) else {
            panic!("{raw}")
        };
        assert_eq!(url.scheme(), scheme);
    }
    assert!(matches!(
        destination("##照片"),
        Ok(Destination::Heading("#照片"))
    ));
    assert!(matches!(
        destination(" 日记.md"),
        Ok(Destination::Relative(" 日记.md"))
    ));
    for invalid in [
        "",
        "app-custom:thing",
        "file:///home/notes.md",
        "data:text/plain,hello",
        "//example.invalid/x",
        "https:missing-host",
        "https://",
        "https://example.org/\n",
        "mailto:",
        "mailto://team@example.com",
        "a\0b",
    ] {
        assert!(destination(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn attachment_confirmation_uses_the_real_file_name_and_checks_again_after_the_dialog() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::document::canonical_document_path(temp.path()).unwrap();
    for name in ["图.PNG", "a.jpg", "报告.Pdf"] {
        let file = root.join(name);
        fs::write(&file, "sample").unwrap();
        assert_eq!(
            check_attachment(&file, &root, |_| panic!("unexpected dialog")),
            Ok(())
        );
    }
    let file = root.join("观测记录.pdf.archive");
    fs::write(&file, "test").unwrap();
    assert_eq!(
        check_attachment(&file, &root, |shown| {
            assert_eq!(shown, file);
            false
        }),
        Err("已取消打开附件")
    );
    assert!(check_attachment(&file, &root, |_| true).is_ok());
    let result = check_attachment(&file, &root, |shown| {
        fs::rename(shown, root.join("已移动")).unwrap();
        true
    });
    assert_eq!(result, Err("附件位置已更改，请重新选择"));
}

#[test]
fn preview_never_visits_paths_outside_the_workspace_or_decoded_network_targets() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("笔记");
    fs::create_dir(&root).unwrap();
    let path = root.join("今天.md");
    fs::write(&path, "# 春天").unwrap();
    fs::write(temp.path().join("其他.md"), "# 其他").unwrap();
    let mut app = isolated_app(temp.path());
    assert!(app.open_paths_now([path]));
    let id = app.session.active_id();
    app.open_preview_destination(0, "%2E%2E/其他.md");
    assert!(app.status.contains("工作区之外"));
    assert_eq!(app.session.active_id(), id);
    assert_eq!(app.session.documents().len(), 1);
    for raw in ["%2F%2Fshare", "%5C%5Cshare", "%2F%5Cname", "%00", "a%0Ab"] {
        assert!(local_path(raw).is_err());
    }
    assert!(local_path("notes/报告.pdf").is_ok());
}
