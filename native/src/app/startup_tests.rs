use super::panel_input::{context, target, wait_for};
use super::*;
use egui::accesskit::Action;

fn draft(root: &Path, name: &str, base: &str, local: &str, disk: &str) -> Document {
    let path = root.join(name);
    fs::write(&path, base).unwrap();
    let mut doc = Document::open(&path).unwrap();
    doc.content = local.to_owned();
    doc.update_after_edit();
    fs::write(&path, disk).unwrap();
    doc
}

fn save_drafts(root: &Path, docs: Vec<Document>) {
    RecoveryStore::at(root.join("recovery.json"))
        .save(&docs)
        .unwrap();
}

fn finish(app: &mut RuporaApp, ctx: &Context) {
    let timeout = Instant::now() + Duration::from_secs(12);
    while app.startup.is_some()
        || app.opening.busy()
        || !app.ordered_raw_input.is_empty()
        || app.ordered_shell_pending
        || app.ordered_input_pass.is_some()
    {
        shortcut_editor_frame(app, ctx, vec![]);
        assert!(Instant::now() < timeout, "startup never delivered");
        std::thread::yield_now();
    }
    for _ in 0..2 {
        shortcut_editor_frame(app, ctx, vec![]);
    }
}

#[test]
fn a_missing_checkpoint_never_holds_the_first_editor_frame() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.start_recovery(Vec::new());
    assert!(app.startup.is_none());
    assert_eq!(app.session.documents().len(), 1);
    assert!(app.session[0].content.is_empty());
    assert!(!dir.path().join("recovery.json").exists());
}

#[test]
fn startup_restores_before_reopening_and_a_conflict_is_reviewed_only_on_request() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let base = "小记\n\n清晨\n\n白鹭\n";
    let local = "手记\n\n清晨\n\n五只白鹭\n";
    let disk = "小记\n\n清晨\n\n三只白鹭\n";
    let path = root.join("河岸.md");
    let other = root.join("参考.md");
    fs::write(&other, "参考资料").unwrap();
    save_drafts(root, vec![draft(root, "河岸.md", base, local, disk)]);
    let ctx = context();
    let mut app = isolated_app(root);
    app.state.session_files = vec![path.clone(), other.clone(), path.clone()];
    app.state.active_session_file = Some(path.clone());
    app.start_recovery(vec![]);
    assert!(app.startup.is_some());
    finish(&mut app, &ctx);
    assert_eq!(app.session.documents().len(), 2);
    assert_eq!(app.session.active().unwrap().content, local);
    assert!(app.external_changes.has_conflict(app.session[0].id()));
    assert_eq!(app.session[1].content, "参考资料");
    assert!(Document::open(&path).is_err());
    let tree = wait_for(&mut app, &ctx, "已恢复上次的草稿");
    shortcut_editor_frame(
        &mut app,
        &ctx,
        vec![target(&tree, "三方合并", Action::Click)],
    );
    let tree = wait_for(&mut app, &ctx, "查看原文");
    shortcut_editor_frame(
        &mut app,
        &ctx,
        vec![target(&tree, "查看原文", Action::Click)],
    );
    let tree = wait_for(&mut app, &ctx, "共同原文");
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| node.value().or(node.label()) == Some("白鹭\n"))
    );
    for name in ["返回对照", "采用磁盘", "预览合并", "应用合并"] {
        let tree = wait_for(&mut app, &ctx, name);
        shortcut_editor_frame(&mut app, &ctx, vec![target(&tree, name, Action::Click)]);
    }
    wait_for(&mut app, &ctx, "");
    assert_eq!(app.session[0].content, "手记\n\n清晨\n\n三只白鹭\n");
    assert!(app.session[0].dirty);
    assert!(!app.external_changes.has_conflict(app.session[0].id()));
    assert!(!app.session[0].awaiting_review());
    assert_eq!(fs::read_to_string(path).unwrap(), disk);
}

