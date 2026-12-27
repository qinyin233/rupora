use super::*;
use crate::document::saving::{SaveJob, hold_next};

fn opened(root: &Path) -> (RuporaApp, PathBuf) {
    let path = root.join("长文.md");
    let text = format!(
        "\u{feff}# 研究笔记\r\n\r\n{}",
        "水鸟从浅滩低飞而过。".repeat(9_000)
    );
    fs::write(&path, text).unwrap();
    let mut app = isolated_app(root);
    assert!(app.open_paths_now([path.clone()]));
    (app, path)
}

fn append(document: &mut Document, text: &str) {
    document.edit(EditKind::Typing, None, |body| {
        body.push_str(text);
        None
    });
}

pub(super) fn settle(app: &mut RuporaApp) {
    let ctx = Context::default();
    let deadline = Instant::now() + Duration::from_secs(20);
    while app.saves.busy() {
        assert!(Instant::now() < deadline);
        app.poll_saves(&ctx);
        std::thread::yield_now();
    }
    poll_timed_recovery(app);
}

fn minimized_frame(
    app: &mut RuporaApp,
    ctx: &Context,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    shortcut_raw_frame(
        app,
        ctx,
        egui::RawInput {
            focused: false,
            events,
            ..Default::default()
        },
        false,
    )
}

fn settle_minimized(app: &mut RuporaApp, ctx: &Context) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.saves.busy() || app.recovery_store.writing() {
        assert!(Instant::now() < deadline, "writes stalled while minimized");
        minimized_frame(app, ctx, vec![]);
        std::thread::yield_now();
    }
    assert!(app.ordered_shell_pending);
}

#[test]
fn minimized_recovery_captures_only_confirmed_text_before_the_timer() {
    for mode in [ViewMode::Hybrid, ViewMode::Edit, ViewMode::Split] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.state.view_mode = mode;
        app.session[0].content = "A🙂B".into();
        app.session[0].update_after_edit();
        app.queue_editor_selection(1..1);
        let ctx = Context::default();
        install_fonts(&ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Ime(egui::ImeEvent::Preedit {
                    text: "xin".into(),
                    active_range_chars: Some(0..3),
                }),
                egui::Event::Ime(egui::ImeEvent::Commit("新".into())),
            ],
        );
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                text: "mo".into(),
                active_range_chars: Some(0..2),
            })],
        );
        assert_eq!(app.session[0].content, "A新🙂B");
        assert!(app.editor_surface.composing());
        app.next_recovery_write = Instant::now() + Duration::from_secs(60);
        minimized_frame(&mut app, &ctx, vec![egui::Event::WindowFocused(false)]);
        assert!(app.ordered_shell_pending);
        assert!(
            app.recovery_store.writing(),
            "{mode:?} must start backup on hide"
        );
        app.recovery_store.finish_write().unwrap().unwrap();
        assert_eq!(app.recovery_store.load().unwrap()[0].content, "A新🙂B");
        let deadline = app.next_recovery_write;
        for _ in 0..4 {
            let frame = minimized_frame(&mut app, &ctx, vec![]);
            let wake = frame.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            assert!(wake <= RECOVERY_INTERVAL, "timer not armed: {wake:?}");
            assert_eq!(app.next_recovery_write, deadline, "unchanged hidden frame");
        }
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(app.session[0].content, "A新🙂B");
    }
}

#[test]
fn minimized_recovery_keeps_the_last_edit_while_keys_wait_for_ui() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    app.queue_editor_selection(0..0);
    let ctx = Context::default();
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    shortcut_editor_frame(&mut app, &ctx, vec![egui::Event::Text("A".into())]);
    assert_eq!(app.session[0].content, "A");
    assert!(app.editor_owns_keyboard(&ctx));
    shortcut_raw_frame(
        &mut app,
        &ctx,
        egui::RawInput {
            events: vec![egui::Event::Text("B".into())],
            ..Default::default()
        },
        false,
    );
    assert!(app.ordered_input_pass.is_some());
    assert_eq!(app.session[0].content, "A");
    // The ordinary timer can still repair a lost checkpoint before showing UI.
    app.recovery_store.finish_write().unwrap().unwrap();
    fs::remove_file(directory.path().join("recovery.json")).unwrap();
    app.next_recovery_write = Instant::now();
    shortcut_raw_frame(&mut app, &ctx, egui::RawInput::default(), false);
    assert!(app.recovery_store.writing());
    app.recovery_store.finish_write().unwrap().unwrap();
    assert_eq!(app.recovery_store.load().unwrap()[0].content, "A");
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    drain_ordered_input(&mut app, &ctx);
    assert_eq!(app.session[0].content, "AB");
}

