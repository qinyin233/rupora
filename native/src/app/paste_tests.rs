use super::*;
use crate::clipboard_image::Target;
use egui::Event;
use pasting::{Paste, hold_next_image};

const SOURCE: &str = "青山和白鹭。";
const LINK: &str = "![image-42](assets/image-42.png)";

fn setup(root: &Path, mode: ViewMode) -> (RuporaApp, Context) {
    let mut app = isolated_app(root);
    let path = root.join("旅途.md");
    fs::write(&path, SOURCE).unwrap();
    app.state.show_sidebar = false;
    app.state.show_outline = false;
    app.state.view_mode = mode;
    assert!(app.open_paths_now([path]));
    app.queue_editor_selection(2..2);
    let ctx = Context::default();
    ctx.enable_accesskit();
    install_fonts(&ctx);
    egui_extras::install_image_loaders(&ctx);
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    (app, ctx)
}

fn pixels(width: usize) -> arboard::ImageData<'static> {
    arboard::ImageData {
        width,
        height: 1,
        bytes: [37u8, 110, 114, 172].repeat(width).into(),
    }
}

fn start(app: &mut RuporaApp, root: &Path) -> std::sync::mpsc::Sender<()> {
    let gate = hold_next_image();
    app.start_image(pixels(3), Target::Assets(root.into(), 42));
    assert!(app.paste.writing());
    gate
}

fn settle(app: &RuporaApp) {
    let now = Instant::now();
    let Paste::Writing { worker, .. } = &app.paste else {
        panic!()
    };
    while !worker.is_finished() {
        assert!(now.elapsed() < Duration::from_secs(15));
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn complete(app: &mut RuporaApp, ctx: &Context, gate: std::sync::mpsc::Sender<()>) {
    gate.send(()).unwrap();
    settle(app);
    shortcut_editor_frame(app, ctx, vec![]);
    assert!(!app.paste.writing());
}

#[test]
fn automatic_paste_is_one_undoable_link_in_the_original_selection() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        let root = tempfile::tempdir().unwrap();
        let (mut app, ctx) = setup(root.path(), mode);
        app.queue_editor_selection(3..5);
        let gate = start(&mut app, root.path());
        let version = app.session[0].snapshot_token();
        app.start_image(pixels(2), Target::Assets(root.path().into(), 43));
        assert_eq!(app.session[0].snapshot_token(), version);
        complete(&mut app, &ctx, gate);
        let expected = format!("青山和{LINK}。");
        assert_eq!(app.session[0].content, expected, "{mode:?}");
        assert!(app.session[0].dirty);
        let path = root.path().join("assets/image-42.png");
        assert_eq!(
            image::open(&path).unwrap().to_rgba8().as_raw().as_slice(),
            pixels(3).bytes.as_ref()
        );
        assert!(!root.path().join("assets/image-43.png").exists());
        app.undo_active();
        assert_eq!(app.session[0].content, SOURCE);
        assert!(!app.session[0].dirty);
        assert_eq!(app.active_selection(0), 3..5);
        assert!(path.exists());
        app.redo_active();
        assert_eq!(app.session[0].content, expected);
    }
}

#[test]
fn pending_paste_does_not_steal_another_tab_or_follow_the_old_index() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, ctx) = setup(root.path(), ViewMode::Edit);
    let gate = start(&mut app, root.path());
    app.new_document();
    app.insert_text("另一篇", EditKind::Other);
    complete(&mut app, &ctx, gate);
    assert!(app.paste.needs_choice());
    app.place_image();
    assert_eq!(app.session.active_index(), Some(1));
    assert_eq!(app.session[1].content, "另一篇");
    assert_eq!(app.session[0].content, SOURCE);
    assert!(!root.path().join("assets/image-42.png").exists());
    click_narrow(&mut app, &ctx, "返回原稿");
    assert_eq!(app.session.active_index(), Some(0));
    assert_eq!(app.session[0].content, SOURCE);
    app.queue_editor_selection(0..2);
    click_narrow(&mut app, &ctx, "替换选区");
    assert_eq!(app.session[0].content, format!("{LINK}和白鹭。"));
    assert_eq!(app.session[1].content, "另一篇");
    app.undo_active();
    assert_eq!(app.session[0].content, SOURCE);
}

