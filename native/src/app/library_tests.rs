use super::panel_input::*;
use super::*;
use crate::app::library::WorkspaceAction;
use egui::accesskit::{Action, TreeUpdate};

fn finish_scan(app: &mut RuporaApp) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.library.loader.target().is_some() {
        app.poll_background();
        assert!(Instant::now() < deadline, "workspace scan did not complete");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn shelf(app: &mut RuporaApp, ctx: &Context, events: Vec<egui::Event>) -> TreeUpdate {
    ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(820., 560.),
            )),
            events,
            ..Default::default()
        },
        |ui| app.sidebar(ui),
    )
    .platform_output
    .accesskit_update
    .unwrap()
}

fn focused(tree: &TreeUpdate) -> &str {
    let (_, node) = tree
        .nodes
        .iter()
        .find(|(id, _)| *id == tree.focus)
        .expect("focus must remain in the shelf");
    let bounds = node.bounds().unwrap();
    assert!(
        bounds.y0 >= 110. && bounds.y1 <= 560.,
        "focused {:?} at {bounds:?}",
        node.label()
    );
    node.label().unwrap()
}

#[test]
fn loading_failures_keep_the_old_root_and_retry_without_hiding_newer_messages() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let new = root.join("later");
    let ctx = context();
    let mut app = isolated_app(root);
    app.new_document();
    app.open_workspace(root.to_owned());
    assert!(app.workspace.is_none());
    finish_scan(&mut app);
    app.open_workspace(new.clone());
    let busy = shelf(&mut app, &ctx, vec![]);
    node(&busy, "取消读取工作区");
    app.status = "另一个操作的结果".into();
    finish_scan(&mut app);
    assert_eq!(app.status, "另一个操作的结果");
    assert_eq!(app.state.workspace_root.as_deref(), Some(root));
    assert_eq!(app.workspace.as_ref().unwrap().root, root);
    let failed = shelf(&mut app, &ctx, vec![]);
    fs::create_dir(&new).unwrap();
    fs::write(new.join("文稿.md"), "body").unwrap();
    shelf(
        &mut app,
        &ctx,
        vec![target(&failed, "重试读取工作区", Action::Click)],
    );
    finish_scan(&mut app);
    assert_eq!(app.state.workspace_root.as_ref(), Some(&new));
    let loaded = shelf(&mut app, &ctx, vec![]);
    node(&loaded, "文稿.md");
    assert!(
        !loaded
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some("重试读取工作区"))
    );

    app.open_workspace(root.to_owned());
    app.handle_workspace_action(WorkspaceAction::Cancel);
    assert_eq!(app.state.workspace_root.as_ref(), Some(&new));
    app.open_workspace(root.to_owned());
    app.handle_workspace_action(WorkspaceAction::Close);
    app.poll_background();
    assert!(app.workspace.is_none() && app.state.workspace_root.is_none());
    assert!(app.library.loader.target().is_none());
    assert_eq!(app.session.documents().len(), 1);
}

#[test]
fn large_shelves_keep_focus_visible_and_open_the_correct_file_across_virtual_rows() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let mut app = isolated_app(root);
    app.new_document();
    app.workspace = Some(Workspace {
        root: root.to_owned(),
        entries: (0..20_000)
            .map(|i| {
                let name = format!("随笔 {i:05}.md");
                WorkspaceEntry {
                    path: root.join(&name),
                    name,
                    children: vec![],
                    is_dir: false,
                }
            })
            .collect(),
        truncated: false,
        skipped_directories: 0,
    });
    fs::write(root.join("随笔 19999.md"), "last").unwrap();
    let ctx = context();
    let tree = shelf(&mut app, &ctx, vec![]);
    assert!(
        tree.nodes.len() < 160,
        "rendered {} nodes",
        tree.nodes.len()
    );
    shelf(
        &mut app,
        &ctx,
        vec![target(&tree, "随笔 00000.md", Action::Focus)],
    );
    for (key, expected) in [
        (Key::ArrowDown, "随笔 00001.md"),
        (Key::End, "随笔 19999.md"),
        (Key::ArrowUp, "随笔 19998.md"),
        (Key::Home, "随笔 00000.md"),
    ] {
        shelf(&mut app, &ctx, vec![pressed(key)]);
        let after = shelf(&mut app, &ctx, vec![]);
        assert_eq!(focused(&after), expected, "{key:?}");
        assert!(after.nodes.len() < 160);
    }
    for i in 1..=24 {
        shelf(&mut app, &ctx, vec![pressed(Key::Tab)]);
        let after = shelf(&mut app, &ctx, vec![]);
        assert_eq!(focused(&after), format!("随笔 {i:05}.md"));
    }
    for key in [Key::PageDown, Key::PageUp, Key::End] {
        shelf(&mut app, &ctx, vec![pressed(key)]);
        let after = shelf(&mut app, &ctx, vec![]);
        let name = focused(&after);
        match key {
            Key::PageDown => assert!(name > "随笔 00024.md"),
            Key::PageUp => assert_eq!(name, "随笔 00024.md"),
            _ => assert_eq!(name, "随笔 19999.md"),
        }
    }
    shelf(&mut app, &ctx, vec![pressed(Key::Enter)]);
    assert_eq!(app.session.active().unwrap().content, "last");
}

