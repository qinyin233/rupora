use super::*;
use egui::Event;
use panel_input::{context, pressed, send};

fn button_pos(app: &mut RuporaApp, ctx: &Context, name: &str) -> egui::Pos2 {
    let tree = send(app, ctx, vec![]);
    let bounds = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some(name))
        .unwrap_or_else(|| panic!("missing {name}"))
        .1
        .bounds()
        .unwrap();
    egui::pos2(
        ((bounds.x0 + bounds.x1) * 0.5) as f32,
        ((bounds.y0 + bounds.y1) * 0.5) as f32,
    )
}

fn click(app: &mut RuporaApp, ctx: &Context, name: &str) {
    let pos = button_pos(app, ctx, name);
    send(app, ctx, vec![Event::PointerMoved(pos), button(pos, true)]);
    send(app, ctx, vec![button(pos, false)]);
}

fn button(pos: egui::Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: egui::Modifiers::NONE,
    }
}

fn select_one(app: &mut RuporaApp, ctx: &Context) {
    let mut event = pressed(Key::ArrowRight);
    if let Event::Key { modifiers, .. } = &mut event {
        modifiers.shift = true;
    }
    send(app, ctx, vec![event]);
}

fn setup(root: &Path, mode: ViewMode) -> (RuporaApp, Context) {
    let mut app = isolated_app(root);
    app.state.view_mode = mode;
    app.state.show_sidebar = true;
    app.state.show_outline = false;
    let a = root.join("湖畔.md");
    let b = root.join("草木.md");
    fs::write(&a, "A🙂B").unwrap();
    fs::write(&b, "初稿").unwrap();
    assert!(app.open_paths_now([a, b]));
    let ctx = context();
    app.queue_editor_selection(1..1);
    send(&mut app, &ctx, vec![]);
    (app, ctx)
}

#[test]
fn clicking_a_document_owns_the_very_next_selection_and_ime() {
    for mode in [ViewMode::Split, ViewMode::Edit, ViewMode::Hybrid] {
        let tmp = tempfile::tempdir().unwrap();
        let (mut app, ctx) = setup(tmp.path(), mode);
        click(&mut app, &ctx, "湖畔.md");
        assert_eq!(app.session.active_index(), Some(0));
        select_one(&mut app, &ctx);
        assert_eq!(app.active_selection(0), 0..1, "{mode:?}");
        send(
            &mut app,
            &ctx,
            vec![Event::Ime(egui::ImeEvent::Preedit {
                text: "xin".into(),
                active_range_chars: None,
            })],
        );
        assert!(app.editor_surface.composing());
        assert_eq!(app.session[0].content, "A🙂B");
        send(
            &mut app,
            &ctx,
            vec![Event::Ime(egui::ImeEvent::Commit("新".into()))],
        );
        assert_eq!(app.session[0].content, "新🙂B");
        assert_eq!(app.session[1].content, "初稿");
        app.undo_active();
        assert_eq!(app.session[0].content, "A🙂B");
    }
}

#[test]
fn switching_views_and_reselecting_a_row_restore_the_caret_but_reading_cannot_edit() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut app, ctx) = setup(tmp.path(), ViewMode::Edit);
    click(&mut app, &ctx, "湖畔.md");
    app.queue_editor_selection(1..1);
    for (button, mode) in [
        ("湖畔.md", ViewMode::Edit),
        ("写作", ViewMode::Hybrid),
        ("分栏", ViewMode::Split),
        ("阅读", ViewMode::Preview),
        ("源码", ViewMode::Edit),
    ] {
        click(&mut app, &ctx, button);
        assert_eq!(app.state.view_mode, mode);
        if mode == ViewMode::Preview {
            send(&mut app, &ctx, vec![Event::Text("读".into())]);
            assert_eq!(app.session[0].content, "A🙂B");
        } else {
            select_one(&mut app, &ctx);
            assert_eq!(app.active_selection(0), 1..2, "{button}");
            send(&mut app, &ctx, vec![pressed(Key::ArrowLeft)]);
        }
    }
}

