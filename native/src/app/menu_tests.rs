use super::*;
use egui::{Event, accesskit::TreeUpdate};
use panel_input::{context, pressed, send};

fn button(tree: &TreeUpdate, prefix: &str) -> egui::Pos2 {
    let bounds = tree
        .nodes
        .iter()
        .rev()
        .find(|(_, n)| {
            n.role() == egui::accesskit::Role::Button
                && n.label().is_some_and(|s| s.starts_with(prefix))
        })
        .unwrap_or_else(|| {
            panic!(
                "missing {prefix}: {:?}",
                tree.nodes
                    .iter()
                    .filter_map(|(_, n)| n.label())
                    .collect::<Vec<_>>()
            )
        })
        .1
        .bounds()
        .unwrap();
    assert!(
        bounds.x0 >= 0. && bounds.y0 >= 0. && bounds.x1 <= 820. && bounds.y1 <= 560.,
        "{prefix} {bounds:?}"
    );
    egui::pos2(
        ((bounds.x0 + bounds.x1) * 0.5) as f32,
        ((bounds.y0 + bounds.y1) * 0.5) as f32,
    )
}

fn click(app: &mut RuporaApp, ctx: &Context, pos: egui::Pos2) -> TreeUpdate {
    for pressed in [true, false] {
        send(
            app,
            ctx,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    send(app, ctx, vec![])
}

fn menu(root: &Path, dark: bool) -> (RuporaApp, Context, TreeUpdate) {
    let mut app = isolated_app(root);
    app.new_document();
    app.state.dark = dark;
    app.state.show_sidebar = !dark;
    app.state.view_mode = ViewMode::Edit;
    app.state.key_bindings.open_file = "F8".to_owned();
    app.insert_text("山水", EditKind::Other);
    app.queue_editor_selection(0..2);
    let ctx = context();
    apply_theme(&ctx, dark);
    send(&mut app, &ctx, vec![]);
    let tree = send(&mut app, &ctx, vec![]);
    let pos = button(&tree, "更多操作");
    let tree = click(&mut app, &ctx, pos);
    (app, ctx, tree)
}

#[test]
fn update_details_distinguish_the_signed_manifest_from_the_download() {
    let info = updater::UpdateInfo {
        version: semver::Version::new(2, 1, 0),
        page_url: format!("{}/tag/v2.1.0", updater::RELEASES_URL),
        notes: "\n## 新版文稿架\n\n后续说明".into(),
        target: "x86_64-pc-windows-msvc".into(),
        artifacts: vec![updater::UpdateArtifact {
            name: "rupora.exe".into(),
            url: "https://example.test/rupora.exe".into(),
            sha256: "1".repeat(64),
            size: 1024,
        }],
    };
    assert_eq!(ReleasePage::All.url(Some(&info)), updater::RELEASES_URL);
    assert_eq!(ReleasePage::Update.url(Some(&info)), info.page_url);
    assert_eq!(ReleasePage::Update.url(None), updater::RELEASES_URL);

    let ctx = context();
    let out = ctx.run_ui(Default::default(), |ui| {
        assert!(!RuporaApp::update_details(ui, &info));
    });
    let painted = shown_text(&out);
    for text in [
        "2.1.0",
        "新版文稿架",
        "已验证更新清单签名",
        "1 个安装包",
        "下载后请核对 SHA-256",
    ] {
        assert!(painted.contains(text), "{painted}");
    }
    assert!(!painted.contains("##") && !painted.contains("后续说明"));
    button(
        out.platform_output.accesskit_update.as_ref().unwrap(),
        "打开新版本发布页",
    );
}

#[test]
fn update_limit_keeps_the_manual_link_and_gets_skipped_by_menu_navigation() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx, tree) = menu(dir.path(), true);
    let until = Instant::now() + Duration::from_secs(3530);
    app.background
        .start_update_check_with(move || Err(updater::CheckError::RateLimited(until)))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.background.poll().is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    let label = "检查更新 · 约 59 分钟后重试";
    let manual = "所有版本与校验信息";
    let group = click(&mut app, &ctx, button(&tree, "帮助"));
    button(&group, label);
    let item = |name| {
        group
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(name))
            .unwrap()
    };
    assert!(item(label).1.is_disabled());
    assert!(!item(manual).1.is_disabled());
    move_to(&mut app, &ctx, Key::Home, manual);
    send(&mut app, &ctx, vec![pressed(Key::Escape)]);

    app.open_command_palette();
    send(&mut app, &ctx, vec![]);
    let filtered = send(&mut app, &ctx, vec![Event::Text("检查更新".into())]);
    assert!(filtered.nodes.iter().any(|(_, n)| n.label() == Some(label)));
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    assert!(!app.command_palette_open);
    assert!(!app.background.update_check_running());
    assert!(app.status.contains("59 分钟后重试"));
    let limited = send(&mut app, &ctx, vec![]);
    assert!(limited.nodes.iter().any(|(_, n)| {
        n.value() == Some(label) && n.description() == Some(updater::LIMIT_HINT)
    }));
    app.status = "已保存文稿".to_owned();
    let saved = send(&mut app, &ctx, vec![]);
    assert!(
        saved
            .nodes
            .iter()
            .any(|(_, n)| n.value() == Some("已保存文稿"))
    );
    assert!(app.update_notice.is_none());
    assert!(app.background.update_retry_after().is_some());
    assert_eq!(app.session[0].content, "山水");
}

