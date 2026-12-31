use super::panel_input::*;
use super::*;
use egui::accesskit::{Action, Role, TreeUpdate};

fn shortcut() -> egui::Event {
    let mut key = command_key(Key::F);
    if let egui::Event::Key { modifiers, .. } = &mut key {
        modifiers.shift = true;
    }
    key
}

fn send(app: &mut RuporaApp, ctx: &Context, events: Vec<egui::Event>) -> TreeUpdate {
    let frame = editor_frame_at_size(app, ctx, events, egui::vec2(820., 560.));
    frame.platform_output.accesskit_update.unwrap()
}

fn drain(app: &mut RuporaApp, ctx: &Context) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.opening.busy()
        || !app.ordered_raw_input.is_empty()
        || app.ordered_shell_pending
        || app.ordered_input_pass.is_some()
    {
        send(app, ctx, vec![]);
        assert!(Instant::now() < deadline, "editor did not settle");
        std::thread::sleep(Duration::from_millis(1));
    }
    send(app, ctx, vec![]);
}

fn results(app: &mut RuporaApp, ctx: &Context) -> TreeUpdate {
    drain(app, ctx);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !app.workspace_search.progress.done {
        assert!(
            app.workspace_search.open && !app.command_query.is_empty(),
            "no active search for {:?}",
            app.command_query
        );
        assert!(
            Instant::now() < deadline,
            "search for {:?} timed out",
            app.command_query
        );
        std::thread::sleep(Duration::from_millis(5));
        send(app, ctx, vec![]);
    }
    send(app, ctx, vec![])
}

fn scan(app: &mut RuporaApp, root: &Path) {
    let limit = Instant::now() + Duration::from_secs(10);
    app.open_workspace(root.to_owned());
    while app.library.loader.target().is_some() {
        app.poll_workspace();
        assert!(Instant::now() < limit);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(app.workspace.is_some());
}

#[test]
fn find_can_search_the_workspace_without_retyping_or_leaking_a_replace_draft() {
    for via_keyboard in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("北岸.md"), "cat\n前Cat后").unwrap();
        let mut app = isolated_app(dir.path());
        app.new_document();
        app.insert_text("Cat CAT", EditKind::Other);
        let source = app.session[0].snapshot_token();
        app.queue_editor_selection(0..0);
        scan(&mut app, dir.path());
        let ctx = context();
        send(&mut app, &ctx, vec![]);
        // A previous workspace session searched only a subset.
        send(
            &mut app,
            &ctx,
            vec![shortcut(), egui::Event::Text("cat".into())],
        );
        let tree = results(&mut app, &ctx);
        send(
            &mut app,
            &ctx,
            vec![target(&tree, "仅已打开", Action::Click)],
        );
        let tree = results(&mut app, &ctx);
        send(
            &mut app,
            &ctx,
            vec![target(&tree, "筛选文件名或路径", Action::Focus)],
        );
        drain(&mut app, &ctx);
        send(&mut app, &ctx, vec![egui::Event::Text("未命名".into())]);
        results(&mut app, &ctx);
        send(&mut app, &ctx, vec![pressed(Key::Escape)]);
        drain(&mut app, &ctx);

        app.replace_query = "不要替换其他文稿".into();
        app.find_match_case = true;
        send(
            &mut app,
            &ctx,
            vec![command_key(Key::F), egui::Event::Text("Cat".into())],
        );
        drain(&mut app, &ctx);
        let tree = send(&mut app, &ctx, vec![]);
        let trigger = if via_keyboard {
            command_key(Key::Enter)
        } else {
            target(&tree, "在工作区搜索", Action::Click)
        };
        send(&mut app, &ctx, vec![trigger]);
        let tree = results(&mut app, &ctx);
        assert!(!app.find_open);
        assert_eq!(tree.focus, node(&tree, "搜索正文"));
        assert_eq!(app.command_query, "Cat");
        assert_eq!(app.workspace_search.hits.len(), 2);
        node(&tree, "北岸.md · 第 2 行，第 2 列");
        assert_eq!(app.session[0].snapshot_token(), source);
        assert_eq!(app.replace_query, "不要替换其他文稿");
        send(&mut app, &ctx, vec![pressed(Key::Escape)]);
        drain(&mut app, &ctx);
        assert_eq!(app.session[0].content, "Cat CAT");
        assert_eq!(
            fs::read_to_string(dir.path().join("北岸.md")).unwrap(),
            "cat\n前Cat后"
        );
    }
}

