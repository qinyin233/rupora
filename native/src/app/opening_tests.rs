use super::panel_input::*;
use super::*;
use egui::accesskit::{Action, TreeUpdate};

fn frame(app: &mut RuporaApp, ctx: &Context, events: Vec<egui::Event>) -> TreeUpdate {
    let output = editor_frame_at_size(app, ctx, events, egui::vec2(925., 610.));
    drain_ordered_input(app, ctx);
    output.platform_output.accesskit_update.unwrap()
}

fn finish(app: &mut RuporaApp, ctx: &Context) {
    let limit = Instant::now() + Duration::from_secs(10);
    while app.opening.busy()
        || !app.ordered_raw_input.is_empty()
        || app.ordered_shell_pending
        || app.ordered_input_pass.is_some()
    {
        editor_frame_at_size(app, ctx, vec![], egui::vec2(925., 610.));
        assert!(Instant::now() < limit, "loading did not complete");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn forward_launch(root: &Path, app: &mut RuporaApp, files: &[PathBuf]) {
    use crate::instance::InstanceRole;
    let InstanceRole::Primary(primary) = InstanceCoordinator::acquire_at(root, &[]).unwrap() else {
        panic!("missing primary")
    };
    app.instance_coordinator = Some(primary);
    assert!(matches!(
        InstanceCoordinator::acquire_at(root, files).unwrap(),
        InstanceRole::Secondary
    ));
}

fn wait_for_forwarded_tab(app: &mut RuporaApp, ctx: &Context) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.session.documents().len() == 1 {
        assert!(
            Instant::now() < deadline,
            "launch request was not delivered"
        );
        shortcut_editor_frame(app, ctx, vec![]);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(app.session.documents().len(), 2);
    assert_eq!(app.session.active().unwrap().content, "外部正文");
}

#[test]
fn forwarded_launch_restores_a_minimized_window_before_opening_the_file() {
    for with_file in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("第二份 笔记.md");
        fs::write(&path, "外部正文").unwrap();
        let mut app = isolated_app(dir.path());
        app.new_document();
        app.queue_editor_selection(0..0);
        let ctx = context();
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        let original = app.session.active_id();
        let paths = if with_file {
            std::slice::from_ref(&path)
        } else {
            &[]
        };
        forward_launch(dir.path(), &mut app, paths);
        let inbox = dir.path().join("open-requests.jsonl");
        let request = fs::read(&inbox).unwrap();
        assert!(!request.is_empty());
        let frame = shortcut_raw_frame(
            &mut app,
            &ctx,
            egui::RawInput {
                events: vec![
                    egui::Event::Text("归原稿".into()),
                    egui::Event::WindowFocused(false),
                ],
                focused: false,
                ..Default::default()
            },
            false,
        );
        assert!(app.ordered_shell_pending);
        let commands = &frame.viewport_output[&egui::ViewportId::ROOT].commands;
        for command in [
            ViewportCommand::Minimized(false),
            ViewportCommand::Visible(true),
            ViewportCommand::Focus,
        ] {
            assert!(
                commands.contains(&command),
                "{commands:?} missing {command:?}"
            );
        }
        assert_eq!(fs::read(&inbox).unwrap(), request);
        assert_eq!(app.session.active_id(), original);
        assert!(app.session[0].content.is_empty());
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(app.session[0].content, "归原稿");
        if with_file {
            wait_for_forwarded_tab(&mut app, &ctx);
            assert!(fs::read(inbox).unwrap().is_empty());
        } else {
            assert_eq!(app.session.active_id(), original);
        }
    }
}

#[test]
fn forwarded_launch_does_not_take_the_current_frames_input() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("转交.md");
    fs::write(&path, "外部正文").unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.queue_editor_selection(0..0);
    let ctx = context();
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    let original = app.session.active_id();
    forward_launch(dir.path(), &mut app, &[path]);
    shortcut_editor_frame(&mut app, &ctx, vec![egui::Event::Text("原窗口".into())]);
    assert_eq!(app.session.active_id(), original);
    assert_eq!(app.session[0].content, "原窗口");
    wait_for_forwarded_tab(&mut app, &ctx);
    assert_eq!(app.session[0].content, "原窗口");
}

