use super::*;
use egui::{
    Event, Pos2,
    accesskit::{Action, ActionRequest, NodeId, TreeId, TreeUpdate},
};
use std::time::{Duration, Instant};

const ORIGINAL: &str = "# 云岸🙂\n\n![白鹭][图]  \n\n尾声\n\n[图]: <图片 1.png> \"清晨\"\n";
const HANDLE: &str = "调整图片宽度";

fn fixture(directory: &Path) -> (RuporaApp, Context) {
    open_image(directory, false)
}

fn open_image(directory: &Path, large: bool) -> (RuporaApp, Context) {
    let path = directory.join("随笔.md");
    fs::write(&path, ORIGINAL).unwrap();
    image::RgbaImage::from_pixel(240, 120, image::Rgba([16, 84, 66, 255]))
        .save(directory.join("图片 1.png"))
        .unwrap();
    if large {
        // Exercise the background fingerprint path while keeping the same
        // decoded dimensions and avoiding slow image generation on CI.
        fs::OpenOptions::new()
            .write(true)
            .open(directory.join("图片 1.png"))
            .unwrap()
            .set_len(1_100_000)
            .unwrap();
    }
    let mut app = isolated_app(directory);
    app.state.show_sidebar = false;
    app.state.show_outline = false;
    app.state.view_mode = ViewMode::Hybrid;
    assert!(app.open_paths_now([path]));
    let ctx = Context::default();
    ctx.enable_accesskit();
    install_fonts(&ctx);
    egui_extras::install_image_loaders(&ctx);
    let start = Instant::now();
    while control(&frame(&mut app, &ctx, vec![]), HANDLE).is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(6),
            "local image was never ready"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    (app, ctx)
}

fn frame(app: &mut RuporaApp, ctx: &Context, events: Vec<Event>) -> TreeUpdate {
    editor_frame_at_size(app, ctx, events, egui::vec2(940.0, 720.0))
        .platform_output
        .accesskit_update
        .unwrap()
}

fn control(tree: &TreeUpdate, label: &str) -> Option<(NodeId, Pos2)> {
    let (id, node) = tree.nodes.iter().find(|(_, n)| n.label() == Some(label))?;
    let b = node.bounds()?;
    Some((
        *id,
        egui::pos2((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5),
    ))
}

fn mouse(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

fn key(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

fn action(target_node: NodeId, action: Action) -> Event {
    Event::AccessKitActionRequest(ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node,
        data: None,
    })
}

fn dragging(app: &mut RuporaApp, ctx: &Context) -> Pos2 {
    let (_, pos) = control(&frame(app, ctx, vec![]), HANDLE).unwrap();
    frame(app, ctx, vec![Event::PointerMoved(pos), mouse(pos, true)]);
    let mut end = pos;
    for dx in [10.0, 22.0, 30.0] {
        end = pos + egui::vec2(dx, 40.0);
        let tree = frame(app, ctx, vec![Event::PointerMoved(end)]);
        let (_, p) = control(&tree, HANDLE).unwrap();
        assert!(
            (p.x - end.x).abs() <= 1.0,
            "initial {pos:?} pointer {end:?} handle {p:?}"
        );
        assert_eq!(app.session[0].content, ORIGINAL);
        assert!(app.session.dirty_ids().is_empty());
    }
    end
}

fn resized(width: u16) -> String {
    ORIGINAL.replace("[图]  ", &format!("[图]<!-- rupora-width={width} -->  "))
}

#[test]
fn image_resize_drag_records_one_format_edit_and_preserves_link_and_caret() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx) = fixture(dir.path());
    let before = ORIGINAL.split("尾声").next().unwrap().chars().count() + 1;
    app.queue_editor_selection(before..before);
    frame(&mut app, &ctx, vec![]);
    let end = dragging(&mut app, &ctx);
    frame(&mut app, &ctx, vec![mouse(end, false)]);
    assert_eq!(app.session[0].content, resized(300));
    let after = before + "<!-- rupora-width=300 -->".len();
    assert_eq!(app.active_selection(0), after..after);
    app.execute(AppCommand::Undo);
    assert_eq!(app.session[0].content, ORIGINAL);
    assert_eq!(app.active_selection(0), before..before);
    assert!(app.session.dirty_ids().is_empty());
    app.execute(AppCommand::Redo);
    assert_eq!(app.session[0].content, resized(300));
    assert_eq!(app.active_selection(0), after..after);
}

