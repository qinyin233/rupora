//! Reading is independent of the hidden edit caret and of egui's window memory.
use super::panel_input::{context, send};
use super::*;
use crate::editor::OutlinePosition;

fn paragraphs() -> String {
    (1..=96)
        .map(|i| format!("第 {i:03} 段  湖岸树影和微风。🙂\n\n"))
        .collect()
}

fn open(root: &Path, source: &str) -> (RuporaApp, Context) {
    let path = root.join("湖岸记录.md");
    fs::write(&path, source).unwrap();
    let mut app = isolated_app(root);
    app.state.view_mode = ViewMode::Preview;
    assert!(app.open_paths_now([path]));
    app.queue_editor_selection(1..1);
    let ctx = context();
    send(&mut app, &ctx, vec![]);
    (app, ctx)
}

fn scroll(app: &mut RuporaApp, ctx: &Context) -> usize {
    send(
        app,
        ctx,
        vec![
            egui::Event::PointerMoved(egui::pos2(480., 240.)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -1771.),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    first_line(app, ctx)
}

fn first_line(app: &mut RuporaApp, ctx: &Context) -> usize {
    for _ in 0..12 {
        send(app, ctx, vec![]);
    }
    let OutlinePosition::Line(line) = app.editor_surface.outline_position(ViewMode::Preview) else {
        panic!("expected reading position")
    };
    line
}

fn reload(app: &mut RuporaApp, src: &str) {
    fs::write(app.session[0].path.as_ref().unwrap(), src).unwrap();
    app.external_changes = ExternalChanges::new(Instant::now() - Duration::from_secs(3));
    app.check_external_changes_if_due();
    assert_eq!(app.session[0].content, src);
}

#[test]
fn two_external_changes_before_first_paint_keep_the_pending_page() {
    let dir = tempfile::tempdir().unwrap();
    let src = paragraphs();
    let (mut app, ctx) = open(dir.path(), &src);
    let at = scroll(&mut app, &ctx);
    let mut app = restore(dir.path(), checkpoint(app));
    reload(&mut app, &format!("开头\n\n{src}"));
    reload(&mut app, &format!("开头\n\n{src}末尾"));
    assert_eq!(first_line(&mut app, &context()), at + 2);
}

#[test]
fn a_line_jump_waiting_for_paint_takes_priority_during_a_reload() {
    let dir = tempfile::tempdir().unwrap();
    let src = paragraphs();
    let (mut app, ctx) = open(dir.path(), &src);
    assert!(scroll(&mut app, &ctx) > 20);
    app.jump_to_line(5);
    reload(&mut app, &format!("开头\n\n{src}"));
    assert_eq!(first_line(&mut app, &ctx), 7);
}

#[test]
fn checkpoint_drops_reading_positions_outside_the_session_and_recent_files() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx) = open(dir.path(), &paragraphs());
    scroll(&mut app, &ctx);
    app.store_active_view_state();
    let mark = *app.state.reading_positions.values().next().unwrap();
    let recent = dir.path().join("已关闭.md");
    app.state.recent_files = vec![recent.clone()];
    app.state.reading_positions.insert(recent.clone(), mark);
    app.state
        .reading_positions
        .insert(dir.path().join("旧文稿.md"), mark);
    let state = checkpoint(app);
    assert_eq!(state.reading_positions.len(), 2);
    assert!(
        state
            .reading_positions
            .contains_key(&state.session_files[0])
    );
    assert!(state.reading_positions.contains_key(&recent));
}

fn checkpoint(mut app: RuporaApp) -> PersistedState {
    let mut storage = TestAppStorage::default();
    eframe::App::save(&mut app, &mut storage);
    restore_persisted_state(Some(&storage))
}

fn restore(root: &Path, state: PersistedState) -> RuporaApp {
    let mut app = isolated_app(root);
    app.state = state;
    app.restore_session(0);
    assert_eq!(app.state.view_mode, ViewMode::Preview);
    app
}

#[test]
fn restart_preserves_the_visible_paragraph_and_the_separate_edit_caret() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx) = open(dir.path(), &paragraphs());
    let at = scroll(&mut app, &ctx);
    assert!(at > 20);
    let mut app = restore(dir.path(), checkpoint(app));
    let ctx = context();
    assert_eq!(first_line(&mut app, &ctx), at);
    app.execute(AppCommand::SetView(ViewMode::Edit));
    send(&mut app, &ctx, vec![]);
    assert_eq!(app.active_selection(0), 1..1);
    assert!(!app.session[0].dirty);
}