#[test]
fn forwarded_launch_waits_through_an_ime_pause_and_confirmation() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("转交.md");
        fs::write(&path, "外部正文").unwrap();
        let mut app = isolated_app(dir.path());
        app.new_document();
        app.state.view_mode = mode;
        app.queue_editor_selection(0..0);
        let ctx = context();
        frame(&mut app, &ctx, vec![]);
        let original = app.session.active_id();
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                text: "xin".into(),
                active_range_chars: Some(0..3),
            })],
        );
        assert!(app.editor_surface.composing());
        forward_launch(dir.path(), &mut app, &[path]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.session.active_id(), original);
        assert!(app.session[0].content.is_empty());
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Ime(egui::ImeEvent::Commit("新".into()))],
        );
        assert_eq!(app.session[0].content, "新");
        wait_for_forwarded_tab(&mut app, &ctx);
        assert_eq!(app.session[0].content, "新");
    }
}

#[test]
fn background_open_preserves_current_edits_history_and_ime_target() {
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("外部.md");
        fs::write(&file, "独立文稿").unwrap();
        let mut app = isolated_app(dir.path());
        app.new_document();
        app.state.view_mode = mode;
        app.queue_editor_selection(0..0);
        let original = app.session.active_id();
        let ctx = context();
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("新".into())]);
        app.start_open([file.clone()]);
        frame(&mut app, &ctx, vec![egui::Event::Text("文".into())]);
        finish(&mut app, &ctx);
        assert_eq!(app.session.active_id(), original);
        assert_eq!(app.session[0].content, "新文");
        assert_eq!(app.active_selection(0), 2..2);
        assert_eq!(app.session[1].content, "独立文稿");
        assert_eq!(app.state.recent_files.len(), 1);
        frame(&mut app, &ctx, vec![egui::Event::Text("稿".into())]);
        assert_eq!(app.session[0].content, "新文稿");
        frame(&mut app, &ctx, vec![command_key(Key::Z)]);
        assert_eq!(app.session[0].content, "", "{mode:?}");
        assert!(!app.session[1].dirty);
        assert_eq!(fs::read_to_string(&file).unwrap(), "独立文稿");
    }
}

#[test]
fn opening_another_file_preserves_redo_in_a_blank_untitled_document() {
    for mode in [ViewMode::Hybrid, ViewMode::Split, ViewMode::Edit] {
        for worker in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("另一篇.md");
            fs::write(&path, "文件").unwrap();
            let mut app = isolated_app(dir.path());
            app.new_document();
            app.state.view_mode = mode;
            app.queue_editor_selection(0..0);
            let ctx = context();
            frame(&mut app, &ctx, vec![]);
            let id = app.session[0].id();
            frame(&mut app, &ctx, vec![egui::Event::Text("新🙂稿".into())]);
            frame(&mut app, &ctx, vec![command_key(Key::Z)]);
            assert!(!app.session[0].dirty && app.session[0].content.is_empty());
            assert!(app.session[0].can_redo());
            if worker {
                app.start_open([path.clone()]);
            } else {
                app.open_paths([path.clone()]);
            }
            finish(&mut app, &ctx);
            assert_eq!(
                app.session.index_of(id),
                Some(0),
                "{mode:?} worker={worker}"
            );
            assert_eq!(app.session.active_index(), Some(1));
            app.cycle_document(false);
            frame(&mut app, &ctx, vec![]);
            frame(&mut app, &ctx, vec![command_key(Key::Y)]);
            assert_eq!(app.session[0].content, "新🙂稿");
            assert_eq!(app.active_selection(0), 3..3);
            assert!(app.session[0].dirty);
            assert_eq!(app.session[1].content, "文件");
            assert_eq!(fs::read_to_string(&path).unwrap(), "文件");
        }
    }
}

#[test]
fn opening_another_file_preserves_undo_after_deleting_the_last_character() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("转交.md");
    fs::write(&path, "外部正文").unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    let id = app.session[0].id();
    app.state.view_mode = ViewMode::Hybrid;
    app.queue_editor_selection(0..0);
    let ctx = context();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![egui::Event::Text("新".into())]);
    frame(&mut app, &ctx, vec![pressed(Key::Backspace)]);
    assert!(!app.session[0].dirty && app.session[0].content.is_empty());
    assert!(app.session[0].can_undo());
    forward_launch(dir.path(), &mut app, &[path]);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.index_of(id), Some(0));
    assert_eq!(app.session.active_index(), Some(1));
    app.cycle_document(false);
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![command_key(Key::Z)]);
    assert_eq!(app.session[0].content, "新");
    assert_eq!(app.session[1].content, "外部正文");
}