#[test]
fn expanded_folders_keep_their_identity_after_a_refresh_and_keyboard_navigation() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    for name in ["甲", "乙"] {
        fs::create_dir(root.join(name)).unwrap();
        fs::write(root.join(name).join("同名.md"), name).unwrap();
    }
    let mut app = isolated_app(root);
    app.open_workspace(root.to_owned());
    finish_scan(&mut app);
    let ctx = context();
    let initial = shelf(&mut app, &ctx, vec![]);
    shelf(&mut app, &ctx, vec![target(&initial, "甲", Action::Focus)]);
    shelf(&mut app, &ctx, vec![pressed(Key::ArrowRight)]);
    let expanded = shelf(&mut app, &ctx, vec![]);
    let id = node(&expanded, "同名.md");
    fs::create_dir(root.join("ABC")).unwrap();
    fs::write(root.join("ABC/test.md"), "another").unwrap();
    app.open_workspace(root.to_owned());
    finish_scan(&mut app);
    let refreshed = shelf(&mut app, &ctx, vec![]);
    assert_eq!(node(&refreshed, "同名.md"), id);
    shelf(&mut app, &ctx, vec![pressed(Key::ArrowRight)]);
    assert_eq!(focused(&shelf(&mut app, &ctx, vec![])), "同名.md");
    shelf(&mut app, &ctx, vec![pressed(Key::ArrowLeft)]);
    assert_eq!(focused(&shelf(&mut app, &ctx, vec![])), "甲");
    shelf(&mut app, &ctx, vec![pressed(Key::ArrowLeft)]);
    let collapsed = shelf(&mut app, &ctx, vec![]);
    assert!(
        !collapsed
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some("同名.md"))
    );
}

#[test]
fn nested_shelf_rows_follow_collapses_and_a_replaced_workspace() {
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("一");
    let second = directory.path().join("二");
    for (root, content) in [(&first, "first"), (&second, "second")] {
        let dir = root.join("年鉴").join("春季");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("观察.md"), content).unwrap();
        fs::write(root.join("索引.md"), "index").unwrap();
    }
    let mut app = isolated_app(directory.path());
    let ctx = context();
    let mut previous = None;
    for root in [first, second] {
        app.open_workspace(root);
        finish_scan(&mut app);
        let initial = shelf(&mut app, &ctx, vec![]);
        assert!(
            !initial
                .nodes
                .iter()
                .any(|(_, row)| row.label() == Some("春季"))
        );
        shelf(
            &mut app,
            &ctx,
            vec![target(&initial, "年鉴", Action::Focus)],
        );
        for (key, name) in [
            (Key::ArrowRight, "年鉴"),
            (Key::ArrowRight, "春季"),
            (Key::ArrowRight, "春季"),
            (Key::ArrowRight, "观察.md"),
            (Key::ArrowLeft, "春季"),
            (Key::ArrowLeft, "春季"),
            (Key::ArrowDown, "索引.md"),
            (Key::ArrowUp, "春季"),
            (Key::ArrowLeft, "年鉴"),
            (Key::ArrowLeft, "年鉴"),
            (Key::ArrowDown, "索引.md"),
            (Key::Home, "年鉴"),
            (Key::ArrowRight, "年鉴"),
            (Key::ArrowRight, "春季"),
            (Key::ArrowRight, "春季"),
            (Key::ArrowRight, "观察.md"),
        ] {
            shelf(&mut app, &ctx, vec![pressed(key)]);
            let tree = shelf(&mut app, &ctx, vec![]);
            assert_eq!(focused(&tree), name, "{key:?}");
        }
        let leaf = node(&shelf(&mut app, &ctx, vec![]), "观察.md");
        assert_ne!(previous, Some(leaf));
        previous = Some(leaf);
    }
    shelf(&mut app, &ctx, vec![pressed(Key::Enter)]);
    assert_eq!(app.session.active().unwrap().content, "second");
}