#[test]
fn find_scope_keeps_uncommitted_input_and_overlong_queries_in_the_local_bar() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.insert_text("原文", EditKind::Other);
    app.queue_editor_selection(0..0);
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(&mut app, &ctx, vec![command_key(Key::F)]);
    drain(&mut app, &ctx);
    let text = "🌱".repeat(257);
    send(
        &mut app,
        &ctx,
        vec![egui::Event::Text(text.clone()), command_key(Key::Enter)],
    );
    drain(&mut app, &ctx);
    assert!(app.find_open && !app.workspace_search.open);
    assert_eq!(app.find_query, text);
    assert!(app.status.contains("256"), "{}", app.status);
    assert!(ctx.memory(|m| m.has_focus(FindField::Query.id())));
    send(&mut app, &ctx, vec![command_key(Key::A)]);
    send(
        &mut app,
        &ctx,
        vec![
            egui::Event::Ime(egui::ImeEvent::Commit("春雨".into())),
            command_key(Key::Enter),
        ],
    );
    drain(&mut app, &ctx);
    assert!(app.find_open && !app.workspace_search.open);
    assert_eq!(app.find_query, "春雨");
    send(&mut app, &ctx, vec![command_key(Key::H)]);
    drain(&mut app, &ctx);
    send(
        &mut app,
        &ctx,
        vec![egui::Event::Text("夏".into()), command_key(Key::Enter)],
    );
    drain(&mut app, &ctx);
    assert!(app.find_open && !app.workspace_search.open);
    assert_eq!(app.replace_query, "夏");
    assert_eq!(app.session[0].content, "原文");
}

#[test]
fn workspace_search_preserves_custom_shortcuts_and_current_document_find() {
    let mut storage = TestAppStorage::default();
    let mut state = PersistedState::default();
    state.key_bindings.quick_open = "Cmd+Shift+F".into();
    eframe::set_value(&mut storage, APP_STATE_KEY, &state);
    let mut keys = restore_persisted_state(Some(&storage)).key_bindings;
    assert_eq!(keys.quick_open, "Cmd+Shift+F");
    assert_ne!(keys.workspace_search, "Ctrl+Shift+F");
    assert!(shortcuts::shortcut_error(&mut keys).is_none());
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.queue_editor_selection(0..0);
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(&mut app, &ctx, vec![command_key(Key::F)]);
    drain(&mut app, &ctx);
    assert!(app.find_open);
    assert!(!app.workspace_search.open);
}

#[test]
fn workspace_search_keyboard_opens_disk_results_and_replays_typing_on_the_exact_match() {
    for mode in [ViewMode::Hybrid, ViewMode::Edit, ViewMode::Split] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for folder in ["春天", "秋天"] {
            fs::create_dir(root.join(folder)).unwrap();
            fs::write(
                root.join(folder).join("日志.md"),
                format!("{folder}\r\n\r\n前🦀水鸟尾"),
            )
            .unwrap();
        }
        let mut app = isolated_app(root);
        app.new_document();
        app.state.view_mode = mode;
        app.queue_editor_selection(0..0);
        scan(&mut app, root);
        let ctx = context();
        send(&mut app, &ctx, vec![]);
        send(
            &mut app,
            &ctx,
            vec![
                egui::Event::Text("草稿".into()),
                shortcut(),
                egui::Event::Text("水鸟".into()),
            ],
        );
        let tree = results(&mut app, &ctx);
        assert_eq!(app.session[0].content, "草稿", "{mode:?}");
        assert_eq!(app.command_query, "水鸟");
        assert_eq!(ctx.memory(|m| m.focused()), Some(search::query_id()));
        let row = "日志.md · 第 3 行，第 3 列 · 秋天";
        node(&tree, row);
        assert_eq!(app.workspace_search.hits.len(), 2);
        send(
            &mut app,
            &ctx,
            vec![
                pressed(Key::ArrowDown),
                pressed(Key::Enter),
                egui::Event::Text("白鹭".into()),
            ],
        );
        drain(&mut app, &ctx);
        assert!(!app.workspace_search.open);
        assert_eq!(app.session[0].content, "草稿", "{mode:?}");
        let doc = app.session.active().unwrap();
        assert!(doc.path.as_ref().unwrap().ends_with("秋天/日志.md"));
        assert_eq!(doc.content, "秋天\n\n前🦀白鹭尾", "{mode:?}");
        assert_eq!(app.state.view_mode, mode);
        app.undo_active();
        assert_eq!(app.session.active().unwrap().content, "秋天\n\n前🦀水鸟尾");
    }
}

