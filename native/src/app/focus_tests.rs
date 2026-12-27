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
    send(app, ctx, vec![extend(Key::ArrowRight)]);
}

fn extend(key: Key) -> Event {
    let mut event = pressed(key);
    if let Event::Key { modifiers, .. } = &mut event {
        modifiers.shift = true;
    }
    event
}

fn with_directed_selection(mut check: impl FnMut(&mut RuporaApp, &Context)) {
    for mode in [ViewMode::Split, ViewMode::Edit, ViewMode::Hybrid] {
        for (key, anchor, caret, extended) in
            [(Key::ArrowLeft, 2, 1, 0..2), (Key::ArrowRight, 1, 2, 1..3)]
        {
            let tmp = tempfile::tempdir().unwrap();
            let (mut app, ctx) = setup(tmp.path(), mode);
            click(&mut app, &ctx, "湖畔.md");
            app.queue_editor_selection(anchor..anchor);
            send(&mut app, &ctx, vec![]);
            send(&mut app, &ctx, vec![extend(key)]);
            assert_eq!(app.active_selection(0), 1..2, "{mode:?}");
            assert_eq!(app.editor_surface.cursor().unwrap().primary.index.0, caret);
            check(&mut app, &ctx);
            send(&mut app, &ctx, vec![]);
            assert_eq!(app.session[0].content, "A🙂B", "{mode:?}");
            assert_eq!(app.active_selection(0), 1..2, "{mode:?}");
            // Same highlighted text, different behavior if the moving end was lost.
            send(&mut app, &ctx, vec![extend(key)]);
            assert_eq!(app.active_selection(0), extended, "{mode:?} {key:?}");
        }
    }
}

#[test]
fn cancelling_preedit_restores_the_anchor_and_does_not_add_undo() {
    for clear in [
        egui::ImeEvent::Preedit {
            text: String::new(),
            active_range_chars: None,
        },
        egui::ImeEvent::Commit(String::new()),
    ] {
        with_directed_selection(|app, ctx| {
            let token = app.session[0].snapshot_token();
            send(
                app,
                ctx,
                vec![Event::Ime(egui::ImeEvent::Preedit {
                    text: "z".into(),
                    active_range_chars: Some(0..1),
                })],
            );
            assert!(app.editor_surface.composing());
            send(app, ctx, vec![Event::Ime(clear.clone())]);
            assert!(!app.editor_surface.composing());
            assert_eq!(app.session[0].snapshot_token(), token);
            assert!(!app.session[0].can_undo());
        });
    }
}

#[test]
fn cancelled_chinese_preedit_leaves_a_styled_selection_for_the_next_candidate() {
    let original = "# 湖岸记\n\nA**中文**🙂B\n\n甲🙂\n乙\n";
    let at = original.split_once('中').unwrap().0.chars().count();
    let preedit = |text: &str| {
        Event::Ime(egui::ImeEvent::Preedit {
            text: text.to_owned(),
            active_range_chars: None,
        })
    };
    for mode in [ViewMode::Hybrid, ViewMode::Edit, ViewMode::Split] {
        for batched in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let mut app = isolated_app(tmp.path());
            app.state.view_mode = mode;
            let path = tmp.path().join("湖岸.md");
            fs::write(&path, original).unwrap();
            assert!(app.open_paths_now([path]));
            let ctx = context();
            app.queue_editor_selection(at..at + 1);
            send(&mut app, &ctx, vec![]);
            send(&mut app, &ctx, vec![preedit("z")]);
            assert!(app.editor_surface.composing());
            let events = vec![
                preedit(""),
                preedit("xin"),
                preedit(""),
                Event::Ime(egui::ImeEvent::Commit("新".into())),
            ];
            if batched {
                send(&mut app, &ctx, events);
            } else {
                for event in events {
                    send(&mut app, &ctx, vec![event]);
                    send(&mut app, &ctx, vec![]);
                }
            }
            assert_eq!(
                app.session[0].content,
                original.replace('中', "新"),
                "{mode:?} batched={batched}"
            );
            assert!(!app.editor_surface.composing());
            app.undo_active();
            assert_eq!(app.session[0].content, original);
            assert_eq!(app.active_selection(0), at..at + 1);
            assert!(!app.session[0].can_undo());
            app.redo_active();
            assert_eq!(app.session[0].content, original.replace('中', "新"));
        }
    }
}

