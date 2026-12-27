//! Drags that start on a rendered block must own the next keyboard input.
use super::panel_input::{at, context, mouse, send};
use super::*;
use egui::{Event, Pos2};

const SOURCE: &str = "# 湖岸记\n\nA**中文**🙂B\n\n甲🙂\n乙\n";

fn scene(app: &mut RuporaApp, source: &str, selection: std::ops::Range<usize>) -> Context {
    app.new_document();
    app.session[0].content = source.to_owned();
    app.session[0].update_after_edit();
    app.state.view_mode = ViewMode::Hybrid;
    app.queue_editor_selection(selection);
    let ctx = context();
    for _ in 0..3 {
        send(app, &ctx, vec![]);
    }
    ctx
}

fn layout(app: &mut RuporaApp, ctx: &Context) -> egui::FullOutput {
    editor_frame_at_size(app, ctx, vec![], egui::vec2(820., 560.))
}

fn drag(app: &mut RuporaApp, ctx: &Context, from: Pos2, to: Pos2) {
    send(app, ctx, mouse(from, true));
    send(app, ctx, vec![Event::PointerMoved(to)]);
    send(app, ctx, mouse(to, false));
    send(app, ctx, vec![]);
}

#[test]
fn dragging_an_inactive_styled_paragraph_preserves_direction_and_markers() {
    let start = SOURCE[..SOURCE.find("中文").unwrap()].chars().count();
    for reverse in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        let ctx = scene(&mut app, SOURCE, 3..3);
        let view = layout(&mut app, &ctx);
        let left = at(&view, "A中文🙂B", 1);
        let right = at(&view, "A中文🙂B", 3);
        let (from, to) = if reverse {
            (right, left)
        } else {
            (left, right)
        };
        drag(&mut app, &ctx, from, to);
        assert_eq!(app.active_selection(0), start..start + 2);
        let cursor = app.editor_surface.cursor().unwrap();
        assert_eq!(cursor.primary.index.0 < cursor.secondary.index.0, reverse);
        assert_eq!(app.session[0].content, SOURCE);
        send(
            &mut app,
            &ctx,
            vec![Event::Ime(egui::ImeEvent::Preedit {
                text: "xin".into(),
                active_range_chars: Some(0..3),
            })],
        );
        assert_eq!(app.session[0].content, SOURCE);
        send(
            &mut app,
            &ctx,
            vec![Event::Ime(egui::ImeEvent::Commit("新".into()))],
        );
        assert_eq!(app.session[0].content, SOURCE.replace("中文", "新"));
        app.undo_active();
        assert_eq!(app.session[0].content, SOURCE);
        assert_eq!(app.editor_surface.cursor(), Some(cursor));
    }
}

#[test]
fn a_batched_drag_and_text_replace_the_new_multiline_selection() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let ctx = scene(&mut app, SOURCE, 10..10);
    let view = layout(&mut app, &ctx);
    let from = at(&view, "甲🙂\n乙", 4);
    let to = at(&view, "甲🙂\n乙", 0);
    let mut events = mouse(from, true);
    events.extend(mouse(to, false));
    events.push(Event::Text("6".into()));
    send(&mut app, &ctx, events);
    assert_eq!(app.session[0].content, SOURCE.replace("甲🙂\n乙", "6"));
    app.undo_active();
    assert_eq!(app.session[0].content, SOURCE);
    let start = SOURCE[..SOURCE.find("甲").unwrap()].chars().count();
    assert_eq!(app.active_selection(0), start..start + 4);
}

#[test]
fn a_new_drag_replaces_the_old_cross_block_selection() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let start = SOURCE[..SOURCE.find("中文").unwrap()].chars().count();
    let ctx = scene(&mut app, SOURCE, start..SOURCE.chars().count() - 1);
    let view = layout(&mut app, &ctx);
    drag(
        &mut app,
        &ctx,
        at(&view, "A中文🙂B", 3),
        at(&view, "A中文🙂B", 1),
    );
    send(&mut app, &ctx, vec![Event::Text("5".into())]);
    assert_eq!(app.session[0].content, SOURCE.replace("中文", "5"));
}