#[test]
fn workspace_search_ime_enter_escape_and_dirty_tabs_leave_documents_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.state.view_mode = ViewMode::Edit;
    app.new_document();
    app.insert_text("开头🦀结尾", EditKind::Other);
    let draft = app.session.active_id();
    app.new_document();
    app.insert_text("春季", EditKind::Other);
    app.queue_editor_selection(0..2);
    let token = app.session[1].snapshot_token();
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(&mut app, &ctx, vec![shortcut()]);
    drain(&mut app, &ctx);
    assert_eq!(app.command_query, "春季");
    send(
        &mut app,
        &ctx,
        vec![
            command_key(Key::A),
            egui::Event::Ime(egui::ImeEvent::Commit("🦀".into())),
            pressed(Key::Enter),
        ],
    );
    let tree = results(&mut app, &ctx);
    assert_eq!(app.command_query, "🦀");
    node(&tree, "未命名.md · 第 1 行，第 3 列 · 未保存");
    send(&mut app, &ctx, vec![pressed(Key::Escape)]);
    drain(&mut app, &ctx);
    assert_eq!(app.session[1].snapshot_token(), token);
    assert_eq!(app.active_selection(1), 0..2);
    send(
        &mut app,
        &ctx,
        vec![shortcut(), egui::Event::Text("🦀".into())],
    );
    results(&mut app, &ctx);
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    drain(&mut app, &ctx);
    assert_eq!(app.session.active_id(), draft);
    assert_eq!(app.active_selection(0), 2..3);
    assert_eq!(app.session[0].content, "开头🦀结尾");
    assert_eq!(app.session[1].snapshot_token(), token);
}

#[test]
fn workspace_search_rejects_changed_files_and_recovers_followup_text() {
    for typed in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("later.md");
        fs::write(&path, "前匹配尾").unwrap();
        let mut app = isolated_app(dir.path());
        app.new_document();
        app.insert_text("起点", EditKind::Other);
        let start = app.session.active_id();
        scan(&mut app, dir.path());
        let ctx = context();
        send(&mut app, &ctx, vec![]);
        send(
            &mut app,
            &ctx,
            vec![shortcut(), egui::Event::Text("匹配".into())],
        );
        results(&mut app, &ctx);
        fs::write(&path, "前改变尾").unwrap();
        let mut input = vec![pressed(Key::Enter)];
        if typed {
            input.push(egui::Event::Text("新内容".into()));
        }
        send(&mut app, &ctx, input);
        drain(&mut app, &ctx);
        assert_eq!(app.session[0].content, "起点");
        if typed {
            assert_eq!(app.session.active().unwrap().content, "新内容");
            assert!(app.session.active().unwrap().path.is_none());
        } else {
            assert_eq!(app.session.active_id(), start);
            assert!(app.status.contains("已过期"), "{}", app.status);
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), "前改变尾");
    }
}

#[test]
fn workspace_search_virtual_rows_keep_keyboard_selection_visible_and_accessible() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    app.insert_text(&"一只白鹭飞过\n".repeat(1600), EditKind::Other);
    app.queue_editor_selection(0..0);
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![shortcut(), egui::Event::Text("白鹭".into())],
    );
    let tree = results(&mut app, &ctx);
    assert!(app.workspace_search.progress.limited);
    assert!(
        tree.nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::ListBoxOption)
            .count()
            < 18
    );
    send(&mut app, &ctx, vec![pressed(Key::ArrowUp)]);
    let tree = send(&mut app, &ctx, vec![]);
    assert_eq!(app.command_selected, Some(499));
    let last = "未命名.md · 第 500 行，第 3 列 · 未保存";
    let id = node(&tree, last);
    let current = tree
        .nodes
        .iter()
        .find(|(i, _)| *i == id)
        .unwrap()
        .1
        .bounds()
        .unwrap();
    assert!(current.y0 > 80. && current.y1 < 560., "{current:?}");
    send(&mut app, &ctx, vec![target(&tree, last, Action::Click)]);
    drain(&mut app, &ctx);
    assert!(!app.workspace_search.open);
    assert_eq!(app.active_selection(0), 3495..3497);
}