#[test]
fn background_open_replaces_an_untouched_placeholder_in_request_order_and_deduplicates_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..6)
        .map(|i| {
            let path = dir.path().join(format!("文稿{i}.md"));
            fs::write(&path, format!("第{i}份")).unwrap();
            path
        })
        .collect();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    let ctx = context();
    frame(&mut app, &ctx, vec![]);
    let mut requested = paths.clone();
    requested.push(dir.path().join(".").join("文稿1.md"));
    app.open_paths(requested);
    assert!(app.opening.busy());
    assert_eq!(app.session.documents().len(), 1);
    let loading = frame(&mut app, &ctx, vec![]);
    node(&loading, "取消打开文稿");
    node(&loading, "正在打开 1/7 · 文稿0.md");
    finish(&mut app, &ctx);
    assert_eq!(app.session.documents().len(), paths.len());
    for (i, doc) in app.session.documents().iter().enumerate() {
        assert_eq!(doc.content, format!("第{i}份"));
    }
    assert_eq!(app.session.active_index(), Some(1));
    assert_eq!(app.state.recent_files.len(), paths.len());
    frame(&mut app, &ctx, vec![egui::Event::Text("稿".into())]);
    assert_eq!(app.session[1].content.replace('稿', ""), "第1份");
    assert!(app.session[1].dirty);
}

#[test]
fn background_open_failure_can_be_dismissed_or_retried_without_touching_the_draft() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("春天.md");
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    app.insert_text("草稿", EditKind::Other);
    let token = app.session[0].snapshot_token();
    let ctx = context();
    frame(&mut app, &ctx, vec![]);
    for dismiss in [true, false] {
        app.open_paths([path.clone()]);
        finish(&mut app, &ctx);
        let failed = frame(&mut app, &ctx, vec![]);
        node(&failed, "打开失败 · 春天.md");
        assert_eq!(app.session.active_index(), Some(0));
        if dismiss {
            let ignore = target(&failed, "忽略打开错误", Action::Click);
            frame(&mut app, &ctx, vec![ignore]);
            let clean = frame(&mut app, &ctx, vec![]);
            assert!(
                !clean
                    .nodes
                    .iter()
                    .any(|(_, n)| n.label() == Some("重试打开文稿"))
            );
        } else {
            fs::write(&path, "恢复文件").unwrap();
            let retry = target(&failed, "重试打开文稿", Action::Click);
            frame(&mut app, &ctx, vec![retry]);
            finish(&mut app, &ctx);
            assert_eq!(app.session.active_index(), Some(1));
            assert_eq!(app.session[1].content, "恢复文件");
        }
    }
    assert_eq!(app.session[0].snapshot_token(), token);
    assert_eq!(app.session[0].content, "草稿");
    assert!(app.session[0].dirty);
}

#[test]
fn background_open_cancel_action_and_escape_do_not_install_late_results() {
    for shortcut in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("临时.md");
        fs::write(&path, "临时").unwrap();
        let mut app = isolated_app(dir.path());
        app.new_document();
        app.state.view_mode = ViewMode::Edit;
        app.queue_editor_selection(0..0);
        let ctx = context();
        frame(&mut app, &ctx, vec![]);
        let previous = app.session.active_id();
        app.start_open([path.clone()]);
        let loading = frame(&mut app, &ctx, vec![]);
        let cancel = if shortcut {
            pressed(Key::Escape)
        } else {
            target(&loading, "取消打开文稿", Action::Click)
        };
        frame(&mut app, &ctx, vec![cancel]);
        assert!(!app.opening.busy());
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.session.active_id(), previous);
        assert!(app.state.recent_files.is_empty());
        app.start_open([path.clone()]);
        finish(&mut app, &ctx);
        assert_eq!(app.session.documents().len(), 1);
        assert_eq!(app.session[0].content, "临时");
    }
}

