use super::*;
use egui::accesskit::{Action, ActionRequest, TreeId};
use export::background::{Destination, Job, Outcome};

#[test]
fn export_uses_the_initial_document_theme_and_relative_image_after_tab_changes() {
    let dir = tempfile::tempdir().unwrap();
    image::RgbaImage::from_pixel(20, 20, image::Rgba([11, 55, 198, 255]))
        .save(dir.path().join("bird.png"))
        .unwrap();
    let input = dir.path().join("观察.md");
    let target = dir.path().join("notes.html");
    fs::write(&input, "# 原标题\n\n![图](bird.png)").unwrap();
    let mut app = isolated_app(dir.path());
    app.session.insert(Document::open(&input).unwrap());
    app.state.dark = true;
    let original = app.session.active_id().unwrap();
    app.start_export(Destination::Html(target.clone()));
    assert!(app.exporting.busy());
    app.state.dark = false;
    app.insert_text("新的段落", EditKind::Typing);
    app.new_document();
    app.insert_text("另一篇文稿", EditKind::Typing);
    let current = app.session.active().unwrap().snapshot();
    app.finish_export();
    assert!(!app.exporting.busy());
    let rendered = fs::read_to_string(&target).unwrap();
    assert!(rendered.contains("原标题") && rendered.contains("data:image/png;base64,"));
    assert!(rendered.contains("color-scheme: dark;"));
    assert!(!rendered.contains("新的段落") && !rendered.contains("另一篇文稿"));
    assert_eq!(app.session.active().unwrap().snapshot(), current);
    assert!(app.session.get(original).unwrap().dirty);
    assert!(app.status.contains("开始时的版本"));
}

#[test]
fn export_and_save_do_not_overwrite_each_others_destinations() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    for file in ["first.md", "second.md"] {
        let path = dir.path().join(file);
        fs::write(&path, file).unwrap();
        app.session.insert(Document::open(path).unwrap());
    }
    for file in ["first.md", "second.md"] {
        let path = dir.path().join(file);
        app.start_export(Destination::Html(path.clone()));
        assert!(!app.exporting.busy());
        assert!(app.status.contains("已打开的文稿"));
        assert_eq!(fs::read_to_string(path).unwrap(), file);
    }
    let path = dir.path().join("out.html");
    let (job, done) = Job::pending(
        app.session.active().unwrap(),
        Destination::Html(path.clone()),
    );
    app.exporting.job = Some(job);
    app.start_export(Destination::Html(dir.path().join("other.html")));
    let error = app
        .save_to_selected_path(0, path.clone(), None)
        .unwrap_err();
    assert!(error.contains("正在向此路径导出"));
    #[cfg(windows)]
    assert!(
        app.exporting
            .check_save_path(&dir.path().join("OUT.HTML"))
            .is_err()
    );
    assert!(!path.exists() && !dir.path().join("other.html").exists());
    done.send(Ok(Outcome::Cancelled)).unwrap();
    app.finish_export();
    assert!(app.exporting.check_save_path(&path).is_ok());
}

#[test]
fn export_cancel_control_does_not_take_typed_text_or_report_an_unwritten_file() {
    for mode in [ViewMode::Hybrid, ViewMode::Edit, ViewMode::Split] {
        exercise_export_cancel(mode);
    }
}

fn exercise_export_cancel(mode: ViewMode) {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.state.view_mode = mode;
    app.execute(AppCommand::New);
    let path = dir.path().join("out.pdf");
    let (job, done) = Job::pending(
        app.session.active().unwrap(),
        Destination::Pdf(path.clone()),
    );
    app.exporting.job = Some(job);
    let ctx = Context::default();
    ctx.enable_accesskit();
    install_fonts(&ctx);
    let frame = |app: &mut RuporaApp, events| {
        editor_frame_at_size(app, &ctx, events, egui::vec2(482., 520.))
            .platform_output
            .accesskit_update
            .unwrap()
    };
    frame(&mut app, vec![]);
    let tree = frame(&mut app, vec![egui::Event::Text("编辑中🙂".into())]);
    assert_eq!(app.session.active().unwrap().content, "编辑中🙂");
    let (id, btn) = tree
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("取消导出 PDF"))
        .unwrap();
    assert!(btn.bounds().unwrap().x1 <= 482.);
    let event = egui::Event::AccessKitActionRequest(ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: *id,
        data: None,
    });
    let before = app.session.active().unwrap().snapshot();
    frame(&mut app, vec![event]);
    assert_eq!(
        app.exporting.job.as_ref().unwrap().phase(),
        export::background::Phase::Cancelling
    );
    done.send(Ok(Outcome::Cancelled)).unwrap();
    app.finish_export();
    assert!(app.status.contains("已取消导出 PDF"));
    assert_eq!(app.session.active().unwrap().snapshot(), before);
    assert!(!path.exists());
}

