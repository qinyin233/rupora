//! Drive the file watcher through the same UI frames and input as editing.
use super::panel_input::{context, send};
use super::*;
use egui::{Event, ImeEvent};

fn opened(root: &Path, mode: ViewMode, src: &str) -> (RuporaApp, PathBuf, Context) {
    let path = root.join("湖岸.md");
    fs::write(&path, src).unwrap();
    let mut app = isolated_app(root);
    app.state.view_mode = mode;
    assert!(app.open_paths_now([path.clone()]));
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    (app, path, ctx)
}

fn refresh(app: &mut RuporaApp, ctx: &Context, text: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.session[0].content != text {
        send(app, ctx, vec![]);
        std::thread::yield_now();
        assert!(Instant::now() < deadline, "{}", app.status);
    }
    send(app, ctx, vec![]);
    assert!(!app.session[0].dirty && !app.session[0].can_undo());
}

fn due(app: &mut RuporaApp) {
    app.external_changes = ExternalChanges::new(Instant::now() - Duration::from_secs(3));
}

#[test]
fn cancelling_ime_then_reloading_keeps_the_next_commit_on_its_own_line() {
    for mode in [ViewMode::Hybrid, ViewMode::Edit, ViewMode::Split] {
        let dir = tempfile::tempdir().unwrap();
        let base = "# 湖岸 10\n\n甲🙂乙\n山。\n";
        let disk = base.replace('山', "湖");
        let (mut app, path, ctx) = opened(dir.path(), mode, base);
        let p = base.chars().position(|c| c == '山').unwrap();
        app.queue_editor_selection(p..p);
        send(&mut app, &ctx, vec![]);
        let preedit = || {
            Event::Ime(ImeEvent::Preedit {
                text: "xin".into(),
                active_range_chars: Some(0..3),
            })
        };
        send(&mut app, &ctx, vec![preedit()]);
        assert!(app.editor_surface.composing());
        fs::write(&path, &disk).unwrap();
        due(&mut app);
        send(&mut app, &ctx, vec![]);
        assert!(app.editor_surface.composing());
        assert_eq!(app.session[0].content, base);
        assert!(!app.external_changes.pending());
        send(
            &mut app,
            &ctx,
            vec![Event::Ime(ImeEvent::Commit(String::new()))],
        );
        refresh(&mut app, &ctx, &disk);
        assert_eq!(app.active_selection(0), p..p, "{mode:?}");
        send(
            &mut app,
            &ctx,
            vec![preedit(), Event::Ime(ImeEvent::Commit("新".into()))],
        );
        assert_eq!(
            app.session[0].content,
            disk.replace("湖。", "新湖。"),
            "{mode:?}"
        );
        app.undo_active();
        assert_eq!(app.session[0].content, disk);
        assert_eq!(fs::read_to_string(path).unwrap(), disk);
    }
}

#[test]
fn an_inactive_reload_follows_the_original_selection_without_moving_the_active_one() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, path, ctx) = opened(dir.path(), ViewMode::Edit, "原文\n甲🙂乙");
    app.editor_surface.select_cursor(CCursorRange {
        primary: CCursor::new(4),
        secondary: CCursor::new(6),
        ..Default::default()
    });
    send(&mut app, &ctx, vec![]);
    assert!(app.editor_surface.current_selection().reversed);
    app.new_document();
    app.insert_text("当前稿", EditKind::Other);
    app.queue_editor_selection(1..2);
    send(&mut app, &ctx, vec![]);
    let disk = "新🌳\n原文\n甲🙂乙";
    fs::write(path, disk).unwrap();
    due(&mut app);
    refresh(&mut app, &ctx, disk);
    assert_eq!(app.session.active_index(), Some(1));
    assert_eq!(app.active_selection(1), 1..2);
    app.activate_document(0);
    send(&mut app, &ctx, vec![]);
    assert_eq!(app.active_selection(0), 7..9);
    assert!(app.editor_surface.current_selection().reversed);
    send(&mut app, &ctx, vec![Event::Text("换".into())]);
    assert_eq!(app.session[0].content, "新🌳\n原文\n甲换");
    app.undo_active();
    assert_eq!(app.session[0].content, disk);
    assert!(app.editor_surface.current_selection().reversed);
}

