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

fn center(r: egui::accesskit::Rect) -> egui::Pos2 {
    egui::pos2(((r.x0 + r.x1) * 0.5) as f32, ((r.y0 + r.y1) * 0.5) as f32)
}

fn click(
    app: &mut RuporaApp,
    ctx: &Context,
    size: Vec2,
    tree: &TreeUpdate,
    name: &str,
) -> TreeUpdate {
    let pos = center(bounds(tree, name, size));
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
fn scrolled_menu_keeps_keyboard_targets_without_exposing_clipped_buttons() {
    let dir = tempfile::tempdir().unwrap();
    for size in [Vec2::new(660., 430.), Vec2::new(410., 280.)] {
        let ctx = context();
        let mut app = with_panels(dir.path());
        app.state.key_bindings.new_document = "F9".into();
        ctx.set_zoom_factor(2.);
        draw(&mut app, &ctx, size);
        let tree = draw(&mut app, &ctx, size);
        let tree = click(&mut app, &ctx, size, &tree, "更多操作");
        let visible = |tree: &TreeUpdate, name: &str| {
            tree.nodes.iter().any(|(_, n)| {
                n.role() == Role::Button
                    && !n.is_hidden()
                    && n.label().is_some_and(|s| s.starts_with(name))
            })
        };
        assert!(visible(&tree, "新建文稿 "));
        let stale = target(&tree, "新建文稿 F9", Action::Click);
        assert!(!visible(&tree, "外观与导航"), "{size:?}");
        assert!(!visible(&tree, "帮助"));
        editor_frame_at_size(&mut app, &ctx, vec![pressed(Key::ArrowUp)], size);
        let tree = draw(&mut app, &ctx, size);
        assert!(visible(&tree, "帮助"));
        assert!(!visible(&tree, "新建文稿 "));
        assert!(
            tree.nodes.iter().any(
                |(id, n)| *id == tree.focus && n.label().is_some_and(|s| s.starts_with("帮助"))
            )
        );
        editor_frame_at_size(&mut app, &ctx, vec![stale], size);
        assert_eq!(app.session.documents().len(), 1);
        let tree = click(&mut app, &ctx, size, &tree, "外观与导航 ⏵");
        assert!(visible(&tree, "深色"));
        // At minimum height the submenu scrolls independently.
        assert_eq!(visible(&tree, "快捷键设置"), size.y > 280.);
        editor_frame_at_size(&mut app, &ctx, vec![pressed(Key::End)], size);
        let tree = draw(&mut app, &ctx, size);
        assert!(visible(&tree, "快捷键设置"));
        assert_eq!(tree.focus, node(&tree, "快捷键设置…"));
        click(&mut app, &ctx, size, &tree, "快捷键设置…");
        assert!(app.shortcut_draft.is_some());
    }
}

#[test]
fn scrolled_shortcut_settings_keep_actions_and_tab_focus_visible() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let mut app = with_panels(dir.path());
    ctx.set_zoom_factor(2.);
    let size = Vec2::new(410., 280.);
    draw(&mut app, &ctx, size);
    app.execute(AppCommand::ShortcutSettings);
    app.shortcut_draft.as_mut().unwrap().workspace_search = "F3".into();
    draw(&mut app, &ctx, size);
    let tree = draw(&mut app, &ctx, size);
    for label in ["新建快捷键", "恢复默认", "应用", "取消"] {
        bounds(&tree, label, size);
    }
    let first = "新建快捷键";
    let last = "编辑链接快捷键";
    let visible = |tree: &TreeUpdate, label: &str| {
        tree.nodes
            .iter()
            .any(|(_, n)| !n.is_hidden() && n.label() == Some(label))
    };
    assert!(!visible(&tree, last));
    let tree = click(&mut app, &ctx, size, &tree, first);
    assert_eq!(tree.focus, node(&tree, first));
    for _ in 1..22 {
        editor_frame_at_size(&mut app, &ctx, vec![pressed(Key::Tab)], size);
        let tree = draw(&mut app, &ctx, size);
        let focused = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
        assert!(!focused.1.is_hidden());
        bounds(&tree, focused.1.label().unwrap(), size);
    }
    let tree = draw(&mut app, &ctx, size);
    assert_eq!(tree.focus, node(&tree, last));
    assert!(visible(&tree, last));
    assert!(!visible(&tree, first));
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.label() == Some("应用") && n.is_disabled())
    );
}

