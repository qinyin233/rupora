use super::panel_input::*;
use super::*;
use egui::accesskit::{Action, TreeUpdate};

fn frame(app: &mut RuporaApp, ctx: &Context, events: Vec<egui::Event>) -> TreeUpdate {
    let out = editor_frame_at_size(app, ctx, events, egui::vec2(1120., 660.));
    drain_ordered_input(app, ctx);
    out.platform_output.accesskit_update.unwrap()
}

fn document(root: &Path, mode: ViewMode, source: &str) -> RuporaApp {
    let mut app = isolated_app(root);
    app.state.view_mode = mode;
    app.new_document();
    app.session[0].content = source.to_owned();
    app.session[0].update_after_edit();
    app.queue_editor_selection(0..0);
    app
}

fn key(forward: bool) -> egui::Event {
    if cfg!(target_os = "macos") {
        command_key(if forward {
            Key::CloseBracket
        } else {
            Key::OpenBracket
        })
    } else {
        let mut event = pressed(if forward {
            Key::ArrowRight
        } else {
            Key::ArrowLeft
        });
        if let egui::Event::Key { modifiers, .. } = &mut event {
            modifiers.alt = true;
        }
        event
    }
}

#[test]
fn jump_history_restores_direction_and_places_survive_edits_in_another_tab() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = document(dir.path(), ViewMode::Edit, "前🙂白鹭尾\n\n## 日期\n\n12月");
    let first = app.session.active_id().unwrap();
    let mut selection = CCursorRange::two(CCursor::new(2), CCursor::new(4));
    std::mem::swap(&mut selection.primary, &mut selection.secondary);
    app.editor_surface.select_cursor(selection);
    app.open_preview_destination(0, "#日期");
    assert_eq!(app.active_selection(0), 7..7);
    app.execute(AppCommand::New);
    app.insert_text("草稿", EditKind::Typing);
    app.execute(AppCommand::SetView(ViewMode::Split));
    let second = app.session.active_id().unwrap();
    app.session[0].edit(EditKind::Other, None, |text| {
        text.insert_str(0, "新🪿\n\n");
        None
    });
    app.execute(AppCommand::NavigateBack);
    assert_eq!(app.session.active_id(), Some(first));
    assert_eq!(app.active_selection(0), 11..11);
    assert_eq!(app.state.view_mode, ViewMode::Edit);
    app.execute(AppCommand::NavigateBack);
    assert_eq!(app.active_selection(0), 6..8);
    let after = app.editor_surface.cursor().unwrap();
    assert_eq!(after.primary.index.0, selection.primary.index.0 + 4);
    assert_eq!(after.secondary.index.0, selection.secondary.index.0 + 4);
    app.execute(AppCommand::NavigateForward);
    assert_eq!(app.active_selection(0), 11..11);
    app.execute(AppCommand::NavigateForward);
    assert_eq!(app.session.active_id(), Some(second));
    assert_eq!(app.state.view_mode, ViewMode::Split);
    assert_eq!(app.active_selection(1), 2..2);
    assert_eq!(app.session[1].content, "草稿");
    app.undo_active();
    assert!(app.session[1].content.is_empty());
}

#[test]
fn navigation_skips_closed_or_reloaded_tabs_and_clears_forward_only_after_a_real_jump() {
    let dir = tempfile::tempdir().unwrap();
    let path = |index| dir.path().join(format!("记录{index}.md"));
    for i in 1..=4 {
        fs::write(path(i), format!("# 日记{i}\n\n## 北岸\n\n## 南岸")).unwrap();
    }
    let mut app = isolated_app(dir.path());
    assert!(app.open_paths_now([path(1)]));
    for n in 2..=4 {
        app.open_paths([path(n)]);
    }
    let second = app.session[1].id();
    app.close_document(2);
    app.session[1].reload().unwrap();
    app.reconcile_reloaded_document(second, None);
    app.follow_history(false);
    assert_eq!(app.session.active_index(), Some(0));
    assert!(app.trail.destination(false).is_none());
    let fourth = app.session[2].id();
    app.open_preview_destination(0, "#不存在");
    app.visit_document(0);
    app.jump_to_line(1);
    assert_eq!(app.trail.destination(true), Some(fourth));
    app.jump_to_line(3);
    assert_eq!(app.trail.destination(true), None);
    assert_eq!(app.session.documents().len(), 3);
    assert!(
        !app.session
            .documents()
            .iter()
            .any(|d| d.dirty || d.can_undo())
    );
}