#[test]
fn minimized_recovery_advances_an_explicit_save_without_writing_later_edits_to_disk() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, path, ctx) = short_draft(dir.path(), ViewMode::Edit);
    let hold = hold_next();
    app.request_save();
    assert!(app.saves.busy());
    append(&mut app.session[0], "尚未保存");
    minimized_frame(&mut app, &ctx, vec![egui::Event::WindowFocused(false)]);
    assert!(app.ordered_shell_pending);
    assert!(!app.recovery_store.writing());
    drop(hold);

    settle_minimized(&mut app, &ctx);
    assert_eq!(fs::read_to_string(path).unwrap(), "\u{feff}初稿");
    let entries = app.recovery_store.load().unwrap();
    assert_eq!(entries[0].base_content.as_deref(), Some("初稿"));
    assert_eq!(entries[0].content, "初稿尚未保存");
    assert!(app.session[0].dirty);
}

#[test]
fn minimized_recovery_catches_up_after_an_older_backup() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let ctx = Context::default();
    app.new_document();
    app.insert_text("第一版", EditKind::Other);
    start_timed_recovery(&mut app);
    app.insert_text("第二版", EditKind::Other);
    let target = app.session[0].snapshot_token();
    minimized_frame(&mut app, &ctx, vec![egui::Event::WindowFocused(false)]);
    settle_minimized(&mut app, &ctx);
    assert!(app.recovery_store.last_write_included(target));
    assert_eq!(
        app.recovery_store.load().unwrap()[0].content,
        "第一版第二版"
    );
}

#[test]
fn minimized_recovery_skips_a_discarded_draft() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.insert_text("已放弃", EditKind::Other);
    app.discard_recovery_on_exit = true;
    let ctx = Context::default();
    minimized_frame(&mut app, &ctx, vec![egui::Event::WindowFocused(false)]);
    assert!(!app.recovery_store.writing());
    assert!(!dir.path().join("recovery.json").exists());
}

#[test]
fn occluded_recovery_writes_each_new_draft_and_removes_a_reverted_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    let ctx = Context::default();
    let hide = |app: &mut RuporaApp| {
        let mut raw = egui::RawInput::default();
        raw.viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .occluded = Some(true);
        eframe::App::raw_input_hook(app, &ctx, &mut raw);
        let _ = ctx.run_ui(raw, |_| {
            eframe::App::logic(app, &ctx, &mut Frame::_new_kittest());
        });
    };
    for text in ["第一个版本", "下一版"] {
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        app.insert_text(text, EditKind::Other);
        hide(&mut app);
        app.recovery_store.finish_write().unwrap().unwrap();
        assert_eq!(
            app.recovery_store.load().unwrap()[0].content,
            app.session[0].content
        );
    }
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    while app.session[0].can_undo() {
        app.session[0].undo().unwrap();
    }
    assert!(!app.session[0].dirty);
    hide(&mut app);
    assert!(!dir.path().join("recovery.json").exists());
}

#[test]
fn manual_save_commits_only_submitted_text_and_checkpoints_later_edits() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, path) = opened(dir.path());
    append(&mut app.session[0], "\n原稿");
    let submitted = app.session[0].snapshot();
    let hold = hold_next();
    app.execute(AppCommand::Save);
    assert!(app.saves.pending(app.session[0].id()));
    assert!(Document::open(&path).is_err());
    append(&mut app.session[0], "继续输入🙂");
    let live = app.session[0].snapshot();
    app.schedule_recovery_snapshot();
    assert!(!app.recovery_store.writing());
    drop(hold);
    settle(&mut app);
    assert_eq!(app.session[0].snapshot(), live);
    assert!(app.session[0].dirty);
    assert!(app.status.contains("新修改未保存"), "{}", app.status);
    assert!(!app.session[0].has_external_changes().unwrap());
    assert_eq!(app.session[0].recovery_base_content(), submitted.text());
    let disk = fs::read_to_string(path).unwrap();
    assert_eq!(
        disk,
        format!("\u{feff}{}", submitted.text().replace('\n', "\r\n"))
    );
    let entries = app.recovery_store.load().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].content, live.text());
    assert_eq!(entries[0].base_content.as_deref(), Some(submitted.text()));
    app.session[0].undo().unwrap();
    assert_eq!(app.session[0].content, submitted.text());
    assert!(!app.session[0].dirty);
    app.session[0].redo().unwrap();
    assert_eq!(app.session[0].content, live.text());
    assert!(app.session[0].dirty);
}