#[test]
fn an_external_replacement_cannot_leave_new_text_selected_for_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, path, ctx) = opened(dir.path(), ViewMode::Edit, "引言\n甲🙂乙\n结尾");
    app.queue_editor_selection(4..6);
    send(&mut app, &ctx, vec![]);
    let disk = "引言\n甲外部改写\n结尾";
    fs::write(&path, disk).unwrap();
    due(&mut app);
    refresh(&mut app, &ctx, disk);
    let selection = app.active_selection(0);
    assert!(
        selection.is_empty() && (4..=8).contains(&selection.start),
        "{selection:?}"
    );
    send(&mut app, &ctx, vec![Event::Text("标".into())]);
    assert_eq!(app.session[0].content.replace('标', ""), disk);
    assert!(app.session[0].dirty);
}

#[test]
fn a_reload_does_not_redirect_find_input_to_the_document() {
    for mode in [ViewMode::Hybrid, ViewMode::Edit, ViewMode::Split] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, path, ctx) = opened(dir.path(), mode, "序\n\n甲🙂乙");
        app.queue_editor_selection(4..4);
        send(&mut app, &ctx, vec![]);
        app.execute(AppCommand::Find);
        send(&mut app, &ctx, vec![Event::Text("甲".into())]);
        assert_eq!(app.find_query, "甲");
        let disk = "新序\n\n甲🙂乙";
        fs::write(path, disk).unwrap();
        due(&mut app);
        refresh(&mut app, &ctx, disk);
        assert!(ctx.memory(|m| m.has_focus(FindField::Query.id())));
        send(&mut app, &ctx, vec![Event::Text("乙".into())]);
        assert_eq!(app.find_query, "甲乙");
        assert_eq!(app.session[0].content, disk);
    }
}

#[test]
fn a_background_reload_updates_the_caret_in_the_persisted_session() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, path, ctx) = opened(dir.path(), ViewMode::Edit, "序\n\n甲🙂乙");
    app.queue_editor_selection(5..5);
    send(&mut app, &ctx, vec![]);
    let key = app.session[0].path.clone().unwrap();
    app.new_document();
    let disk = "开头🌷\n序\n\n甲🙂乙";
    fs::write(&path, disk).unwrap();
    due(&mut app);
    refresh(&mut app, &ctx, disk);
    let mut storage = TestAppStorage::default();
    eframe::App::save(&mut app, &mut storage);
    let restored = restore_persisted_state(Some(&storage));
    assert_eq!(restored.cursor_positions[&key], 9);
    drop(app);
    let mut other = isolated_app(dir.path());
    other.state = restored;
    assert!(other.open_paths_now([path]));
    send(&mut other, &context(), vec![]);
    assert_eq!(other.active_selection(0), 9..9);
}

#[test]
fn a_rewritten_background_file_drops_stale_session_and_view_positions() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, path, ctx) = opened(dir.path(), ViewMode::Edit, "原文🙂\n");
    let key = app.session[0].path.clone().unwrap();
    app.queue_editor_selection(1..3);
    send(&mut app, &ctx, vec![]);
    app.new_document();
    assert_eq!(app.state.cursor_positions[&key], 3);
    let disk = "另一份文件\n";
    fs::write(&path, disk).unwrap();
    due(&mut app);
    refresh(&mut app, &ctx, disk);
    assert!(!app.state.cursor_positions.contains_key(&key));
    assert!(!app.state.scroll_positions.contains_key(&key));
    app.activate_document(0);
    assert!(app.editor_surface.cursor().is_none());
    send(&mut app, &ctx, vec![]);
    assert_eq!(app.active_selection(0), 0..0);
}

