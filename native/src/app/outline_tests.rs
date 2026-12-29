use super::panel_input::*;
use super::*;
use egui::accesskit::{Action, TreeUpdate};

fn panel(app: &mut RuporaApp, ctx: &Context, events: Vec<egui::Event>) -> TreeUpdate {
    ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(820., 560.),
            )),
            events,
            ..Default::default()
        },
        |ui| app.outline(ui),
    )
    .platform_output
    .accesskit_update
    .unwrap()
}

fn load(app: &mut RuporaApp, content: String) {
    app.new_document();
    app.state.show_outline = true;
    app.session[0].content = content;
    app.session[0].update_after_edit();
    app.queue_editor_selection(0..0);
}

fn selected(tree: &TreeUpdate) -> Option<&str> {
    tree.nodes.iter().find_map(|(_, node)| {
        (node.is_selected() == Some(true))
            .then(|| node.label())
            .flatten()
    })
}

#[test]
fn virtual_headings_keep_focus_separate_from_current_and_jump_on_enter() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let source = (0..20_000)
        .map(|i| format!("{} 记录 {i:05}\n\n", "#".repeat(1 + i % 3)))
        .collect();
    load(&mut app, source);
    let ctx = context();
    let initial = panel(&mut app, &ctx, vec![]);
    assert!(initial.nodes.len() < 120);
    assert_eq!(selected(&initial), Some("记录 00000"));
    assert!(initial.nodes.iter().any(
        |(_, n)| n.role() == egui::accesskit::Role::ListBox && n.size_of_set() == Some(20_000)
    ));
    assert!(
        initial
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some("记录 00000")
                && n.position_in_set() == Some(1)
                && n.level() == Some(1))
    );
    panel(
        &mut app,
        &ctx,
        vec![target(&initial, "记录 00000", Action::Focus)],
    );
    for (key, expected) in [
        (Key::ArrowRight, Some("记录 00001")),
        (Key::ArrowDown, Some("记录 00002")),
        (Key::ArrowLeft, Some("记录 00001")),
        (Key::PageDown, None),
        (Key::PageUp, Some("记录 00001")),
        (Key::End, Some("记录 19999")),
        (Key::ArrowUp, Some("记录 19998")),
        (Key::Home, Some("记录 00000")),
        (Key::End, Some("记录 19999")),
    ] {
        panel(&mut app, &ctx, vec![pressed(key)]);
        let after = panel(&mut app, &ctx, vec![]);
        assert!(after.nodes.len() < 120);
        let focused = &after
            .nodes
            .iter()
            .find(|(id, _)| *id == after.focus)
            .unwrap()
            .1;
        let bounds = focused.bounds().unwrap();
        let name = focused.label().unwrap();
        assert!(
            bounds.y0 >= 40. && bounds.y1 <= 560.,
            "{key:?} {name} {bounds:?}"
        );
        if let Some(expected) = expected {
            assert_eq!(name, expected, "{key:?}");
        } else {
            assert!(name > "记录 00001");
        }
        if after
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some("记录 00000"))
        {
            assert_eq!(selected(&after), Some("记录 00000"));
        }
        assert_eq!(app.active_selection(0), 0..0);
    }
    panel(&mut app, &ctx, vec![pressed(Key::Enter)]);
    let after = panel(&mut app, &ctx, vec![]);
    assert_eq!(selected(&after), Some("记录 19999"));
    assert_eq!(
        app.active_selection(0).start,
        editing::char_index_for_line(&app.session[0].content, 39999)
    );
}

#[test]
fn jumps_preserve_each_view_and_never_type_the_activation_key() {
    for mode in [
        ViewMode::Preview,
        ViewMode::Edit,
        ViewMode::Hybrid,
        ViewMode::Split,
    ] {
        for key in [Key::Enter, Key::Space] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = isolated_app(dir.path());
            let source = format!("# 起点\n\n{}## 终点\n\n最后一行", "正文🙂\n\n".repeat(80));
            let at = source[..source.find("## 终点").unwrap()].chars().count();
            load(&mut app, source.clone());
            app.state.view_mode = mode;
            let ctx = context();
            let draw = |app: &mut RuporaApp, events| {
                editor_frame_at_size(app, &ctx, events, egui::vec2(980., 620.))
            };
            draw(&mut app, vec![]);
            let first = draw(&mut app, vec![])
                .platform_output
                .accesskit_update
                .unwrap();
            draw(&mut app, vec![target(&first, "终点", Action::Focus)]);
            let mut events = vec![pressed(key)];
            if key == Key::Space {
                events.push(egui::Event::Text(" ".into()));
            }
            draw(&mut app, events);
            for _ in 0..5 {
                draw(&mut app, vec![]);
            }
            assert_eq!(app.state.view_mode, mode);
            assert_eq!(app.session[0].content, source, "{mode:?} {key:?}");
            assert_eq!(app.active_selection(0), at..at, "{mode:?} {key:?}");
            let after = panel(&mut app, &ctx, vec![]);
            assert_eq!(selected(&after), Some("终点"), "{mode:?} {key:?}");
            if mode == ViewMode::Preview {
                let output = draw(&mut app, vec![]);
                assert!(output.shapes.iter().any(|shape| {
                    match &shape.shape {
                        egui::Shape::Text(text) if text.galley.job.text == "最后一行" => shape
                            .clip_rect
                            .intersects(text.galley.rect.translate(text.pos.to_vec2())),
                        _ => false,
                    }
                }));
            }
        }
    }
}