#[test]
fn early_exit_and_eframe_autosave_leave_an_undelivered_checkpoint_intact() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    save_drafts(root, vec![draft(root, "暂停.md", "旧", "今", "旧")]);
    let file = root.join("recovery.json");
    let bytes = fs::read(&file).unwrap();
    let mut app = isolated_app(root);
    app.state.session_files = vec![root.join("暂停.md")];
    app.start_recovery(vec![]);
    assert!(app.startup.is_some());
    let mut storage = TestAppStorage::default();
    storage.set_string(APP_STATE_KEY, "unchanged".into());
    eframe::App::save(&mut app, &mut storage);
    assert_eq!(
        storage.get_string(APP_STATE_KEY).as_deref(),
        Some("unchanged")
    );
    assert!(app.recovery_store.clear().is_err());
    app.finish_recovery_on_exit().unwrap();
    assert_eq!(fs::read(&file).unwrap(), bytes);
    let ctx = context();
    let mut input = egui::RawInput::default();
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    shortcut_raw_frame(&mut app, &ctx, input, true);
    assert!(app.startup.is_some());
    assert_eq!(fs::read(&file).unwrap(), bytes);
    finish(&mut app, &ctx);
    assert_eq!(app.session[0].content, "今");
    assert_eq!(fs::read(file).unwrap(), bytes);
}

#[test]
fn typed_ahead_ime_and_paste_are_delivered_to_a_new_draft_after_a_visible_frame() {
    for mode in [ViewMode::Preview, ViewMode::Edit, ViewMode::Split] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        save_drafts(root, vec![draft(root, "旧稿.md", "旧", "保留这篇", "旧")]);
        let mut app = isolated_app(root);
        app.state.view_mode = mode;
        app.start_recovery(vec![]);
        let ctx = context();
        let events = vec![
            egui::Event::PointerButton {
                pos: egui::pos2(32., 32.),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::Text("先".into()),
            egui::Event::Ime(egui::ImeEvent::Preedit {
                text: "hou".into(),
                active_range_chars: None,
            }),
            egui::Event::Ime(egui::ImeEvent::Commit("后".into())),
            egui::Event::Paste("🙂\n追加".into()),
        ];
        shortcut_raw_frame(
            &mut app,
            &ctx,
            egui::RawInput {
                events,
                ..Default::default()
            },
            false,
        );
        assert!(!app.ordered_raw_input.is_empty());
        finish(&mut app, &ctx);
        assert_eq!(app.session.documents().len(), 2, "{mode:?}");
        assert_eq!(app.session[0].content, "保留这篇");
        assert_eq!(
            app.session.active().unwrap().content,
            "先后🙂\n追加",
            "{mode:?}"
        );
        assert!(app.session[1].path.is_none());
        assert_eq!(fs::read_to_string(root.join("旧稿.md")).unwrap(), "旧");
    }
}

#[test]
fn pending_review_action_cycles_the_other_tabs_and_disappears_after_resolution() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    save_drafts(
        root,
        vec![
            draft(root, "第一篇.md", "原一", "本一", "外一"),
            draft(root, "独立.md", "原文", "本地", "原文"),
            draft(root, "第三篇.md", "原三", "本三", "外三"),
        ],
    );
    let ctx = context();
    let mut app = isolated_app(root);
    app.state.show_sidebar = true;
    app.start_recovery(vec![]);
    finish(&mut app, &ctx);
    assert_eq!(app.session.active_index(), Some(0));
    for (current, wanted) in [(0, 2), (2, 0)] {
        let tree = wait_for(&mut app, &ctx, "待核对 2");
        assert_eq!(app.session.active_index(), Some(current));
        let node = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some("待核对 2"))
            .unwrap();
        assert!(
            node.1
                .description()
                .unwrap()
                .contains(&app.session[wanted].title())
        );
        let bounds = node.1.bounds().unwrap();
        assert!(bounds.x0 >= 0. && bounds.x1 <= 820. && bounds.y1 <= 560.);
        panel_input::send(
            &mut app,
            &ctx,
            vec![target(&tree, "待核对 2", Action::Click)],
        );
        assert_eq!(app.session.active_index(), Some(wanted));
    }
    for (index, filename) in [(0, "一的副本.md"), (2, "三的副本.md")] {
        if index == 2 {
            let tree = wait_for(&mut app, &ctx, "待核对 1");
            panel_input::send(
                &mut app,
                &ctx,
                vec![target(&tree, "待核对 1", Action::Click)],
            );
        }
        assert_eq!(app.session.active_index(), Some(index));
        app.save_to_selected_path(index, root.join(filename), None)
            .unwrap();
        app.note_saved(index);
        assert!(!app.session[index].awaiting_review());
    }
    let tree = panel_input::send(&mut app, &ctx, vec![]);
    assert!(
        !tree
            .nodes
            .iter()
            .any(|(_, n)| n.label().is_some_and(|s| s.starts_with("待核对 ")))
    );
    assert_eq!(fs::read_to_string(root.join("第一篇.md")).unwrap(), "外一");
    assert_eq!(fs::read_to_string(root.join("第三篇.md")).unwrap(), "外三");
}