#[test]
fn update_status_does_not_relabel_an_installed_build_as_an_older_version() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.apply_update_result(Ok(UpdateStatus::Current {
        latest: semver::Version::new(1, 1, 0),
    }));
    assert!(app.status.contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn every_main_menu_group_and_insert_command_is_clickable_at_minimum_size() {
    for dark in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx, tree) = menu(dir.path(), dark);
        let mut previous = 0.;
        for item in [
            "新建文稿 ",
            "打开文件…",
            "快速打开…",
            "打开文件夹…",
            "保存与编码",
            "导出",
            "编辑与查找",
            "插入 ⏵",
            "格式 ⏵",
            "命令面板",
            "外观与导航",
            "扩展",
            "帮助",
        ] {
            let pos = button(&tree, item);
            assert!(pos.x > 520. && pos.y > previous + 20., "{item} {pos}");
            previous = pos.y;
        }
        assert!(tree.nodes.iter().any(|(_, n)| {
            n.label()
                .is_some_and(|s| s.starts_with("打开文件…") && s.contains("F8"))
        }));
        let items = click(&mut app, &ctx, button(&tree, "插入"));
        let mut last = 0.;
        for item in [
            "粘贴剪贴板图片",
            "可视化表格…",
            "插入或编辑链接…",
            "快速插入链接",
            "交叉引用…",
            "目录 [TOC]",
            "脚注",
        ] {
            let pos = button(&items, item);
            assert!(pos.x < 540. && pos.y > last + 20., "{item} {pos}");
            last = pos.y;
        }
        click(&mut app, &ctx, button(&items, "快速插入链接"));
        assert!(
            app.session[0].content.contains("[山水]("),
            "{}",
            app.session[0].content
        );
        app.undo_active();
        assert_eq!(app.session[0].content, "山水");
    }
}

#[test]
fn writing_menu_clicks_above_the_page_keep_the_active_selection() {
    for mode in [ViewMode::Hybrid, ViewMode::Edit, ViewMode::Split] {
        for dark in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = isolated_app(dir.path());
            app.new_document();
            app.state.view_mode = mode;
            app.state.show_sidebar = true;
            app.state.show_outline = false;
            app.state.dark = dark;
            let original = "# 湖岸记\n\nA**中文**🙂B\n\n甲🙂\n乙\n";
            app.insert_text(original, EditKind::Other);
            let start = original.split_once('中').unwrap().0.chars().count();
            app.queue_editor_selection(start..start + 1);
            let ctx = context();
            apply_theme(&ctx, dark);
            send(&mut app, &ctx, vec![]);
            let tree = send(&mut app, &ctx, vec![]);
            let menu = click(&mut app, &ctx, button(&tree, "更多操作"));
            let group = click(&mut app, &ctx, button(&menu, "外观与导航"));
            let action = if dark { "浅色" } else { "深色" };
            click(&mut app, &ctx, button(&group, action));
            assert_eq!(app.state.dark, !dark);
            assert!(!egui::Popup::is_any_open(&ctx));
            let mut extend = pressed(Key::ArrowRight);
            if let Event::Key { modifiers, .. } = &mut extend {
                modifiers.shift = true;
            }
            send(&mut app, &ctx, vec![extend]);
            assert_eq!(
                app.active_selection(0),
                start..start + 2,
                "{mode:?}, {action}"
            );
            send(&mut app, &ctx, vec![Event::Text("新".into())]);
            assert_eq!(app.session[0].content, original.replace("中文", "新"));
            app.undo_active();
            assert_eq!(app.session[0].content, original);
            assert_eq!(app.active_selection(0), start..start + 2);
        }
    }
}

#[test]
fn each_heading_button_has_an_accessible_name_and_changes_only_the_selected_paragraph() {
    for level in 1..=6 {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx, tree) = menu(dir.path(), level % 2 == 0);
        let items = click(&mut app, &ctx, button(&tree, "格式"));
        let pos = button(&items, &format!("标题 {level}"));
        click(&mut app, &ctx, pos);
        assert_eq!(
            app.session[0].content,
            format!("{} 山水", "#".repeat(level))
        );
        app.undo_active();
        assert_eq!(app.session[0].content, "山水");
    }
}