#[test]
fn heading_renames_update_the_existing_accessibility_node() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    load(&mut app, "# 北岸\n\n## 记录".into());
    let ctx = context();
    let before = panel(&mut app, &ctx, vec![]);
    let title = node(&before, "北岸");
    let next = node(&before, "记录");
    let focused = panel(&mut app, &ctx, vec![target(&before, "北岸", Action::Focus)]);
    assert_eq!(focused.focus, title);
    app.session[0].edit(EditKind::Typing, None, |text| {
        text.insert(2, '南');
        None
    });
    app.session[0].refresh_derived_state();
    let after = panel(&mut app, &ctx, vec![]);
    assert_eq!(node(&after, "南北岸"), title);
    assert_eq!(after.focus, title);
    assert_eq!(node(&after, "记录"), next);
    assert!(!after.nodes.iter().any(|(_, n)| n.label() == Some("北岸")));
    app.new_document();
    app.session[1].content = "# 南北岸".into();
    app.session[1].update_after_edit();
    assert_ne!(node(&panel(&mut app, &ctx, vec![]), "南北岸"), title);
}

#[test]
fn stale_heading_rows_resolve_against_current_text_or_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    load(&mut app, "前言🙂\n\n## 甲\n\n## 乙\n\n## 乙".into());
    let ctx = context();
    let first = panel(&mut app, &ctx, vec![]);
    assert_eq!(selected(&first), None);
    let title = first
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("乙") && node.description() == Some("第 7 行 · H2"))
        .unwrap()
        .0;
    let activate = || {
        egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: Action::Click,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: title,
            data: None,
        })
    };
    app.session[0].edit(EditKind::Typing, None, |text| {
        text.insert_str(0, "新内容\n\n");
        None
    });
    assert!(app.session[0].derived_state_is_stale());
    panel(&mut app, &ctx, vec![activate()]);
    let expected = app.session[0]
        .content
        .strip_suffix("## 乙")
        .unwrap()
        .chars()
        .count();
    assert_eq!(app.active_selection(0), expected..expected);
    let updated = panel(&mut app, &ctx, vec![]);
    app.queue_editor_selection(0..0);
    app.session[0].edit(EditKind::Typing, None, |text| {
        text.push_str("\n\n## 乙");
        None
    });
    panel(&mut app, &ctx, vec![target(&updated, "乙", Action::Click)]);
    assert_eq!(app.active_selection(0), 0..0);
    assert!(app.status.contains("标题已变化"));
}

#[test]
fn outline_follows_reading_through_reflow_and_scrolling() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let mut source = String::from("# 旅行\n\n");
    for day in 1..=24 {
        source.push_str(&format!("## 第 {day} 天\n\n"));
        source.push_str(
            &"清早沿河道向东走，石桥那头传来几声短促的鸟鸣。第一只**白鹭**就停在水边的木桩上。\n\n"
                .repeat(15),
        );
    }
    let at = source.chars().count();
    source.push_str("## 观鸟记录\n\n");
    source.push_str(&"后续段落\n\n".repeat(15));
    source.push_str("## 尾声\n\n");
    source.push_str(&"最后一段\n\n".repeat(18));
    load(&mut app, source);
    app.state.view_mode = ViewMode::Preview;
    let ctx = context();
    let wide = egui::vec2(1230., 760.);
    let narrow = egui::vec2(820., 560.);
    let draw = |app: &mut RuporaApp, size, events| editor_frame_at_size(app, &ctx, events, size);
    draw(&mut app, wide, vec![]);
    draw(&mut app, wide, vec![]);
    app.queue_editor_selection(at..at);
    for size in [wide, narrow, wide, narrow] {
        for _ in 0..10 {
            draw(&mut app, size, vec![]);
        }
        let after = panel(&mut app, &ctx, vec![]);
        assert_eq!(
            selected(&after),
            Some("观鸟记录"),
            "{size:?} {:?}",
            app.editor_surface.outline_position(app.state.view_mode)
        );
    }
    let events = vec![
        egui::Event::PointerMoved(egui::pos2(440., 240.)),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., -1024.),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        },
    ];
    draw(&mut app, narrow, events);
    for _ in 0..32 {
        draw(&mut app, narrow, vec![]);
    }
    let after = panel(&mut app, &ctx, vec![]);
    assert_eq!(selected(&after), Some("尾声"));
    assert_eq!(app.active_selection(0), at..at);
}

#[test]
fn a_large_multibyte_heading_has_a_bounded_label_but_keeps_its_source() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let title = "长🙂".repeat(20_000);
    load(&mut app, format!("# {title}\n\n## 下一章"));
    let ctx = context();
    let initial = panel(&mut app, &ctx, vec![]);
    let first = selected(&initial).unwrap();
    assert!(first.len() <= 1027 && first.ends_with('…'));
    panel(
        &mut app,
        &ctx,
        vec![target(&initial, "下一章", Action::Click)],
    );
    assert_eq!(app.active_selection(0).start, title.chars().count() + 4);
    assert_eq!(app.session[0].analysis.headings[0].text, title);
}