#[test]
fn workspace_search_refresh_discards_stale_hits_and_preserves_case_choice() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("old.md"), "ABC").unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    scan(&mut app, dir.path());
    let ctx = context();
    let initial = send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![target(&initial, "搜索工作区", Action::Click)],
    );
    drain(&mut app, &ctx);
    send(&mut app, &ctx, vec![egui::Event::Text("abc".into())]);
    let tree = results(&mut app, &ctx);
    assert_eq!(app.workspace_search.hits.len(), 1);
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "区分英文字母大小写", Action::Click)],
    );
    let tree = results(&mut app, &ctx);
    assert!(app.workspace_search.hits.is_empty());
    fs::write(dir.path().join("new.md"), "abc").unwrap();
    app.state.show_sidebar = false;
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "重新搜索", Action::Click)],
    );
    let tree = results(&mut app, &ctx);
    node(&tree, "new.md · 第 1 行，第 1 列");
    assert_eq!(app.workspace_search.hits.len(), 1);
    assert!(!app.state.show_sidebar);
    let stale = target(&tree, "new.md · 第 1 行，第 1 列", Action::Click);
    fs::remove_file(dir.path().join("new.md")).unwrap();
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "重新搜索", Action::Click)],
    );
    assert!(app.workspace_search.hits.is_empty());
    send(&mut app, &ctx, vec![stale, pressed(Key::Enter)]);
    results(&mut app, &ctx);
    assert!(app.workspace_search.open);
    assert!(app.workspace_search.hits.is_empty());
    assert_eq!(app.workspace_search.progress.skipped, 0);
    assert_eq!(app.command_query, "abc");
    assert!(!app.state.show_sidebar);
}

#[test]
fn workspace_search_warns_when_refresh_fails_and_can_retry() {
    let dir = tempfile::tempdir().unwrap();
    let docs = dir.path().join("docs");
    fs::create_dir(&docs).unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.insert_text("春风", EditKind::Other);
    app.queue_editor_selection(0..0);
    scan(&mut app, &docs);
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![shortcut(), egui::Event::Text("风".into())],
    );
    let tree = results(&mut app, &ctx);
    let original = app.library.files.clone();
    fs::remove_dir(&docs).unwrap();
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "重新搜索", Action::Click)],
    );
    let tree = results(&mut app, &ctx);
    assert!(app.workspace_refresh_failed());
    assert!(std::sync::Arc::ptr_eq(&original, &app.library.files));
    node(
        &tree,
        "1 篇文稿中找到 1 处  ·  刷新失败，使用上次的文件列表",
    );
    fs::create_dir(&docs).unwrap();
    fs::write(docs.join("夏.md"), "风").unwrap();
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "重新搜索", Action::Click)],
    );
    let tree = results(&mut app, &ctx);
    assert!(!app.workspace_refresh_failed());
    node(&tree, "2 篇文稿中找到 2 处");
    assert_eq!(app.session[0].content, "春风");
}

#[test]
fn workspace_search_filters_files_before_reaching_the_limit_and_ignores_old_rows() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let folder = root.join("春季");
    fs::create_dir(&folder).unwrap();
    fs::write(root.join("a.md"), "水鸟 ".repeat(510)).unwrap();
    fs::write(folder.join("日志.md"), "🦀水鸟\n水鸟").unwrap();
    let mut app = isolated_app(root);
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    app.insert_text("水鸟记录", EditKind::Other);
    app.queue_editor_selection(0..0);
    let token = app.session[0].snapshot_token();
    scan(&mut app, root);
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![shortcut(), egui::Event::Text("水鸟".into())],
    );
    let tree = results(&mut app, &ctx);
    assert!(app.workspace_search.progress.limited);
    let stale = target(
        &tree,
        "未命名.md · 第 1 行，第 1 列 · 未保存",
        Action::Click,
    );
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "筛选文件名或路径", Action::Focus)],
    );
    drain(&mut app, &ctx);
    assert!(ctx.memory(|m| m.has_focus(search::filter_id())));
    send(
        &mut app,
        &ctx,
        vec![
            egui::Event::Ime(egui::ImeEvent::Commit("春季 日志".into())),
            pressed(Key::Enter),
        ],
    );
    let tree = results(&mut app, &ctx);
    assert_eq!(app.command_query, "水鸟");
    assert_eq!(app.workspace_search.progress.scanned, 1);
    assert_eq!(app.workspace_search.hits.len(), 2);
    assert_eq!(tree.focus, node(&tree, "筛选文件名或路径"));
    node(&tree, "日志.md · 第 1 行，第 2 列 · 春季");
    send(&mut app, &ctx, vec![stale]);
    drain(&mut app, &ctx);
    assert!(app.workspace_search.open);
    send(
        &mut app,
        &ctx,
        vec![pressed(Key::ArrowDown), pressed(Key::Enter)],
    );
    drain(&mut app, &ctx);
    assert!(!app.workspace_search.open);
    assert_eq!(app.session[0].snapshot_token(), token);
    let doc = app.session.active().unwrap();
    assert!(doc.path.as_ref().unwrap().ends_with("春季/日志.md"));
    assert_eq!(
        app.active_selection(app.session.active_index().unwrap()),
        4..6
    );
}