#[test]
fn background_open_restores_saved_active_file_and_persists_unfinished_tabs_without_resurrecting_closed_ones()
 {
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..6)
        .map(|i| {
            let path = dir.path().join(format!("旧会话{i}.md"));
            fs::write(&path, format!("第{i}页")).unwrap();
            crate::document::canonical_document_path(&path).unwrap()
        })
        .collect();
    for close_first in [false, true] {
        let mut app = isolated_app(dir.path());
        app.state.session_files = paths.clone();
        app.state.active_session_file = Some(paths[3].clone());
        app.restore_session(0);
        assert!(app.opening.busy());
        let ctx = context();
        let mut storage = TestAppStorage::default();
        eframe::App::save(&mut app, &mut storage);
        let state = restore_persisted_state(Some(&storage));
        assert_eq!(state.session_files, paths);
        assert_eq!(state.active_session_file.as_ref(), Some(&paths[3]));
        if close_first {
            let limit = Instant::now() + Duration::from_secs(5);
            while app.session[0].path.is_none() {
                frame(&mut app, &ctx, vec![]);
                assert!(Instant::now() < limit);
            }
            app.close_document(0);
            eframe::App::save(&mut app, &mut storage);
            let state = restore_persisted_state(Some(&storage));
            assert_eq!(state.session_files, &paths[1..]);
        }
        finish(&mut app, &ctx);
        if close_first {
            assert!(app.session.document_id_for_path(&paths[0]).is_none());
        } else {
            assert_eq!(app.session.documents().len(), paths.len());
            assert_eq!(app.session.active_index(), Some(3));
            assert_eq!(app.session[3].content, "第3页");
        }
    }
}

#[test]
fn background_open_keeps_recovered_drafts_active_during_session_reload() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.insert_text("未保存的工作", EditKind::Other);
    let previous = app.session.active().unwrap().snapshot_token();
    for i in 0..5 {
        let path = dir.path().join(format!("{i}.md"));
        fs::write(&path, "archive").unwrap();
        app.state.session_files.push(path);
    }
    let ignored = dir.path().join("忽略.exe");
    fs::write(&ignored, "unrelated").unwrap();
    app.state.session_files.push(ignored);
    app.restore_session(1);
    finish(&mut app, &context());
    assert_eq!(app.session.active().unwrap().snapshot_token(), previous);
    assert_eq!(app.session[0].content, "未保存的工作");
    assert_eq!(app.session.documents().len(), 6);
}

#[test]
fn background_open_quick_open_suffix_stays_with_the_chosen_file_while_an_older_request_is_pending()
{
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("待处理.md");
    let next = dir.path().join("新选择.md");
    fs::write(&first, "先前的文件").unwrap();
    fs::write(&next, "新选择").unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    app.insert_text("原文", EditKind::Other);
    app.state.recent_files.push(next.clone());
    let ctx = context();
    frame(&mut app, &ctx, vec![]);
    frame(
        &mut app,
        &ctx,
        vec![command_key(Key::P), egui::Event::Text("新选择".into())],
    );
    app.start_open([first.clone()]);
    editor_frame_at_size(
        &mut app,
        &ctx,
        vec![pressed(Key::Enter), egui::Event::Text("入".into())],
        egui::vec2(925., 610.),
    );
    finish(&mut app, &ctx);
    let a = app.session.document_id_for_path(&first).unwrap();
    let b = app.session.document_id_for_path(&next).unwrap();
    assert_eq!(app.session[0].content, "原文");
    assert_eq!(app.session.get(a).unwrap().content, "先前的文件");
    let chosen = app.session.get(b).unwrap();
    assert_eq!(app.session.active_id(), Some(b));
    assert!(chosen.content.contains('入'));
    assert_eq!(chosen.content.replace('入', ""), "新选择");
}

#[test]
fn background_open_keeps_preedit_and_commit_in_the_current_document() {
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("另一篇.md");
        fs::write(&path, "文件").unwrap();
        let mut app = isolated_app(dir.path());
        app.new_document();
        app.state.view_mode = mode;
        app.queue_editor_selection(0..0);
        let ctx = context();
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                text: "ni".into(),
                active_range_chars: Some(0..2),
            })],
        );
        assert!(app.editor_surface.composing(), "{mode:?}");
        app.start_open([path.clone()]);
        finish(&mut app, &ctx);
        assert_eq!(app.session.active_index(), Some(0));
        assert!(app.session[0].content.is_empty());
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Ime(egui::ImeEvent::Commit("你".into()))],
        );
        assert_eq!(app.session[0].content, "你", "{mode:?}");
        assert_eq!(app.session[1].content, "文件");
    }
}