#[test]
fn selection_direction_after_undoing_an_ime_commit() {
    with_directed_selection(|app, ctx| {
        send(
            app,
            ctx,
            vec![Event::Ime(egui::ImeEvent::Preedit {
                text: "xin".into(),
                active_range_chars: None,
            })],
        );
        assert_eq!(app.session[0].content, "A🙂B");
        send(
            app,
            ctx,
            vec![Event::Ime(egui::ImeEvent::Commit("新".into()))],
        );
        assert_eq!(app.session[0].content, "A新B");
        send(app, ctx, vec![command_key(Key::Z)]);
        assert_eq!(app.session[0].content, "A🙂B");
        app.redo_active();
        assert_eq!(app.session[0].content, "A新B");
        app.undo_active();
    });
}

#[test]
fn selection_direction_after_deleting_and_undoing() {
    with_directed_selection(|app, ctx| {
        send(app, ctx, vec![pressed(Key::Backspace)]);
        assert_eq!(app.session[0].content, "AB");
        send(app, ctx, vec![command_key(Key::Z)]);
    });
}

#[test]
fn selection_direction_after_cancelling_a_link() {
    with_directed_selection(|app, ctx| {
        app.open_link_editor();
        send(app, ctx, vec![]);
        assert!(app.link_editor.is_some());
        send(app, ctx, vec![pressed(Key::Escape)]);
        assert!(app.link_editor.is_none());
    });
}

#[test]
fn selection_direction_after_applying_a_link() {
    with_directed_selection(|app, ctx| {
        app.open_link_editor();
        send(app, ctx, vec![]);
        app.link_editor.as_mut().unwrap().draft.destination = "path.md".into();
        send(app, ctx, vec![pressed(Key::Enter)]);
        assert_eq!(app.session[0].content, "A[🙂](path.md)B");
        app.undo_active();
    });
}

#[test]
fn selection_direction_after_format_and_redo() {
    with_directed_selection(|app, ctx| {
        let reversed = app.editor_surface.current_selection().reversed;
        send(app, ctx, vec![command_key(Key::B)]);
        let range = app.active_selection(0);
        let text = &app.session[0].content;
        assert_ne!(text, "A🙂B");
        assert_eq!(
            &text[char_to_byte(text, range.start)..char_to_byte(text, range.end)],
            "🙂"
        );
        assert_eq!(
            app.editor_surface.cursor().unwrap().primary.index.0,
            if reversed { range.start } else { range.end }
        );
        app.undo_active();
        app.redo_active();
        send(app, ctx, vec![]);
        assert_eq!(app.active_selection(0), range);
        assert_eq!(
            app.editor_surface.cursor().unwrap().primary.index.0,
            if reversed { range.start } else { range.end }
        );
        app.undo_active();
    });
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

#[test]
fn small_startup_files_and_restored_sessions_accept_the_first_keystroke() {
    for mode in [
        ViewMode::Split,
        ViewMode::Edit,
        ViewMode::Hybrid,
        ViewMode::Preview,
    ] {
        for restore in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = isolated_app(dir.path());
            app.state.view_mode = mode;
            let a = dir.path().join("第一篇.md");
            let b = dir.path().join("第二篇.md");
            fs::write(&a, "原稿").unwrap();
            fs::write(&b, "湖🙂心").unwrap();
            if restore {
                app.state.session_files = vec![a, b.clone()];
                app.state.active_session_file = Some(b);
                app.start_recovery(vec![]);
            } else {
                app.start_recovery(vec![a, b]);
            }
            let ctx = context();
            send(&mut app, &ctx, vec![]);
            send(&mut app, &ctx, vec![]);
            assert_eq!(app.session.active_index(), Some(1));
            if mode == ViewMode::Preview {
                send(&mut app, &ctx, vec![Event::Text("水".into())]);
                assert_eq!(app.session[1].content, "湖🙂心");
                continue;
            }
            select_one(&mut app, &ctx);
            assert_eq!(app.active_selection(1), 0..1, "{mode:?} restore {restore}");
            send(&mut app, &ctx, vec![Event::Text("水".into())]);
            assert_eq!(app.session[1].content, "水🙂心");
            assert_eq!(app.session[0].content, "原稿");
        }
    }
}