#[test]
fn workspace_search_switches_between_open_tabs_and_files_without_losing_the_query() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("saved.md"), "岸边").unwrap();
    let mut app = isolated_app(root);
    app.new_document();
    app.insert_text("南岸", EditKind::Other);
    app.queue_editor_selection(0..0);
    scan(&mut app, root);
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![shortcut(), egui::Event::Text("岸".into())],
    );
    let tree = results(&mut app, &ctx);
    assert_eq!(app.workspace_search.hits.len(), 2);
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "仅已打开", Action::Click)],
    );
    let tree = results(&mut app, &ctx);
    assert_eq!(app.workspace_search.hits.len(), 1);
    assert_eq!(app.workspace_search.progress.scanned, 1);
    assert!(app.workspace_search.hits[0].source.dirty);
    assert_eq!(tree.focus, node(&tree, "搜索正文"));
    let index = app.library.files.clone();
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "重新搜索", Action::Click)],
    );
    let tree = results(&mut app, &ctx);
    assert!(app.library.loader.target().is_none());
    assert!(std::sync::Arc::ptr_eq(&index, &app.library.files));
    assert_eq!(app.workspace_search.hits.len(), 1);
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "筛选文件名或路径", Action::Focus)],
    );
    drain(&mut app, &ctx);
    send(&mut app, &ctx, vec![egui::Event::Text("saved".into())]);
    let tree = results(&mut app, &ctx);
    node(&tree, "没有符合文件筛选条件的文稿");
    assert!(app.workspace_search.hits.is_empty());
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "仅已打开", Action::Click)],
    );
    let tree = results(&mut app, &ctx);
    node(&tree, "saved.md · 第 1 行，第 1 列");
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "清除文件筛选", Action::Click)],
    );
    let tree = results(&mut app, &ctx);
    assert_eq!(app.workspace_search.hits.len(), 2);
    assert_eq!(app.command_query, "岸");
    assert_eq!(tree.focus, node(&tree, "筛选文件名或路径"));
    send(&mut app, &ctx, vec![pressed(Key::Escape)]);
    drain(&mut app, &ctx);
    assert_eq!(app.session[0].content, "南岸");
    assert_eq!(app.active_selection(0), 0..0);

    // The next visit starts with the body query selected, even after editing the filter.
    send(&mut app, &ctx, vec![shortcut()]);
    let tree = results(&mut app, &ctx);
    assert_eq!(tree.focus, node(&tree, "搜索正文"));
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "仅已打开", Action::Click)],
    );
    send(&mut app, &ctx, vec![egui::Event::Text("南".into())]);
    let tree = results(&mut app, &ctx);
    assert_eq!(tree.focus, node(&tree, "搜索正文"));
    assert_eq!(app.command_query, "南");
    assert_eq!(app.workspace_search.hits.len(), 1);
}