#[test]
fn background_open_failed_or_cancelled_input_goes_to_an_undoable_draft() {
    for outcome in ["missing", "escape", "button", "pointer", "locked"] {
        let dir = tempfile::tempdir().unwrap();
        let next = dir.path().join("另一份.md");
        let mut app = isolated_app(dir.path());
        app.new_document();
        app.state.view_mode = ViewMode::Edit;
        app.insert_text("原稿", EditKind::Other);
        let old = app.session[0].snapshot_token();
        app.state.recent_files.push(next.clone());
        let _lock = if outcome == "locked" {
            fs::write(&next, "独占").unwrap();
            Some(Document::open(&next).unwrap())
        } else {
            None
        };
        let ctx = context();
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![command_key(Key::P), egui::Event::Text("另一".into())],
        );
        let size = egui::vec2(925., 610.);
        let tree = editor_frame_at_size(
            &mut app,
            &ctx,
            vec![
                pressed(Key::Enter),
                egui::Event::Text("留".into()),
                egui::Event::Ime(egui::ImeEvent::Commit("下".into())),
                egui::Event::Paste("来\r\n🙂".into()),
                command_key(Key::Z),
            ],
            size,
        )
        .platform_output
        .accesskit_update
        .unwrap();
        if !matches!(outcome, "missing" | "locked") {
            assert!(app.opening.waiting_for_editor);
            let cancel = match outcome {
                "escape" => vec![pressed(Key::Escape)],
                "button" => vec![target(&tree, "取消打开文稿", Action::Click)],
                _ => {
                    let id = node(&tree, "取消打开文稿");
                    let r = tree
                        .nodes
                        .iter()
                        .find(|(key, _)| *key == id)
                        .unwrap()
                        .1
                        .bounds()
                        .unwrap();
                    let pos =
                        egui::pos2(((r.x0 + r.x1) * 0.5) as f32, ((r.y0 + r.y1) * 0.5) as f32);
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            modifiers: egui::Modifiers::NONE,
                        },
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: false,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ]
                }
            };
            editor_frame_at_size(&mut app, &ctx, cancel, size);
            assert!(!app.opening.busy(), "{outcome}");
        }
        finish(&mut app, &ctx);
        assert_eq!(app.session[0].snapshot_token(), old, "{outcome}");
        assert_eq!(app.session[0].content, "原稿");
        assert_eq!(app.session.active_index(), Some(1), "{outcome}");
        assert!(app.session[1].dirty);
        assert!(app.session[1].path.is_none());
        assert_eq!(app.session[1].content, "留下来\n🙂", "{outcome}");
        frame(&mut app, &ctx, vec![command_key(Key::Z)]);
        assert!(app.session[1].content.is_empty(), "{outcome}");
        assert_eq!(app.session[0].content, "原稿");
    }
}