#[test]
fn typing_undo_and_moved_carets_each_require_a_fresh_insertion_choice() {
    for action in ["move", "undo", "type"] {
        let root = tempfile::tempdir().unwrap();
        let (mut app, ctx) = setup(root.path(), ViewMode::Edit);
        let gate = start(&mut app, root.path());
        match action {
            "move" => app.queue_editor_selection(1..1),
            "undo" => {
                app.insert_text("新", EditKind::Typing);
                app.undo_active();
            }
            _ => app.insert_text("新", EditKind::Typing),
        }
        let before = app.session[0].content.clone();
        complete(&mut app, &ctx, gate);
        assert!(app.paste.needs_choice(), "{action}");
        assert_eq!(app.session[0].content, before);
        click_narrow(&mut app, &ctx, "插入此处");
        let mut expected = before.clone();
        let index = match action {
            "move" => 1,
            "undo" => 2,
            _ => 3,
        };
        expected.insert_str(char_to_byte(&before, index), LINK);
        assert_eq!(app.session[0].content, expected, "{action}");
        app.undo_active();
        assert_eq!(app.session[0].content, before);
    }
}

#[test]
fn same_frame_ime_commit_and_concurrent_save_never_overwrite_typing() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        let root = tempfile::tempdir().unwrap();
        let (mut app, ctx) = setup(root.path(), mode);
        let gate = start(&mut app, root.path());
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![Event::Text("雨".into()), command_key(Key::S)],
        );
        drain_ordered_input(&mut app, &ctx);
        gate.send(()).unwrap();
        settle(&app);
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![
                Event::Ime(egui::ImeEvent::Preedit {
                    text: "lu".into(),
                    active_range_chars: None,
                }),
                Event::Ime(egui::ImeEvent::Commit("露".into())),
            ],
        );
        drain_ordered_input(&mut app, &ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        app.finish_saves();
        assert!(app.paste.needs_choice(), "{mode:?}");
        assert_eq!(app.session[0].content, "青山雨露和白鹭。", "{mode:?}");
        assert_eq!(
            fs::read_to_string(root.path().join("旅途.md")).unwrap(),
            "青山雨和白鹭。"
        );
        click_narrow(&mut app, &ctx, "插入此处");
        assert_eq!(app.session[0].content, format!("青山雨露{LINK}和白鹭。"));
        app.undo_active();
        assert_eq!(app.session[0].content, "青山雨露和白鹭。");
    }
}

#[test]
fn cancelling_during_encoding_or_at_the_choice_leaves_no_file_or_history() {
    for early in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let (mut app, ctx) = setup(root.path(), ViewMode::Edit);
        let gate = start(&mut app, root.path());
        let token = app.session[0].snapshot_token();
        let id = app.session[0].id();
        app.close_document(0);
        assert_eq!(app.session.active_id(), Some(id));
        assert!(app.defer_exit_for_writes());
        if early {
            click_narrow(&mut app, &ctx, "继续编辑");
            assert!(!app.waiting_to_exit);
            if let Paste::Writing { started, .. } = &mut app.paste {
                *started -= Duration::from_secs(1);
            }
            click_narrow(&mut app, &ctx, "取消粘贴");
        } else {
            app.queue_editor_selection(0..0);
        }
        complete(&mut app, &ctx, gate);
        if !early {
            assert!(!app.waiting_to_exit && app.paste.needs_choice());
            assert!(app.defer_exit_for_writes());
            assert!(!app.waiting_to_exit);
            click_narrow(&mut app, &ctx, "取消粘贴");
        }
        assert!(matches!(app.paste, Paste::Idle));
        assert_eq!(app.session[0].snapshot_token(), token);
        assert!(!app.session[0].can_undo());
        assert_eq!(fs::read_dir(root.path().join("assets")).unwrap().count(), 0);
        app.close_document(0);
        assert!(app.session.get(id).is_none());
    }
}

