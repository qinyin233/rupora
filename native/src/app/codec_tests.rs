use super::panel_input::*;
use super::*;
use egui::accesskit::{Action, TreeUpdate};

fn send(app: &mut RuporaApp, ctx: &Context, events: Vec<egui::Event>) -> TreeUpdate {
    let size = egui::vec2(820., 560.);
    let mut frame = editor_frame_at_size(app, ctx, events, size);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !app.ordered_raw_input.is_empty()
        || app.ordered_shell_pending
        || app.ordered_input_pass.is_some()
    {
        frame = editor_frame_at_size(app, ctx, vec![], size);
        assert!(Instant::now() < deadline);
    }
    frame.platform_output.accesskit_update.unwrap()
}

fn wait_for(app: &mut RuporaApp, ctx: &Context, label: &str) -> TreeUpdate {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let tree = send(app, ctx, vec![]);
        if label.is_empty() && !app.codecs.active()
            || !label.is_empty()
                && tree
                    .nodes
                    .iter()
                    .any(|(_, n)| n.label().or(n.value()).is_some_and(|s| s.contains(label)))
        {
            return tree;
        }
        assert!(
            Instant::now() < deadline,
            "waiting for {label}, {:?}",
            tree.nodes
                .iter()
                .filter_map(|(_, n)| n.label().or(n.value()))
                .take(60)
                .collect::<Vec<_>>()
        );
        std::thread::yield_now();
    }
}

fn setup(root: &Path, ctx: &Context, bytes: &[u8]) -> (RuporaApp, PathBuf) {
    let path = root.join("观测.md");
    fs::write(&path, bytes).unwrap();
    let mut app = isolated_app(root);
    app.state.view_mode = ViewMode::Edit;
    app.open_paths_now([path.clone()]);
    for _ in 0..3 {
        send(&mut app, ctx, vec![]);
    }
    (app, path)
}

#[test]
fn status_button_previews_and_reopens_a_clean_tab_without_rewriting_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let source = b"A\0B\0C\0\r\0\n\0";
    let (mut app, path) = setup(dir.path(), &ctx, source);
    let id = app.session.active_id();
    let tree = send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "按编码重新打开", Action::Click)],
    );
    let tree = wait_for(&mut app, &ctx, "A␀B␀C␀");
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "UTF-16 LE", Action::Click)],
    );
    let tree = wait_for(&mut app, &ctx, "UTF-16 LE (无 BOM)");
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.label().or(n.value()).is_some_and(|s| s.contains("ABC")))
    );
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "重新打开", Action::Click)],
    );
    wait_for(&mut app, &ctx, "");
    assert_eq!(app.session.active_id(), id);
    assert_eq!(app.session[0].content, "ABC\n");
    assert_eq!(
        app.session[0].encoding_override(),
        Some(&TextEncoding::Utf16LeNoBom)
    );
    assert!(!app.session[0].dirty);
    assert_eq!(fs::read(&path).unwrap(), source);
    assert!(Document::open(&path).is_err());
    send(&mut app, &ctx, vec![egui::Event::Text("新".into())]);
    assert_eq!(app.session[0].content, "新ABC\n");
    app.execute(AppCommand::ReopenEncoding);
    assert!(!app.codecs.active());
    assert!(app.status.contains("请先保存"));
}

#[test]
fn keyboard_choice_keeps_the_undo_stack_if_decoding_did_not_change() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let (mut app, _) = setup(dir.path(), &ctx, b"ABC");
    app.insert_text("2", EditKind::Typing);
    app.undo_active();
    assert!(app.session[0].can_redo());
    app.execute(AppCommand::ReopenEncoding);
    wait_for(&mut app, &ctx, "3 字节");
    send(&mut app, &ctx, vec![pressed(Key::ArrowDown)]);
    wait_for(&mut app, &ctx, "3 字节");
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    wait_for(&mut app, &ctx, "");
    assert_eq!(
        app.session[0].encoding_override(),
        Some(&TextEncoding::Utf8)
    );
    assert!(app.session[0].can_redo());
    assert_eq!(app.session[0].content, "ABC");
}

#[test]
fn cancel_modal_ignores_late_results_and_blocks_shortcuts() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let (mut app, _) = setup(dir.path(), &ctx, b"ABC");
    app.execute(AppCommand::ReopenEncoding);
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![
            command_key(Key::N),
            egui::Event::Text("X".into()),
            pressed(Key::Escape),
        ],
    );
    assert!(!app.codecs.active());
    assert_eq!(app.session.documents().len(), 1);
    assert_eq!(app.session[0].content, "ABC");
    app.execute(AppCommand::ReopenEncoding);
    let tree = wait_for(&mut app, &ctx, "3 字节");
    send(&mut app, &ctx, vec![target(&tree, "GBK", Action::Click)]);
    let tree = wait_for(&mut app, &ctx, "GBK    ·");
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "重新打开", Action::Click)],
    );
    send(&mut app, &ctx, vec![pressed(Key::Escape)]);
    assert!(!app.codecs.active());
    for _ in 0..4 {
        send(&mut app, &ctx, vec![]);
    }
    assert_eq!(app.session[0].encoding_override(), None);
    assert!(!app.session[0].dirty);
    send(&mut app, &ctx, vec![egui::Event::Text("新".into())]);
    assert_eq!(app.session[0].content, "新ABC");
}