#[test]
fn repeated_saves_coalesce_per_tab_without_saving_unrequested_text() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, path) = opened(dir.path());
    let other = dir.path().join("短文.md");
    fs::write(&other, "初稿").unwrap();
    append(&mut app.session[0], "甲");
    let hold = hold_next();
    app.request_save();
    app.request_save();
    assert!(app.open_paths_now([other.clone()]));
    append(&mut app.session[1], "乙");
    app.request_save();
    append(&mut app.session[1], "未提交");
    app.activate_document(0);
    append(&mut app.session[0], "丙");
    app.request_save();
    append(&mut app.session[0], "丁");
    app.request_save();
    append(&mut app.session[0], "未提交");
    let latest = app.session[0].snapshot();
    assert!(app.saves.pending(app.session[0].id()));
    assert!(app.saves.pending(app.session[1].id()));
    drop(hold);
    settle(&mut app);
    assert_eq!(app.session.active().unwrap().snapshot(), latest);
    assert!(fs::read_to_string(path).unwrap().ends_with("甲丙丁"));
    assert_eq!(fs::read_to_string(other).unwrap(), "初稿乙");
    assert!(app.session.documents().iter().all(|doc| doc.dirty));
    assert_eq!(app.recovery_store.load().unwrap().len(), 2);
}

#[test]
fn undo_to_the_old_baseline_and_redo_during_save_keep_correct_dirty_flags() {
    for redo in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, path) = opened(dir.path());
        append(&mut app.session[0], "最新");
        let hold = hold_next();
        app.request_save();
        app.session[0].undo().unwrap();
        assert!(!app.session[0].dirty);
        if redo {
            app.session[0].redo().unwrap();
        }
        drop(hold);
        settle(&mut app);
        assert!(fs::read_to_string(path).unwrap().ends_with("最新"));
        assert_eq!(app.session[0].dirty, !redo);
        assert_eq!(app.recovery_store.load().unwrap().len(), usize::from(!redo));
    }
}

#[test]
fn conflicting_save_cancels_queued_overwrite_and_exit_without_losing_either_version() {
    for removed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, path) = opened(dir.path());
        let id = app.session[0].id();
        let before = app.session[0].content.clone();
        append(&mut app.session[0], "甲");
        let hold = hold_next();
        app.request_save();
        append(&mut app.session[0], "乙");
        app.request_save();
        assert!(app.defer_exit_for_writes());
        if removed {
            fs::remove_file(&path).unwrap();
        } else {
            fs::write(&path, "磁盘新版本").unwrap();
        }
        drop(hold);
        settle(&mut app);
        assert!(!app.waiting_to_exit);
        assert!(app.external_changes.has_conflict(id));
        assert_eq!(app.external_changes.missing(id), removed);
        assert!(app.session[0].dirty);
        assert!(app.session[0].content.ends_with("甲乙"));
        assert_eq!(app.session[0].recovery_base_content(), before);
        assert_eq!(
            app.recovery_store.load().unwrap()[0].content,
            app.session[0].content
        );
        assert_eq!(path.exists(), !removed);
        if !removed {
            assert_eq!(fs::read_to_string(&path).unwrap(), "磁盘新版本");
        }
        assert!(
            !app.save_current_path(0, |_, exists| {
                assert_ne!(exists, removed);
                false
            })
            .unwrap()
        );
        assert_eq!(path.exists(), !removed);
    }
}

