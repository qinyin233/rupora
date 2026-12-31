//! Composition in the shell must never publish candidate text to a document.
use super::panel_input::*;
use super::*;
use egui::{
    Event, ImeEvent,
    accesskit::{Action, TreeUpdate},
};

fn preedit(s: &str) -> Event {
    Event::Ime(ImeEvent::Preedit {
        text: s.into(),
        active_range_chars: Some(0..s.chars().count()),
    })
}

fn commit(s: &str) -> Event {
    Event::Ime(ImeEvent::Commit(s.into()))
}

fn click(app: &mut RuporaApp, ctx: &Context, label: &str) {
    let tree = send(app, ctx, vec![]);
    let bounds = tree
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some(label))
        .unwrap()
        .1
        .bounds()
        .unwrap();
    let pos = egui::pos2(
        (bounds.x0 + bounds.x1) as f32 / 2.,
        (bounds.y0 + bounds.y1) as f32 / 2.,
    );
    // A real pointer gesture spans frames. Focus can disappear on press,
    // before the button runs its command on release.
    send(app, ctx, vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        send(
            app,
            ctx,
            vec![Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        send(app, ctx, vec![]);
    }
}

fn find(app: &mut RuporaApp, ctx: &Context, field: FindField) -> TreeUpdate {
    app.new_document();
    app.state.view_mode = ViewMode::Split;
    app.insert_text("中文🙂中文", EditKind::Other);
    app.queue_editor_selection(0..1);
    send(app, ctx, vec![]);
    app.find_query = "中".into();
    app.replace_query = "原🙂".into();
    app.open_find(field);
    send(app, ctx, vec![]);
    send(app, ctx, vec![])
}

fn selected(ctx: &Context, id: egui::Id) -> std::ops::Range<usize> {
    cursor_range_to_char_range(
        TextEdit::load_state(ctx, id)
            .unwrap()
            .cursor
            .char_range()
            .unwrap(),
    )
}

#[test]
fn expanding_and_collapsing_replace_preserves_drafts_and_the_query_caret() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let mut app = isolated_app(dir.path());
    find(&mut app, &ctx, FindField::Query);
    send(&mut app, &ctx, vec![Event::Text("春风".into())]);
    send(&mut app, &ctx, vec![pressed(Key::ArrowLeft)]);
    click(&mut app, &ctx, "展开替换");
    assert!(ctx.memory(|m| m.has_focus(FindField::Replacement.id())));
    send(&mut app, &ctx, vec![Event::Text("草木".into())]);
    send(&mut app, &ctx, vec![preedit("xin")]);
    click(&mut app, &ctx, "收起替换");
    assert!(ctx.memory(|m| m.has_focus(FindField::Query.id())));
    send(&mut app, &ctx, vec![Event::Text("与".into())]);
    assert_eq!(app.find_query, "春与风");
    assert_eq!(app.replace_query, "草木");
    send(&mut app, &ctx, vec![pressed(Key::Escape)]);
    send(&mut app, &ctx, vec![command_key(Key::F)]);
    let tree = send(&mut app, &ctx, vec![]);
    node(&tree, "展开替换");
    assert!(!tree.nodes.iter().any(|(_, n)| n.label() == Some("替换为")));
    send(&mut app, &ctx, vec![command_key(Key::H)]);
    assert_eq!(selected(&ctx, FindField::Replacement.id()), 0..2);
    assert_eq!(app.replace_query, "草木");
    assert_eq!(app.session[0].content, "中文🙂中文");
}

