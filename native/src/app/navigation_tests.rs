//! App zoom changes egui points without changing the native window size.
use super::panel_input::{context, mouse, node, pressed, target};
use super::*;
use egui::{
    Event,
    accesskit::{Action, Role, TreeUpdate},
    containers::PanelState,
};

fn draw(app: &mut RuporaApp, ctx: &Context, size: Vec2) -> TreeUpdate {
    editor_frame_at_size(app, ctx, vec![], size);
    editor_frame_at_size(app, ctx, vec![], size)
        .platform_output
        .accesskit_update
        .unwrap()
}

fn bounds(tree: &TreeUpdate, name: &str, size: Vec2) -> egui::accesskit::Rect {
    let node = tree
        .nodes
        .iter()
        .find(|(_, n)| {
            n.label() == Some(name)
                && matches!(
                    n.role(),
                    Role::Button
                        | Role::CheckBox
                        | Role::TextInput
                        | Role::Status
                        | Role::ListBoxOption
                )
        })
        .unwrap_or_else(|| {
            panic!(
                "missing {name}: {:?}",
                tree.nodes
                    .iter()
                    .filter_map(|(_, n)| n.label())
                    .collect::<Vec<_>>()
            )
        });
    let rect = node.1.bounds().unwrap();
    assert!(
        rect.x0 >= -0.5
            && rect.y0 >= -0.5
            && rect.x1 <= f64::from(size.x) + 0.5
            && rect.y1 <= f64::from(size.y) + 0.5,
        "{name} {rect:?} at {size:?}"
    );
    rect
}

fn click(
    app: &mut RuporaApp,
    ctx: &Context,
    size: Vec2,
    tree: &TreeUpdate,
    name: &str,
) -> TreeUpdate {
    let r = bounds(tree, name, size);
    let pos = egui::pos2(((r.x0 + r.x1) * 0.5) as f32, ((r.y0 + r.y1) * 0.5) as f32);
    for down in [true, false] {
        editor_frame_at_size(app, ctx, mouse(pos, down), size);
    }
    draw(app, ctx, size)
}

fn with_panels(root: &Path) -> RuporaApp {
    let mut app = isolated_app(root);
    app.new_document();
    app.state.show_sidebar = true;
    app.state.show_outline = true;
    app.state.view_mode = ViewMode::Split;
    app.session[0].content = "# 河岸\n\n初春🙂\n\n## 记录\n\n复测".into();
    app.session[0].update_after_edit();
    app.queue_editor_selection(0..0);
    app
}

#[test]
fn zoomed_find_and_toolbar_fit_and_restore_the_pinned_widths() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = with_panels(dir.path());
    let ctx = context();
    app.find_query = "春风".into();
    app.open_find(FindField::Replacement);
    let wide = egui::vec2(1320., 860.);
    draw(&mut app, &ctx, wide);
    let panel = |name: &str| {
        PanelState::load(&ctx, egui::Id::new(name))
            .unwrap()
            .outer_rect
    };
    let pinned = (panel("documents"), panel("outline"));
    editor_frame_at_size(&mut app, &ctx, vec![Event::Text("草木".into())], wide);
    editor_frame_at_size(&mut app, &ctx, vec![pressed(Key::ArrowLeft)], wide);
    for zoom in [1., 1.1, 1.2, 1.3, 1.4, 1.5, 1.7, 2.] {
        ctx.set_zoom_factor(zoom);
        let size = egui::vec2(820., 560.) / zoom;
        let tree = draw(&mut app, &ctx, size);
        let mut seen = Vec::new();
        for name in [
            "文稿架",
            "文档大纲",
            "保存",
            "更多操作",
            "写作",
            "源码",
            "分栏",
            "阅读",
            "查找内容",
            "替换为",
            "上一个匹配项",
            "下一个匹配项",
            "区分大小写",
            "关闭查找",
            "替换",
            "全部替换",
            "匹配结果：无匹配",
        ] {
            let r = bounds(&tree, name, size);
            for &(label, other) in &seen {
                assert!(
                    r.intersect(other).area() <= 0.,
                    "{label} overlaps {name} at {zoom}"
                );
            }
            seen.push((name, r));
        }
        assert!(ctx.memory(|m| m.has_focus(FindField::Replacement.id())));
        assert!(app.state.show_sidebar && app.state.show_outline);
    }
    editor_frame_at_size(
        &mut app,
        &ctx,
        vec![Event::Text("与".into())],
        egui::vec2(410., 280.),
    );
    assert_eq!(app.replace_query, "草与木");
    ctx.set_zoom_factor(1.);
    draw(&mut app, &ctx, wide);
    assert_eq!((panel("documents"), panel("outline")), pinned);
}