#[test]
fn incompatible_checkpoints_stay_protected_after_worker_delivery_and_exit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("recovery.json");
    let bytes = r#"{"version":999,"entries":[],"future":true}"#;
    fs::write(&path, bytes).unwrap();
    let ctx = context();
    let mut app = isolated_app(root);
    app.start_recovery(vec![]);
    finish(&mut app, &ctx);
    let reason = app.recovery_error.clone().unwrap();
    app.insert_text("本次草稿", EditKind::Typing);
    app.save_recovery_snapshot();
    app.schedule_recovery_snapshot();
    assert!(!app.recovery_store.writing());
    app.next_recovery_write = Instant::now();
    app.save_recovery_snapshot_if_due();
    assert_eq!(app.recovery_error.as_deref(), Some(reason.as_str()));
    let tree = wait_for(&mut app, &ctx, "原备份已保护");
    let notice = tree
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("未能恢复 · 原备份已保护 · 请手动保存"))
        .unwrap();
    assert!(notice.1.description().unwrap().contains(&reason));
    assert!(
        !tree
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some("草稿备份异常 · 重试"))
    );
    assert!(app.recovery_store.clear().is_err());
    assert!(app.finish_recovery_on_exit().is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), bytes);
}

#[test]
fn typing_on_the_loading_screen_never_edits_a_file_requested_at_launch() {
    for copies in [0, 1, 5] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        save_drafts(root, vec![draft(root, "旧稿.md", "原", "草稿", "原")]);
        let mut app = isolated_app(root);
        app.state.view_mode = ViewMode::Preview;
        let paths = if copies == 0 {
            vec![root.join("旧稿.md")]
        } else {
            (0..copies)
                .map(|index| {
                    let file = root.join(format!("附件{index}.md"));
                    fs::write(&file, "待查阅").unwrap();
                    file
                })
                .collect()
        };
        app.start_recovery(paths);
        let ctx = context();
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Text("启动".into()),
                egui::Event::Paste("输入".into()),
            ],
        );
        finish(&mut app, &ctx);
        assert_eq!(app.session.documents().len(), copies + 2, "{copies}");
        assert_eq!(app.session[0].content, "草稿");
        let scratch = app.session.active().unwrap();
        assert!(scratch.dirty && scratch.path.is_none());
        assert_eq!(scratch.content, "启动输入");
        for doc in app
            .session
            .documents()
            .iter()
            .skip(1)
            .filter(|doc| doc.path.is_some())
        {
            assert!(!doc.dirty);
            assert_eq!(doc.content, "待查阅");
        }
    }
}