fn send(app: &mut RuporaApp, ctx: &Context, events: Vec<egui::Event>) -> TreeUpdate {
    let output = editor_frame_at_size(app, ctx, events, egui::vec2(820., 560.));
    drain_ordered_input(app, ctx);
    output.platform_output.accesskit_update.unwrap()
}

#[test]
fn quick_open_picker_exposes_only_visible_results_and_wraps_to_the_last_file() {
    let directory = tempfile::tempdir().unwrap();
    for i in 0..32 {
        fs::write(directory.path().join(format!("书稿{i:02}.md")), "正文").unwrap();
    }
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.open_workspace(directory.path().to_owned());
    finish_scan(&mut app);
    app.state.show_sidebar = false;
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![command_key(Key::P), egui::Event::Text("书稿".into())],
    );
    for (step, name) in [("first", "书稿00.md"), ("last", "书稿31.md")] {
        if step == "last" {
            send(&mut app, &ctx, vec![pressed(Key::ArrowUp)]);
        }
        let tree = send(&mut app, &ctx, vec![]);
        let rows: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == egui::accesskit::Role::ListBoxOption)
            .collect();
        assert!(
            !rows.is_empty() && rows.len() < 10,
            "{} exposed",
            rows.len()
        );
        assert!(
            rows.iter()
                .all(|(_, n)| n.bounds().is_some_and(|r| r.y0 > 90. && r.y1 < 535.))
        );
        let active = rows
            .iter()
            .find(|(_, n)| n.is_selected() == Some(true))
            .unwrap();
        assert_eq!(active.1.label(), Some(name));
        assert_eq!(
            active.1.position_in_set(),
            Some(if step == "first" { 1 } else { 32 })
        );
        assert_eq!(tree.focus, node(&tree, "搜索文稿和文件"));
    }
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    assert!(
        app.session
            .active()
            .unwrap()
            .path
            .as_ref()
            .unwrap()
            .ends_with("书稿31.md")
    );
}

#[test]
fn quick_open_paints_the_different_parts_of_long_titles_and_directories() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.state.show_sidebar = false;
    let common = "春季候鸟栖息地调查与周边环境变化记录".repeat(3);
    for (branch, shore) in [("东区", "南岸"), ("西区", "北岸")] {
        let folder = directory.path().join(format!("{common}·{branch}"));
        app.state.recent_files.push(folder.join("周报.md"));
        app.state
            .recent_files
            .push(folder.join(format!("{common}·{shore}.md")));
    }
    let ctx = context();
    app.open_quick_open();
    let frame =
        |app: &mut RuporaApp| editor_frame_at_size(app, &ctx, vec![], egui::vec2(820., 560.));
    frame(&mut app);
    let out = frame(&mut app);
    let list = out.platform_output.accesskit_update.as_ref().unwrap();
    for path in &app.state.recent_files {
        assert!(list.nodes.iter().any(|(_, n)| {
            n.role() == egui::accesskit::Role::ListBoxOption
                && n.label() == path.file_name().unwrap().to_str()
                && n.description()
                    .is_some_and(|desc| desc.ends_with(&path.display().to_string()))
        }));
    }
    let visible = picker_text(&out);
    for distinctive in ["南岸", "北岸", "东区", "西区"] {
        assert!(visible.contains(distinctive), "{distinctive}: {visible}");
    }
}