#[test]
fn export_defers_clean_window_exit_and_keeps_the_window_open_after_failure() {
    for failed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        app.new_document();
        let file = dir.path().join("out.pdf");
        let (job, done) = Job::pending(
            app.session.active().unwrap(),
            Destination::Pdf(file.clone()),
        );
        app.exporting.job = Some(job);
        let ctx = Context::default();
        install_fonts(&ctx);
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .events
            .push(egui::ViewportEvent::Close);
        let output = shortcut_raw_frame(&mut app, &ctx, input, true);
        let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(
            commands
                .iter()
                .any(|c| matches!(c, ViewportCommand::CancelClose))
        );
        assert!(!app.allow_close);
        let outcome = if failed {
            Err("目标已被替换".to_owned())
        } else {
            Ok(Outcome::Finished(file))
        };
        done.send(outcome).unwrap();
        app.finish_export();
        let output = shortcut_editor_frame(&mut app, &ctx, vec![]);
        let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
        assert_eq!(
            commands
                .iter()
                .filter(|c| matches!(c, ViewportCommand::Close))
                .count(),
            usize::from(!failed)
        );
        assert_eq!(app.allow_close, !failed);
        if failed {
            assert!(app.status.contains("目标已被替换"));
        }
    }
}

#[test]
fn export_error_details_can_be_opened_copied_and_closed_from_the_keyboard() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.state.view_mode = ViewMode::Edit;
    app.execute(AppCommand::New);
    app.insert_text("不应改写的正文🙂", EditKind::Typing);
    let before = app.session.active().unwrap().snapshot();
    let (job, done) = Job::pending(
        app.session.active().unwrap(),
        Destination::Html(dir.path().join("x.html")),
    );
    let detail = "文件在导出期间被更改，请检查磁盘版本。";
    app.exporting.job = Some(job);
    done.send(Err(detail.to_owned())).unwrap();
    app.finish_export();
    let ctx = Context::default();
    install_fonts(&ctx);
    ctx.enable_accesskit();
    let activate = |app: &mut RuporaApp, label: &str| {
        let draw = |app: &mut RuporaApp, events| {
            editor_frame_at_size(app, &ctx, events, egui::vec2(492., 540.))
        };
        let tree = draw(app, vec![]).platform_output.accesskit_update.unwrap();
        let (id, control) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label))
            .unwrap_or_else(|| panic!("没有控件 {label}"));
        let rect = control.bounds().unwrap();
        assert!(rect.x0 >= 0. && rect.x1 <= 492., "{label} {rect:?}");
        draw(
            app,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Focus,
                target_tree: TreeId::ROOT,
                target_node: *id,
                data: None,
            })],
        );
        let focused = draw(app, vec![])
            .platform_output
            .accesskit_update
            .unwrap()
            .focus;
        assert_eq!(focused, *id, "{label}");
        let key = |pressed| egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let out = draw(app, vec![key(true)]);
        draw(app, vec![key(false)]);
        out.platform_output
    };
    activate(&mut app, "查看导出失败原因");
    // The details should stay open when a wider window docks the shelf.
    app.state.show_sidebar = true;
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    let copy = activate(&mut app, "复制失败原因");
    assert!(
        copy.commands
            .iter()
            .any(|c| matches!(c,egui::OutputCommand::CopyText(text) if text==detail))
    );
    activate(&mut app, "关闭导出提示");
    assert_eq!(app.session.active().unwrap().snapshot(), before);
    assert!(!egui::Popup::is_any_open(&ctx));
    assert!(app.status.is_empty());
}

#[test]
fn export_continue_editing_revokes_only_the_pending_exit() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.execute(AppCommand::New);
    let dest = dir.path().join("out.pdf");
    let (job, done) = Job::pending(
        app.session.active().unwrap(),
        Destination::Pdf(dest.clone()),
    );
    app.exporting.job = Some(job);
    assert!(app.defer_exit_for_writes());
    let ctx = Context::default();
    ctx.enable_accesskit();
    install_fonts(&ctx);
    let tree = shortcut_editor_frame(&mut app, &ctx, vec![])
        .platform_output
        .accesskit_update
        .unwrap();
    let id = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("继续编辑"))
        .unwrap()
        .0;
    shortcut_editor_frame(
        &mut app,
        &ctx,
        vec![egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: id,
            data: None,
        })],
    );
    assert!(app.exporting.busy());
    done.send(Ok(Outcome::Finished(dest))).unwrap();
    app.finish_export();
    let out = shortcut_editor_frame(&mut app, &ctx, vec![]);
    assert!(
        !out.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|c| matches!(c, ViewportCommand::Close))
    );
    assert!(!app.allow_close);
    assert!(app.status.starts_with("已导出 PDF"));
}