#[test]
fn toolbar_formatting_returns_focus_and_find_keeps_its_own_input() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut app, ctx) = setup(tmp.path(), ViewMode::Hybrid);
    click(&mut app, &ctx, "粗体");
    send(&mut app, &ctx, vec![Event::Text("新".into())]);
    assert_eq!(app.session[1].content, "初**新**稿");
    click(&mut app, &ctx, "查找");
    assert!(app.find_open);
    send(&mut app, &ctx, vec![Event::Text("春".into())]);
    assert_eq!(app.find_query, "春");
    assert_eq!(app.session[1].content, "初**新**稿");
    assert!(ctx.memory(|m| m.has_focus(FindField::Query.id())));
    click(&mut app, &ctx, "关闭查找");
    assert!(!app.find_open);
    assert_eq!(ctx.memory(|m| m.focused()), app.editor_surface.widget_id());
    send(&mut app, &ctx, vec![Event::Text("风".into())]);
    assert_eq!(app.session[1].content, "初**新风**稿");
    assert_eq!(app.find_query, "春");
}

#[test]
fn click_and_typing_in_one_native_packet_reach_the_new_document() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut app, ctx) = setup(tmp.path(), ViewMode::Split);
    let pos = button_pos(&mut app, &ctx, "湖畔.md");
    send(
        &mut app,
        &ctx,
        vec![
            Event::PointerMoved(pos),
            button(pos, true),
            button(pos, false),
            Event::Text("春".into()),
        ],
    );
    assert_eq!(app.session[0].content, "春A🙂B");
    assert_eq!(app.session[1].content, "初稿");
}

#[test]
fn leaving_reading_on_a_newly_selected_document_can_take_input() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut app, ctx) = setup(tmp.path(), ViewMode::Preview);
    click(&mut app, &ctx, "湖畔.md");
    click(&mut app, &ctx, "写作");
    send(&mut app, &ctx, vec![Event::Text("春".into())]);
    assert_eq!(app.session[0].content, "春A🙂B");
}

#[test]
fn saving_and_toggling_panels_keep_the_selection_ready_for_the_next_edit() {
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        let tmp = tempfile::tempdir().unwrap();
        let (mut app, ctx) = setup(tmp.path(), mode);
        let path = tmp.path().join("草木.md");
        send(&mut app, &ctx, vec![Event::Text("春".into())]);
        app.queue_editor_selection(1..2);
        for button in ["保存", "文稿架", "文档大纲", "文稿架"] {
            click(&mut app, &ctx, button);
            assert_eq!(app.active_selection(1), 1..2, "{mode:?} {button}");
            assert_eq!(
                ctx.memory(|m| m.focused()),
                app.editor_surface.widget_id(),
                "{mode:?} {button}"
            );
        }
        send(&mut app, &ctx, vec![Event::Text("夏".into())]);
        app.finish_saves();
        assert_eq!(app.session[1].content, "初夏稿");
        assert_eq!(fs::read_to_string(path).unwrap(), "初春稿");
        assert!(app.session[1].dirty);
        app.undo_active();
        assert_eq!(app.session[1].content, "初春稿");
        assert_eq!(app.active_selection(1), 1..2);
    }
}

#[test]
fn clicking_save_during_composition_preserves_the_original_and_refocuses() {
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        let tmp = tempfile::tempdir().unwrap();
        let (mut app, ctx) = setup(tmp.path(), mode);
        send(
            &mut app,
            &ctx,
            vec![Event::Ime(egui::ImeEvent::Preedit {
                text: "chun".into(),
                active_range_chars: None,
            })],
        );
        assert!(app.editor_surface.composing());
        click(&mut app, &ctx, "保存");
        send(
            &mut app,
            &ctx,
            vec![Event::Ime(egui::ImeEvent::Commit(String::new()))],
        );
        assert!(!app.editor_surface.composing());
        assert_eq!(app.session[1].content, "初稿");
        assert_eq!(
            fs::read_to_string(tmp.path().join("草木.md")).unwrap(),
            "初稿"
        );
        select_one(&mut app, &ctx);
        assert_eq!(app.active_selection(1), 1..2, "{mode:?}");
    }
}