#[test]
fn escaping_the_more_menu_returns_the_keyboard_to_the_selected_text() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx, _) = menu(dir.path(), false);
    send(&mut app, &ctx, vec![pressed(Key::Escape)]);
    send(&mut app, &ctx, vec![]);
    assert!(!egui::Popup::is_any_open(&ctx));
    assert_eq!(app.active_selection(0), 0..2);
    send(&mut app, &ctx, vec![Event::Text("夏".into())]);
    assert_eq!(app.session[0].content, "夏");
}

fn find_with_caret(root: &Path, dark: bool, field: FindField) -> (RuporaApp, Context, TreeUpdate) {
    let (mut app, ctx, _) = menu(root, dark);
    send(&mut app, &ctx, vec![pressed(Key::Escape)]);
    let tree = place_find_caret(&mut app, &ctx, field);
    (app, ctx, tree)
}

fn place_find_caret(app: &mut RuporaApp, ctx: &Context, field: FindField) -> TreeUpdate {
    app.find_query = "原".into();
    app.open_find(field);
    send(app, ctx, vec![]);
    send(app, ctx, vec![Event::Text("春风".into())]);
    let tree = send(app, ctx, vec![pressed(Key::ArrowLeft)]);
    assert!(ctx.memory(|m| m.has_focus(field.id())));
    tree
}

#[track_caller]
fn assert_find_edit(app: &RuporaApp, field: FindField) {
    let value = match field {
        FindField::Query => &app.find_query,
        FindField::Replacement => &app.replace_query,
    };
    assert_eq!(value, "春和风");
    assert_eq!(app.session[0].content, "山水");
}

fn about(app: &mut RuporaApp, ctx: &Context, tree: &TreeUpdate) -> TreeUpdate {
    let group = click(app, ctx, button(tree, "帮助"));
    let dialog = click(app, ctx, button(&group, "关于 RUPORA"));
    assert!(app.about_open);
    assert!(!egui::Popup::is_any_open(ctx));
    dialog
}

#[test]
fn about_blocks_document_commands_and_restores_the_selection() {
    for pointer in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx, tree) = menu(dir.path(), pointer);
        let dialog = about(&mut app, &ctx, &tree);
        send(
            &mut app,
            &ctx,
            vec![
                command_key(Key::N),
                Event::Text("误".into()),
                Event::Ime(egui::ImeEvent::Commit("误".into())),
                command_key(Key::Z),
            ],
        );
        assert!(app.about_open);
        assert_eq!(app.session.documents().len(), 1);
        assert_eq!(app.session[0].content, "山水");
        assert!(!app.session[0].can_redo());
        if pointer {
            click(&mut app, &ctx, button(&dialog, "关闭"));
            send(&mut app, &ctx, vec![Event::Text("夏".into())]);
        } else {
            send(
                &mut app,
                &ctx,
                vec![pressed(Key::Escape), Event::Text("夏".into())],
            );
        }
        assert!(!app.about_open);
        assert_eq!(app.session[0].content, "夏");
        send(&mut app, &ctx, vec![command_key(Key::Z)]);
        assert_eq!(app.session[0].content, "山水");
    }
}

#[test]
fn about_from_the_palette_accepts_enter_without_leaking_input_to_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx, _) = menu(dir.path(), true);
    send(&mut app, &ctx, vec![pressed(Key::Escape)]);
    app.open_command_palette();
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![Event::Text("关于".into()), pressed(Key::Enter)],
    );
    // Holding the key that picked the command must not immediately dismiss it.
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    assert!(app.about_open && !app.command_palette_open);
    let mut release = pressed(Key::Enter);
    if let Event::Key { pressed, .. } = &mut release {
        *pressed = false;
    }
    send(&mut app, &ctx, vec![release]);
    send(&mut app, &ctx, vec![Event::Text("误".into())]);
    assert_eq!(app.session[0].content, "山水");
    send(
        &mut app,
        &ctx,
        vec![pressed(Key::Enter), Event::Text("冬".into())],
    );
    assert!(!app.about_open);
    assert_eq!(app.session[0].content, "冬");
}

#[test]
fn about_returns_the_next_character_to_the_original_find_caret() {
    for field in [FindField::Query, FindField::Replacement] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx, tree) = find_with_caret(dir.path(), false, field);
        let popup = click(&mut app, &ctx, button(&tree, "更多操作"));
        about(&mut app, &ctx, &popup);
        send(
            &mut app,
            &ctx,
            vec![pressed(Key::Escape), Event::Text("和".into())],
        );
        assert!(!app.about_open);
        assert!(app.find_open && ctx.memory(|m| m.has_focus(field.id())));
        assert_find_edit(&app, field);
    }
}

