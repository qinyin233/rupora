use super::panel_input::*;
use super::*;
use egui::accesskit::{Action, TreeUpdate};

fn setup(root: &Path, ctx: &Context, base: &str, local: &str, disk: &str) -> (RuporaApp, PathBuf) {
    let path = root.join("河岸的鸟.md");
    fs::write(&path, base).unwrap();
    let mut app = isolated_app(root);
    app.state.view_mode = ViewMode::Edit;
    app.open_paths_now([path.clone()]);
    app.session[0].edit(EditKind::Other, None, |s| {
        *s = local.to_owned();
        None
    });
    fs::write(&path, disk).unwrap();
    app.external_changes.mark_conflict(app.session[0].id());
    for _ in 0..3 {
        send(&mut app, ctx, vec![]);
    }
    (app, path)
}

fn has(tree: &TreeUpdate, value: &str) -> bool {
    tree.nodes
        .iter()
        .any(|(_, n)| n.label().or(n.value()).is_some_and(|s| s.contains(value)))
}

fn click(app: &mut RuporaApp, ctx: &Context, label: &str) {
    let tree = send(app, ctx, vec![]);
    send(app, ctx, vec![target(&tree, label, Action::Click)]);
}

fn bounds(tree: &TreeUpdate, label: &str) -> egui::accesskit::Rect {
    let id = node(tree, label);
    tree.nodes
        .iter()
        .find(|(key, _)| *key == id)
        .unwrap()
        .1
        .bounds()
        .unwrap()
}

fn tap(app: &mut RuporaApp, ctx: &Context, rect: egui::accesskit::Rect) {
    let pos = egui::pos2(
        (rect.x0 + rect.x1) as f32 * 0.5,
        (rect.y0 + rect.y1) as f32 * 0.5,
    );
    for pressed in [true, false] {
        send(
            app,
            ctx,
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
}

#[test]
fn undo_to_the_saved_version_keeps_redo_across_external_scans() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let (mut app, path) = setup(dir.path(), &ctx, "山。\n", "新山。\n", "湖。\n");
    assert!(!app.save_current_path(0, |_, _| false).unwrap());
    app.undo_active();
    assert!(app.session[0].can_redo() && !app.session[0].dirty);
    let now = Instant::now();
    for round in 1..=3 {
        let events = app
            .external_changes
            .scan(&mut app.session, now + Duration::from_secs(round * 3));
        app.apply_external_events(events);
        assert_eq!(app.session[0].content, "山。\n");
        assert!(app.session[0].can_redo());
        assert!(app.external_changes.has_conflict(app.session[0].id()));
    }
    let tree = send(&mut app, &ctx, vec![]);
    assert!(has(&tree, "仍可重做"));
    assert!(has(&tree, "三方合并"));
    app.redo_active();
    assert_eq!(app.session[0].content, "新山。\n");
    assert!(app.session[0].dirty);
    assert_eq!(fs::read_to_string(&path).unwrap(), "湖。\n");
    assert!(!has(&send(&mut app, &ctx, vec![]), "仍可重做"));
}

#[test]
fn applying_a_review_checkpoints_the_decision_without_waiting_for_the_timer() {
    for (choice, result) in [
        ("都保留", Some("新山。\n湖。\n")),
        ("保留当前", Some("新山。\n")),
        ("采用磁盘", None),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let (mut app, path) = setup(dir.path(), &ctx, "山。\n", "新山。\n", "湖。\n");
        app.new_document();
        app.insert_text("另一篇草稿", EditKind::Typing);
        app.activate_document(0);
        app.save_recovery_snapshot();
        click(&mut app, &ctx, "三方合并");
        wait_for(&mut app, &ctx, "都保留");
        click(&mut app, &ctx, choice);
        click(&mut app, &ctx, "预览合并");
        wait_for(&mut app, &ctx, "应用合并");
        let before = app.recovery_store.load().unwrap();
        assert_eq!(before[0].base_content.as_deref(), Some("山。\n"));
        assert_eq!(before[0].content, "新山。\n");

        click(&mut app, &ctx, "应用合并");
        wait_for(&mut app, &ctx, "");
        poll_timed_recovery(&mut app);
        assert!(app.recovery_error.is_none());
        let mut drafts = app.recovery_store.load().unwrap();
        let other = drafts.pop().unwrap();
        assert_eq!(other.path, None);
        assert_eq!(other.content, "另一篇草稿");
        if let Some(content) = result {
            assert_eq!(drafts.len(), 1);
            assert_eq!(
                drafts[0].base_content.as_deref(),
                Some("湖。\n"),
                "{choice}"
            );
            assert_eq!(drafts[0].content, content);
            assert!(
                app.recovery_store
                    .last_write_included(app.session[0].snapshot_token())
            );
        } else {
            assert!(drafts.is_empty());
            assert!(!app.session[0].dirty);
        }
        assert_eq!(fs::read_to_string(path).unwrap(), "湖。\n");
    }
}

#[test]
fn double_click_on_preview_does_not_confirm_the_result() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let (mut app, path) = setup(dir.path(), &ctx, "A\n\nB", "C\n\nB", "A\n\nD");
    click(&mut app, &ctx, "比较");
    wait_for(&mut app, &ctx, "查看合并");
    let pos = bounds(&send(&mut app, &ctx, vec![]), "查看合并");
    tap(&mut app, &ctx, pos);
    wait_for(&mut app, &ctx, "应用合并");
    send(&mut app, &ctx, vec![]);
    for _ in 0..2 {
        tap(&mut app, &ctx, pos);
        let tree = send(&mut app, &ctx, vec![]);
        assert!(has(&tree, "应用合并"));
    }
    assert_eq!(app.session[0].content, "C\n\nB");
    assert_eq!(fs::read_to_string(&path).unwrap(), "A\n\nD");
    click(&mut app, &ctx, "应用合并");
    wait_for(&mut app, &ctx, "");
    assert_eq!(app.session[0].content, "C\n\nD");
    assert_eq!(fs::read_to_string(path).unwrap(), "A\n\nD");
}