#[test]
fn command_picker_exposes_only_visible_results_and_rejects_stale_clicks() {
    let dir = tempfile::tempdir().unwrap();
    for size in [Vec2::new(820., 560.), Vec2::new(410., 280.)] {
        let ctx = context();
        let mut app = with_panels(dir.path());
        app.state.show_outline = false;
        let original = app.session[0].snapshot_token();
        draw(&mut app, &ctx, size);
        app.open_command_palette();
        draw(&mut app, &ctx, size);
        let tree = draw(&mut app, &ctx, size);
        let stale = target(&tree, "新建文档", Action::Click);
        let check = |tree: &TreeUpdate, first: bool| {
            let mut rows: Vec<_> = tree
                .nodes
                .iter()
                .filter(|(_, n)| n.role() == Role::ListBoxOption)
                .collect();
            // Updates carry changed nodes in arbitrary order.
            rows.sort_by(|a, b| {
                a.1.bounds()
                    .unwrap()
                    .y0
                    .total_cmp(&b.1.bounds().unwrap().y0)
            });
            assert!(
                !rows.is_empty() && rows.len() < 16,
                "{size:?}: {} exposed",
                rows.len()
            );
            let list = tree
                .nodes
                .iter()
                .find(|(_, n)| n.role() == Role::ListBox && n.label() == Some("匹配命令"))
                .unwrap();
            let count = list.1.size_of_set().unwrap();
            assert!(count > rows.len());
            let heading = bounds(tree, "搜索命令", size);
            for (_, row) in &rows {
                let rect = row.bounds().unwrap();
                assert!(
                    rect.y0 > heading.y1 && rect.y1 < f64::from(size.y) - 22.,
                    "{rect:?} at {size:?}"
                );
                assert!(rect.x0 >= 0. && rect.x1 <= f64::from(size.x), "{rect:?}");
            }
            if first {
                assert_eq!(rows[0].1.label(), Some("新建文档"));
                assert_eq!(rows[0].1.position_in_set(), Some(1));
                assert!(rows.iter().all(|(_, n)| n.label() != Some("搜索工作区")));
            } else {
                let last = rows.last().unwrap();
                assert_eq!(last.1.label(), Some("格式：代码块"));
                assert_eq!(last.1.position_in_set(), Some(count));
                let field = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
                assert_eq!(field.1.active_descendant(), Some(last.0));
            }
        };
        check(&tree, true);
        editor_frame_at_size(&mut app, &ctx, vec![pressed(Key::ArrowUp)], size);
        check(&draw(&mut app, &ctx, size), false);
        editor_frame_at_size(&mut app, &ctx, vec![Event::Text("搜索工作区".into())], size);
        let filtered = draw(&mut app, &ctx, size);
        let result = filtered
            .nodes
            .iter()
            .find(|(_, n)| n.role() == Role::ListBoxOption && n.label() == Some("搜索工作区"))
            .unwrap();
        assert_eq!(result.1.position_in_set(), Some(1));
        editor_frame_at_size(&mut app, &ctx, vec![stale], size);
        let tree = draw(&mut app, &ctx, size);
        assert!(app.command_palette_open && !app.workspace_search.open);
        assert_eq!(app.session.documents().len(), 1);
        let pos = center(
            tree.nodes
                .iter()
                .find(|(id, _)| *id == result.0)
                .unwrap()
                .1
                .bounds()
                .unwrap(),
        );
        for down in [true, false] {
            editor_frame_at_size(&mut app, &ctx, mouse(pos, down), size);
        }
        draw(&mut app, &ctx, size);
        assert!(app.workspace_search.open);
        assert_eq!(app.session[0].snapshot_token(), original);
    }
}

#[test]
fn compact_find_keeps_results_visible_and_expandable_at_every_zoom() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = with_panels(dir.path());
    let ctx = context();
    app.find_query = "不存在的查找内容🙂".repeat(8);
    app.open_find(FindField::Query);
    for dark in [false, true] {
        apply_theme(&ctx, dark);
        app.state.dark = dark;
        for zoom in [1., 1.1, 1.2, 1.3, 1.4, 1.5, 1.7, 2.] {
            ctx.set_zoom_factor(zoom);
            let size = egui::vec2(820., 560.) / zoom;
            let tree = draw(&mut app, &ctx, size);
            let panel = PanelState::load(&ctx, egui::Id::new("find-and-replace"))
                .unwrap()
                .outer_rect;
            assert!(panel.height() <= 54., "find bar {panel:?} at {zoom}");
            for hidden in ["替换为", "全部替换", "收起替换"] {
                assert!(!tree.nodes.iter().any(|(_, n)| n.label() == Some(hidden)));
            }
            let mut seen = Vec::new();
            for label in [
                "查找内容",
                "匹配结果：无匹配",
                "上一个匹配项",
                "下一个匹配项",
                "区分大小写",
                "展开替换",
                "在工作区搜索",
                "关闭查找",
            ] {
                let r = bounds(&tree, label, size);
                for &(other, prev) in &seen {
                    assert!(
                        r.intersect(prev).area() <= 0.,
                        "{other} overlaps {label} at {zoom}"
                    );
                }
                seen.push((label, r));
            }
            assert!(ctx.memory(|m| m.has_focus(FindField::Query.id())));
        }
    }
}