#[test]
fn save_all_and_closing_a_tab_wait_for_earlier_writes_and_retire_old_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, path) = opened(dir.path());
    append(&mut app.session[0], "旧稿");
    start_timed_recovery(&mut app);
    append(&mut app.session[0], "提交");
    app.request_save();
    assert!(app.saves.busy());
    append(&mut app.session[0], "新稿");
    assert!(app.try_save_all(|_, _| panic!(), |_, _| panic!()).unwrap());
    assert!(!app.saves.busy());
    assert!(!app.session[0].dirty);
    assert!(fs::read_to_string(&path).unwrap().ends_with("旧稿提交新稿"));
    assert!(app.recovery_store.load().unwrap().is_empty());
    append(&mut app.session[0], "终稿");
    app.request_save();
    let id = app.session[0].id();
    app.close_document(0);
    assert!(app.session.get(id).is_none());
    assert!(!app.saves.busy());
    assert!(Document::open(&path).unwrap().content.ends_with("新稿终稿"));
}

#[test]
fn receipts_cannot_rebind_another_document_or_replace_a_fresher_disk_baseline() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, path) = opened(dir.path());
    append(&mut app.session[0], "稿");
    let submitted = app.session[0].snapshot();
    let other = Document::untitled(4);
    assert!(SaveJob::start(&other, submitted.clone()).is_err());
    let job = SaveJob::start(&app.session[0], submitted).unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while !job.ready() {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    fs::write(&path, "审核结果").unwrap();
    app.session[0].reload().unwrap();
    assert!(job.finish(&mut app.session[0]).is_err());
    assert_eq!(app.session[0].content, "审核结果");
    assert!(!app.session[0].dirty);
    assert!(!app.session[0].has_external_changes().unwrap());
}

fn short_draft(root: &Path, mode: ViewMode) -> (RuporaApp, PathBuf, Context) {
    let (mut app, path) = opened(root);
    app.session[0].edit(EditKind::Other, None, |text| {
        *text = "初稿".to_owned();
        Some(2..2)
    });
    app.state.view_mode = mode;
    app.queue_editor_selection(2..2);
    let ctx = Context::default();
    install_fonts(&ctx);
    ctx.enable_accesskit();
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    (app, path, ctx)
}

#[test]
fn save_in_an_input_batch_owns_the_prefix_and_preserves_ime_text_afterwards() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, path, ctx) = short_draft(dir.path(), mode);
        let hold = hold_next();
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Text("已提交".into()),
                command_key(Key::S),
                egui::Event::Text("继续".into()),
            ],
        );
        drain_ordered_input(&mut app, &ctx);
        assert!(app.saves.busy(), "{mode:?}");
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Ime(egui::ImeEvent::Preedit {
                    text: "xie".into(),
                    active_range_chars: None,
                }),
                egui::Event::Ime(egui::ImeEvent::Commit("写".into())),
            ],
        );
        drop(hold);
        settle(&mut app);
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            "\u{feff}初稿已提交",
            "{mode:?}"
        );
        assert_eq!(app.session[0].content, "初稿已提交继续写", "{mode:?}");
        assert!(app.session[0].dirty);
    }
}

#[test]
fn close_waits_for_a_manual_save_and_can_be_withdrawn_without_cancelling_the_write() {
    for cancel in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, path, ctx) = short_draft(dir.path(), ViewMode::Edit);
        let hold = hold_next();
        app.request_save();
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .events
            .push(egui::ViewportEvent::Close);
        let out = shortcut_raw_frame(&mut app, &ctx, input, true);
        assert!(
            out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&ViewportCommand::CancelClose)
        );
        assert!(!app.allow_close);
        if cancel {
            click_narrow(&mut app, &ctx, "继续编辑");
        }
        assert!(app.saves.busy());
        drop(hold);
        settle(&mut app);
        let output = shortcut_editor_frame(&mut app, &ctx, vec![]);
        assert_eq!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .filter(|c| matches!(c, ViewportCommand::Close))
                .count(),
            usize::from(!cancel)
        );
        assert_eq!(app.allow_close, !cancel);
        assert_eq!(fs::read_to_string(path).unwrap(), "\u{feff}初稿");
    }
}

#[test]
fn input_on_the_completion_frame_prevents_a_deferred_exit() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _, ctx) = short_draft(dir.path(), ViewMode::Edit);
    app.request_save();
    assert!(app.defer_exit_for_writes());
    settle(&mut app);
    let output = shortcut_editor_frame(&mut app, &ctx, vec![egui::Event::Text("留下".into())]);
    assert!(!app.allow_close);
    assert!(
        !output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .contains(&ViewportCommand::Close)
    );
    assert_eq!(app.session[0].content, "初稿留下");
    assert!(app.session[0].dirty);
}