#[test]
fn compare_and_preview_show_different_changes_and_apply_is_one_undoable_edit() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let local = "河岸\n\n两只白鹭\n";
    let disk = "西岸\r\n\r\n一只白鹭\r\n";
    let (mut app, path) = setup(dir.path(), &ctx, "河岸\n\n一只白鹭\n", local, disk);
    let id = app.session[0].id();
    app.queue_editor_selection(4..6);
    let tree = send(&mut app, &ctx, vec![]);
    let rect = bounds(&tree, "比较");
    tap(&mut app, &ctx, rect);
    let tree = wait_for(&mut app, &ctx, "查看合并");
    assert!(has(&tree, "一只白鹭"));
    assert!(has(&tree, "+2 行"));
    click(&mut app, &ctx, "查看合并");
    let tree = wait_for(&mut app, &ctx, "应用合并");
    assert!(has(&tree, "+1 行"));
    assert!(!has(&tree, "一只白鹭"));
    assert!(has(&tree, "西岸\n\n两只白鹭"));
    assert!(has(&tree, "CRLF"));
    assert_eq!(app.session[0].content, local);
    click(&mut app, &ctx, "应用合并");
    wait_for(&mut app, &ctx, "");
    assert_eq!(app.session.active_id(), Some(id));
    assert_eq!(app.session[0].content, "西岸\n\n两只白鹭\n");
    assert!(app.session[0].dirty);
    assert!(!app.external_changes.has_conflict(id));
    assert!(!app.session[0].has_external_changes().unwrap());
    assert!(Document::open(&path).is_err());
    send(&mut app, &ctx, vec![command_key(Key::Z)]);
    assert_eq!(app.session[0].content, local);
    assert_eq!(fs::read_to_string(path).unwrap(), disk);
}