#[test]
fn appearance_menu_returns_pointer_and_keyboard_choices_to_the_selection() {
    for (setting, key) in [
        ("深色", None),
        ("大纲", Some(Key::Enter)),
        ("文稿架", Some(Key::Space)),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx, tree) = menu(dir.path(), false);
        let outline = app.state.show_outline;
        let sidebar = app.state.show_sidebar;
        if let Some(key) = key {
            for (key, label) in [
                (Key::End, "帮助"),
                (Key::ArrowUp, "扩展"),
                (Key::ArrowUp, "外观与导航"),
                (Key::ArrowRight, "深色"),
                (Key::ArrowDown, "大纲"),
            ] {
                move_to(&mut app, &ctx, key, label);
            }
            if setting == "文稿架" {
                move_to(&mut app, &ctx, Key::ArrowDown, "文稿架");
            }
            let mut events = vec![pressed(key)];
            if key == Key::Space {
                events.push(Event::Text(" ".into()));
            }
            send(&mut app, &ctx, events);
            send(&mut app, &ctx, vec![]);
        } else {
            let group = click(&mut app, &ctx, button(&tree, "外观与导航"));
            click(&mut app, &ctx, button(&group, setting));
        }
        assert!(!egui::Popup::is_any_open(&ctx), "{setting}");
        assert_eq!(app.state.dark, setting == "深色");
        assert_eq!(app.state.show_outline, outline ^ (setting == "大纲"));
        assert_eq!(app.state.show_sidebar, sidebar ^ (setting == "文稿架"));
        assert_eq!(app.session[0].content, "山水", "{setting}");
        assert_eq!(app.active_selection(0), 0..2, "{setting}");
        send(&mut app, &ctx, vec![Event::Text("夏".into())]);
        assert_eq!(app.session[0].content, "夏", "{setting}");
        app.undo_active();
        assert_eq!(app.session[0].content, "山水");
    }
}

#[test]
fn appearance_menu_keeps_the_find_field_and_its_caret() {
    for field in [FindField::Query, FindField::Replacement] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx, tree) = find_with_caret(dir.path(), true, field);
        let popup = click(&mut app, &ctx, button(&tree, "更多操作"));
        let group = click(&mut app, &ctx, button(&popup, "外观与导航"));
        click(&mut app, &ctx, button(&group, "浅色"));
        assert!(!egui::Popup::is_any_open(&ctx));
        assert!(!app.state.dark);
        assert!(ctx.memory(|m| m.has_focus(field.id())));
        send(&mut app, &ctx, vec![Event::Text("和".into())]);
        assert_find_edit(&app, field);
    }
}

#[test]
fn appearance_buttons_keep_the_same_find_or_replace_caret() {
    for field in [FindField::Query, FindField::Replacement] {
        for (i, label) in ["切换深色主题", "文档大纲", "文稿架"]
            .into_iter()
            .enumerate()
        {
            let dir = tempfile::tempdir().unwrap();
            let (mut app, ctx, tree) = find_with_caret(dir.path(), false, field);
            let settings = |app: &RuporaApp| {
                [
                    app.state.dark,
                    app.state.show_outline,
                    app.state.show_sidebar,
                ]
            };
            let mut expected = settings(&app);
            expected[i] = !expected[i];
            click(&mut app, &ctx, button(&tree, label));
            assert_eq!(settings(&app), expected, "{label}");
            assert!(ctx.memory(|m| m.has_focus(field.id())), "{label}");
            send(&mut app, &ctx, vec![Event::Text("和".into())]);
            assert_find_edit(&app, field);
        }
    }
}

fn pending_save(app: &mut RuporaApp, path: &Path) {
    // Give the document an empty on-disk baseline and a real pending edit.
    app.session[0].undo().unwrap();
    app.session[0].save_as(path.to_owned(), false).unwrap();
    app.session[0].redo().unwrap();
    assert!(app.session[0].dirty);
}

#[test]
fn saving_preserves_the_active_find_or_replace_caret() {
    for field in [FindField::Query, FindField::Replacement] {
        // The shortcut follows a space in the submenu, unlike 保存与编码.
        for entry in [None, Some("保存 "), Some("全部保存")] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("春日.md");
            let (mut app, ctx, tree) = find_with_caret(dir.path(), entry.is_some(), field);
            pending_save(&mut app, &path);
            if let Some(label) = entry {
                let popup = click(&mut app, &ctx, button(&tree, "更多操作"));
                let group = click(&mut app, &ctx, button(&popup, "保存与编码"));
                click(&mut app, &ctx, button(&group, label));
            } else {
                click(&mut app, &ctx, button(&tree, "保存"));
            }
            assert!(!egui::Popup::is_any_open(&ctx), "{entry:?}");
            app.finish_saves();
            assert_eq!(fs::read_to_string(&path).unwrap(), "山水");
            assert!(!app.session[0].dirty);
            send(&mut app, &ctx, vec![Event::Text("和".into())]);
            assert_find_edit(&app, field);
            assert!(ctx.memory(|m| m.has_focus(field.id())));
        }
    }
}