#[test]
fn find_controls_return_to_the_replacement_selection_without_applying_it() {
    for label in ["区分大小写", "下一个匹配项", "上一个匹配项"] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let mut app = isolated_app(dir.path());
        find(&mut app, &ctx, FindField::Replacement);
        let mut select_last = pressed(Key::ArrowLeft);
        if let Event::Key { modifiers, .. } = &mut select_last {
            modifiers.shift = true;
        }
        let tree = send(
            &mut app,
            &ctx,
            vec![Event::Text("草🙂".into()), select_last],
        );
        assert_eq!(selected(&ctx, FindField::Replacement.id()), 1..2);
        match label {
            "区分大小写" => click(&mut app, &ctx, label),
            "下一个匹配项" => {
                send(&mut app, &ctx, vec![target(&tree, label, Action::Click)]);
            }
            _ => {
                send(&mut app, &ctx, vec![target(&tree, label, Action::Focus)]);
                let focused = send(&mut app, &ctx, vec![]);
                assert_eq!(focused.focus, node(&focused, label));
                send(&mut app, &ctx, vec![pressed(Key::Enter)]);
            }
        }
        let tree = send(&mut app, &ctx, vec![Event::Text("木".into())]);
        assert_eq!(app.find_query, "中", "{label}");
        assert_eq!(app.replace_query, "草木", "{label}");
        assert_eq!(tree.focus, node(&tree, "替换为"));
        assert_eq!(app.session[0].content, "中文🙂中文");
        if label == "区分大小写" {
            assert!(app.find_match_case);
        } else {
            assert_eq!(app.active_selection(0), 3..4);
        }

        send(&mut app, &ctx, vec![command_key(Key::F)]);
        click(&mut app, &ctx, label);
        send(&mut app, &ctx, vec![Event::Text("新".into())]);
        assert_eq!(app.find_query, "新");
        assert_eq!(app.replace_query, "草木");
    }
}

#[test]
fn replace_shortcut_with_no_query_shows_both_fields_and_types_into_find() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let mut app = isolated_app(dir.path());
    app.new_document();
    send(&mut app, &ctx, vec![]);
    send(
        &mut app,
        &ctx,
        vec![command_key(Key::H), Event::Text("猫".into())],
    );
    let tree = send(&mut app, &ctx, vec![]);
    assert_eq!(tree.focus, node(&tree, "查找内容"));
    node(&tree, "替换为");
    node(&tree, "收起替换");
    assert_eq!(app.find_query, "猫");
    assert!(app.replace_query.is_empty());
    assert!(app.session[0].content.is_empty());
}

#[test]
fn query_cancel_preserves_original_highlights_selection_and_undo_history() {
    for cancel in [preedit(""), commit(""), pressed(Key::Escape)] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        let ctx = context();
        find(&mut app, &ctx, FindField::Query);
        let tree = send(&mut app, &ctx, vec![preedit("x")]);
        assert_eq!(tree.focus, node(&tree, "查找内容"));
        assert_eq!(app.find_query, "中");
        send(&mut app, &ctx, vec![preedit("xin")]);
        send(&mut app, &ctx, vec![]);
        send(&mut app, &ctx, vec![cancel]);
        assert!(app.find_open);
        assert_eq!(app.find_query, "中");
        assert_eq!(selected(&ctx, FindField::Query.id()), 0..1);
        send(&mut app, &ctx, vec![Event::Text("雨".into())]);
        assert_eq!(app.find_query, "雨");
        send(&mut app, &ctx, vec![command_key(Key::Z)]);
        assert_eq!(app.find_query, "中");
        assert_eq!(app.session[0].content, "中文🙂中文");
    }
}

#[test]
fn pointer_replace_during_composition_cannot_replace_or_erase_text() {
    for label in ["替换", "全部替换"] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        let ctx = context();
        find(&mut app, &ctx, FindField::Replacement);
        let token = app.session[0].snapshot_token();
        send(&mut app, &ctx, vec![preedit("xin")]);
        click(&mut app, &ctx, label);
        assert_eq!(app.session[0].content, "中文🙂中文");
        assert_eq!(app.session[0].snapshot_token(), token);
        assert_eq!(app.replace_query, "原🙂");
        click(&mut app, &ctx, label);
        assert_eq!(
            app.session[0].content,
            if label == "替换" {
                "原🙂文🙂中文"
            } else {
                "原🙂文🙂原🙂文"
            }
        );
    }
}

#[test]
fn switching_find_fields_never_keeps_unconfirmed_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let ctx = context();
    find(&mut app, &ctx, FindField::Replacement);
    send(&mut app, &ctx, vec![preedit("xin")]);
    click(&mut app, &ctx, "查找内容");
    assert_eq!(app.replace_query, "原🙂");
    assert!(ctx.memory(|m| m.has_focus(FindField::Query.id())));
    click(&mut app, &ctx, "全部替换");
    assert_eq!(app.session[0].content, "原🙂文🙂原🙂文");
    app.undo_active();
    assert_eq!(app.session[0].content, "中文🙂中文");
}