#[test]
fn image_resize_cancel_and_tab_switch_drop_uncommitted_widths() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx) = fixture(dir.path());
    let end = dragging(&mut app, &ctx);
    frame(&mut app, &ctx, vec![key(Key::Escape)]);
    frame(&mut app, &ctx, vec![mouse(end, false)]);
    assert_eq!(app.session[0].content, ORIGINAL);
    let end = dragging(&mut app, &ctx);
    app.new_document();
    frame(&mut app, &ctx, vec![mouse(end, false)]);
    assert_eq!(app.session[0].content, ORIGINAL);
    assert!(app.session.dirty_ids().is_empty());
}

#[test]
fn image_resize_buttons_accessibility_keyboard_and_reset_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx) = fixture(dir.path());
    let (_, plus) = control(&frame(&mut app, &ctx, vec![]), "放大图片").unwrap();
    frame(
        &mut app,
        &ctx,
        vec![
            Event::PointerMoved(plus),
            mouse(plus, true),
            mouse(plus, false),
        ],
    );
    assert_eq!(app.session[0].content, resized(256));
    let (handle, _) = control(&frame(&mut app, &ctx, vec![]), HANDLE).unwrap();
    frame(&mut app, &ctx, vec![action(handle, Action::Decrement)]);
    assert_eq!(app.session[0].content, resized(255));
    frame(&mut app, &ctx, vec![action(handle, Action::Focus)]);
    frame(&mut app, &ctx, vec![key(Key::ArrowRight)]);
    assert_eq!(app.session[0].content, resized(256));
    let (reset, _) = control(&frame(&mut app, &ctx, vec![]), "还原图片尺寸").unwrap();
    frame(&mut app, &ctx, vec![action(reset, Action::Click)]);
    assert_eq!(app.session[0].content, ORIGINAL);
    assert!(app.session.dirty_ids().is_empty());
}

#[test]
fn image_resize_first_gesture_on_a_large_file_survives_initial_fingerprinting() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx) = open_image(dir.path(), true);
    let end = dragging(&mut app, &ctx);
    frame(&mut app, &ctx, vec![mouse(end, false)]);
    assert_eq!(app.session[0].content, resized(300));
}

#[test]
fn image_resize_does_not_commit_after_the_file_changes_during_drag() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx) = fixture(dir.path());
    let end = dragging(&mut app, &ctx);
    image::RgbaImage::from_pixel(90, 480, image::Rgba([66, 83, 164, 255]))
        .save(dir.path().join("图片 1.png"))
        .unwrap();
    frame(&mut app, &ctx, vec![mouse(end, false)]);
    assert_eq!(app.session[0].content, ORIGINAL);
    assert!(app.session.dirty_ids().is_empty());
}

#[test]
fn image_resize_limits_do_not_activate_source_or_swallow_ordinary_clicks() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx) = fixture(dir.path());
    let tree = frame(&mut app, &ctx, vec![]);
    let (handle, _) = control(&tree, HANDLE).unwrap();
    let (_, reset) = control(&tree, "还原图片尺寸").unwrap();
    let click = |p| vec![Event::PointerMoved(p), mouse(p, true), mouse(p, false)];
    frame(&mut app, &ctx, click(reset));
    assert_eq!(app.session[0].content, ORIGINAL);
    let set = Event::AccessKitActionRequest(ActionRequest {
        action: Action::SetValue,
        target_tree: TreeId::ROOT,
        target_node: handle,
        data: Some(egui::accesskit::ActionData::NumericValue(9000.0)),
    });
    frame(&mut app, &ctx, vec![set]);
    let tree = frame(&mut app, &ctx, vec![]);
    let size = tree
        .nodes
        .iter()
        .find(|(id, _)| *id == handle)
        .unwrap()
        .1
        .numeric_value()
        .unwrap() as u16;
    assert!((241..714).contains(&size));
    assert_eq!(app.session[0].content, resized(size));
    let (_, plus) = control(&tree, "放大图片").unwrap();
    frame(&mut app, &ctx, click(plus));
    let (_, p) = control(&frame(&mut app, &ctx, vec![]), HANDLE).unwrap();
    assert_eq!(app.session[0].content, resized(size));
    frame(&mut app, &ctx, click(p - egui::vec2(56.0, 0.0)));
    assert!(control(&frame(&mut app, &ctx, vec![]), HANDLE).is_none());
    assert_eq!(app.session[0].content, resized(size));
}