#[test]
fn single_filtered_result_keeps_the_matching_name_and_parent_visible() {
    let directory = tempfile::tempdir().unwrap();
    let common = "春季候鸟栖息地调查与周边环境变化记录".repeat(3);
    let parent = directory.path().join(format!("{common}·西区"));
    for (query, folder) in [
        ("西区 南", &parent),
        ("南", &directory.path().join(&common).join("西区")),
    ] {
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.state.show_sidebar = false;
        let title = format!("{common}·南岸·跟踪笔记.md");
        app.state.recent_files.push(folder.join(&title));
        app.state
            .recent_files
            .push(folder.join(format!("{common}·北岸·跟踪笔记.md")));
        let ctx = context();
        app.open_quick_open();
        send(&mut app, &ctx, vec![]);
        send(&mut app, &ctx, vec![egui::Event::Text(query.into())]);
        let out = editor_frame_at_size(&mut app, &ctx, vec![], egui::vec2(820., 560.));
        let tree = out.platform_output.accesskit_update.as_ref().unwrap();
        let mut results = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::ListBoxOption);
        assert_eq!(results.next().unwrap().1.label(), Some(title.as_str()));
        assert!(results.next().is_none());
        let painted = picker_text(&out);
        assert!(
            painted.contains("南岸") && painted.contains("西区"),
            "{query}: {painted}"
        );
    }
}

#[test]
fn shelf_displays_distinct_sibling_names_without_shortening_their_accessible_labels() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    let names = ["南岸", "北岸"]
        .map(|branch| format!("湖岸记录·春季候鸟栖息地调查与周边环境变化·{branch}.md"));
    for name in &names {
        fs::write(directory.path().join(name), "观察").unwrap();
    }
    app.open_workspace(directory.path().to_owned());
    finish_scan(&mut app);
    let ctx = context();
    let out = editor_frame_at_size(&mut app, &ctx, vec![], egui::vec2(820., 560.));
    let list = out.platform_output.accesskit_update.as_ref().unwrap();
    for name in &names {
        node(list, name);
    }
    let visible = shown_text(&out);
    assert!(
        visible.contains("南岸") && visible.contains("北岸"),
        "{visible}"
    );
}

#[test]
fn quick_open_preserves_custom_shortcuts_and_rejects_duplicate_assignments() {
    let mut storage = TestAppStorage::default();
    let mut state = PersistedState::default();
    state.key_bindings.find = "Cmd+P".to_owned();
    eframe::set_value(&mut storage, APP_STATE_KEY, &state);
    let mut bindings = restore_persisted_state(Some(&storage)).key_bindings;
    assert_eq!(bindings.find, "Cmd+P");
    assert_ne!(bindings.quick_open, "Ctrl+P");
    assert!(shortcuts::shortcut_error(&mut bindings).is_none());
    bindings.quick_open = "Ctrl+P".into();
    assert!(shortcuts::shortcut_error(&mut bindings).is_some());
    let old: KeyBindings = serde_json::from_str(r#"{"save":"F8"}"#).unwrap();
    assert_eq!(old.quick_open, "Ctrl+P");
}

#[test]
fn quick_open_finds_decomposed_names_without_rewriting_the_file_path() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let file = root.join("Cafe\u{301}.md");
    fs::write(&file, "来自原路径🙂").unwrap();
    let mut app = isolated_app(root);
    app.new_document();
    app.open_workspace(root.to_owned());
    finish_scan(&mut app);

    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![command_key(Key::P), egui::Event::Text("CAFÉ".into())],
    );
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    assert!(app.quick_open.is_none());
    let doc = app.session.active().unwrap();
    assert_eq!(doc.content, "来自原路径🙂");
    assert_eq!(
        fs::canonicalize(doc.path.as_ref().unwrap()).unwrap(),
        fs::canonicalize(&file).unwrap()
    );
}