#[test]
fn returning_from_a_cross_block_drag_uses_the_final_release_position() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let ctx = scene(&mut app, SOURCE, 3..3);
    let view = layout(&mut app, &ctx);
    send(&mut app, &ctx, mouse(at(&view, "A中文🙂B", 1), true));
    send(
        &mut app,
        &ctx,
        vec![Event::PointerMoved(at(&view, "甲🙂\n乙", 4))],
    );
    send(
        &mut app,
        &ctx,
        vec![Event::PointerMoved(at(&view, "A中文🙂B", 2))],
    );
    send(&mut app, &ctx, mouse(at(&view, "A中文🙂B", 3), false));
    send(&mut app, &ctx, vec![Event::Text("9".into())]);
    assert_eq!(app.session[0].content, SOURCE.replace("中文", "9"));
}

#[test]
fn moving_out_of_a_local_drag_keeps_the_whole_cross_block_selection() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let ctx = scene(&mut app, SOURCE, 3..3);
    let view = layout(&mut app, &ctx);
    send(&mut app, &ctx, mouse(at(&view, "A中文🙂B", 1), true));
    send(
        &mut app,
        &ctx,
        vec![Event::PointerMoved(at(&view, "A中文🙂B", 3))],
    );
    send(&mut app, &ctx, mouse(at(&view, "甲🙂\n乙", 4), false));
    send(&mut app, &ctx, vec![Event::Text("8".into())]);
    assert_eq!(app.session[0].content, "# 湖岸记\n\nA8\n");
}

#[test]
fn dragging_text_in_a_preview_cell_preserves_neighboring_values() {
    let source = "引言\n\n| 左 | 右 |\n| --- | --- |\n| 前格 | **白鹭**🙂 |";
    for label in ["引言", "前格", "白鹭"] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        let at_start = source[..source.find(label).unwrap()].chars().count();
        let ctx = scene(&mut app, source, at_start..at_start);
        let view = layout(&mut app, &ctx);
        drag(
            &mut app,
            &ctx,
            at(&view, "白鹭🙂", 2),
            at(&view, "白鹭🙂", 0),
        );
        send(&mut app, &ctx, vec![Event::Text("水鸟".into())]);
        assert_eq!(
            app.session[0].content,
            source.replace("白鹭", "水鸟"),
            "{label:?}"
        );
    }
}

#[test]
fn dragging_inside_a_rendered_link_preserves_destination_and_undo_selection() {
    let source = "另起一段\n\n参见[湖岸](https://example.org/ \"题注\")。";
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let ctx = scene(&mut app, source, 1..1);
    let view = layout(&mut app, &ctx);
    drag(
        &mut app,
        &ctx,
        at(&view, "参见湖岸。", 2),
        at(&view, "参见湖岸。", 4),
    );
    send(&mut app, &ctx, vec![Event::Text("河道".into())]);
    assert_eq!(app.session[0].content, source.replace("湖岸", "河道"));
    app.undo_active();
    assert_eq!(app.session[0].content, source);
    let at = source[..source.find("湖岸").unwrap()].chars().count();
    assert_eq!(app.active_selection(0), at..at + 2);
}

#[test]
fn dragging_after_clicking_blank_space_reactivates_the_selected_block() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let ctx = scene(&mut app, SOURCE, 3..3);
    let view = layout(&mut app, &ctx);
    let blank = at(&view, "A中文🙂B", 1) + egui::vec2(25., 180.);
    for pressed in [true, false] {
        send(&mut app, &ctx, mouse(blank, pressed));
    }
    let view = layout(&mut app, &ctx);
    drag(
        &mut app,
        &ctx,
        at(&view, "A中文🙂B", 1),
        at(&view, "A中文🙂B", 3),
    );
    send(&mut app, &ctx, vec![Event::Text("7".into())]);
    assert_eq!(app.session[0].content, SOURCE.replace("中文", "7"));
}