#[test]
fn floating_navigation_is_actionable_and_keeps_the_find_field() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = with_panels(dir.path());
    app.state.show_sidebar = false;
    app.state.show_outline = false;
    let ctx = context();
    let size = egui::vec2(410., 280.);
    app.open_find(FindField::Query);
    let tree = draw(&mut app, &ctx, size);
    let shelf = click(&mut app, &ctx, size, &tree, "文稿架");
    assert!(egui::Popup::is_any_open(&ctx));
    bounds(&shelf, "新建文稿", size);
    let tree = click(&mut app, &ctx, size, &shelf, "文稿架");
    assert!(!egui::Popup::is_any_open(&ctx));
    assert!(ctx.memory(|m| m.has_focus(FindField::Query.id())));
    let outline = click(&mut app, &ctx, size, &tree, "文档大纲");
    bounds(&outline, "河岸", size);
    click(&mut app, &ctx, size, &outline, "记录");
    assert!(!egui::Popup::is_any_open(&ctx));
    assert_eq!(app.active_selection(0), 11..11);
    assert!(!app.state.show_sidebar && !app.state.show_outline);
}

#[test]
fn wide_shelf_leaves_room_for_find_and_remembers_the_drag() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = with_panels(dir.path());
    app.state.view_mode = ViewMode::Edit;
    app.state.show_outline = false;
    let ctx = context();
    let wide = egui::vec2(1320., 860.);
    draw(&mut app, &ctx, wide);
    let shelf = || {
        PanelState::load(&ctx, egui::Id::new("documents"))
            .unwrap()
            .outer_rect
    };
    let start = shelf().right_center();
    let end = start + egui::vec2(48., 0.);
    editor_frame_at_size(&mut app, &ctx, mouse(start, true), wide);
    editor_frame_at_size(&mut app, &ctx, mouse(end, false), wide);
    draw(&mut app, &ctx, wide);
    assert_eq!(shelf().right(), end.x);
    app.find_query = "河岸入春".repeat(40);
    app.open_find(FindField::Query);
    for width in [740., 650., 620., 610., 410., 620.] {
        let size = egui::vec2(width, 360.);
        let tree = draw(&mut app, &ctx, size);
        bounds(&tree, "关闭查找", size);
        bounds(&tree, "匹配结果：无匹配", size);
        if width >= 620. {
            assert!(shelf().right() <= width - find::BAR_MIN);
        }
    }
    draw(&mut app, &ctx, wide);
    assert_eq!(shelf().right(), end.x);
}

#[test]
fn floating_shelf_scrolls_to_the_active_tab_and_can_switch_documents() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = with_panels(dir.path());
    for _ in 1..12 {
        app.new_document();
    }
    let ctx = context();
    app.state.dark = true;
    apply_theme(&ctx, true);
    let size = egui::vec2(410., 280.);
    let tree = draw(&mut app, &ctx, size);
    bounds(&tree, "所有文稿", size);
    let shelf = click(&mut app, &ctx, size, &tree, "文稿架");
    let name = app.session[10].title();
    let tree = click(&mut app, &ctx, size, &shelf, &name);
    assert_eq!(app.session.active_index(), Some(10));
    assert!(!egui::Popup::is_any_open(&ctx));
    let shelf = click(&mut app, &ctx, size, &tree, "文稿架");
    click(&mut app, &ctx, size, &shelf, "切换浅色主题");
    assert!(!app.state.dark && !egui::Popup::is_any_open(&ctx));
    app.open_find(FindField::Query);
    let tree = draw(&mut app, &ctx, size);
    click(&mut app, &ctx, size, &tree, "文稿架");
    editor_frame_at_size(&mut app, &ctx, vec![pressed(Key::Escape)], size);
    editor_frame_at_size(&mut app, &ctx, vec![Event::Text("江".into())], size);
    assert!(app.find_open && !egui::Popup::is_any_open(&ctx));
    assert_eq!(app.find_query, "江");
    assert!(app.session[10].content.is_empty());
}