#[test]
fn confirmed_replacement_keeps_only_the_candidate_in_field_history() {
    for separate in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        let ctx = context();
        find(&mut app, &ctx, FindField::Replacement);
        send(&mut app, &ctx, vec![preedit("x")]);
        send(&mut app, &ctx, vec![preedit("xin")]);
        let mut events = vec![preedit("")];
        if separate {
            send(&mut app, &ctx, std::mem::take(&mut events));
        }
        events.extend([commit("新"), pressed(Key::Enter)]);
        send(&mut app, &ctx, events);
        assert_eq!(app.session[0].content, "中文🙂中文");
        assert_eq!(app.replace_query, "新");
        send(&mut app, &ctx, vec![command_key(Key::Z)]);
        assert_eq!(app.replace_query, "原🙂");
        assert_eq!(app.session[0].content, "中文🙂中文");
    }
}

const LINK: &str = "A[**中文**](原.md)🙂B";
fn link(app: &mut RuporaApp, ctx: &Context) {
    app.new_document();
    app.state.view_mode = ViewMode::Split;
    app.insert_text(LINK, EditKind::Other);
    app.queue_editor_selection(4..6);
    send(app, ctx, vec![]);
    send(app, ctx, vec![command_key(Key::K)]);
    let tree = send(app, ctx, vec![]);
    assert_eq!(tree.focus, node(&tree, "链接地址"));
}

#[test]
fn link_mouse_apply_while_composing_never_submits_the_address() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let ctx = context();
    link(&mut app, &ctx);
    send(&mut app, &ctx, vec![preedit("xin")]);
    click(&mut app, &ctx, "应用");
    assert_eq!(app.session[0].content, LINK);
    assert_eq!(app.link_editor.as_ref().unwrap().draft.destination, "原.md");
    click(&mut app, &ctx, "应用");
    assert!(app.link_editor.is_none());
    assert_eq!(app.session[0].content, LINK);
}

#[test]
fn link_cancel_reselects_address_and_commit_applies_only_after_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let ctx = context();
    link(&mut app, &ctx);
    send(&mut app, &ctx, vec![preedit("z")]);
    send(&mut app, &ctx, vec![commit("")]);
    assert_eq!(app.link_editor.as_ref().unwrap().draft.destination, "原.md");
    assert_eq!(selected(&ctx, links::Field::Address.id()), 0..4);
    send(
        &mut app,
        &ctx,
        vec![preedit("xin"), commit("新.md"), pressed(Key::Enter)],
    );
    assert_eq!(app.session[0].content, LINK);
    assert_eq!(app.link_editor.as_ref().unwrap().draft.destination, "新.md");
    click(&mut app, &ctx, "应用");
    assert_eq!(app.session[0].content, "A[**中文**](新.md)🙂B");
    app.undo_active();
    assert_eq!(app.session[0].content, LINK);
}

#[test]
fn link_field_switch_and_accessible_activation_keep_the_committed_draft() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let ctx = context();
    link(&mut app, &ctx);
    send(&mut app, &ctx, vec![preedit("z")]);
    click(&mut app, &ctx, "链接说明");
    assert_eq!(app.link_editor.as_ref().unwrap().draft.destination, "原.md");
    let tree = send(&mut app, &ctx, vec![preedit("y")]);
    assert_eq!(tree.focus, node(&tree, "链接说明"));
    send(&mut app, &ctx, vec![target(&tree, "应用", Action::Click)]);
    assert_eq!(app.session[0].content, LINK);
    assert!(app.link_editor.as_ref().unwrap().draft.title.is_empty());
}

#[test]
fn an_unconfirmed_cell_cannot_be_applied_to_the_document() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let ctx = context();
    let source = "| 名称 | 值 |\n| --- | ---: |\n| 旧 | 42 |";
    app.new_document();
    app.insert_text(source, EditKind::Other);
    let cell = source[..source.find('旧').unwrap()].chars().count();
    app.queue_editor_selection(cell..cell);
    send(&mut app, &ctx, vec![]);
    app.open_table_editor();
    for _ in 0..4 {
        send(&mut app, &ctx, vec![]);
    }
    let tree = send(&mut app, &ctx, vec![command_key(Key::A)]);
    assert_eq!(tree.focus, node(&tree, "第 1 行，第 1 列"));
    send(&mut app, &ctx, vec![preedit("xin")]);
    click(&mut app, &ctx, "应用到正文");
    assert_eq!(app.session[0].content, source);
    assert_eq!(app.table_editor.as_ref().unwrap().table.rows[0][0], "旧");
    click(&mut app, &ctx, "应用到正文");
    assert!(app.table_editor.is_none());
    assert_eq!(app.session[0].content, source);
}