#[test]
fn recovered_deletions_prompt_before_save_all_and_survive_cancellation() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let path = root.join("空稿.md");
    save_drafts(root, vec![draft(root, "空稿.md", "原文", "", "原文")]);
    fs::remove_file(&path).unwrap();
    let ctx = context();
    let mut app = isolated_app(root);
    app.start_recovery(vec![]);
    finish(&mut app, &ctx);
    let id = app.session[0].id();
    assert!(app.session[0].needs_recreation());
    assert!(app.session[0].dirty && app.session[0].content.is_empty());
    assert!(app.external_changes.missing(id));
    wait_for(&mut app, &ctx, "草稿已恢复。原文件已移动或删除");
    app.insert_text("写入", EditKind::Typing);
    app.undo_active();
    assert!(app.session[0].content.is_empty() && app.session[0].dirty);
    let mut prompted = 0;
    let saved = app
        .try_save_all(
            |_, _| panic!("expected the original file name"),
            |p, exists| {
                assert_eq!(p.file_name(), path.file_name());
                assert!(!exists);
                prompted += 1;
                false
            },
        )
        .unwrap();
    assert_eq!(prompted, 1);
    assert!(!saved && app.session[0].dirty);
    assert!(!path.exists());
    let entry = app.recovery_store.load().unwrap().pop().unwrap();
    assert_eq!(entry.base_content.as_deref(), Some("原文"));
    assert_eq!(entry.content, "");
    assert!(
        app.try_save_all(
            |_, _| panic!("expected the original file name"),
            |_, exists| {
                assert!(!exists);
                true
            }
        )
        .unwrap()
    );
    assert!(fs::read(path).unwrap().is_empty());
    assert!(!app.session[0].awaiting_review() && !app.session[0].dirty);
    assert!(!app.external_changes.has_conflict(id));
}

#[test]
fn a_locked_original_is_identified_with_its_own_dismissible_copy_notice() {
    for dismiss in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let file = root.join("河滩.md");
        let local = if dismiss { "" } else { "副本正文" };
        save_drafts(
            root,
            vec![draft(root, "河滩.md", "原文", local, "磁盘正文")],
        );
        let _owner = Document::open(&file).unwrap();
        let ctx = context();
        let mut app = isolated_app(root);
        let launch = root.join("附录.md");
        fs::write(&launch, "阅读").unwrap();
        app.start_recovery(vec![launch]);
        finish(&mut app, &ctx);
        assert_eq!(app.session.documents().len(), 2);
        let doc = &app.session[0];
        assert_eq!(doc.content, local);
        assert!(doc.dirty && doc.path.is_none());
        app.select_document(0);
        let tree = wait_for(&mut app, &ctx, "无法关联「河滩.md」");
        let warning = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label().is_some_and(|s| s.contains("未命名副本")))
            .unwrap();
        assert!(warning.1.description().unwrap().contains("河滩.md"));
        assert!(warning.1.bounds().unwrap().x1 <= 820.);
        if dismiss {
            panel_input::send(&mut app, &ctx, vec![target(&tree, "知道了", Action::Click)]);
            assert!(app.session[0].dirty && app.session[0].path.is_none());
        } else {
            let copy = root.join("新稿.md");
            app.save_to_selected_path(0, copy.clone(), None).unwrap();
            app.note_saved(0);
            assert_eq!(fs::read_to_string(copy).unwrap(), local);
        }
        assert!(app.recovered_copies.is_empty());
        assert_eq!(fs::read_to_string(file).unwrap(), "磁盘正文");
    }
}

#[test]
fn a_fully_recovered_session_remembers_its_active_draft_without_rereading_any_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let first = draft(root, "甲.md", "a", "甲稿", "a");
    let second = draft(root, "乙.md", "b", "乙稿", "b");
    let wanted = second.path.clone().unwrap();
    let mut app = isolated_app(root);
    app.state.session_files = vec![
        first.path.clone().unwrap(),
        wanted.clone(),
        root.join("不存在.md"),
        wanted.clone(),
    ];
    app.state.active_session_file = Some(wanted.clone());
    save_drafts(root, vec![first, second]);
    app.start_recovery(vec![]);
    let ctx = context();
    finish(&mut app, &ctx);
    assert_eq!(app.session.documents().len(), 2);
    assert_eq!(app.session.active_index(), Some(1));
    assert_eq!(app.session.active().unwrap().content, "乙稿");
    assert_eq!(app.status, "已恢复 2 篇草稿");
    assert!(!app.opening.busy());
    let mut settings = TestAppStorage::default();
    eframe::App::save(&mut app, &mut settings);
    assert_eq!(app.state.active_session_file, Some(wanted));
    assert_eq!(app.state.session_files.len(), 2);
}