#[test]
fn a_reload_during_reading_does_not_jump_back_to_the_hidden_edit_caret() {
    let dir = tempfile::tempdir().unwrap();
    let base = "沿着湖岸散步。\n\n".repeat(80);
    let (mut app, path, ctx) = opened(dir.path(), ViewMode::Preview, &base);
    app.queue_editor_selection(0..0);
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![
            Event::PointerMoved(egui::pos2(480., 240.)),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -1500.),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    let position = |app: &mut RuporaApp| {
        for _ in 0..16 {
            send(app, &ctx, vec![]);
        }
        let crate::editor::OutlinePosition::Line(line) =
            app.editor_surface.outline_position(ViewMode::Preview)
        else {
            panic!("no visible preview line");
        };
        line
    };
    let before = position(&mut app);
    assert!(before > 10, "{before}");
    let disk = format!("{base}最后一段。");
    fs::write(&path, &disk).unwrap();
    due(&mut app);
    refresh(&mut app, &ctx, &disk);
    let after = position(&mut app);
    assert_eq!(after, before);
    let prefixed = format!("{}{}", "新段🙂\n\n".repeat(12), disk);
    fs::write(&path, &prefixed).unwrap();
    due(&mut app);
    refresh(&mut app, &ctx, &prefixed);
    assert_eq!(position(&mut app), before + 24);
}

#[test]
fn ongoing_drag_survives_a_disk_update_until_the_pointer_is_released() {
    use super::panel_input::{at, mouse};
    let dir = tempfile::tempdir().unwrap();
    let base = "# 山水\n\n甲🙂乙丁\n";
    let (mut app, path, ctx) = opened(dir.path(), ViewMode::Hybrid, base);
    let view = editor_frame_at_size(&mut app, &ctx, vec![], egui::vec2(820., 560.));
    let p = at(&view, "甲🙂乙丁", 1);
    let q = at(&view, "甲🙂乙丁", 3);
    send(&mut app, &ctx, mouse(p, true));
    let disk = format!("# 新增标题\n\n{base}");
    fs::write(&path, &disk).unwrap();
    due(&mut app);
    send(&mut app, &ctx, vec![Event::PointerMoved(q)]);
    assert!(ctx.input(|input| input.pointer.primary_down()));
    assert!(!app.external_changes.pending());
    assert_eq!(app.session[0].content, base);
    send(&mut app, &ctx, mouse(q, false));
    refresh(&mut app, &ctx, &disk);
    let start = disk.chars().position(|c| c == '🙂').unwrap();
    assert_eq!(app.active_selection(0), start..start + 2);
    send(&mut app, &ctx, vec![Event::Text("替换".into())]);
    assert_eq!(app.session[0].content, disk.replace("🙂乙", "替换"));
}

#[test]
fn an_automatic_reload_does_not_steal_command_palette_typing() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, path, ctx) = opened(dir.path(), mode, "序\n\n甲🙂乙");
        app.queue_editor_selection(4..4);
        send(&mut app, &ctx, vec![]);
        app.execute(AppCommand::Palette);
        send(&mut app, &ctx, vec![]);
        send(&mut app, &ctx, vec![Event::Text("打".into())]);
        assert_eq!(app.command_query, "打");
        let disk = "新序\n\n甲🙂乙";
        fs::write(path, disk).unwrap();
        due(&mut app);
        refresh(&mut app, &ctx, disk);
        send(&mut app, &ctx, vec![Event::Text("开".into())]);
        assert_eq!(app.command_query, "打开", "{mode:?}");
        assert_eq!(app.session[0].content, disk, "{mode:?}");
    }
}

#[test]
fn command_preedit_holds_external_updates_until_commit_or_cancellation() {
    for candidate in ["开", ""] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, path, ctx) = opened(dir.path(), ViewMode::Split, "甲🙂乙");
        app.execute(AppCommand::Palette);
        send(&mut app, &ctx, vec![]);
        send(&mut app, &ctx, vec![Event::Text("打".into())]);
        send(
            &mut app,
            &ctx,
            vec![Event::Ime(ImeEvent::Preedit {
                text: "kai".into(),
                active_range_chars: Some(0..3),
            })],
        );
        let disk = "甲🙂乙丁";
        fs::write(path, disk).unwrap();
        due(&mut app);
        send(&mut app, &ctx, vec![]);
        assert!(fields::busy(&ctx));
        assert!(!app.external_changes.pending());
        assert_eq!(app.command_query, "打");
        send(
            &mut app,
            &ctx,
            vec![Event::Ime(ImeEvent::Commit(candidate.into()))],
        );
        refresh(&mut app, &ctx, disk);
        send(&mut app, &ctx, vec![Event::Text("文".into())]);
        assert_eq!(app.command_query, format!("打{candidate}文"));
        assert_eq!(app.session[0].content, disk);
    }
}