#[test]
fn background_open_mixed_drop_keeps_attachments_out_of_the_wrong_document() {
    let dir = tempfile::tempdir().unwrap();
    // Missing paths cannot yet be canonicalized. On retry, the same
    // spelling may resolve to a different absolute path (including on macOS).
    let nested = dir.path().join("文件夹");
    fs::create_dir(&nested).unwrap();
    let target = nested.join("..").join("稿件.md");
    let image = dir.path().join("配图.png");
    fs::write(&image, b"fixture").unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    app.insert_text("不动", EditKind::Other);
    let ctx = context();
    frame(&mut app, &ctx, vec![]);
    for success in [false, true] {
        if success {
            fs::write(&target, "稿件").unwrap();
        }
        let raw = egui::RawInput {
            dropped_files: [&target, &image]
                .into_iter()
                .map(|path| egui::DroppedFile {
                    path: Some(path.clone()),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        shortcut_raw_frame(&mut app, &ctx, raw, true);
        assert_eq!(app.session[0].content, "不动");
        let tree = frame(&mut app, &ctx, vec![]);
        if success {
            assert_eq!(app.session.active_index(), Some(1));
            assert!(app.session[1].content.contains("![配图]"));
            assert!(
                !tree
                    .nodes
                    .iter()
                    .any(|(_, n)| n.label() == Some("重试打开文稿"))
            );
        } else {
            node(&tree, "重试打开文稿");
        }
    }
}

#[test]
fn background_open_large_file_preserves_an_edit_made_while_loading() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("长篇.md");
    let data = "段落 body\n\n".repeat(24000);
    assert!(data.len() >= 256 * 1024);
    fs::write(&path, &data).unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    let ctx = context();
    app.queue_editor_selection(0..0);
    frame(&mut app, &ctx, vec![]);
    app.open_paths([path]);
    assert!(app.opening.busy());
    frame(&mut app, &ctx, vec![egui::Event::Text("原稿".into())]);
    finish(&mut app, &ctx);
    assert_eq!(app.session[0].content, "原稿");
    assert!(app.session[1].content == data);
    assert_eq!(app.session.active_index(), Some(0));
}

#[test]
fn background_open_queued_alias_keeps_ordered_input_across_minimization() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("同一篇.md");
    fs::write(&path, "原文").unwrap();
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        let mut app = isolated_app(dir.path());
        app.new_document();
        app.state.view_mode = mode;
        app.insert_text("草稿", EditKind::Other);
        let token = app.session[0].snapshot_token();
        app.state.recent_files.push(path.clone());
        let ctx = context();
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![command_key(Key::P), egui::Event::Text("同一".into())],
        );
        app.start_open([dir.path().join(".").join("同一篇.md")]);
        editor_frame_at_size(
            &mut app,
            &ctx,
            vec![pressed(Key::Enter), egui::Event::Text("新".into())],
            egui::vec2(925., 610.),
        );
        shortcut_raw_frame(
            &mut app,
            &ctx,
            egui::RawInput {
                events: vec![egui::Event::Ime(egui::ImeEvent::Commit("字".into()))],
                ..Default::default()
            },
            false,
        );
        assert_eq!(app.session[0].snapshot_token(), token);
        finish(&mut app, &ctx);
        assert_eq!(app.session.documents().len(), 2);
        assert_eq!(app.session.active_index(), Some(1));
        assert_eq!(app.session[0].snapshot_token(), token);
        assert!(
            app.session[1].content.contains("新字"),
            "{mode:?} {:?}",
            app.session[1].content
        );
        assert_eq!(app.session[1].content.replace("新字", ""), "原文");
        assert_eq!(fs::read_to_string(&path).unwrap(), "原文");
    }
}

#[test]
fn background_open_clears_only_the_repaired_request_after_an_alias_becomes_available() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("临时");
    let target = nested.join("..").join("恢复.md");
    let other = dir.path().join("缺失.md");
    let mut app = isolated_app(dir.path());
    app.new_document();
    let ctx = context();
    frame(&mut app, &ctx, vec![]);
    app.open_paths([target.clone(), other.clone()]);
    finish(&mut app, &ctx);
    node(&frame(&mut app, &ctx, vec![]), "2 项打开失败 · 恢复.md");
    fs::create_dir(&nested).unwrap();
    fs::write(&target, "恢复正文").unwrap();
    app.start_open([target]);
    finish(&mut app, &ctx);
    node(&frame(&mut app, &ctx, vec![]), "打开失败 · 缺失.md");
    assert_eq!(app.session.documents().len(), 1);
    assert_eq!(app.session[0].content, "恢复正文");
    assert!(app.session[0].path.as_ref().unwrap().ends_with("恢复.md"));
}

fn linked_notes(root: &Path) -> (RuporaApp, usize) {
    let source = root.join("计划.md");
    fs::write(&source, "[记录](长篇.md#水位)").unwrap();
    let mut text = "北岸观测记录，白鹭。\n\n".repeat(11000);
    assert!(text.len() >= 256 * 1024);
    let at = text.chars().count();
    text.push_str("## 水位\n\n水深 3 米");
    fs::write(root.join("长篇.md"), text).unwrap();
    let mut app = isolated_app(root);
    app.state.view_mode = ViewMode::Edit;
    assert!(app.open_paths_now([source]));
    app.queue_editor_selection(3..3);
    (app, at)
}