#[test]
fn a_failed_save_remains_visible_on_other_tabs_and_links_to_the_exact_draft() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, path, ctx) = short_draft(dir.path(), ViewMode::Edit);
    fs::write(&path, "他人修订").unwrap();
    let before = app.session[0].snapshot();
    app.request_save();
    app.new_document();
    let other = app.session[1].snapshot();
    settle(&mut app);
    app.status = "其他消息".into();
    click_narrow(&mut app, &ctx, "保存失败 · 长文.md");
    click_narrow(&mut app, &ctx, "查看文稿");
    assert_eq!(app.session.active().unwrap().snapshot(), before);
    assert_eq!(app.session[1].snapshot(), other);
    assert_eq!(fs::read_to_string(path).unwrap(), "他人修订");
    assert!(app.external_changes.has_conflict(app.session[0].id()));
}

#[test]
fn shutdown_bypassing_window_close_finishes_submitted_versions_and_saves_remaining_drafts() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, path) = opened(dir.path());
    append(&mut app.session[0], "已提交");
    app.request_save();
    append(&mut app.session[0], "未提交");
    eframe::App::on_exit(&mut app, None);
    assert!(!app.saves.busy());
    assert!(fs::read_to_string(&path).unwrap().ends_with("已提交"));
    let entries = app.recovery_store.load().unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].content.ends_with("未提交"));
    assert!(
        entries[0]
            .base_content
            .as_ref()
            .unwrap()
            .ends_with("已提交")
    );
}

#[test]
fn file_checks_ignore_only_saving_tabs_for_new_and_in_flight_reads() {
    for started in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, path) = opened(dir.path());
        let before = app.session[0].snapshot();
        let other = dir.path().join("另文.md");
        fs::write(&other, "旧稿").unwrap();
        assert!(app.open_paths_now([other.clone()]));
        app.activate_document(0);
        fs::write(&other, "外部程序的新稿").unwrap();
        if started {
            queue_disk_reload(&mut app, &path);
        }
        let hold = hold_next();
        app.request_save();
        let ctx = Context::default();
        if !started {
            fs::write(&path, "external text arrived").unwrap();
            app.external_changes = ExternalChanges::new(Instant::now() - Duration::from_secs(3));
            app.poll_external_changes(&ctx);
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.external_changes.pending() {
            app.poll_external_changes(&ctx);
            std::thread::yield_now();
            assert!(Instant::now() < deadline);
        }
        assert_eq!(app.session[0].snapshot(), before);
        assert_eq!(app.session[1].content, "外部程序的新稿");
        drop(hold);
        settle(&mut app);
        assert!(app.external_changes.has_conflict(app.session[0].id()));
        assert_eq!(fs::read_to_string(path).unwrap(), "external text arrived");
    }
}

#[test]
fn legacy_save_failure_exposes_utf8_conversion_and_retry_on_the_original_tab() {
    for convert in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("旧稿.md");
        let raw = encoding_rs::GBK.encode("中文测试\r\n").0;
        fs::write(&path, &raw).unwrap();
        let mut app = isolated_app(dir.path());
        app.state.view_mode = ViewMode::Edit;
        assert!(app.open_paths_now([path.clone()]));
        assert_eq!(
            app.session[0].encoding,
            TextEncoding::Legacy(encoding_rs::GBK)
        );
        append(&mut app.session[0], "🙂");
        app.execute(AppCommand::Save);
        assert!(app.saves.busy());
        settle(&mut app);
        assert_eq!(fs::read(&path).unwrap(), raw.as_ref());
        assert!(app.session[0].dirty);
        let ctx = Context::default();
        ctx.enable_accesskit();
        install_fonts(&ctx);
        click_narrow(&mut app, &ctx, "保存失败 · 旧稿.md");
        let tree = shortcut_editor_frame(&mut app, &ctx, vec![])
            .platform_output
            .accesskit_update
            .unwrap();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.label() == Some("另存为 UTF-8…"))
        );
        if convert {
            let dest = dir.path().join("新稿.md");
            app.save_to_selected_path(0, dest.clone(), Some(TextEncoding::Utf8))
                .unwrap();
            app.note_saved(0);
            app.save_recovery_snapshot();
            assert_eq!(fs::read_to_string(dest).unwrap(), "中文测试\r\n🙂");
            assert_eq!(fs::read(&path).unwrap(), raw.as_ref());
        } else {
            app.session[0].undo().unwrap();
            append(&mut app.session[0], "追加");
            click_narrow(&mut app, &ctx, "重试保存");
            settle(&mut app);
            assert_eq!(
                fs::read(&path).unwrap(),
                encoding_rs::GBK.encode("中文测试\r\n追加").0.as_ref()
            );
            assert_eq!(
                app.session[0].encoding,
                TextEncoding::Legacy(encoding_rs::GBK)
            );
        }
        assert!(!app.session[0].dirty);
        assert!(app.recovery_store.load().unwrap().is_empty());
        let tree = shortcut_editor_frame(&mut app, &ctx, vec![])
            .platform_output
            .accesskit_update
            .unwrap();
        assert!(
            !tree
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some("保存失败 · 旧稿.md"))
        );
    }
}