#[test]
fn finishing_between_press_and_release_never_turns_cancel_into_insert() {
    use panel_input::{node, send};
    let root = tempfile::tempdir().unwrap();
    let (mut app, ctx) = setup(root.path(), ViewMode::Edit);
    app.queue_editor_selection(3..5);
    let gate = start(&mut app, root.path());
    if let Paste::Writing { started, .. } = &mut app.paste {
        *started -= Duration::from_secs(1);
    }
    send(&mut app, &ctx, vec![]);
    let tree = send(&mut app, &ctx, vec![]);
    let id = node(&tree, "取消粘贴");
    let bounds = tree
        .nodes
        .iter()
        .find(|(k, _)| *k == id)
        .unwrap()
        .1
        .bounds()
        .unwrap();
    let pos = egui::pos2(
        ((bounds.x0 + bounds.x1) * 0.5) as f32,
        ((bounds.y0 + bounds.y1) * 0.5) as f32,
    );
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    send(&mut app, &ctx, vec![Event::PointerMoved(pos), button(true)]);
    gate.send(()).unwrap();
    settle(&app);
    send(&mut app, &ctx, vec![button(false)]);
    send(&mut app, &ctx, vec![]);
    assert_eq!(app.session[0].content, SOURCE);
    assert_eq!(app.active_selection(0), 3..5);
    assert!(matches!(app.paste, Paste::Idle));
    assert_eq!(root.path().join("assets").read_dir().unwrap().count(), 0);
}

#[test]
fn a_failed_worker_reports_the_error_and_preserves_document_and_selection() {
    let root = tempfile::tempdir().unwrap();
    let (mut app, ctx) = setup(root.path(), ViewMode::Edit);
    let gate = start(&mut app, root.path());
    assert!(app.defer_exit_for_writes());
    fs::write(root.path().join("assets"), b"not a directory").unwrap();
    complete(&mut app, &ctx, gate);
    assert!(!app.waiting_to_exit && !app.allow_close);
    assert!(!app.session[0].can_undo());
    assert_eq!(app.active_selection(0), 2..2);
    let Paste::Notice { label, detail } = &app.paste else {
        panic!()
    };
    assert!(label.contains("未插入") && detail.contains("assets"));
    click_narrow(&mut app, &ctx, "查看图片详情");
    app.state.show_sidebar = true;
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    click_narrow(&mut app, &ctx, "复制详情");
    click_narrow(&mut app, &ctx, "关闭图片提示");
    assert!(matches!(app.paste, Paste::Idle));
    assert_eq!(app.session[0].content, SOURCE);
    assert_eq!(
        fs::read(root.path().join("assets")).unwrap(),
        b"not a directory"
    );
}

#[test]
fn manual_saves_survive_cancel_and_tab_change_while_large_images_keep_their_size() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut app, ctx) = setup(root, ViewMode::Edit);
    let output = root.join("湖心 #1 (风).png");
    let manual = || Target::selected(output.clone()).unwrap();
    let gate = hold_next_image();
    app.start_image(pixels(5), manual());
    app.new_document();
    let id = app.session.active_id();
    complete(&mut app, &ctx, gate);
    assert_eq!(app.session.active_id(), id);
    click_narrow(&mut app, &ctx, "不插入");
    assert_eq!(app.session[0].content, SOURCE);
    assert_eq!(app.session[1].content, "");
    assert_eq!(image::image_dimensions(&output).unwrap(), (5, 1));
    app.select_document(0);
    let gate = hold_next_image();
    app.start_image(pixels(8193), manual());
    complete(&mut app, &ctx, gate);
    assert!(
        app.session[0]
            .content
            .contains("湖心%20%231%20%28风%29.png"),
        "{}",
        app.session[0].content
    );
    assert_eq!(image::image_dimensions(&output).unwrap(), (8193, 1));
    let Paste::Notice { label, detail } = &app.paste else {
        panic!()
    };
    assert!(label.contains("超过导出限制"));
    assert!(detail.contains("8193×1"));
    assert!(export::image_export_warning(&output, 1, 1, 8 * 1024 * 1024).is_none());
    assert!(
        export::image_export_warning(&output, 1, 1, 8 * 1024 * 1024 + 1)
            .unwrap()
            .contains("8 MiB")
    );
    click_narrow(&mut app, &ctx, "关闭图片提示");
    app.undo_active();
    assert_eq!(app.session[0].content, SOURCE);
    assert!(output.is_file());
}