#[test]
fn switching_windows_cancels_the_preview_and_rejects_late_input() {
    for explicit in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        let ctx = context();
        find(&mut app, &ctx, FindField::Replacement);
        send(&mut app, &ctx, vec![preedit("zhi")]);
        let blur = if explicit {
            vec![Event::WindowFocused(false)]
        } else {
            vec![]
        };
        for events in [blur, vec![preedit("late")], vec![commit("迟")]] {
            shortcut_raw_frame(
                &mut app,
                &ctx,
                egui::RawInput {
                    focused: false,
                    events,
                    ..Default::default()
                },
                true,
            );
            assert_eq!(app.replace_query, "原🙂");
        }
        send(
            &mut app,
            &ctx,
            vec![
                Event::WindowFocused(true),
                commit(""),
                Event::Text("新".into()),
            ],
        );
        assert_eq!(app.replace_query, "新");
        assert_eq!(app.session[0].content, "中文🙂中文");
    }
}

#[test]
fn undo_during_preedit_cancels_only_the_preview() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let ctx = context();
    find(&mut app, &ctx, FindField::Replacement);
    send(&mut app, &ctx, vec![preedit("xin")]);
    send(&mut app, &ctx, vec![command_key(Key::Z)]);
    assert_eq!(app.replace_query, "原🙂");
    assert_eq!(selected(&ctx, FindField::Replacement.id()), 0..2);
    click(&mut app, &ctx, "全部替换");
    assert_eq!(app.session[0].content, "原🙂文🙂原🙂文");
}

#[test]
fn a_standalone_enter_cannot_confirm_a_live_composition() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let ctx = context();
    link(&mut app, &ctx);
    send(&mut app, &ctx, vec![preedit("xin")]);
    send(&mut app, &ctx, vec![pressed(Key::Enter)]);
    assert_eq!(app.session[0].content, LINK);
    assert_eq!(app.link_editor.as_ref().unwrap().draft.destination, "原.md");
    send(&mut app, &ctx, vec![commit("新")]);
    click(&mut app, &ctx, "应用");
    assert_eq!(app.session[0].content, "A[**中文**](新)🙂B");
}

#[test]
fn search_and_navigation_wait_for_committed_queries() {
    for action in [
        AppCommand::Palette,
        AppCommand::QuickOpen,
        AppCommand::WorkspaceSearch,
        AppCommand::GoToLine,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = isolated_app(dir.path());
        let ctx = context();
        app.new_document();
        app.insert_text("第一行\n第二行", EditKind::Other);
        app.queue_editor_selection(0..0);
        send(&mut app, &ctx, vec![]);
        app.execute(action);
        send(&mut app, &ctx, vec![]);
        send(&mut app, &ctx, vec![Event::Text("1".into())]);
        assert_eq!(app.command_query, "1");
        send(&mut app, &ctx, vec![command_key(Key::A)]);
        send(&mut app, &ctx, vec![preedit("xin")]);
        assert_eq!(app.command_query, "1");
        send(&mut app, &ctx, vec![pressed(Key::Escape)]);
        assert!(app.command_palette_open);
        assert_eq!(app.command_query, "1");
        send(&mut app, &ctx, vec![preedit("er"), commit("2")]);
        assert_eq!(app.command_query, "2");
        assert_eq!(app.session[0].content, "第一行\n第二行");
    }
}

#[test]
fn shortcuts_never_save_unconfirmed_text() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let ctx = context();
    app.new_document();
    app.execute(AppCommand::ShortcutSettings);
    for _ in 0..3 {
        send(&mut app, &ctx, vec![]);
    }
    let original = app.state.key_bindings.new_document.clone();
    click(&mut app, &ctx, "新建快捷键");
    let tree = send(&mut app, &ctx, vec![command_key(Key::A)]);
    assert_eq!(tree.focus, node(&tree, "新建快捷键"));
    send(&mut app, &ctx, vec![preedit("x")]);
    send(&mut app, &ctx, vec![preedit("")]);
    assert_eq!(app.shortcut_draft.as_ref().unwrap().new_document, original);
    assert_eq!(app.state.key_bindings.new_document, original);
}