#[test]
fn save_detects_a_same_length_rewrite_with_the_original_timestamp() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, path) = opened(dir.path());
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(1700000000))
        .unwrap();
    app.session[0].reload().unwrap();
    let before = fs::metadata(&path).unwrap();
    let disk = fs::read_to_string(&path)
        .unwrap()
        .replacen("研究", "随笔", 1);
    append(&mut app.session[0], "编辑中");
    let submitted = app.session[0].snapshot();
    let hold = hold_next();
    app.request_save();
    fs::write(&path, &disk).unwrap();
    let modified = before.modified().unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_eq!(before.len(), fs::metadata(&path).unwrap().len());
    assert_eq!(modified, fs::metadata(&path).unwrap().modified().unwrap());
    drop(hold);
    settle(&mut app);
    assert!(app.external_changes.has_conflict(app.session[0].id()));
    assert_eq!(app.session[0].snapshot(), submitted);
    assert!(app.session[0].dirty);
    assert_eq!(fs::read_to_string(&path).unwrap(), disk);
    assert_eq!(
        app.recovery_store.load().unwrap()[0].content,
        submitted.text()
    );
    // A metadata-only poll must not dismiss a confirmed save conflict.
    let now = Instant::now();
    for round in 1..=3 {
        app.external_changes
            .scan(&mut app.session, now + Duration::from_secs(3 * round));
        assert!(app.external_changes.has_conflict(app.session[0].id()));
    }
    assert_eq!(app.session[0].snapshot(), submitted);
}

#[test]
fn simultaneous_export_and_save_share_one_exit_request_in_both_completion_orders() {
    use export::background::{Destination, Job, Outcome};
    for export_first in [false, true] {
        for failure in [None, Some("save"), Some("export")] {
            let dir = tempfile::tempdir().unwrap();
            let (mut app, path, ctx) = short_draft(dir.path(), ViewMode::Edit);
            let output = dir.path().join("打印.pdf");
            let (job, done) = Job::pending(&app.session[0], Destination::Pdf(output.clone()));
            app.exporting.job = Some(job);
            let hold = hold_next();
            app.request_save();
            assert!(app.defer_exit_for_writes());
            if failure == Some("save") {
                fs::write(&path, "外部修订").unwrap();
            }
            let export = |app: &mut RuporaApp| {
                let outcome = if failure == Some("export") {
                    Err("导出失败".into())
                } else {
                    Ok(Outcome::Finished(output))
                };
                done.send(outcome).unwrap();
                app.finish_export();
            };
            if export_first {
                export(&mut app);
                assert!(!app.allow_close);
                drop(hold);
                settle(&mut app);
            } else {
                drop(hold);
                settle(&mut app);
                assert!(!app.allow_close);
                export(&mut app);
            }
            assert_eq!(app.waiting_to_exit, failure.is_none());
            let frame = shortcut_editor_frame(&mut app, &ctx, vec![]);
            assert_eq!(app.allow_close, failure.is_none());
            assert_eq!(
                frame.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .contains(&ViewportCommand::Close),
                failure.is_none()
            );
            assert_eq!(app.session[0].dirty, failure == Some("save"));
        }
    }
}