#[test]
fn untitled_drafts_choose_a_local_path_or_save_first_for_a_relative_link() {
    for save_first in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut app = isolated_app(root);
        app.new_document();
        app.state.show_sidebar = false;
        app.state.show_outline = false;
        app.state.view_mode = ViewMode::Edit;
        let ctx = panel_input::context();
        let path = root.join("白鹭 #1.png");
        let note = root.join("笔记.md");
        let gate = hold_next_image();
        app.start_image(pixels(5), Target::selected(path.clone()).unwrap());
        complete(&mut app, &ctx, gate);
        assert!(app.paste.needs_choice());
        assert_eq!(app.session[0].content, "");
        let tree = panel_input::send(&mut app, &ctx, vec![]);
        panel_input::node(&tree, "未保存文稿将使用本机绝对路径");
        if save_first {
            app.save_to_selected_path(0, note.clone(), None).unwrap();
            app.note_saved(0);
        }
        click_narrow(&mut app, &ctx, "插入此处");
        let destination = app.session[0]
            .content
            .split_once("](")
            .unwrap()
            .1
            .strip_suffix(')')
            .unwrap();
        let expected = local_path(destination).unwrap();
        assert_eq!(expected.is_absolute(), !save_first);
        assert_eq!(
            root.join(expected).canonicalize().unwrap(),
            path.canonicalize().unwrap()
        );
        if save_first {
            assert_eq!(destination, "白鹭%20%231.png");
        } else {
            let sub = root.join("异地");
            fs::create_dir(&sub).unwrap();
            let note = sub.join("文稿.md");
            let uri = crate::native_preview::document_image_uri(&sub, destination).unwrap();
            assert!(uri.contains("白鹭 #1.png"));
            app.save_to_selected_path(0, note.clone(), None).unwrap();
            assert_eq!(fs::read_to_string(note).unwrap(), app.session[0].content);
        }
        app.undo_active();
        assert!(app.session[0].content.is_empty());
        assert!(path.is_file());
    }
}

#[test]
fn save_as_keeps_a_pending_asset_next_to_its_document_and_rechecks_the_caret() {
    for typed in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let (mut app, ctx) = setup(root, ViewMode::Edit);
        let gate = start(&mut app, root);
        let folder = root.join("异地 #1");
        fs::create_dir(&folder).unwrap();
        let doc = folder.join("新旅途.md");
        app.save_to_selected_path(0, doc.clone(), None).unwrap();
        app.note_saved(0);
        complete(&mut app, &ctx, gate);
        assert!(app.paste.needs_choice());
        assert_eq!(app.session[0].content, SOURCE);
        let moving = hold_next_image();
        click_narrow(&mut app, &ctx, "插入此处");
        assert!(app.paste.writing());
        if typed {
            app.insert_text("新", EditKind::Typing);
        }
        complete(&mut app, &ctx, moving);
        assert_eq!(app.paste.needs_choice(), typed);
        if typed {
            assert_eq!(app.session[0].content, "青山新和白鹭。");
            click_narrow(&mut app, &ctx, "插入此处");
        }
        let extra = if typed { "新" } else { "" };
        assert_eq!(app.session[0].content, format!("青山{extra}{LINK}和白鹭。"));
        assert_eq!(fs::read_to_string(doc).unwrap(), SOURCE);
        assert_eq!(root.join("assets").read_dir().unwrap().count(), 0);
        assert_eq!(
            image::open(folder.join("assets/image-42.png"))
                .unwrap()
                .to_rgba8()
                .as_raw()
                .as_slice(),
            pixels(3).bytes.as_ref()
        );
        app.undo_active();
        assert_eq!(app.session[0].content, format!("青山{extra}和白鹭。"));
    }
}