#[test]
fn returning_to_another_tab_does_not_scroll_back_to_its_edit_caret() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx) = open(dir.path(), &paragraphs());
    let at = scroll(&mut app, &ctx);
    assert!(at > 20);
    app.new_document();
    send(&mut app, &ctx, vec![]);
    app.select_document(0);
    assert_eq!(first_line(&mut app, &ctx), at);
}

#[test]
fn a_prefix_change_in_a_background_tab_moves_the_saved_reading_position() {
    let dir = tempfile::tempdir().unwrap();
    let src = paragraphs();
    let (mut app, ctx) = open(dir.path(), &src);
    let at = scroll(&mut app, &ctx);
    assert!(at > 20);
    app.new_document();
    reload(&mut app, &format!("{}{src}", "新段🌳\n\n".repeat(12)));
    let mut app = restore(dir.path(), checkpoint(app));
    assert_eq!(first_line(&mut app, &context()), at + 24);
}

#[test]
fn explicit_jump_beats_a_saved_reading_position_even_before_first_paint() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx) = open(dir.path(), &paragraphs());
    assert!(scroll(&mut app, &ctx) > 20);
    let mut app = restore(dir.path(), checkpoint(app));
    app.queue_editor_selection(0..0);
    assert_eq!(first_line(&mut app, &context()), 1);
}

#[test]
fn a_different_document_under_the_same_name_does_not_reuse_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let src = paragraphs();
    let (mut app, ctx) = open(dir.path(), &src);
    assert!(scroll(&mut app, &ctx) > 20);
    let state = checkpoint(app);
    fs::write(&state.session_files[0], src.replace("湖岸", "晨光")).unwrap();
    let mut app = restore(dir.path(), state);
    assert_eq!(first_line(&mut app, &context()), 1);
}

#[test]
fn a_second_checkpoint_before_first_paint_keeps_a_pending_page_without_a_caret() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx) = open(dir.path(), &paragraphs());
    app.editor_surface.clear_selection();
    let at = scroll(&mut app, &ctx);
    assert!(at > 20);
    let app = restore(dir.path(), checkpoint(app));
    assert!(app.editor_surface.cursor().is_none());
    let mut app = restore(dir.path(), checkpoint(app));
    assert_eq!(first_line(&mut app, &context()), at);
}

#[test]
fn untitled_tabs_keep_their_own_reading_position_only_in_memory() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.state.view_mode = ViewMode::Preview;
    app.new_document();
    app.session[0].content = paragraphs();
    app.session[0].update_after_edit();
    let ctx = context();
    app.queue_editor_selection(1..1);
    send(&mut app, &ctx, vec![]);
    let at = scroll(&mut app, &ctx);
    assert!(at > 20);
    app.new_document();
    send(&mut app, &ctx, vec![]);
    app.select_document(0);
    assert_eq!(first_line(&mut app, &ctx), at);
    assert!(checkpoint(app).reading_positions.is_empty());
}

#[test]
fn a_restart_keeps_the_offset_inside_a_single_tall_block() {
    fn top(app: &mut RuporaApp, ctx: &Context) -> f32 {
        let frame = editor_frame_at_size(app, ctx, vec![], egui::vec2(820., 560.));
        frame
            .shapes
            .iter()
            .find_map(|s| {
                if let egui::Shape::Text(t) = &s.shape
                    && t.galley.job.text.starts_with("沿河")
                    && s.clip_rect
                        .intersects(t.galley.rect.translate(t.pos.to_vec2()))
                {
                    return Some(t.pos.y);
                }
                None
            })
            .expect("long paragraph in view")
    }
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx) = open(
        dir.path(),
        &"沿河走过青石桥，水里倒映着一只白鹭。".repeat(260),
    );
    scroll(&mut app, &ctx);
    let before = top(&mut app, &ctx);
    assert!(before < -400., "{before}");
    let mut app = restore(dir.path(), checkpoint(app));
    let ctx = context();
    first_line(&mut app, &ctx);
    let after = top(&mut app, &ctx);
    assert!((after - before).abs() <= 2., "{before} -> {after}");
}

#[test]
fn a_damaged_bookmark_and_a_legacy_session_use_the_caret() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx) = open(dir.path(), &paragraphs());
    assert!(scroll(&mut app, &ctx) > 20);
    let mut state = checkpoint(app);
    state
        .reading_positions
        .values_mut()
        .next()
        .unwrap()
        .source_byte = usize::MAX;
    let mut old = serde_json::to_value(&state).unwrap();
    old.as_object_mut().unwrap().remove("reading_positions");
    for state in [state, serde_json::from_value(old).unwrap()] {
        let mut app = restore(dir.path(), state);
        assert_eq!(first_line(&mut app, &context()), 1);
        assert_eq!(app.active_selection(0), 1..1);
    }
}