#[test]
fn workspace_controls_keep_the_file_filter_selection_for_the_next_keystroke() {
    for control in ["重新搜索", "区分英文字母大小写", "仅已打开"] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("湖畔2028.md"), "501").unwrap();
        let mut app = isolated_app(dir.path());
        app.new_document();
        app.insert_text("正文", EditKind::Other);
        app.queue_editor_selection(0..0);
        scan(&mut app, dir.path());
        let ctx = context();
        send(&mut app, &ctx, vec![]);
        send(
            &mut app,
            &ctx,
            vec![shortcut(), egui::Event::Text("501".into())],
        );
        let tree = results(&mut app, &ctx);
        send(
            &mut app,
            &ctx,
            vec![target(&tree, "筛选文件名或路径", Action::Focus)],
        );
        drain(&mut app, &ctx);
        let mut select_last = pressed(Key::ArrowLeft);
        if let egui::Event::Key { modifiers, .. } = &mut select_last {
            modifiers.shift = true;
        }
        send(
            &mut app,
            &ctx,
            vec![egui::Event::Text("2028".into()), select_last],
        );
        let tree = results(&mut app, &ctx);
        assert_eq!(app.workspace_search.hits.len(), 1);
        match control {
            "重新搜索" => {
                let button = tree
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label() == Some(control))
                    .unwrap();
                let rect = button.1.bounds().unwrap();
                let point = egui::pos2(
                    (rect.x0 + rect.x1) as f32 * 0.5,
                    (rect.y0 + rect.y1) as f32 * 0.5,
                );
                for down in [true, false] {
                    send(&mut app, &ctx, mouse(point, down));
                    drain(&mut app, &ctx);
                }
            }
            "仅已打开" => {
                for _ in 0..2 {
                    send(&mut app, &ctx, vec![pressed(Key::Tab)]);
                    drain(&mut app, &ctx);
                }
                let tree = send(&mut app, &ctx, vec![]);
                assert_eq!(tree.focus, node(&tree, control));
                send(&mut app, &ctx, vec![pressed(Key::Enter)]);
            }
            _ => {
                send(&mut app, &ctx, vec![target(&tree, control, Action::Click)]);
            }
        }
        send(&mut app, &ctx, vec![egui::Event::Text("6".into())]);
        let tree = results(&mut app, &ctx);
        assert_eq!(app.command_query, "501", "{control}");
        let filter = node(&tree, "筛选文件名或路径");
        assert_eq!(tree.focus, filter, "{control}");
        assert_eq!(
            tree.nodes.iter().find(|n| n.0 == filter).unwrap().1.value(),
            Some("2026"),
            "{control}"
        );
        assert_eq!(app.session[0].content, "正文");
    }
}

#[test]
fn workspace_results_keep_similar_paths_and_graphemes_visible() {
    let dir = tempfile::tempdir().unwrap();
    let common = "春季候鸟栖息地调查与周边环境变化记录".repeat(3);
    let contents = "等风来e\u{301}xyz归巢\n";
    let mut app = isolated_app(dir.path());
    let mut paths = Vec::new();
    for (branch, side) in [("南堤", "东区"), ("北堤", "西区")] {
        let folder = dir.path().join(&common).join(branch).join("记录");
        fs::create_dir_all(&folder).unwrap();
        for title in ["周报.md".to_owned(), format!("{common}·{side}.md")] {
            let path = folder.join(title);
            fs::write(&path, contents).unwrap();
            paths.push(path);
        }
    }
    app.new_document();
    scan(&mut app, dir.path());
    app.state.show_sidebar = false;
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![shortcut(), egui::Event::Text("归巢".into())],
    );
    results(&mut app, &ctx);
    assert_eq!(app.workspace_search.hits.len(), 4);
    for width in [820., 358.] {
        let mut frame = || editor_frame_at_size(&mut app, &ctx, vec![], egui::vec2(width, 560.));
        for _ in 0..4 {
            frame();
        }
        let out = frame();
        let tree = out.platform_output.accesskit_update.as_ref().unwrap();
        for path in &paths {
            let title = path.file_name().unwrap().to_str().unwrap();
            let parent = path.parent().unwrap().strip_prefix(dir.path()).unwrap();
            let label = format!("{title} · 第 1 行，第 9 列 · {}", parent.display());
            node(tree, &label);
        }
        let glyphs = picker_text(&out);
        for (word, count) in [
            ("周报.md", 2),
            ("南堤", 2),
            ("北堤", 2),
            ("东区", 1),
            ("西区", 1),
            ("e\u{301}xyz归巢", 4),
        ] {
            assert_eq!(
                glyphs.matches(word).count(),
                count,
                "{width} {word} {glyphs}"
            );
        }
    }
    let chosen = app.workspace_search.hits[1].source.clone();
    send(
        &mut app,
        &ctx,
        vec![pressed(Key::ArrowDown), pressed(Key::Enter)],
    );
    drain(&mut app, &ctx);
    let doc = app.session.active().unwrap();
    assert!(chosen.matches(doc));
    assert_eq!(doc.content, contents);
}