#[test]
fn background_link_reveals_the_fragment_and_reuses_an_edited_tab() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, at) = linked_notes(dir.path());
    let ctx = context();
    app.open_preview_destination(0, "长篇.md#%E6%B0%B4%E4%BD%8D");
    assert!(app.opening.busy());
    assert_eq!(app.session.active_index(), Some(0));
    assert_eq!(app.active_selection(0), 3..3);
    finish(&mut app, &ctx);
    assert_eq!(app.session.active_index(), Some(1));
    assert_eq!(app.active_selection(1), at..at);
    assert_eq!(app.status, "已定位到：水位");
    app.session[1].edit(EditKind::Other, None, |s| {
        s.insert_str(0, "新🙂\n\n");
        None
    });
    app.follow_history(false);
    assert_eq!(app.session.active_index(), Some(0));
    assert_eq!(app.active_selection(0), 3..3);
    app.open_preview_destination(0, "长篇.md#水位");
    assert!(!app.opening.busy());
    assert_eq!(app.active_selection(1), at + 4..at + 4);
    assert!(app.session[1].dirty);
    assert_eq!(app.session.documents().len(), 2);
}

#[test]
fn background_link_cannot_move_a_caret_after_typing_or_cancellation() {
    for cancel in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _) = linked_notes(dir.path());
        let ctx = context();
        frame(&mut app, &ctx, vec![]);
        app.open_preview_destination(0, "长篇.md#水位");
        app.launch_open(&ctx);
        if cancel {
            app.cancel_open();
        }
        frame(&mut app, &ctx, vec![egui::Event::Text("稿".into())]);
        finish(&mut app, &ctx);
        assert_eq!(app.session.active_index(), Some(0));
        assert_eq!(app.active_selection(0), 4..4);
        assert!(app.session[0].content.contains('稿'));
        assert_eq!(app.session.documents().len(), if cancel { 1 } else { 2 });
        assert!(!app.status.contains("已定位"));
        assert_eq!(app.trail.destination(false), None);
    }
}

#[test]
fn background_link_only_follows_the_final_request_and_its_own_anchor() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = linked_notes(dir.path());
    let other = dir.path().join("短篇.md");
    fs::write(&other, "### 水位\n\n## 日期\n\n阴").unwrap();
    let ctx = context();
    app.open_preview_destination(0, "长篇.md#水位");
    app.open_preview_destination(0, "短篇.md#日期");
    finish(&mut app, &ctx);
    assert_eq!(app.session.active_index(), Some(2));
    let expected = "### 水位\n\n".chars().count();
    assert_eq!(app.active_selection(2), expected..expected);
    assert_eq!(app.status, "已定位到：日期");
    app.follow_history(false);
    assert_eq!(app.session.active_index(), Some(0));
    assert_eq!(app.active_selection(0), 3..3);
    assert_eq!(app.trail.destination(false), None);
    app.follow_history(true);
    assert_eq!(app.active_selection(2), expected..expected);
}

#[test]
fn background_link_reports_a_missing_heading_without_claiming_success() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = linked_notes(dir.path());
    app.open_preview_destination(0, "长篇.md#过期标题");
    finish(&mut app, &context());
    assert_eq!(app.session.active_index(), Some(1));
    assert_eq!(app.active_selection(1), 0..0);
    assert_eq!(app.status, "找不到文档内锚点：#过期标题");
}

#[cfg(unix)]
#[test]
fn background_link_does_not_follow_an_alias_introduced_while_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("workspace");
    fs::create_dir(&root).unwrap();
    let (mut app, _) = linked_notes(&root);
    app.open_preview_destination(0, "长篇.md#水位");
    let outside = dir.path().join("其他.md");
    fs::write(&outside, "## 水位").unwrap();
    fs::rename(root.join("长篇.md"), root.join("已移走.md")).unwrap();
    std::os::unix::fs::symlink(outside, root.join("长篇.md")).unwrap();
    finish(&mut app, &context());
    assert_eq!(app.session.documents().len(), 1);
    assert_eq!(app.active_selection(0), 3..3);
    assert!(app.status.contains("文件位置已更改"));
}