#[test]
fn keyboard_back_and_forward_keep_typing_on_the_correct_side_of_a_tab_switch() {
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let mut app = document(dir.path(), mode, "甲🙂乙");
        app.queue_editor_selection(1..2);
        frame(&mut app, &ctx, vec![]);
        app.execute(AppCommand::New);
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Text("稿".into()),
                key(false),
                egui::Event::Text("中".into()),
                key(true),
                egui::Event::Text("件".into()),
            ],
        );
        assert_eq!(app.session[0].content, "甲中乙", "{mode:?}");
        assert_eq!(app.session[1].content, "稿件", "{mode:?}");
        assert_eq!(app.session.active_index(), Some(1));
        app.undo_active();
        assert_eq!(app.session[1].content, "稿");
    }
}

#[test]
fn go_to_line_and_find_restore_source_selection_without_creating_text_history() {
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let mut app = document(dir.path(), mode, "白鹭过江\n\n远方🙂在此\n\n结尾");
        app.queue_editor_selection(0..2);
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![command_key(Key::G), egui::Event::Text("3:3".into())],
        );
        frame(&mut app, &ctx, vec![pressed(Key::Enter)]);
        assert_eq!(app.active_selection(0), 8..8, "{mode:?}");
        app.find_query = "结尾".into();
        app.find_match(true);
        assert_eq!(app.active_selection(0), 13..15);
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![key(false)]);
        assert_eq!(app.active_selection(0), 8..8, "{mode:?}");
        app.follow_history(false);
        assert_eq!(app.active_selection(0), 0..2, "{mode:?}");
        app.follow_history(true);
        assert_eq!(app.active_selection(0), 8..8, "{mode:?}");
        assert!(!app.session[0].can_undo());
    }
}

#[test]
fn preview_links_return_to_the_visible_section_and_keep_reading_mode() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let body = format!(
        "## 起点\n\n{}## 途中\n\n{}## 终点\n\n到了",
        "前文\n\n".repeat(80),
        "后文\n\n".repeat(80)
    );
    let mut app = document(dir.path(), ViewMode::Preview, &body);
    for _ in 0..3 {
        frame(&mut app, &ctx, vec![]);
    }
    let line = |app: &RuporaApp| app.editor_surface.outline_position(ViewMode::Preview);
    for id in ["途中", "终点"] {
        app.open_preview_destination(0, &format!("#{id}"));
        for _ in 0..5 {
            frame(&mut app, &ctx, vec![]);
        }
    }
    let end = line(&app);
    frame(&mut app, &ctx, vec![key(false)]);
    for _ in 0..5 {
        frame(&mut app, &ctx, vec![]);
    }
    assert_eq!(line(&app), crate::editor::OutlinePosition::Line(163));
    frame(&mut app, &ctx, vec![key(true)]);
    for _ in 0..5 {
        frame(&mut app, &ctx, vec![]);
    }
    assert_eq!(line(&app), end);
    assert_eq!(app.state.view_mode, ViewMode::Preview);
    assert_eq!(app.session[0].content, body);
}

#[test]
fn toolbar_side_buttons_and_custom_commands_navigate_without_leaking_into_dialogs() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let mut app = document(dir.path(), ViewMode::Edit, "春\n\n秋");
    app.jump_to_line(3);
    frame(&mut app, &ctx, vec![]);
    let tree = frame(&mut app, &ctx, vec![]);
    frame(
        &mut app,
        &ctx,
        vec![target(&tree, "返回上一位置", Action::Click)],
    );
    assert_eq!(app.active_selection(0), 0..0);
    let button = egui::Event::PointerButton {
        button: egui::PointerButton::Extra2,
        pos: egui::pos2(20., 40.),
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut app, &ctx, vec![button]);
    assert_eq!(app.active_selection(0), 3..3);
    app.state.key_bindings.navigate_back = "F8".into();
    app.open_line_jump();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![pressed(Key::F8)]);
    assert!(app.line_jump.is_some());
    assert_eq!(app.active_selection(0), 3..3);
    app.close_command_palette();
    frame(&mut app, &ctx, vec![]);
    let mut release = pressed(Key::F8);
    if let egui::Event::Key { pressed, .. } = &mut release {
        *pressed = false;
    }
    frame(&mut app, &ctx, vec![release, pressed(Key::F8)]);
    assert_eq!(app.active_selection(0), 0..0);
}