#[test]
fn conflicting_hunks_require_choices_before_applying_and_return_to_the_draft() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let middle = "\n1\n2\n3\n4\n5\n6\n7\n8\n9\n";
    let base = format!("A{middle}B");
    let local = format!("一{middle}二");
    let disk = format!("甲{middle}乙");
    let (mut app, path) = setup(dir.path(), &ctx, &base, &local, &disk);
    click(&mut app, &ctx, "比较");
    wait_for(&mut app, &ctx, "改动 1 / 2");
    send(&mut app, &ctx, vec![pressed(Key::F7)]);
    wait_for(&mut app, &ctx, "改动 2 / 2");
    click(&mut app, &ctx, "查看合并");
    wait_for(&mut app, &ctx, "冲突 1 / 2");
    let tree = send(&mut app, &ctx, vec![]);
    for name in [
        "比较改动",
        "查看原文",
        "保留当前",
        "采用磁盘",
        "都保留",
        "下一处未处理",
        "取消",
    ] {
        let r = bounds(&tree, name);
        assert!(
            r.x0 >= 0. && r.x1 <= 820. && r.y0 >= 0. && r.y1 <= 560.,
            "{name} {r:?}"
        );
    }
    assert!(!has(&tree, "应用合并"));
    click(&mut app, &ctx, "查看原文");
    wait_for(&mut app, &ctx, "共同原文");
    click(&mut app, &ctx, "返回对照");
    click(&mut app, &ctx, "采用磁盘");
    click(&mut app, &ctx, "下一处未处理");
    let tree = wait_for(&mut app, &ctx, "冲突 2 / 2");
    assert!(has(&tree, "已处理 1 / 2"));
    assert!(!has(&tree, "应用合并"));
    click(&mut app, &ctx, "都保留");
    wait_for(&mut app, &ctx, "已处理 2 / 2");
    assert_eq!(app.session[0].content, local);
    click(&mut app, &ctx, "预览合并");
    wait_for(&mut app, &ctx, "应用合并");
    click(&mut app, &ctx, "下一处改动（F7）");
    let tree = wait_for(&mut app, &ctx, "改动 2 / 2");
    assert!(has(&tree, "二\n乙"));
    click(&mut app, &ctx, "调整选择");
    wait_for(&mut app, &ctx, "冲突 2 / 2");
    click(&mut app, &ctx, "采用磁盘");
    click(&mut app, &ctx, "预览合并");
    wait_for(&mut app, &ctx, "应用合并");
    click(&mut app, &ctx, "下一处改动（F7）");
    let changed = wait_for(&mut app, &ctx, "改动 2 / 2");
    assert!(has(&changed, "9\n乙"));
    assert!(!has(&changed, "二\n乙"));
    click(&mut app, &ctx, "调整选择");
    click(&mut app, &ctx, "都保留");
    click(&mut app, &ctx, "预览合并");
    wait_for(&mut app, &ctx, "应用合并");
    click(&mut app, &ctx, "应用合并");
    wait_for(&mut app, &ctx, "");
    assert_eq!(app.session[0].content, format!("甲{middle}二\n乙"));
    assert!(app.session[0].dirty);
    assert_eq!(fs::read_to_string(&path).unwrap(), disk);
    send(&mut app, &ctx, vec![egui::Event::Text("🙂".into())]);
    assert_eq!(app.session[0].content, format!("🙂甲{middle}二\n乙"));
}

#[test]
fn dismissal_quarantines_late_work_and_keeps_input_out_of_the_underlying_tab() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let (mut app, path) = setup(dir.path(), &ctx, "A", "B", "C");
    for after_click in [false, true] {
        app.open_review(review::Page::Merge);
        send(&mut app, &ctx, vec![]);
        if after_click {
            wait_for(&mut app, &ctx, "采用磁盘");
            click(&mut app, &ctx, "采用磁盘");
            click(&mut app, &ctx, "预览合并");
            wait_for(&mut app, &ctx, "应用合并");
            click(&mut app, &ctx, "应用合并");
        }
        send(
            &mut app,
            &ctx,
            vec![
                command_key(Key::S),
                command_key(Key::N),
                egui::Event::Ime(egui::ImeEvent::Commit("未提交".into())),
                egui::Event::Text("X".into()),
                pressed(Key::Escape),
            ],
        );
        assert!(!app.reviews.active());
        assert_eq!(app.session.documents().len(), 1);
        assert_eq!(app.session[0].content, "B");
        assert_eq!(fs::read_to_string(&path).unwrap(), "C");
        assert!(app.external_changes.has_conflict(app.session[0].id()));
    }
    fs::write(&path, "新版本").unwrap();
    app.open_review(review::Page::Compare);
    wait_for(&mut app, &ctx, "新版本");
    click(&mut app, &ctx, "取消");
    send(&mut app, &ctx, vec![egui::Event::Text("本地".into())]);
    assert!(app.session[0].content.contains("本地"));
    assert_eq!(fs::read_to_string(path).unwrap(), "新版本");
}