#[test]
fn filtered_workspace_rows_show_the_matching_path_even_for_repeated_hits_in_one_file() {
    let dir = tempfile::tempdir().unwrap();
    let common = "候鸟观察记录".repeat(8);
    let parent = dir.path().join(&common).join("北堤").join("记录");
    fs::create_dir_all(&parent).unwrap();
    fs::write(parent.join(format!("{common}·冬季.md")), "归巢\n归巢").unwrap();
    fs::write(dir.path().join("其他.md"), "归巢").unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    scan(&mut app, dir.path());
    app.state.show_sidebar = false;
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![shortcut(), egui::Event::Text("归巢".into())],
    );
    let tree = results(&mut app, &ctx);
    assert_eq!(app.workspace_search.hits.len(), 3);
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "筛选文件名或路径", Action::Focus)],
    );
    drain(&mut app, &ctx);
    send(&mut app, &ctx, vec![egui::Event::Text("北堤 冬季".into())]);
    results(&mut app, &ctx);
    assert_eq!(app.workspace_search.hits.len(), 2);
    let out = editor_frame_at_size(&mut app, &ctx, vec![], egui::vec2(820., 560.));
    let text = picker_text(&out);
    for word in ["北堤", "冬季"] {
        assert_eq!(text.matches(word).count(), 2, "{word} {text}");
    }
}

#[test]
fn workspace_file_filters_and_a_result_fit_the_zoomed_minimum_window() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("海岸日记.md"), "春风".repeat(20)).unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    scan(&mut app, dir.path());
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![shortcut(), egui::Event::Text("春风".into())],
    );
    results(&mut app, &ctx);
    ctx.set_zoom_factor(2.);
    let size = egui::vec2(410., 280.);
    for dark in [false, true] {
        app.state.dark = dark;
        apply_theme(&ctx, dark);
        for _ in 0..6 {
            editor_frame_at_size(&mut app, &ctx, vec![], size);
        }
        let tree = editor_frame_at_size(&mut app, &ctx, vec![], size)
            .platform_output
            .accesskit_update
            .unwrap();
        let rows = |tree: &TreeUpdate| {
            tree.nodes
                .iter()
                .filter(|(_, n)| n.role() == Role::ListBoxOption)
                .map(|(_, n)| (n.position_in_set().unwrap(), n.bounds().unwrap().height()))
                .collect::<Vec<_>>()
        };
        assert_eq!(rows(&tree), [(1, 54.)]);
        let mut seen = Vec::new();
        for name in [
            "搜索正文",
            "区分英文字母大小写",
            "重新搜索",
            "筛选文件名或路径",
            "清除文件筛选",
            "仅已打开",
            "海岸日记.md · 第 1 行，第 1 列",
        ] {
            let id = node(&tree, name);
            let rect = tree
                .nodes
                .iter()
                .find(|n| n.0 == id)
                .unwrap()
                .1
                .bounds()
                .unwrap();
            assert!(
                rect.x0 >= 0. && rect.y0 >= 0. && rect.x1 <= 410. && rect.y1 <= 280.,
                "{name} {rect:?}"
            );
            for &(other, prev) in &seen {
                assert!(rect.intersect(prev).area() <= 0., "{other} overlaps {name}");
            }
            seen.push((name, rect));
        }
        // A single row fits. Moving the keyboard selection should reveal
        // the next row in full and retire the old click target.
        let mut step = |key| {
            editor_frame_at_size(&mut app, &ctx, vec![pressed(key)], size);
            let out = editor_frame_at_size(&mut app, &ctx, vec![], size);
            rows(out.platform_output.accesskit_update.as_ref().unwrap())
        };
        assert_eq!(step(Key::ArrowDown), [(2, 54.)]);
        assert_eq!(step(Key::ArrowUp), [(1, 54.)]);
    }
}