#[test]
fn find_options_keep_their_place_and_report_their_state_to_accesskit() {
    use egui::accesskit::Toggled;
    let dir = tempfile::tempdir().unwrap();
    let mut app = with_panels(dir.path());
    app.session[0].content = "Cat cat CAT".to_owned();
    app.session[0].update_after_edit();
    let ctx = context();
    let size = egui::vec2(410., 280.);
    app.open_find(FindField::Query);
    let empty = draw(&mut app, &ctx, size);
    let buttons = |tree: &TreeUpdate, toggle: &str| {
        [
            "上一个匹配项",
            "下一个匹配项",
            "区分大小写",
            toggle,
            "在工作区搜索",
            "关闭查找",
        ]
        .map(|name| bounds(tree, name, size))
    };
    let initial = buttons(&empty, "展开替换");
    let control = |tree: &TreeUpdate, label: &str| {
        let n = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .unwrap();
        (n.1.is_expanded(), n.1.toggled())
    };
    assert_eq!(control(&empty, "展开替换").0, Some(false));
    assert_eq!(control(&empty, "区分大小写").1, Some(Toggled::False));
    editor_frame_at_size(&mut app, &ctx, vec![Event::Text("cat".into())], size);
    let matches = draw(&mut app, &ctx, size);
    node(&matches, "匹配结果：3 处");
    assert_eq!(buttons(&matches, "展开替换"), initial);
    let exact = click(&mut app, &ctx, size, &matches, "区分大小写");
    assert_eq!(control(&exact, "区分大小写").1, Some(Toggled::True));
    node(&exact, "匹配结果：1 处");
    let toggle = target(&exact, "展开替换", Action::Click);
    editor_frame_at_size(&mut app, &ctx, vec![toggle], size);
    let expanded = draw(&mut app, &ctx, size);
    assert_eq!(control(&expanded, "收起替换").0, Some(true));
    assert_eq!(buttons(&expanded, "收起替换"), initial);
    assert_eq!(expanded.focus, node(&expanded, "替换为"));
    node(&expanded, "匹配结果：1 处");
    let collapse = target(&expanded, "收起替换", Action::Click);
    editor_frame_at_size(&mut app, &ctx, vec![collapse], size);
    let closed = draw(&mut app, &ctx, size);
    assert_eq!(closed.focus, node(&closed, "查找内容"));
    assert_eq!(buttons(&closed, "展开替换"), initial);
    assert_eq!(app.session[0].content, "Cat cat CAT");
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
            "收起替换",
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

fn check_hovered_path(app: &mut RuporaApp, ctx: &Context, size: Vec2, rect: egui::accesskit::Rect) {
    let point = center(rect);
    editor_frame_at_size(app, ctx, vec![Event::PointerMoved(point)], size);
    for _ in 0..4 {
        draw(app, ctx, size);
    }
    let tips = ctx.memory(|m| {
        m.areas()
            .visible_layer_ids()
            .into_iter()
            .filter(|layer| layer.order == egui::Order::Tooltip)
            .filter_map(|layer| m.area_rect(layer.id))
            .collect::<Vec<_>>()
    });
    assert_eq!(tips.len(), 1, "{tips:?}");
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    let tip = tips[0];
    assert!(screen.expand(0.5).contains_rect(tip), "{screen:?} {tip:?}");
    assert!(
        f64::from(tip.bottom()) <= rect.y0 || f64::from(tip.top()) >= rect.y1,
        "{tip:?} {rect:?}"
    );
}

#[test]
fn quick_open_path_tooltip_stays_on_screen_and_clear_of_the_click_target() {
    let dir = tempfile::tempdir().unwrap();
    let common = "湖岸记录和候鸟栖息地调查·".repeat(4);
    let folder = dir.path().join(&common).join(&common).join("北岸");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("周报.md");
    fs::write(&path, "北岸").unwrap();
    let mut app = isolated_app(dir.path());
    assert!(app.open_paths_now([path]));
    let detail = app.session[0].path.as_ref().unwrap().display().to_string();
    app.new_document();
    app.state.show_sidebar = false;
    let ctx = context();
    ctx.set_zoom_factor(2.);
    ctx.global_style_mut(|s| s.interaction.tooltip_delay = 0.);
    let size = egui::vec2(410., 280.);
    app.open_quick_open();
    for _ in 0..6 {
        draw(&mut app, &ctx, size);
    }
    let tree = draw(&mut app, &ctx, size);
    let (_, row) = tree
        .nodes
        .iter()
        .find(|(_, n)| n.role() == Role::ListBoxOption && n.label() == Some("周报.md"))
        .unwrap();
    assert!(row.description().unwrap().ends_with(&detail));
    let rect = row.bounds().unwrap();
    check_hovered_path(&mut app, &ctx, size, rect);
    let point = center(rect);
    for down in [true, false] {
        editor_frame_at_size(&mut app, &ctx, mouse(point, down), size);
    }
    assert_eq!(app.session.active_index(), Some(0));
    assert!(app.quick_open.is_none());
}

#[test]
fn reopen_encoding_keeps_the_hovered_path_within_the_minimum_window() {
    let dir = tempfile::tempdir().unwrap();
    let common = "湖岸记录和候鸟栖息地调查·".repeat(4);
    let folder = dir.path().join(&common).join("北岸");
    fs::create_dir_all(&folder).unwrap();
    let title = format!("{common}周报.md");
    let path = folder.join(&title);
    fs::write(&path, "abc").unwrap();
    let mut app = isolated_app(dir.path());
    assert!(app.open_paths_now([path]));
    app.state.show_sidebar = false;
    let ctx = context();
    ctx.set_zoom_factor(2.);
    ctx.global_style_mut(|s| s.interaction.tooltip_delay = 0.);
    let size = egui::vec2(410., 280.);
    draw(&mut app, &ctx, size);
    app.execute(AppCommand::ReopenEncoding);
    super::panel_input::wait_for(&mut app, &ctx, "3 字节");
    for _ in 0..6 {
        draw(&mut app, &ctx, size);
    }
    let tree = draw(&mut app, &ctx, size);
    let (_, name) = tree
        .nodes
        .iter()
        .find(|(_, n)| n.role() == Role::Label && n.label().or(n.value()) == Some(title.as_str()))
        .expect("current filename on the encoding dialog");
    check_hovered_path(&mut app, &ctx, size, name.bounds().unwrap());
    let detail = app.session[0].path.as_ref().unwrap().display().to_string();
    assert_eq!(name.description(), Some(detail.as_str()));
    bounds(&tree, "取消", size);
    bounds(&tree, "重新打开", size);
}

#[test]
fn a_long_hover_path_does_not_cover_the_shelf_row_or_intercept_the_click() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let paths = ["南岸", "北岸"].map(|side| {
        let prefix = "湖岸记录·春季候鸟栖息地调查与周边环境变化·".repeat(3);
        let path = dir.path().join(format!("{prefix}{side}·跟踪笔记.md"));
        fs::write(&path, side).unwrap();
        path
    });
    assert!(app.open_paths_now(paths));
    app.select_document(1);
    let ctx = context();
    ctx.set_zoom_factor(2.);
    ctx.global_style_mut(|s| s.interaction.tooltip_delay = 0.);
    let size = egui::vec2(410., 280.);
    for index in [0, 1] {
        let tree = draw(&mut app, &ctx, size);
        let shelf = click(&mut app, &ctx, size, &tree, "文稿架");
        let title = app.session[index].title();
        let row = bounds(&shelf, &title, size);
        let point = center(row);
        // Move after the previous click's grace period, then let the tooltip settle.
        for _ in 0..8 {
            editor_frame_at_size(&mut app, &ctx, vec![], size);
        }
        editor_frame_at_size(&mut app, &ctx, vec![Event::PointerMoved(point)], size);
        for _ in 0..8 {
            editor_frame_at_size(&mut app, &ctx, vec![], size);
        }
        let out = editor_frame_at_size(&mut app, &ctx, vec![], size);
        let path = app.session[index]
            .path
            .as_ref()
            .unwrap()
            .display()
            .to_string();
        let tip = out
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == path => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .expect("hover should reveal the path");
        assert!(
            f64::from(tip.bottom()) <= row.y0 || f64::from(tip.top()) >= row.y1,
            "tooltip {tip:?} covers the row {row:?}"
        );
        click(&mut app, &ctx, size, &shelf, &title);
        assert_eq!(app.session.active_index(), Some(index));
        assert!(!egui::Popup::is_any_open(&ctx));
    }
}