#[test]
fn shelf_save_all_preserves_a_reversed_replace_selection() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("春日.md");
    let second = dir.path().join("夏夜.md");
    let (mut app, ctx, _) = find_with_caret(dir.path(), false, FindField::Replacement);
    pending_save(&mut app, &first);
    let mut other = Document::untitled(2);
    other.save_as(second.clone(), false).unwrap();
    other.edit(EditKind::Typing, None, |text| {
        text.push_str("星空");
        None
    });
    app.session.insert_background(other);

    let mut select = pressed(Key::ArrowLeft);
    if let Event::Key { modifiers, .. } = &mut select {
        modifiers.shift = true;
    }
    let tree = send(&mut app, &ctx, vec![select]);
    click(&mut app, &ctx, button(&tree, "全部保存 · 2"));
    send(&mut app, &ctx, vec![Event::Text("暖".into())]);
    assert_eq!(app.replace_query, "暖风");
    assert_eq!(app.find_query, "原");
    assert_eq!(app.session.active_index(), Some(0));
    assert!(app.session.dirty_ids().is_empty());
    assert_eq!(fs::read_to_string(first).unwrap(), "山水");
    assert_eq!(fs::read_to_string(second).unwrap(), "星空");
}

#[test]
fn starting_a_menu_paste_preserves_typing_before_the_png_is_ready() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx, tree) = menu(dir.path(), false);
    app.session[0].path = Some(dir.path().join("临江.md"));
    let gate = pasting::hold_next_image();
    let items = click(&mut app, &ctx, button(&tree, "插入 ⏵"));
    click(&mut app, &ctx, button(&items, "粘贴剪贴板图片"));
    assert!(app.paste.writing());
    assert!(!egui::Popup::is_any_open(&ctx));
    assert_eq!(app.active_selection(0), 0..2);
    send(&mut app, &ctx, vec![Event::Text("漫步".into())]);
    gate.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.paste.writing() {
        send(&mut app, &ctx, vec![]);
        assert!(Instant::now() < deadline);
    }
    assert_eq!(app.session[0].content, "漫步");
    assert!(app.paste.needs_choice());
    app.cancel_image();
    app.undo_active();
    assert_eq!(app.session[0].content, "山水");
}

#[test]
fn closing_a_menu_with_its_button_keeps_the_previous_caret() {
    for field in [FindField::Query, FindField::Replacement] {
        for label in ["更多操作", "标题级别", "所有文稿"] {
            let dir = tempfile::tempdir().unwrap();
            let (mut app, ctx, _) = menu(dir.path(), label == "所有文稿");
            send(&mut app, &ctx, vec![pressed(Key::Escape)]);
            if label == "所有文稿" {
                app.new_document();
                app.activate_document(0);
                send(&mut app, &ctx, vec![]);
            }
            let tree = place_find_caret(&mut app, &ctx, field);
            let popup = click(&mut app, &ctx, button(&tree, label));
            assert!(egui::Popup::is_any_open(&ctx));
            click(&mut app, &ctx, button(&popup, label));
            assert!(!egui::Popup::is_any_open(&ctx));
            assert_eq!(app.session.active_index(), Some(0));
            assert!(ctx.memory(|m| m.has_focus(field.id())), "after {label}");
            send(&mut app, &ctx, vec![Event::Text("和".into())]);
            assert_find_edit(&app, field);
        }
    }
}

#[test]
fn dismissing_the_menu_on_window_blur_preserves_the_editor_selection() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx, _) = menu(dir.path(), false);
    shortcut_raw_frame(
        &mut app,
        &ctx,
        egui::RawInput {
            focused: false,
            ..Default::default()
        },
        false,
    );
    send(
        &mut app,
        &ctx,
        vec![Event::WindowFocused(true), Event::Text("夏".into())],
    );
    assert!(!egui::Popup::is_any_open(&ctx));
    assert_eq!(app.session[0].content, "夏");
}