#[test]
fn focused_panel_controls_block_automatic_paste() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx) = setup(dir.path(), ViewMode::Hybrid);
    let gate = start(&mut app, dir.path());
    let control = egui::Id::new("different control");
    ctx.memory_mut(|memory| memory.request_focus(control));
    gate.send(()).unwrap();
    settle(&app);
    let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.memory_mut(|memory| memory.request_focus(control));
        app.poll_image(ui.ctx());
    });
    assert!(app.paste.needs_choice());
    assert_eq!(app.session[0].content, SOURCE);
    assert!(!dir.path().join("assets/image-42.png").exists());
    app.cancel_image();
}

#[test]
fn keyboard_and_mouse_confirm_the_new_selection_without_inserting_the_activation_key() {
    use egui::accesskit::Action;
    use panel_input::{node, pressed, send, target};

    for key in [Some(Key::Enter), Some(Key::Space), None] {
        let root = tempfile::tempdir().unwrap();
        let (mut app, ctx) = setup(root.path(), ViewMode::Edit);
        let gate = start(&mut app, root.path());
        app.queue_editor_selection(3..5);
        complete(&mut app, &ctx, gate);
        let tree = send(&mut app, &ctx, vec![]);
        let label = "替换选区";
        let id = node(&tree, label);
        if let Some(key) = key {
            let focused = send(&mut app, &ctx, vec![target(&tree, label, Action::Focus)]);
            assert_eq!(focused.focus, id);
            let mut input = vec![pressed(key)];
            if key == Key::Space {
                input.push(Event::Text(" ".into()));
            }
            send(&mut app, &ctx, input);
        } else {
            let bounds = tree
                .nodes
                .iter()
                .find(|(k, _)| *k == id)
                .unwrap()
                .1
                .bounds()
                .unwrap();
            let pos = egui::pos2(
                ((bounds.x0 + bounds.x1) * 0.5) as f32,
                ((bounds.y0 + bounds.y1) * 0.5) as f32,
            );
            for pressed in [true, false] {
                send(
                    &mut app,
                    &ctx,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
        }
        let result = send(&mut app, &ctx, vec![]);
        assert_eq!(app.session[0].content, format!("青山和{LINK}。"), "{key:?}");
        assert_eq!(
            Some(result.focus),
            app.editor_surface.widget_id().map(|id| id.accesskit_id())
        );
        app.undo_active();
        assert_eq!(app.session[0].content, SOURCE);
        assert_eq!(app.active_selection(0), 3..5);
    }
}

#[test]
fn losing_window_focus_waits_for_an_explicit_choice() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx) = setup(dir.path(), ViewMode::Hybrid);
    let gate = start(&mut app, dir.path());
    gate.send(()).unwrap();
    settle(&app);
    let input = egui::RawInput {
        focused: false,
        events: vec![Event::WindowFocused(false)],
        ..Default::default()
    };
    let _ = ctx.run_ui(input, |ui| app.poll_image(ui.ctx()));
    assert!(app.paste.needs_choice());
    assert_eq!(app.session[0].content, SOURCE);
    assert!(!dir.path().join("assets/image-42.png").exists());
    click_narrow(&mut app, &ctx, "取消粘贴");
    assert!(!app.session[0].can_undo());
}

#[test]
fn view_changes_and_a_new_find_field_keep_input_until_the_user_inserts() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ctx) = setup(dir.path(), ViewMode::Split);
    let gate = start(&mut app, dir.path());
    app.execute(AppCommand::SetView(ViewMode::Hybrid));
    app.open_find(FindField::Query);
    complete(&mut app, &ctx, gate);
    panel_input::send(&mut app, &ctx, vec![Event::Text("青山".into())]);
    assert!(app.paste.needs_choice());
    assert_eq!(app.find_query, "青山");
    assert_eq!(app.session[0].content, SOURCE);
    app.close_find();
    app.queue_editor_selection(1..1);
    click_narrow(&mut app, &ctx, "插入此处");
    assert_eq!(app.session[0].content, format!("青{LINK}山和白鹭。"));
    app.undo_active();
    assert_eq!(app.session[0].content, SOURCE);
}