#[test]
fn the_first_partial_checkpoint_after_recovery_does_not_resurrect_closed_drafts() {
    fn note(index: usize, text: String) -> Document {
        let mut doc = Document::untitled(index);
        doc.content = text;
        doc.update_after_edit();
        doc
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    save_drafts(root, vec![note(1, "已放弃".into()), note(2, "保留".into())]);
    let ctx = context();
    let mut app = isolated_app(root);
    app.start_recovery(vec![]);
    finish(&mut app, &ctx);
    let closed = app.session[0].id();
    app.session.remove(closed);
    for i in 0..100 {
        app.session.insert(note(i + 3, format!("新稿 {i}")));
    }
    app.schedule_recovery_snapshot();
    poll_timed_recovery(&mut app);
    let entries = app.recovery_store.load().unwrap();
    assert!(!entries.iter().any(|entry| entry.content == "已放弃"));
    assert!(entries.iter().any(|entry| entry.content == "保留"));
    assert_eq!(entries.len(), 100);
    assert!(
        app.recovery_error
            .as_ref()
            .unwrap()
            .contains("1 个无恢复副本")
    );

    // Even a valid replacement at this path invalidates the old identities.
    save_drafts(root, vec![note(1, "另一批草稿".into())]);
    app.save_recovery_snapshot();
    assert!(
        app.recovery_error
            .as_ref()
            .unwrap()
            .contains("旧快照已变化")
    );
    assert_eq!(app.recovery_store.load().unwrap()[0].content, "另一批草稿");
}

#[test]
fn manual_utf16_and_crlf_survive_two_startups_a_conflict_and_a_real_save() {
    use crate::document::{
        codec::Preview,
        review::{Operation, Target},
    };
    use crate::merge::plan::Side;

    for little in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let path = root.join("晨间.md");
        let bytes = |s: &str| {
            s.replace('\n', "\r\n")
                .encode_utf16()
                .flat_map(|v| {
                    if little {
                        v.to_le_bytes()
                    } else {
                        v.to_be_bytes()
                    }
                })
                .collect::<Vec<_>>()
        };
        let base = "晨间\n\n白鹭\n\n<<<<<<< ours\n\n晴\n";
        let local = base.replace("白鹭", "五只白鹭🙂");
        let disk = base.replace("白鹭", "三只白鹭").replace("晴", "雨");
        fs::write(&path, bytes(base)).unwrap();
        let choice = if little {
            TextEncoding::Utf16Le
        } else {
            TextEncoding::Utf16Be
        };
        let mut doc = *Preview::read(path.clone(), Some(choice))
            .unwrap()
            .prepare(false)
            .unwrap();
        let encoding = doc.encoding.clone();
        doc.content = local.clone();
        doc.update_after_edit();
        save_drafts(root, vec![doc]);
        fs::write(&path, bytes(&disk)).unwrap();
        for pass in 0..2 {
            let mut app = isolated_app(root);
            app.start_recovery(vec![]);
            finish(&mut app, &context());
            let doc = &app.session[0];
            assert_eq!(doc.encoding_override(), Some(&encoding));
            assert_eq!(doc.content, local);
            assert!(doc.awaiting_review());
            assert_eq!(doc.recovery_base_content(), base);
            assert_eq!(fs::read(&path).unwrap(), bytes(&disk));
            if pass == 0 {
                app.finish_recovery_on_exit().unwrap();
                continue;
            }
            let review = Target::capture(doc)
                .unwrap()
                .request(doc, &Operation::Merge)
                .unwrap()
                .read()
                .unwrap();
            assert_eq!(review.conflicts(), 1);
            let expected = local.replace("晴", "雨");
            review
                .prepare(&[Some(Side::Local)])
                .unwrap()
                .install(&mut app.session[0], None)
                .unwrap();
            assert_eq!(app.session[0].content, expected);
            assert_eq!(fs::read(&path).unwrap(), bytes(&disk));
            assert!(
                app.save_current_path(0, |_, _| panic!("already reviewed"))
                    .unwrap()
            );
            assert_eq!(fs::read(&path).unwrap(), bytes(&expected));
        }
    }
}