#[test]
fn floating_outline_jumps_to_an_offscreen_heading_from_the_keyboard() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = with_panels(dir.path());
    let prefix = "# 春天\n\n".repeat(48);
    let offset = prefix.chars().count();
    app.session[0].content = format!("{prefix}## 秋天");
    app.session[0].update_after_edit();
    let ctx = context();
    let size = egui::vec2(410., 280.);
    let tree = draw(&mut app, &ctx, size);
    let outline = click(&mut app, &ctx, size, &tree, "文档大纲");
    editor_frame_at_size(
        &mut app,
        &ctx,
        vec![target(&outline, "春天", Action::Focus)],
        size,
    );
    editor_frame_at_size(&mut app, &ctx, vec![pressed(Key::End)], size);
    let scrolled = draw(&mut app, &ctx, size);
    bounds(&scrolled, "秋天", size);
    assert_eq!(scrolled.focus, node(&scrolled, "秋天"));
    assert_eq!(app.active_selection(0), 0..0);
    editor_frame_at_size(&mut app, &ctx, vec![pressed(Key::Enter)], size);
    let tree = draw(&mut app, &ctx, size);
    assert!(!egui::Popup::is_any_open(&ctx));
    assert_eq!(app.active_selection(0), offset..offset);
    let reopened = click(&mut app, &ctx, size, &tree, "文档大纲");
    bounds(&reopened, "秋天", size);

    // The pinned outline owns a separate scroll area.
    let wide = egui::vec2(820., 560.);
    let pinned = draw(&mut app, &ctx, wide);
    bounds(&pinned, "秋天", wide);
}

#[test]
fn compact_appearance_menu_opens_the_panel_and_resizing_restores_find() {
    for (down, label) in [(1, "河岸"), (2, "新建文稿")] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = with_panels(dir.path());
        app.state.show_sidebar = false;
        let ctx = context();
        let size = egui::vec2(410., 280.);
        app.open_find(FindField::Query);
        draw(&mut app, &ctx, size);
        editor_frame_at_size(&mut app, &ctx, vec![Event::Text("照应".into())], size);
        editor_frame_at_size(&mut app, &ctx, vec![pressed(Key::ArrowLeft)], size);
        let tree = draw(&mut app, &ctx, size);
        click(&mut app, &ctx, size, &tree, "更多操作");
        for key in [Key::End, Key::ArrowUp, Key::ArrowUp, Key::ArrowRight]
            .into_iter()
            .chain(std::iter::repeat_n(Key::ArrowDown, down))
            .chain([Key::Enter])
        {
            let mut event = pressed(key);
            editor_frame_at_size(&mut app, &ctx, vec![event.clone()], size);
            if let Event::Key { pressed, .. } = &mut event {
                *pressed = false;
            }
            editor_frame_at_size(&mut app, &ctx, vec![event], size);
        }
        let tree = draw(&mut app, &ctx, size);
        bounds(&tree, label, size);
        assert!(egui::Popup::is_any_open(&ctx));
        let wide = egui::vec2(820., 560.);
        draw(&mut app, &ctx, wide);
        assert!(!egui::Popup::is_any_open(&ctx));
        assert!(app.state.show_outline && !app.state.show_sidebar);
        editor_frame_at_size(&mut app, &ctx, vec![Event::Text("相".into())], wide);
        assert_eq!(app.find_query, "照相应");
    }
}