#[test]
fn opening_a_new_local_file_or_link_uses_its_own_bookmark_or_line_start() {
    for linked in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx) = setup(dir.path(), ViewMode::Split);
        fs::create_dir(dir.path().join("子目录")).unwrap();
        for at in [0, 1] {
            // Temp roots may themselves be aliases. Exercise the same path
            // resolution as a click before the loader checks the pinned target.
            let relative = format!("子目录/../小稿{at}.md");
            let path = dir.path().join(&relative);
            fs::write(&path, "山🙂雪").unwrap();
            let target = crate::document::canonical_document_path(&path).unwrap();
            if at > 0 {
                app.state.cursor_positions.insert(target.clone(), at);
            }
            if linked {
                app.open_local_preview_link(app.session.active_index().unwrap(), &relative);
            } else {
                app.open_paths([path]);
            }
            send(&mut app, &ctx, vec![]);
            let index = app.session.active_index().unwrap();
            assert_eq!(
                app.session[index].path.as_ref(),
                Some(&target),
                "{}",
                app.status
            );
            select_one(&mut app, &ctx);
            assert_eq!(app.active_selection(index), at..at + 1, "link {linked}");
            assert_eq!(app.session[index].content, "山🙂雪");
            assert!(!app.session[index].dirty);
        }
    }
}

#[test]
fn opening_special_first_blocks_keeps_their_rendered_form() {
    for (source, label) in [
        ("[TOC]\n\n# 河边", "• 河边"),
        ("- [x] 河边", "河边"),
        ("> 河边", "河边"),
        ("1. 河边", "河边"),
        ("## 河边", "河边"),
        ("```text\n河边\n```", "河边"),
        ("![封面](cover.png)\n\n# 河边", "河边"),
        ("---\ntitle: 手记\n---\n\n# 河边", "文档元数据"),
        ("| 名称 | 数量 |\n| --- | --- |\n| 白鹭 | 1 |", "数量"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("手记.md");
        fs::write(&file, source).unwrap();
        let mut app = isolated_app(dir.path());
        app.state.view_mode = ViewMode::Hybrid;
        app.start_recovery(vec![file]);
        let ctx = context();
        for _ in 0..2 {
            let frame = editor_frame_at_size(&mut app, &ctx, vec![], egui::vec2(820., 560.));
            let text = audit_painted_text(&frame);
            assert!(text.contains(label), "{label:?} missing in {text:?}");
        }
        assert_eq!(app.session[0].content, source);
        assert!(!app.session[0].dirty);
        send(&mut app, &ctx, vec![Event::Text("水".into())]);
        let expected = source.replace("河边", "水河边").replace("名称", "水名称");
        assert_eq!(app.session[0].content, expected);
        app.undo_active();
        assert_eq!(app.session[0].content, source);
        assert!(!app.session[0].dirty);
    }
}

#[test]
fn visiting_a_new_tab_starts_after_the_heading_marker_even_from_reading_mode() {
    for mode in [ViewMode::Preview, ViewMode::Hybrid] {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("一.md");
        let b = dir.path().join("二.md");
        fs::write(&a, "# 云").unwrap();
        fs::write(&b, "雨").unwrap();
        let mut app = isolated_app(dir.path());
        app.state.view_mode = mode;
        app.state.show_sidebar = true;
        app.start_recovery(vec![a, b]);
        let ctx = context();
        send(&mut app, &ctx, vec![]);
        click(&mut app, &ctx, "一.md");
        if mode == ViewMode::Preview {
            click(&mut app, &ctx, "写作");
        }
        send(&mut app, &ctx, vec![Event::Text("白".into())]);
        assert_eq!(app.session[0].content, "# 白云", "{mode:?}");
        assert_eq!(app.session[1].content, "雨");
    }
}