#[test]
fn a_failed_open_can_be_retried_after_selecting_a_decoder() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    // The long tail makes both detection passes guess EUC-JP, which
    // cannot decode the ending. A valid GBK open needs no disk edits.
    let source = format!("# 初冬的水鸟\n\n{}\n！", "观察记录。".repeat(2_000));
    let raw = encoding_rs::GBK.encode(&source).0;
    let (mut app, path) = setup(dir.path(), &ctx, &raw);
    let tree = send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "指定编码…", Action::Click)],
    );
    let tree = wait_for(&mut app, &ctx, "解码的字节");
    send(&mut app, &ctx, vec![target(&tree, "GBK", Action::Click)]);
    let tree = wait_for(&mut app, &ctx, "初冬的水鸟");
    send(
        &mut app,
        &ctx,
        vec![target(&tree, "按此编码打开", Action::Click)],
    );
    let tree = wait_for(&mut app, &ctx, "");
    assert_eq!(app.session.active().unwrap().content, source);
    assert_eq!(fs::read(&path).unwrap(), raw.as_ref());
    assert!(Document::open(&path).is_err());
    assert!(
        !tree
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some("指定编码…"))
    );
}

#[test]
fn command_palette_arrows_and_ime_never_confirm_an_unseen_preview() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let (mut app, _) = setup(dir.path(), &ctx, b"ABC");
    app.execute(AppCommand::Palette);
    for _ in 0..3 {
        send(&mut app, &ctx, vec![]);
    }
    send(
        &mut app,
        &ctx,
        vec![egui::Event::Text("按编码".into()), pressed(Key::Enter)],
    );
    let tree = wait_for(&mut app, &ctx, "3 字节");
    assert!(!app.command_palette_open);
    for name in ["UTF-16 BE", "取消", "重新打开"] {
        let id = node(&tree, name);
        let rect = tree
            .nodes
            .iter()
            .find(|(i, _)| *i == id)
            .unwrap()
            .1
            .bounds()
            .unwrap();
        assert!(rect.x0 >= 0. && rect.x1 <= 820. && rect.y0 >= 0. && rect.y1 <= 560.);
    }
    send(
        &mut app,
        &ctx,
        vec![pressed(Key::ArrowDown), pressed(Key::ArrowDown)],
    );
    wait_for(&mut app, &ctx, "GBK    ·");
    send(
        &mut app,
        &ctx,
        vec![
            egui::Event::Ime(egui::ImeEvent::Commit("候选字".into())),
            pressed(Key::Enter),
        ],
    );
    let mut repeated = pressed(Key::Enter);
    if let egui::Event::Key { repeat, .. } = &mut repeated {
        *repeat = true
    }
    send(&mut app, &ctx, vec![repeated]);
    let tree = wait_for(&mut app, &ctx, "GBK    ·");
    send(&mut app, &ctx, vec![target(&tree, "GBK", Action::Click)]);
    wait_for(&mut app, &ctx, "GBK    ·");
    assert_eq!(app.session[0].content, "ABC");
    assert_eq!(app.session[0].encoding_override(), None);
    send(&mut app, &ctx, vec![pressed(Key::Escape)]);
    assert!(!app.codecs.active());
}

#[test]
fn changed_disk_or_undone_edit_never_takes_the_place_of_the_reviewed_text() {
    for disk in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let (mut app, path) = setup(dir.path(), &ctx, b"ABC");
        app.execute(AppCommand::ReopenEncoding);
        let tree = wait_for(&mut app, &ctx, "3 字节");
        send(&mut app, &ctx, vec![target(&tree, "GBK", Action::Click)]);
        let tree = wait_for(&mut app, &ctx, "GBK    ·");
        let warning = if disk {
            fs::write(&path, b"XYZ").unwrap();
            "文件在预览期间发生了变化"
        } else {
            app.insert_text("1", EditKind::Typing);
            app.undo_active();
            "文稿已更改"
        };
        send(
            &mut app,
            &ctx,
            vec![target(&tree, "重新打开", Action::Click)],
        );
        wait_for(&mut app, &ctx, warning);
        assert!(app.codecs.active());
        assert_eq!(app.session[0].content, "ABC");
        assert_eq!(app.session[0].encoding_override(), None);
        assert_eq!(fs::read(&path).unwrap(), if disk { b"XYZ" } else { b"ABC" });
        assert!(Document::open(&path).is_err());
    }
}