#[test]
fn stale_disk_review_retries_with_new_choices_and_rejects_switching_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let (mut app, path) = setup(dir.path(), &ctx, "A", "B", "C");
    let id = app.session[0].id();
    click(&mut app, &ctx, "三方合并");
    wait_for(&mut app, &ctx, "采用磁盘");
    click(&mut app, &ctx, "采用磁盘");
    fs::write(&path, "D").unwrap();
    click(&mut app, &ctx, "预览合并");
    wait_for(&mut app, &ctx, "应用合并");
    click(&mut app, &ctx, "应用合并");
    wait_for(&mut app, &ctx, "磁盘文件又有变化");
    assert_eq!(app.session[0].content, "B");
    assert!(app.external_changes.has_conflict(id));
    click(&mut app, &ctx, "重新比较");
    let tree = wait_for(&mut app, &ctx, "已处理 0 / 1");
    assert!(!has(&tree, "应用合并"));
    click(&mut app, &ctx, "采用磁盘");
    click(&mut app, &ctx, "预览合并");
    wait_for(&mut app, &ctx, "应用合并");
    click(&mut app, &ctx, "应用合并");
    app.new_document();
    wait_for(&mut app, &ctx, "");
    assert_eq!(app.session[0].content, "B");
    assert!(app.external_changes.has_conflict(id));
    assert_ne!(app.session.active_id(), Some(id));
    assert_eq!(fs::read_to_string(path).unwrap(), "D");
}

#[test]
fn explicit_reload_previews_the_disk_then_remains_undoable() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let local = "本地\n第二行";
    let disk = "外部\r\n第二行";
    let (mut app, path) = setup(dir.path(), &ctx, "原稿\n第二行", local, disk);
    app.save_recovery_snapshot();
    let token = app.session[0].snapshot_token();
    for apply in [false, true] {
        click(&mut app, &ctx, "从磁盘重新加载");
        let tree = wait_for(&mut app, &ctx, "载入磁盘版本");
        assert!(has(&tree, "外部\n第二行"));
        assert!(!has(&tree, "应用合并"));
        assert_eq!(app.session[0].snapshot_token(), token);
        assert_eq!(app.session[0].content, local);
        if !apply {
            send(&mut app, &ctx, vec![pressed(Key::Escape)]);
            assert!(app.external_changes.has_conflict(token.document_id()));
            assert_eq!(app.recovery_store.load().unwrap()[0].content, local);
        } else {
            click(&mut app, &ctx, "载入磁盘版本");
        }
        wait_for(&mut app, &ctx, "");
    }
    assert_eq!(app.session[0].content, "外部\n第二行");
    assert_eq!(app.session[0].id(), token.document_id());
    assert!(!app.session[0].dirty && !app.external_changes.has_conflict(token.document_id()));
    poll_timed_recovery(&mut app);
    assert!(app.recovery_store.load().unwrap().is_empty());
    send(&mut app, &ctx, vec![command_key(Key::Z)]);
    assert_eq!(app.session[0].content, local);
    assert!(app.session[0].dirty);
    assert_eq!(fs::read_to_string(path).unwrap(), disk);
}

#[test]
fn relink_leaves_the_old_lock_in_place_until_confirmation_and_can_be_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let (mut app, path) = setup(dir.path(), &ctx, "原稿", "昨日记要", "外部");
    let id = app.session[0].id();
    let old = app.session[0].path.clone();
    app.save_recovery_snapshot();
    let new = dir.path().join("新位置.md");
    fs::rename(&path, &new).unwrap();
    app.external_changes.mark_save_conflict(id, false);
    app.review_move(new.clone());
    let tree = wait_for(&mut app, &ctx, "查看合并");
    assert!(has(&tree, "新位置.md"));
    assert!(Document::open(&new).is_err());
    assert_eq!(app.session[0].path, old);
    click(&mut app, &ctx, "取消");
    wait_for(&mut app, &ctx, "");
    assert!(app.external_changes.missing(id));
    let held = Document::open(&new).unwrap();
    app.review_move(new.clone());
    wait_for(&mut app, &ctx, "重新比较");
    assert_eq!(app.session[0].path, old);
    assert_eq!(app.session[0].content, "昨日记要");
    drop(held);
    click(&mut app, &ctx, "重新比较");
    wait_for(&mut app, &ctx, "查看合并");
    click(&mut app, &ctx, "查看合并");
    wait_for(&mut app, &ctx, "都保留");
    click(&mut app, &ctx, "都保留");
    click(&mut app, &ctx, "预览合并");
    wait_for(&mut app, &ctx, "确认关联");
    fs::write(&path, "原路径新文件").unwrap();
    assert!(Document::open(&path).is_err());
    click(&mut app, &ctx, "确认关联");
    wait_for(&mut app, &ctx, "");
    assert_eq!(app.session[0].id(), id);
    assert_ne!(app.session[0].path, old);
    assert_eq!(app.session[0].path.as_ref(), app.state.recent_files.first());
    assert_eq!(app.session[0].content, "昨日记要\n外部");
    assert!(app.session[0].dirty && !app.external_changes.has_conflict(id));
    assert!(Document::open(&new).is_err());
    assert!(Document::open(&path).is_ok());
    poll_timed_recovery(&mut app);
    let drafts = app.recovery_store.load().unwrap();
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].path, app.session[0].path);
    assert_eq!(drafts[0].content, app.session[0].content);
    assert_eq!(drafts[0].base_content.as_deref(), Some("外部"));
    send(&mut app, &ctx, vec![command_key(Key::Z)]);
    assert_eq!(app.session[0].content, "昨日记要");
    assert_eq!(
        app.session[0]
            .path
            .as_ref()
            .unwrap()
            .canonicalize()
            .unwrap(),
        new.canonicalize().unwrap()
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "原路径新文件");
    assert_eq!(fs::read_to_string(new).unwrap(), "外部");
}