#[test]
fn quick_open_chooses_by_path_and_keeps_immediate_input_in_the_correct_document() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        for folder in ["春天", "秋天"] {
            fs::create_dir(root.join(folder)).unwrap();
            fs::write(root.join(folder).join("读书笔记.md"), folder).unwrap();
        }
        let mut app = isolated_app(root);
        app.new_document();
        app.state.view_mode = mode;
        app.queue_editor_selection(0..0);
        app.open_workspace(root.to_owned());
        finish_scan(&mut app);
        let ctx = context();
        send(&mut app, &ctx, vec![]);
        send(
            &mut app,
            &ctx,
            vec![
                egui::Event::Text("前".into()),
                command_key(Key::P),
                egui::Event::Text("读书".into()),
            ],
        );
        assert_eq!(app.session[0].content, "前", "{mode:?}");
        assert_eq!(app.command_query, "读书", "{mode:?}");
        assert_eq!(ctx.memory(|m| m.focused()), Some(quick_open::query_id()));
        let list = send(&mut app, &ctx, vec![]);
        let mut options: Vec<_> = list
            .nodes
            .iter()
            .filter(|(_, node)| {
                node.role() == egui::accesskit::Role::ListBoxOption
                    && node.label() == Some("读书笔记.md")
            })
            .collect();
        assert_eq!(options.len(), 2);
        options.sort_by(|a, b| {
            a.1.bounds()
                .unwrap()
                .y0
                .total_cmp(&b.1.bounds().unwrap().y0)
        });
        assert!(options[0].1.description().unwrap().contains("春天"));
        assert!(options[1].1.description().unwrap().contains("秋天"));
        send(
            &mut app,
            &ctx,
            vec![
                pressed(Key::ArrowDown),
                pressed(Key::Enter),
                egui::Event::Text("后".into()),
            ],
        );
        assert!(app.quick_open.is_none());
        assert_eq!(app.session[0].content, "前", "{mode:?}");
        assert_eq!(app.session.documents().len(), 2);
        let doc = app.session.active().unwrap();
        assert!(doc.path.as_ref().unwrap().ends_with("秋天/读书笔记.md"));
        assert!(doc.content.contains('后'), "{mode:?} {:?}", doc.content);
        assert_eq!(doc.content.replace('后', ""), "秋天");
    }
}

#[test]
fn quick_open_deduplicates_open_files_and_uses_document_identity_for_dirty_drafts() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let first = root.join("共享.md");
    let recent = root.join("最近.md");
    fs::write(&first, "disk").unwrap();
    fs::write(&recent, "recent").unwrap();
    let mut app = isolated_app(root);
    app.state.view_mode = ViewMode::Edit;
    app.open_workspace(root.to_owned());
    finish_scan(&mut app);
    app.open_paths([first.clone()]);
    app.state.recent_files.push(recent.clone());
    app.new_document();
    let draft = app.session.active_id().unwrap();
    app.insert_text("草稿🙂", EditKind::Typing);
    app.select_document(0);
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(&mut app, &ctx, vec![command_key(Key::P)]);
    let tree = send(&mut app, &ctx, vec![]);
    let options: Vec<_> = tree
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == egui::accesskit::Role::ListBoxOption)
        .collect();
    assert_eq!(
        options.len(),
        3,
        "one draft, one open file, one recent file"
    );
    let selected: Vec<_> = options
        .iter()
        .filter(|(_, n)| n.is_selected() == Some(true))
        .collect();
    assert_eq!(selected.len(), 1);
    assert!(selected[0].1.description().unwrap().contains("未保存"));
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    assert_eq!(app.session.active_id(), Some(draft));
    assert_eq!(app.session.active().unwrap().content, "草稿🙂");
    assert_eq!(app.session.documents().len(), 2);
}

#[test]
fn quick_open_ime_confirm_does_not_open_a_file_and_escape_returns_to_typing() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    fs::write(root.join("中文.md"), "disk").unwrap();
    let mut app = isolated_app(root);
    app.state.view_mode = ViewMode::Edit;
    app.new_document();
    app.open_workspace(root.to_owned());
    finish_scan(&mut app);
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    send(&mut app, &ctx, vec![command_key(Key::P)]);
    send(
        &mut app,
        &ctx,
        vec![
            egui::Event::Ime(egui::ImeEvent::Commit("中文".into())),
            pressed(Key::Enter),
        ],
    );
    assert_eq!(app.command_query, "中文");
    assert!(app.quick_open.is_some());
    assert!(app.session[0].path.is_none());
    send(
        &mut app,
        &ctx,
        vec![pressed(Key::Escape), egui::Event::Text("正文".into())],
    );
    assert_eq!(app.session[0].content, "正文");
    assert!(app.quick_open.is_none());
}