#[test]
fn workspace_search_navigation_keeps_the_query_caret_and_fits_narrow_windows() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.insert_text(&"春天呢\n".repeat(20), EditKind::Other);
    app.queue_editor_selection(0..0);
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![shortcut(), egui::Event::Text("春天".into())],
    );
    results(&mut app, &ctx);
    for (width, height) in [(410., 493.), (358., 384.)] {
        let mut frame = |events| {
            editor_frame_at_size(&mut app, &ctx, events, egui::vec2(width, height))
                .platform_output
                .accesskit_update
                .unwrap()
        };
        for _ in 0..5 {
            frame(vec![]);
        }
        let tree = frame(vec![]);
        // The native fonts give the heading and query different heights on
        // each OS. Check all exposed rows against the real viewport, not a
        // fixed count or a filtered subset that could hide clipped options.
        let mut rows: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::ListBoxOption)
            .map(|(_, n)| n.bounds().expect("each result needs a focus target"))
            .collect();
        rows.sort_by(|a, b| a.y0.total_cmp(&b.y0));
        assert!(rows.len() >= 2, "{width} {rows:?}");
        assert!(rows.windows(2).all(|pair| pair[0].y1 <= pair[1].y0));
        for rect in &rows {
            assert!(
                rect.x0 > 6.
                    && rect.x1 < f64::from(width) - 6.
                    && rect.y0 > 100.
                    && rect.y1 - rect.y0 >= 53.,
                "{rect:?}"
            );
        }
        // Leave room for the footer, but less than a whole extra unused row.
        let space = f64::from(height) - rows.last().unwrap().y1;
        assert!((60.0..124.0).contains(&space), "{width} {rows:?}");
    }
    send(&mut app, &ctx, vec![pressed(Key::ArrowUp)]);
    send(&mut app, &ctx, vec![egui::Event::Text("呢".into())]);
    results(&mut app, &ctx);
    assert_eq!(app.command_query, "春天呢");
    assert_eq!(app.command_selected, Some(0));
    assert_eq!(app.workspace_search.hits.len(), 20);
}

#[test]
fn workspace_search_safely_reveals_source_only_matches_and_long_documents() {
    for (mode, source, expected) in [
        (
            ViewMode::Hybrid,
            "| 名称 | 数量 |\n| --- | --- |\n| 候鸟 | 2 |".into(),
            ViewMode::Edit,
        ),
        (
            ViewMode::Hybrid,
            "```候鸟\ncode\n```".into(),
            ViewMode::Edit,
        ),
        (ViewMode::Preview, "# 候鸟\n".into(), ViewMode::Edit),
        (
            ViewMode::Split,
            format!("{}\n\n最后一行的候鸟。", "枯草与芦苇\n\n".repeat(1600)),
            ViewMode::Split,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        app.new_document();
        app.state.view_mode = mode;
        let at = source[..source.find("候鸟").unwrap()].chars().count();
        app.insert_text(&source, EditKind::Other);
        app.queue_editor_selection(0..0);
        let ctx = context();
        send(&mut app, &ctx, vec![]);
        send(
            &mut app,
            &ctx,
            vec![shortcut(), egui::Event::Text("候鸟".into())],
        );
        results(&mut app, &ctx);
        send(&mut app, &ctx, vec![pressed(Key::Enter)]);
        drain(&mut app, &ctx);
        assert_eq!(app.state.view_mode, expected, "{mode:?}");
        assert_eq!(app.active_selection(0), at..at + 2);
        assert_eq!(app.session[0].content, source);
    }
}

#[test]
fn workspace_search_invalidates_previous_results_before_enter_or_a_stale_click() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.insert_text("文稿包含鹭鸟", EditKind::Other);
    app.queue_editor_selection(0..0);
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![shortcut(), egui::Event::Text("鹭鸟".into())],
    );
    let old = results(&mut app, &ctx);
    let stale = target(&old, "未命名.md · 第 1 行，第 5 列 · 未保存", Action::Click);
    app.session[0].commit_edit(EditKind::Other, None, None, "鹭鸟改变位置".into());
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    assert!(app.workspace_search.open);
    results(&mut app, &ctx);
    send(&mut app, &ctx, vec![stale]);
    drain(&mut app, &ctx);
    assert!(app.workspace_search.open);
    assert_eq!(app.workspace_search.hits[0].selection, 0..2);
    send(&mut app, &ctx, vec![command_key(Key::P)]);
    drain(&mut app, &ctx);
    assert!(!app.workspace_search.open);
    assert!(app.quick_open.is_some());
    assert!(app.command_query.is_empty());
}

#[test]
fn workspace_search_deleted_targets_do_not_fall_back_to_the_regular_open_queue() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.md");
    fs::write(&path, "查找文本").unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.insert_text("保留内容", EditKind::Other);
    app.queue_editor_selection(1..1);
    let token = app.session[0].snapshot_token();
    scan(&mut app, dir.path());
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![shortcut(), egui::Event::Text("查找".into())],
    );
    results(&mut app, &ctx);
    fs::remove_file(&path).unwrap();
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    drain(&mut app, &ctx);
    assert_eq!(app.session[0].snapshot_token(), token);
    assert_eq!(app.active_selection(0), 1..1);
    assert!(app.status.contains("重新搜索"), "{}", app.status);
    let tree = send(&mut app, &ctx, vec![]);
    assert!(
        !tree
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some("重试打开文稿"))
    );
}