#[test]
fn holding_enter_or_space_cannot_apply_the_next_screen() {
    for key in [Key::Enter, Key::Space] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let (mut app, path) = setup(dir.path(), &ctx, "A\n\nB", "C\n\nB", "A\n\nD");
        click(&mut app, &ctx, "比较");
        let tree = wait_for(&mut app, &ctx, "查看合并");
        send(
            &mut app,
            &ctx,
            vec![target(&tree, "查看合并", Action::Focus)],
        );
        send(&mut app, &ctx, vec![pressed(key)]);
        let tree = wait_for(&mut app, &ctx, "应用合并");
        send(
            &mut app,
            &ctx,
            vec![target(&tree, "应用合并", Action::Focus)],
        );
        let mut repeat = pressed(key);
        if let egui::Event::Key { repeat: flag, .. } = &mut repeat {
            *flag = true;
        }
        for _ in 0..3 {
            send(&mut app, &ctx, vec![repeat.clone()]);
        }
        let tree = send(&mut app, &ctx, vec![]);
        assert!(
            has(&tree, "应用合并"),
            "held {key:?} activated the next command"
        );
        send(
            &mut app,
            &ctx,
            vec![
                egui::Event::Ime(egui::ImeEvent::Commit("字".into())),
                pressed(Key::Enter),
            ],
        );
        let tree = send(&mut app, &ctx, vec![]);
        assert!(has(&tree, "应用合并"));
        send(
            &mut app,
            &ctx,
            vec![pressed(Key::Escape), egui::Event::Text("X".into())],
        );
        assert_eq!(app.session[0].content, "XC\n\nB");
        assert_eq!(fs::read_to_string(&path).unwrap(), "A\n\nD");
    }
}

#[test]
fn copying_review_pages_excludes_decorations_and_preserves_every_original_character() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let long = format!(
        "# 观测\n{}👩🏽‍💻台账\n{}\n收尾",
        "晴".repeat(1362),
        "·".repeat(1408)
    );
    let external = "# 观测\n新的短句";
    let (mut app, path) = setup(dir.path(), &ctx, "# 观测\n旧版", &long, external);
    click(&mut app, &ctx, "比较");
    wait_for(&mut app, &ctx, "复制当前文稿本页");
    let copy = |app: &mut RuporaApp, label: &str| {
        let tree = send(app, &ctx, vec![]);
        let command = target(&tree, label, Action::Click);
        editor_frame_at_size(app, &ctx, vec![command], egui::vec2(820., 560.))
            .platform_output
            .commands
            .into_iter()
            .find_map(|output| match output {
                egui::OutputCommand::CopyText(t) => Some(t),
                _ => None,
            })
            .expect("copy command")
    };
    assert_eq!(copy(&mut app, "复制磁盘版本片段"), external);
    let first = copy(&mut app, "复制当前文稿本页");
    click(&mut app, &ctx, "当前文稿下一页");
    let second = copy(&mut app, "复制当前文稿本页");
    assert_eq!(format!("{first}{second}"), long);
    click(&mut app, &ctx, "当前文稿上一页");
    assert_eq!(copy(&mut app, "复制当前文稿本页"), first);
    assert_eq!(app.session[0].content, long);
    assert_eq!(fs::read_to_string(&path).unwrap(), external);
}