#[test]
fn quick_open_does_not_retarget_enter_when_a_refresh_removes_the_selected_file() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let first = root.join("文稿A.md");
    fs::write(&first, "first").unwrap();
    fs::write(root.join("文稿B.md"), "second").unwrap();
    let mut app = isolated_app(root);
    app.new_document();
    app.open_workspace(root.to_owned());
    finish_scan(&mut app);
    let ctx = context();
    let shelf_tree = shelf(&mut app, &ctx, vec![]);
    shelf(
        &mut app,
        &ctx,
        vec![target(&shelf_tree, "快速打开", Action::Click)],
    );
    assert!(app.quick_open.is_some());
    send(&mut app, &ctx, vec![]);
    send(&mut app, &ctx, vec![egui::Event::Text("文稿".into())]);
    assert_eq!(app.command_selected, Some(0));
    fs::remove_file(&first).unwrap();
    app.open_workspace(root.to_owned());
    finish_scan(&mut app);
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    assert!(app.quick_open.is_some());
    assert!(app.command_selected.is_none());
    assert!(app.session.active().unwrap().path.is_none());
    send(&mut app, &ctx, vec![pressed(Key::ArrowDown)]);
    let mut release = pressed(Key::Enter);
    if let egui::Event::Key { pressed, .. } = &mut release {
        *pressed = false;
    }
    send(&mut app, &ctx, vec![release, pressed(Key::Enter)]);
    assert_eq!(app.session.active().unwrap().content, "second");
}

#[test]
fn quick_open_lists_one_result_for_an_alias_and_the_canonical_open_document() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    fs::create_dir(root.join("nested")).unwrap();
    let alias = root.join("nested").join("..");
    fs::write(root.join("笔记.md"), "disk").unwrap();
    let mut app = isolated_app(root);
    app.open_workspace(alias.clone());
    finish_scan(&mut app);
    app.open_paths([root.join("笔记.md")]);
    let document = app.session.active().unwrap().id();
    app.insert_text("本地", EditKind::Typing);
    app.state.recent_files.push(alias.join("笔记.md"));
    app.open_quick_open();
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    let tree = send(&mut app, &ctx, vec![]);
    let results = tree
        .nodes
        .iter()
        .filter(|(_, node)| {
            node.role() == egui::accesskit::Role::ListBoxOption && node.label() == Some("笔记.md")
        })
        .count();
    assert_eq!(results, 1);
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    assert_eq!(app.session.active_id(), Some(document));
    assert!(app.session.active().unwrap().content.contains("本地"));
    assert_eq!(fs::read_to_string(root.join("笔记.md")).unwrap(), "disk");
}

#[test]
fn dropping_a_folder_with_an_attachment_uses_the_new_folder_while_loading() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let old = root.join("旧");
    let new = root.join("新");
    fs::create_dir(&old).unwrap();
    fs::create_dir(&new).unwrap();
    let image = new.join("a b.png");
    fs::write(&image, "").unwrap();
    let mut app = isolated_app(root);
    app.new_document();
    app.open_workspace(old);
    finish_scan(&mut app);
    let ctx = context();
    let dropped_files = [image, new.clone()]
        .into_iter()
        .map(|path| egui::DroppedFile {
            path: Some(path),
            ..Default::default()
        })
        .collect();
    let _ = ctx.run_ui(
        egui::RawInput {
            dropped_files,
            ..Default::default()
        },
        |ui| app.handle_dropped_files(ui.ctx()),
    );
    assert!(
        app.session[0].content.contains("](a%20b.png)"),
        "{}",
        app.session[0].content
    );
    finish_scan(&mut app);
    assert_eq!(app.state.workspace_root, Some(new));
}