#[test]
fn switching_windows_with_a_menu_open_returns_to_the_find_caret() {
    for visible in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let field = FindField::Replacement;
        let (mut app, ctx, tree) = find_with_caret(dir.path(), false, field);
        let popup = click(&mut app, &ctx, button(&tree, "更多操作"));
        click(&mut app, &ctx, button(&popup, "帮助 ⏵"));
        move_to(&mut app, &ctx, Key::Home, "检查更新");
        shortcut_raw_frame(
            &mut app,
            &ctx,
            egui::RawInput {
                focused: false,
                events: vec![Event::WindowFocused(false)],
                ..Default::default()
            },
            visible,
        );
        send(
            &mut app,
            &ctx,
            vec![Event::WindowFocused(true), Event::Text("和".into())],
        );
        assert!(!egui::Popup::is_any_open(&ctx), "visible={visible}");
        assert!(ctx.memory(|m| m.has_focus(field.id())), "visible={visible}");
        assert_find_edit(&app, field);
    }
}

#[test]
fn escape_closes_the_popup_before_find_and_returns_to_the_same_field() {
    for field in [FindField::Query, FindField::Replacement] {
        for heading in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let (mut app, ctx, tree) = find_with_caret(dir.path(), false, field);
            let item = if heading {
                "标题级别"
            } else {
                "更多操作"
            };
            let popup = click(&mut app, &ctx, button(&tree, item));
            if !heading {
                click(&mut app, &ctx, button(&popup, "插入 ⏵"));
            }
            assert!(egui::Popup::is_any_open(&ctx));
            send(&mut app, &ctx, vec![pressed(Key::Escape)]);
            assert!(!egui::Popup::is_any_open(&ctx), "{item}");
            assert!(app.find_open, "{item}");
            assert!(ctx.memory(|m| m.has_focus(field.id())), "{item}");
            send(&mut app, &ctx, vec![Event::Text("和".into())]);
            assert_find_edit(&app, field);
            send(&mut app, &ctx, vec![pressed(Key::Escape)]);
            assert!(!app.find_open);
            assert_eq!(app.active_selection(0), 0..2);
        }
    }
}

fn move_to(app: &mut RuporaApp, ctx: &Context, key: Key, label: &str) {
    let mut event = pressed(key);
    let reverse = label.starts_with('←');
    if reverse && let Event::Key { modifiers, .. } = &mut event {
        modifiers.shift = true;
    }
    let mut release = event.clone();
    if let Event::Key { pressed, .. } = &mut release {
        *pressed = false;
    }
    send(app, ctx, vec![event]);
    let tree = send(app, ctx, vec![release]);
    let focused = tree
        .nodes
        .iter()
        .find(|(id, _)| *id == tree.focus)
        .and_then(|(_, node)| node.label())
        .unwrap_or_default();
    assert!(
        focused.starts_with(label.trim_start_matches('←')),
        "{key:?}: expected {label}, got {focused:?}"
    );
}

#[test]
fn collapsed_menu_keeps_long_titles_readable_and_selects_the_right_document() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.state.show_sidebar = false;
    let paths = ["南岸", "北岸"].map(|area| {
        let path = dir.path().join(format!(
            "湖岸记录·春季候鸟栖息地调查与周边环境变化·{area}·跟踪笔记.md"
        ));
        fs::write(&path, area).unwrap();
        path
    });
    app.open_paths_now(paths);
    app.session[1].dirty = true;
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    let tree = send(&mut app, &ctx, vec![]);
    click(&mut app, &ctx, button(&tree, "所有文稿"));
    let title = app.session[0].title();
    move_to(&mut app, &ctx, Key::Home, &title);
    let output = editor_frame_at_size(&mut app, &ctx, vec![], egui::vec2(820., 560.));
    let tree = output.platform_output.accesskit_update.unwrap();
    for (i, area) in ["南岸", "北岸"].into_iter().enumerate() {
        let pos = button(&tree, &format!("{}    ", app.session[i].title()));
        assert!(
            output.shapes.iter().any(|s| {
                let egui::Shape::Text(text) = &s.shape else {
                    return false;
                };
                (text.visual_bounding_rect().center().y - pos.y).abs() < 4.
                    && text.galley.rows.iter().any(|r| {
                        r.glyphs
                            .iter()
                            .map(|g| g.chr)
                            .collect::<String>()
                            .contains(area)
                    })
            }),
            "{area}"
        );
    }
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    send(&mut app, &ctx, vec![]);
    assert_eq!(app.session.active_index(), Some(0));
    assert_eq!(app.session[0].content, "南岸");
    assert!(app.session[1].dirty);
}