#[test]
fn navigation_stack_is_bounded_and_never_claims_text_movement_keys() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = document(dir.path(), ViewMode::Edit, &"ab\n".repeat(100));
    for n in 2..=90 {
        app.jump_to_line(n);
    }
    for _ in 0..80 {
        app.follow_history(false);
    }
    assert_eq!(app.active_selection(0), 75..75);
    for _ in 0..80 {
        app.follow_history(true);
    }
    assert_eq!(app.active_selection(0), 267..267);
    for spec in [
        "Left",
        "Shift+Right",
        "Ctrl+Left",
        "Ctrl+Shift+ArrowRight",
        "[",
        "]",
    ] {
        assert!(parse_shortcut(spec).is_none(), "{spec}");
    }
    let mut keys = KeyBindings::default();
    assert!(shortcuts::shortcut_error(&mut keys).is_none());
    keys.navigate_back = keys.find.clone();
    assert!(shortcuts::shortcut_error(&mut keys).is_some());
}

#[test]
fn reading_back_restores_the_page_inside_one_very_long_paragraph() {
    fn paragraph(output: egui::FullOutput) -> (f32, f32) {
        output
            .shapes
            .iter()
            .find_map(|s| {
                if let egui::Shape::Text(t) = &s.shape
                    && t.galley.job.text.starts_with("沿河")
                    && s.clip_rect
                        .intersects(t.galley.rect.translate(t.pos.to_vec2()))
                {
                    let fraction = (s.clip_rect.top() - t.pos.y) / t.galley.rect.height();
                    return Some((t.pos.y, fraction));
                }
                None
            })
            .expect("the long paragraph must be visible")
    }
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let source = format!(
        "# 开始\n\n{}\n\n## 晚霞\n\n{}",
        "沿河走过青石桥，水里倒映着一只白鹭。".repeat(260),
        "日落\n\n".repeat(60)
    );
    let mut app = document(dir.path(), ViewMode::Preview, &source);
    let draw = |app: &mut RuporaApp, events| {
        editor_frame_at_size(app, &ctx, events, egui::vec2(968., 610.))
    };
    for _ in 0..5 {
        draw(&mut app, vec![]);
    }
    draw(
        &mut app,
        vec![
            egui::Event::PointerMoved(egui::pos2(440., 280.)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -1330.),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    for _ in 0..38 {
        draw(&mut app, vec![]);
    }
    let (before, fraction) = paragraph(draw(&mut app, vec![]));
    assert!(before < -400., "{before}");
    app.open_preview_destination(0, "#晚霞");
    for _ in 0..8 {
        draw(&mut app, vec![]);
    }
    app.follow_history(false);
    for _ in 0..8 {
        draw(&mut app, vec![]);
    }
    let (after, _) = paragraph(draw(&mut app, vec![]));
    assert!(
        (after - before).abs() <= 2.0,
        "page shifted from {before} to {after}"
    );

    app.follow_history(true);
    let narrow =
        |app: &mut RuporaApp| editor_frame_at_size(app, &ctx, vec![], egui::vec2(820., 560.));
    for _ in 0..8 {
        narrow(&mut app);
    }
    app.follow_history(false);
    for _ in 0..8 {
        narrow(&mut app);
    }
    let (_, resized) = paragraph(narrow(&mut app));
    assert!((fraction - resized).abs() < 0.01, "{fraction} to {resized}");
}

#[test]
fn toolbar_keeps_navigation_and_link_controls_separate_at_desktop_widths() {
    for expanded in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let mut app = document(dir.path(), ViewMode::Hybrid, "春");
        app.execute(AppCommand::New);
        app.state.show_sidebar = expanded;
        for width in [820., 864., 959., 960., 1008., 1320.] {
            let mut draw = || editor_frame_at_size(&mut app, &ctx, vec![], egui::vec2(width, 560.));
            draw();
            let tree = draw().platform_output.accesskit_update.unwrap();
            let mut right = 0.;
            for name in [
                "文稿架",
                "返回上一位置",
                "前进到下一位置",
                "粗体",
                "斜体",
                "链接",
                "保存",
                "查找",
                "文档大纲",
                "更多操作",
            ] {
                let rect = tree
                    .nodes
                    .iter()
                    .find_map(|(_, n)| {
                        (n.role() == egui::accesskit::Role::Button && n.label() == Some(name))
                            .then(|| n.bounds().unwrap())
                    })
                    .unwrap_or_else(|| panic!("missing {name}, shelf={expanded} width={width}"));
                assert!(
                    rect.x0 >= right && rect.x1 <= width as f64 && rect.y1 <= 60.,
                    "{name} {rect:?} after {right}, shelf={expanded} width={width}"
                );
                right = rect.x1;
            }
        }
    }
}