#[test]
fn keyboard_selects_the_correct_same_named_document_in_a_scrolled_menu() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.state.show_sidebar = false;
    for _ in 0..18 {
        app.new_document();
    }
    let paths = ["南区", "北区"].map(|area| {
        let path = dir.path().join(area).join("记录").join("README.md");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, area).unwrap();
        path
    });
    app.open_paths_now(paths);
    let south = app.session.documents().len() - 2;
    let north = south + 1;
    app.session[north].dirty = true;
    app.activate_document(0);
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    let tree = send(&mut app, &ctx, vec![]);
    click(&mut app, &ctx, button(&tree, "所有文稿"));
    move_to(&mut app, &ctx, Key::End, "README.md    北区 / 记录，未保存");
    move_to(&mut app, &ctx, Key::ArrowUp, "README.md    南区 / 记录");
    let output = editor_frame_at_size(&mut app, &ctx, vec![], egui::vec2(820., 560.));
    let tree = output.platform_output.accesskit_update.unwrap();
    let focused = button(&tree, "README.md    南区 / 记录");
    let current = button(&tree, "README.md    北区 / 记录，未保存");
    // Popups fade in, so the accent's alpha can change between frames.
    let outlined = |pos| {
        output.shapes.iter().any(|s| {
            matches!(&s.shape, egui::Shape::Rect(r)
                if r.rect.contains(pos)
                && r.rect.height() <= 36.0
                && r.stroke.color.a() != 0
                && r.stroke.width >= 1.0)
        })
    };
    assert!(outlined(focused));
    assert!(!outlined(current));
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    send(&mut app, &ctx, vec![]);
    assert!(!egui::Popup::is_any_open(&ctx));
    assert_eq!(app.session.active_index(), Some(south));
    assert_eq!(app.session[south].content, "南区");
    assert_eq!(app.session[north].content, "北区");
    assert!(app.session[north].dirty);
}

#[test]
fn menu_keyboard_cycles_and_runs_only_the_selected_command() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx, _) = menu(dir.path(), false);
    for (key, label) in [
        (Key::Tab, "新建文稿 "),
        (Key::Tab, "←帮助"),
        (Key::ArrowDown, "新建文稿 "),
        (Key::Tab, "打开文件… F8"),
        (Key::End, "帮助"),
        (Key::ArrowUp, "扩展"),
        (Key::ArrowUp, "外观与导航"),
        (Key::ArrowUp, "命令面板"),
        (Key::ArrowUp, "格式 ⏵"),
        (Key::ArrowUp, "插入 ⏵"),
        (Key::ArrowRight, "粘贴剪贴板图片"),
        (Key::ArrowUp, "脚注"),
        (Key::ArrowLeft, "插入 ⏵"),
        (Key::ArrowUp, "编辑与查找"),
        (Key::Enter, "撤销"),
        (Key::ArrowDown, "查找"),
        (Key::ArrowLeft, "编辑与查找"),
        (Key::ArrowDown, "插入 ⏵"),
        (Key::Enter, "粘贴剪贴板图片"),
        (Key::Tab, "可视化表格…"),
        (Key::ArrowDown, "插入或编辑链接"),
        (Key::Tab, "快速插入链接"),
    ] {
        move_to(&mut app, &ctx, key, label);
        assert_eq!(app.session[0].content, "山水");
    }
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    send(&mut app, &ctx, vec![]);
    assert!(!egui::Popup::is_any_open(&ctx));
    assert!(app.session[0].content.starts_with("[山水]("));
    assert!(!app.session[0].content.contains('\n'));
    app.undo_active();
    assert_eq!(app.session[0].content, "山水");
}

#[test]
fn heading_menu_traps_arrows_and_tab_away_from_the_shelf() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx, _) = menu(dir.path(), false);
    send(&mut app, &ctx, vec![pressed(Key::Escape)]);
    let tree = send(&mut app, &ctx, vec![]);
    click(&mut app, &ctx, button(&tree, "标题级别"));
    move_to(&mut app, &ctx, Key::ArrowDown, "标题 1");
    move_to(&mut app, &ctx, Key::Tab, "←标题 6");
    move_to(&mut app, &ctx, Key::Home, "标题 1");
    move_to(&mut app, &ctx, Key::Tab, "标题 2");
    send(
        &mut app,
        &ctx,
        vec![pressed(Key::Space), Event::Text(" ".into())],
    );
    assert_eq!(app.session[0].content, "## 山水");
    assert!(!egui::Popup::is_any_open(&ctx));
    assert!(!app.state.dark);
}

#[test]
fn holding_a_submenu_key_does_not_activate_the_first_command() {
    for key in [Key::Enter, Key::Space] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx, _) = menu(dir.path(), false);
        for (key, label) in [
            (Key::End, "帮助"),
            (Key::ArrowUp, "扩展"),
            (Key::ArrowUp, "外观与导航"),
            (Key::ArrowUp, "命令面板"),
            (Key::ArrowUp, "格式 ⏵"),
        ] {
            move_to(&mut app, &ctx, key, label);
        }
        let mut down = vec![pressed(key)];
        if key == Key::Space {
            down.push(Event::Text(" ".into()));
        }
        for _ in 0..3 {
            send(&mut app, &ctx, down.clone());
            let tree = send(&mut app, &ctx, vec![]);
            assert_eq!(app.session[0].content, "山水", "{key:?}");
            assert!(tree.nodes.iter().any(
                |(id, n)| *id == tree.focus && n.label().is_some_and(|s| s.starts_with("粗体"))
            ));
        }
        let mut release = pressed(key);
        if let Event::Key { pressed, .. } = &mut release {
            *pressed = false;
        }
        send(&mut app, &ctx, vec![release.clone()]);
        send(&mut app, &ctx, down.clone());
        assert_eq!(app.session[0].content, "**山水**");
        send(&mut app, &ctx, vec![]);
        send(&mut app, &ctx, down);
        assert_eq!(app.session[0].content, "**山水**");
        send(&mut app, &ctx, vec![release]);
        send(&mut app, &ctx, vec![Event::Text("峰".into())]);
        assert!(app.session[0].content.contains('峰'));
    }
}

#[test]
fn parked_pointer_does_not_reopen_or_replace_keyboard_submenus() {
    for key in [Key::ArrowRight, Key::Enter, Key::Space] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx, tree) = menu(dir.path(), false);
        let pos = button(&tree, "格式 ⏵");
        let tree = click(&mut app, &ctx, pos);
        button(&tree, "标题 1");
        move_to(&mut app, &ctx, Key::ArrowDown, "粗体");
        move_to(&mut app, &ctx, Key::ArrowLeft, "格式 ⏵");
        let tree = send(&mut app, &ctx, vec![]);
        assert!(
            !tree.nodes.iter().any(|(_, n)| n.label() == Some("标题 1")),
            "hover reopened Format"
        );
        move_to(&mut app, &ctx, Key::ArrowUp, "插入 ⏵");
        move_to(&mut app, &ctx, key, "粘贴剪贴板图片");
        move_to(&mut app, &ctx, Key::Tab, "可视化表格…");
        let tree = send(&mut app, &ctx, vec![]);
        button(&tree, "快速插入链接");
        assert!(!tree.nodes.iter().any(|(_, n)| n.label() == Some("标题 1")));
        let edit = button(&tree, "编辑与查找");
        send(&mut app, &ctx, vec![Event::PointerMoved(edit)]);
        for _ in 0..3 {
            send(&mut app, &ctx, vec![]);
        }
        let tree = send(&mut app, &ctx, vec![]);
        button(&tree, "撤销 ");
        assert!(
            !tree
                .nodes
                .iter()
                .any(|(_, n)| n.label().is_some_and(|s| s.starts_with("快速插入链接")))
        );
        assert_eq!(app.session[0].content, "山水");
    }
}

#[test]
fn recent_documents_distinguish_siblings_and_keep_their_paths_when_opened() {
    use egui::accesskit::Action;
    let dir = tempfile::tempdir().unwrap();
    let paths = ["南区", "北区"].map(|area| {
        let path = dir.path().join(area).join("记录").join("README.md");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, area).unwrap();
        path
    });
    for dark in [false, true] {
        let mut app = isolated_app(dir.path());
        app.state.show_sidebar = true;
        app.state.dark = dark;
        app.state.recent_files = paths.to_vec();
        let ctx = context();
        apply_theme(&ctx, dark);
        send(&mut app, &ctx, vec![]);
        let tree = send(&mut app, &ctx, vec![]);
        let south = "README.md · 南区 / 记录";
        let north = "README.md · 北区 / 记录";
        for (name, path) in [south, north].into_iter().zip(&paths) {
            let id = panel_input::node(&tree, name);
            let row = tree.nodes.iter().find(|(key, _)| *key == id).unwrap();
            assert_eq!(row.1.description(), Some(path.to_string_lossy().as_ref()));
        }
        let focused = send(
            &mut app,
            &ctx,
            vec![panel_input::target(&tree, north, Action::Focus)],
        );
        assert_eq!(focused.focus, panel_input::node(&tree, north));
        send(&mut app, &ctx, vec![pressed(Key::Enter)]);
        let tree = send(&mut app, &ctx, vec![]);
        assert_eq!(app.session.active().unwrap().content, "北区");
        // The remaining recent entry must still be distinct from the open one.
        let tree = click(&mut app, &ctx, button(&tree, south));
        assert_eq!(app.session.active().unwrap().content, "南区");
        for name in [north, south] {
            assert_eq!(
                tree.nodes
                    .iter()
                    .filter(|(_, n)| n.label() == Some(name))
                    .count(),
                1
            );
        }
    }
}
