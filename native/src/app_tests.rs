//! Shell integration regressions: menus, file lifecycle and editor wiring.
#[path = "app/codec_tests.rs"]
mod codec_tests;
#[path = "app/drag_tests.rs"]
mod drag_tests;
#[path = "app/export_tests.rs"]
mod export_tests;
#[path = "app/field_tests.rs"]
mod field_tests;
#[path = "app/focus_tests.rs"]
mod focus_tests;
#[path = "app/history_tests.rs"]
mod history_tests;
#[path = "app/image_tests.rs"]
mod image_tests;
#[path = "app/library_tests.rs"]
mod library_tests;
#[path = "app/link_tests.rs"]
mod link_tests;
#[path = "app/location_tests.rs"]
mod location_tests;
#[path = "app/marks_tests.rs"]
mod marks_tests;
#[path = "app/menu_tests.rs"]
mod menu_tests;
#[path = "app/navigation_tests.rs"]
mod navigation_tests;
#[path = "app/opening_tests.rs"]
mod opening_tests;
#[path = "app/outline_tests.rs"]
mod outline_tests;
#[path = "app/panel_input.rs"]
mod panel_input;
#[path = "app/paste_tests.rs"]
mod paste_tests;
#[path = "app/reading_tests.rs"]
mod reading_tests;
#[path = "app/reload_tests.rs"]
mod reload_tests;
#[path = "app/review_tests.rs"]
mod review_tests;
#[path = "app/save_tests.rs"]
mod save_tests;
#[path = "app/search_tests.rs"]
mod search_tests;
#[path = "app/startup_tests.rs"]
mod startup_tests;
#[path = "app/table_tests.rs"]
mod table_tests;
#[path = "app/trail_tests.rs"]
mod trail_tests;

#[derive(Default)]
struct TestAppStorage(std::collections::HashMap<String, String>);

impl Storage for TestAppStorage {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }

    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.to_owned(), value);
    }

    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }

    fn flush(&mut self) {}
}

#[test]
fn minimized_autosave_keeps_the_last_visible_window_and_the_editor_session() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let path = dir.path().join("湖岸记录.md");
    fs::write(&path, "A🙂B").unwrap();
    assert!(app.open_paths_now([path]));
    let ctx = Context::default();
    let mut raw = egui::RawInput::default();
    let view = raw.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
    view.inner_rect = Some(egui::Rect::from_min_size(
        egui::pos2(300., 97.),
        egui::vec2(1320., 860.),
    ));
    view.outer_rect = Some(egui::Rect::from_min_size(
        egui::pos2(292., 66.),
        egui::vec2(1336., 899.),
    ));
    eframe::App::raw_input_hook(&mut app, &ctx, &mut raw);

    // eframe writes the size of the native window before calling App::save.
    // On Windows it measured this placement during a minimized autosave.
    let mut storage = TestAppStorage::default();
    let mut hidden = egui::RawInput::default();
    let view = hidden.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
    view.minimized = Some(true);
    view.inner_rect = Some(egui::Rect::ZERO);
    view.outer_rect = Some(egui::Rect::ZERO);
    eframe::App::raw_input_hook(&mut app, &ctx, &mut hidden);
    let minimized = concat!(
        "(inner_position_pixels:Some((x:-32000.0,y:-32000.0)),",
        "outer_position_pixels:Some((x:-32000.0,y:-32000.0)),",
        "fullscreen:false,maximized:false,",
        "inner_size_points:Some((x:0.0,y:0.0)))",
    );
    let visible = concat!(
        "(inner_position_pixels:Some((x:300.0,y:97.0)),",
        "outer_position_pixels:Some((x:292.0,y:66.0)),",
        "fullscreen:false,maximized:false,",
        "inner_size_points:Some((x:1320.0,y:860.0)))",
    );
    for _ in 0..2 {
        storage.set_string("window", minimized.to_owned());
        eframe::App::save(&mut app, &mut storage);
        assert_eq!(storage.get_string("window").as_deref(), Some(visible));
        assert_eq!(
            restore_persisted_state(Some(&storage)).active_session_file,
            app.session[0].path
        );
    }
}

#[test]
fn minimized_settings_preserve_the_last_monitor_scale_and_maximized_state() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let ctx = Context::default();
    let mut raw = egui::RawInput::default();
    let view = raw.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
    view.native_pixels_per_point = Some(1.25);
    view.maximized = Some(true);
    view.inner_rect = Some(egui::Rect::from_min_size(
        egui::pos2(-1528., 24.),
        egui::vec2(1520., 784.),
    ));
    view.outer_rect = Some(egui::Rect::from_min_size(
        egui::pos2(-1536., 0.),
        egui::vec2(1536., 816.),
    ));
    eframe::App::raw_input_hook(&mut app, &ctx, &mut raw);
    let mut storage = TestAppStorage::default();
    storage.set_string(
        "window",
        "(inner_size_points:Some((x:0.0,y:0.0)))".to_owned(),
    );
    eframe::App::save(&mut app, &mut storage);
    let saved = storage.get_string("window").unwrap();
    assert!(
        saved.contains("outer_position_pixels:Some((x:-1920.0,y:0.0))"),
        "{saved}"
    );
    assert!(saved.contains("inner_size_points:Some((x:1520.0,y:784.0))"));
    assert!(saved.contains("maximized:true"));

    // The native window may have moved again since the last input packet.
    // Leave its newer record, including unfamiliar fields, byte-for-byte intact.
    for native in [
        "(inner_size_points:Some((x:955.0,y:640.0)),extra:1)",
        "(unknown_setting:56)",
        "unrecognized",
    ] {
        storage.set_string("window", native.to_owned());
        eframe::App::save(&mut app, &mut storage);
        assert_eq!(storage.get_string("window").as_deref(), Some(native));
    }
}

#[test]
fn persisted_ui_roundtrip_preserves_all_current_view_modes() {
    for mode in [
        ViewMode::Edit,
        ViewMode::Hybrid,
        ViewMode::Split,
        ViewMode::Preview,
    ] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = RuporaApp::from_state(
            PersistedState {
                dark: true,
                show_sidebar: false,
                show_outline: true,
                ..Default::default()
            },
            RecoveryStore::at(directory.path().join("recovery.json")),
            None,
            ExtensionRegistry::disabled(directory.path().join("extensions.json")),
            None,
        );
        // Exercise an alias even on runners whose temp directory is canonical.
        let child = directory.path().join("child");
        fs::create_dir(&child).unwrap();
        let path = child.join("..").join("中文🙂.md");
        let source = "前🙂尾\n";
        fs::write(&path, source).unwrap();
        app.open_paths([path.clone()]);
        let opened = app.session[0].path.clone().unwrap();
        assert_eq!(opened.canonicalize().unwrap(), path.canonicalize().unwrap());
        app.execute(AppCommand::SetView(mode));
        let mut storage = TestAppStorage::default();
        eframe::App::save(&mut app, &mut storage);
        let restored = restore_persisted_state(Some(&storage));
        assert_eq!(restored.view_mode, mode, "saved mode {mode:?}");
        assert_eq!(restored.session_files, std::slice::from_ref(&opened));
        assert_eq!(restored.active_session_file.as_ref(), Some(&opened));
        assert_eq!(
            serde_json::to_value(&restored).unwrap(),
            serde_json::to_value(&app.state).unwrap(),
        );
        assert_eq!(app.session[0].content, source);
        assert_eq!(fs::read_to_string(path).unwrap(), source);
    }
}

#[test]
fn persisted_ui_migration_runs_once_for_older_versions() {
    for version in 0..CURRENT_UI_EXPERIENCE {
        let mut storage = TestAppStorage::default();
        let old = PersistedState {
            dark: true,
            show_sidebar: false,
            show_outline: true,
            view_mode: ViewMode::Preview,
            ..Default::default()
        };
        eframe::set_value(&mut storage, APP_STATE_KEY, &old);
        eframe::set_value(&mut storage, UI_EXPERIENCE_KEY, &version);
        let migrated = restore_persisted_state(Some(&storage));
        assert_eq!(migrated.view_mode, ViewMode::Hybrid);
        assert!(!migrated.show_outline);
        assert!(migrated.dark);
        assert!(!migrated.show_sidebar);

        let directory = tempfile::tempdir().unwrap();
        let mut app = RuporaApp::from_state(
            migrated,
            RecoveryStore::at(directory.path().join("recovery.json")),
            None,
            ExtensionRegistry::disabled(directory.path().join("extensions.json")),
            None,
        );
        app.new_document();
        app.execute(AppCommand::SetView(ViewMode::Split));
        eframe::App::save(&mut app, &mut storage);
        assert_eq!(
            restore_persisted_state(Some(&storage)).view_mode,
            ViewMode::Split
        );
    }
}

#[test]
fn persisted_ui_restoration_handles_missing_or_invalid_storage() {
    let empty = TestAppStorage::default();
    let mut invalid = TestAppStorage::default();
    invalid.set_string(APP_STATE_KEY, "invalid stored state".to_owned());
    eframe::set_value(&mut invalid, UI_EXPERIENCE_KEY, &CURRENT_UI_EXPERIENCE);
    for storage in [
        None,
        Some(&empty as &dyn Storage),
        Some(&invalid as &dyn Storage),
    ] {
        let restored = restore_persisted_state(storage);
        assert_eq!(
            serde_json::to_value(restored).unwrap(),
            serde_json::to_value(PersistedState::default()).unwrap(),
        );
    }
}

fn code_and_following_paragraph_rects(
    app: &mut RuporaApp,
    context: &Context,
) -> (egui::Rect, egui::Rect) {
    fn collect(
        shape: &egui::Shape,
        code: &mut Option<egui::Rect>,
        paragraph: &mut Option<egui::Rect>,
    ) {
        match shape {
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, code, paragraph);
                }
            }
            egui::Shape::Rect(shape) if shape.fill == app_palette(false).code_bg => {
                *code = Some(shape.rect);
            }
            egui::Shape::Text(shape) if shape.galley.job.text == "wdadawd" => {
                *paragraph = Some(shape.galley.rect.translate(shape.pos.to_vec2()));
            }
            _ => {}
        }
    }
    let output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 800.0),
            )),
            ..Default::default()
        },
        |ui| app.hybrid_pane(ui, 0),
    );
    let (mut code, mut paragraph) = (None, None);
    for shape in output.shapes {
        collect(&shape.shape, &mut code, &mut paragraph);
    }
    (
        code.expect("code surface must be painted"),
        paragraph.expect("following paragraph must be painted"),
    )
}
use super::*;

fn click_narrow(app: &mut RuporaApp, ctx: &Context, label: &str) {
    use egui::accesskit::{Action, ActionRequest, TreeId};
    let draw = |app: &mut RuporaApp, events| {
        editor_frame_at_size(app, ctx, events, egui::vec2(490., 540.))
    };
    draw(app, vec![]);
    let tree = draw(app, vec![]).platform_output.accesskit_update.unwrap();
    let (id, button) = tree
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some(label))
        .unwrap_or_else(|| panic!("没有控件 {label}"));
    let bounds = button.bounds().unwrap();
    assert!(
        bounds.x0 >= 0. && bounds.x1 <= 490. && bounds.y1 <= 540.,
        "{label} {bounds:?}"
    );
    draw(
        app,
        vec![egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: *id,
            data: None,
        })],
    );
}

fn shortcut_editor_frame(
    app: &mut RuporaApp,
    ctx: &Context,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    editor_frame_at_size(app, ctx, events, egui::vec2(1000.0, 800.0))
}

fn editor_frame_at_size(
    app: &mut RuporaApp,
    ctx: &Context,
    events: Vec<egui::Event>,
    size: egui::Vec2,
) -> egui::FullOutput {
    let mut raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        events,
        ..Default::default()
    };
    eframe::App::raw_input_hook(app, ctx, &mut raw);
    ctx.run_ui(raw, |ui| {
        let mut frame = Frame::_new_kittest();
        eframe::App::logic(app, ctx, &mut frame);
        eframe::App::ui(app, ui, &mut frame);
    })
}

#[test]
fn ime_batches_keep_prefixes_and_candidates_across_pass_limits() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.state.view_mode = mode;
        app.session[0].content = "A🙂B".into();
        app.session[0].update_after_edit();
        app.queue_editor_selection(1..1);
        let ctx = Context::default();
        install_fonts(&ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        let events = (0..12)
            .flat_map(|_| {
                [
                    egui::Event::Text("X".into()),
                    egui::Event::Ime(egui::ImeEvent::Preedit {
                        text: "ni".into(),
                        active_range_chars: Some(0..2),
                    }),
                    egui::Event::Ime(egui::ImeEvent::Commit("你".into())),
                ]
            })
            .collect();
        shortcut_editor_frame(&mut app, &ctx, events);
        assert!(app.ordered_input_pass.is_some());
        shortcut_editor_frame(&mut app, &ctx, vec![egui::Event::Text("尾".into())]);
        drain_ordered_input(&mut app, &ctx);
        let expected = format!("A{}尾🙂B", "X你".repeat(12));
        assert_eq!(app.session[0].content, expected, "{mode:?}");
        while app.session[0].can_undo() {
            app.undo_active();
        }
        assert_eq!(app.session[0].content, "A🙂B");
        while app.session[0].can_redo() {
            app.redo_active();
        }
        assert_eq!(app.session[0].content, expected);
    }
}

#[test]
fn ime_commit_then_preedit_and_native_focus_loss_keeps_only_candidate() {
    for mode in [ViewMode::Edit, ViewMode::Split] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.state.view_mode = mode;
        app.session[0].content = "A🙂B".into();
        app.session[0].update_after_edit();
        app.queue_editor_selection(1..1);
        let ctx = Context::default();
        install_fonts(&ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        shortcut_raw_frame(
            &mut app,
            &ctx,
            egui::RawInput {
                focused: false,
                events: vec![
                    egui::Event::Ime(egui::ImeEvent::Preedit {
                        text: "zhong".into(),
                        active_range_chars: Some(0..5),
                    }),
                    egui::Event::Ime(egui::ImeEvent::Commit("中".into())),
                    egui::Event::Ime(egui::ImeEvent::Preedit {
                        text: "wen".into(),
                        active_range_chars: Some(0..3),
                    }),
                    egui::Event::WindowFocused(false),
                ],
                ..Default::default()
            },
            true,
        );
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(app.session[0].content, "A中🙂B", "{mode:?}");
        shortcut_editor_frame(&mut app, &ctx, vec![egui::Event::Text("末".into())]);
        assert_eq!(app.session[0].content, "A中末🙂B", "{mode:?}");
        while app.session[0].can_undo() {
            app.undo_active();
        }
        assert_eq!(app.session[0].content, "A🙂B");
    }
}

#[test]
fn ime_commit_after_modal_focus_round_trip_is_one_undoable_edit() {
    // Captured at raw_input_hook on Windows/Microsoft Pinyin after cancelling
    // the close dialog: focus lost, empty preedit, commit, focus regained.
    // The OS really commits the spelling; do not mistake it for ghost preedit.
    // The native dialog itself is covered by Computer Use, not this replay.
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.state.view_mode = mode;
        app.session[0].content = "A末🙂B".into();
        app.session[0].update_after_edit();
        app.queue_editor_selection(2..2);
        let ctx = Context::default();
        install_fonts(&ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                text: "z".into(),
                active_range_chars: Some(0..1),
            })],
        );
        assert_eq!(app.session[0].content, "A末🙂B", "{mode:?}");
        assert!(!app.session[0].can_undo(), "{mode:?}");
        shortcut_raw_frame(
            &mut app,
            &ctx,
            egui::RawInput {
                focused: true,
                events: vec![
                    egui::Event::WindowFocused(false),
                    egui::Event::Ime(egui::ImeEvent::Preedit {
                        text: String::new(),
                        active_range_chars: None,
                    }),
                    egui::Event::Ime(egui::ImeEvent::Commit("z".into())),
                    egui::Event::WindowFocused(true),
                ],
                ..Default::default()
            },
            true,
        );
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(app.session[0].content, "A末z🙂B", "{mode:?}");
        app.undo_active();
        assert_eq!(app.session[0].content, "A末🙂B", "{mode:?}");
        assert!(!app.session[0].can_undo(), "{mode:?}");
        app.redo_active();
        assert_eq!(app.session[0].content, "A末z🙂B", "{mode:?}");
        shortcut_editor_frame(&mut app, &ctx, vec![egui::Event::Text("尾".into())]);
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(app.session[0].content, "A末z尾🙂B", "{mode:?}");
    }
}

#[test]
fn ime_with_scroll_or_held_pointer_preserves_plain_input_before_cancellation() {
    for held_pointer in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.state.view_mode = ViewMode::Edit;
        app.session[0].content = "A🙂B".into();
        app.session[0].update_after_edit();
        app.queue_editor_selection(1..1);
        let ctx = Context::default();
        install_fonts(&ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        if held_pointer {
            shortcut_editor_frame(
                &mut app,
                &ctx,
                vec![egui::Event::PointerButton {
                    pos: egui::pos2(990.0, 790.0),
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            app.queue_editor_selection(1..1);
            shortcut_editor_frame(&mut app, &ctx, vec![]);
        }
        let mut events = vec![
            egui::Event::Text("X".into()),
            egui::Event::Ime(egui::ImeEvent::Preedit {
                text: "ni".into(),
                active_range_chars: Some(0..2),
            }),
            egui::Event::Ime(egui::ImeEvent::Commit(String::new())),
        ];
        if !held_pointer {
            events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -5.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            });
        }
        shortcut_editor_frame(&mut app, &ctx, events);
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(
            app.session[0].content, "AX🙂B",
            "held_pointer={held_pointer}"
        );
        app.undo_active();
        assert_eq!(app.session[0].content, "A🙂B");
    }
}

#[test]
fn ime_and_close_deliver_candidate_before_the_single_close_request() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    app.queue_editor_selection(0..0);
    let ctx = Context::default();
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    // Avoid opening a native confirmation dialog in this scheduler regression.
    app.allow_close = true;
    let mut raw = egui::RawInput {
        events: vec![
            egui::Event::Ime(egui::ImeEvent::Commit("中".into())),
            egui::Event::Ime(egui::ImeEvent::Preedit {
                text: "wen".into(),
                active_range_chars: Some(0..3),
            }),
        ],
        ..Default::default()
    };
    raw.viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    let output = shortcut_raw_frame(&mut app, &ctx, raw, true);
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .contains(&ViewportCommand::CancelClose)
    );
    assert_eq!(app.session[0].content, "中");
    let mut closes = 0;
    for _ in 0..8 {
        let output = shortcut_editor_frame(&mut app, &ctx, vec![]);
        closes += output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .filter(|command| matches!(command, ViewportCommand::Close))
            .count();
    }
    assert_eq!(closes, 1);
    assert_eq!(app.session[0].content, "中");
}

#[test]
fn ime_interruption_reaches_the_backend_after_all_input_passes() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    app.session[0].content = "A🙂B".into();
    app.session[0].update_after_edit();
    app.queue_editor_selection(1..1);
    let ctx = Context::default();
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    shortcut_editor_frame(
        &mut app,
        &ctx,
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "ni".into(),
            active_range_chars: Some(0..2),
        })],
    );
    let output = shortcut_editor_frame(
        &mut app,
        &ctx,
        vec![
            egui::Event::Text("X".into()),
            egui::Event::Ime(egui::ImeEvent::Commit(String::new())),
        ],
    );
    assert_eq!(app.session[0].content, "AX🙂B");
    assert!(
        output
            .platform_output
            .ime
            .unwrap()
            .should_interrupt_composition
    );
}

#[test]
fn ime_new_preedit_after_literal_input_supersedes_the_old_interruption() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    app.session[0].content = "A🙂B".into();
    app.session[0].update_after_edit();
    app.queue_editor_selection(1..1);
    let ctx = Context::default();
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    let preedit = egui::Event::Ime(egui::ImeEvent::Preedit {
        text: "ni".into(),
        active_range_chars: Some(0..2),
    });
    shortcut_editor_frame(&mut app, &ctx, vec![preedit.clone()]);
    let output =
        shortcut_editor_frame(&mut app, &ctx, vec![egui::Event::Text("X".into()), preedit]);
    assert_eq!(app.session[0].content, "AX🙂B");
    assert!(
        !output
            .platform_output
            .ime
            .unwrap()
            .should_interrupt_composition
    );
    shortcut_editor_frame(
        &mut app,
        &ctx,
        vec![egui::Event::Ime(egui::ImeEvent::Commit(String::new()))],
    );
    assert_eq!(app.session[0].content, "AX🙂B");
}

fn command_key(key: Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            ctrl: !cfg!(target_os = "macos"),
            mac_cmd: cfg!(target_os = "macos"),
            command: true,
            ..Default::default()
        },
    }
}

#[test]
fn ime_late_preedit_after_window_focus_loss_never_changes_the_document() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        for explicit_focus_event in [false, true] {
            for already_composing in [false, true] {
                let directory = tempfile::tempdir().unwrap();
                let mut app = isolated_app(directory.path());
                app.new_document();
                app.state.view_mode = mode;
                app.session[0].content = "A🙂B".into();
                app.session[0].update_after_edit();
                app.queue_editor_selection(1..1);
                let ctx = Context::default();
                install_fonts(&ctx);
                shortcut_editor_frame(&mut app, &ctx, vec![]);
                let token = app.session[0].snapshot_token();
                if already_composing {
                    shortcut_editor_frame(
                        &mut app,
                        &ctx,
                        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                            text: "zhong'wen".into(),
                            active_range_chars: Some(0..8),
                        })],
                    );
                }
                shortcut_raw_frame(
                    &mut app,
                    &ctx,
                    egui::RawInput {
                        focused: false,
                        events: if explicit_focus_event {
                            vec![egui::Event::WindowFocused(false)]
                        } else {
                            vec![]
                        },
                        ..Default::default()
                    },
                    true,
                );
                shortcut_raw_frame(
                    &mut app,
                    &ctx,
                    egui::RawInput {
                        focused: false,
                        events: vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                            text: "ni".into(),
                            active_range_chars: Some(0..2),
                        })],
                        ..Default::default()
                    },
                    true,
                );
                assert_eq!(
                    app.session[0].content, "A🙂B",
                    "mode={mode:?}, explicit_focus_event={explicit_focus_event}, already_composing={already_composing}"
                );
                assert_eq!(app.session[0].snapshot_token(), token);
                assert!(!app.session[0].can_undo());
                shortcut_editor_frame(
                    &mut app,
                    &ctx,
                    vec![
                        egui::Event::WindowFocused(true),
                        egui::Event::Ime(egui::ImeEvent::Commit(String::new())),
                        egui::Event::Text("X".into()),
                    ],
                );
                drain_ordered_input(&mut app, &ctx);
                assert_eq!(
                    app.session[0].content, "AX🙂B",
                    "{mode:?}, explicit_focus_event={explicit_focus_event}"
                );
                app.undo_active();
                assert_eq!(app.session[0].content, "A🙂B");
            }
        }
    }
}

#[test]
fn italic_shortcut_preserves_bold_on_the_same_unicode_selection() {
    for mode in [ViewMode::Hybrid, ViewMode::Edit, ViewMode::Split] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.state.view_mode = mode;
        app.session[0].content = "甲🙂尾\n\n乙".into();
        app.session[0].update_after_edit();
        app.queue_editor_selection(0..2);
        let ctx = Context::default();
        install_fonts(&ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        shortcut_editor_frame(&mut app, &ctx, vec![command_key(Key::B)]);
        drain_ordered_input(&mut app, &ctx);
        let html = crate::markdown::render_html_fragment(&app.session[0].content);
        assert!(html.contains("<strong>甲🙂</strong>尾"), "{mode:?}: {html}");
        let bold = app.session[0].content.clone();
        shortcut_editor_frame(&mut app, &ctx, vec![command_key(Key::I)]);
        drain_ordered_input(&mut app, &ctx);
        let html = crate::markdown::render_html_fragment(&app.session[0].content);
        assert!(
            html.contains("<strong>") && html.contains("<em>"),
            "{mode:?}: {html}"
        );
        assert!(html.contains("尾</p>\n<p>乙</p>"), "{mode:?}: {html}");
        let both = app.session[0].content.clone();
        let selected = app.active_selection(0);
        assert_eq!(
            app.session[0]
                .content
                .chars()
                .skip(selected.start)
                .take(selected.len())
                .collect::<String>(),
            "甲🙂",
            "{mode:?}"
        );
        shortcut_editor_frame(&mut app, &ctx, vec![command_key(Key::K)]);
        drain_ordered_input(&mut app, &ctx);
        let linked = app.session[0].content.clone();
        let html = crate::markdown::render_html_fragment(&linked);
        // The placeholder is not a navigable URL and is sanitized on export.
        assert!(linked.contains("[甲🙂](https://)"), "{mode:?}: {linked}");
        assert!(html.contains(">甲🙂</a>"), "{mode:?}: {html}");
        assert!(html.contains("尾</p>\n<p>乙</p>"), "{mode:?}: {html}");
        for expected in [both.as_str(), bold.as_str(), "甲🙂尾\n\n乙"] {
            app.undo_active();
            assert_eq!(app.session[0].content, expected, "{mode:?}");
        }
        for expected in [&bold, &both, &linked] {
            app.redo_active();
            assert_eq!(&app.session[0].content, expected, "{mode:?}");
        }
    }
}

#[test]
fn escaped_emphasis_shortcuts_restore_exact_source_on_undo() {
    for mode in [ViewMode::Hybrid, ViewMode::Edit, ViewMode::Split] {
        for (original, selection) in [
            ("甲\\尾", 1..2),
            ("\\x", 1..2),
            ("甲\\🙂尾", 2..3),
            ("\\甲\\尾", 1..3),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let mut app = isolated_app(directory.path());
            app.new_document();
            app.state.view_mode = mode;
            app.session[0].content = original.into();
            app.session[0].update_after_edit();
            app.queue_editor_selection(selection.clone());
            let ctx = Context::default();
            install_fonts(&ctx);
            shortcut_editor_frame(&mut app, &ctx, vec![]);
            let mut states = vec![(app.session[0].content.clone(), app.active_selection(0))];
            for key in [Key::B, Key::I] {
                shortcut_editor_frame(&mut app, &ctx, vec![command_key(key)]);
                drain_ordered_input(&mut app, &ctx);
                let source = &app.session[0].content;
                let projection = crate::wysiwyg::VisualProjection::from_markdown(source);
                assert_eq!(projection.text(), original, "{mode:?}: {source}");
                assert_eq!(
                    projection.visual_char_range(source, app.active_selection(0)),
                    selection
                );
                let html = crate::markdown::render_html_fragment(source);
                assert!(html.contains("<strong>"), "{mode:?}: {html}");
                if key == Key::I {
                    assert!(html.contains("<em>"), "{mode:?}: {html}");
                }
                states.push((source.clone(), app.active_selection(0)));
            }
            for (expected, selected) in states[..2].iter().rev() {
                app.undo_active();
                assert_eq!(&app.session[0].content, expected, "{mode:?}");
                assert_eq!(&app.active_selection(0), selected, "{mode:?}");
            }
            for (expected, selected) in &states[1..] {
                app.redo_active();
                assert_eq!(&app.session[0].content, expected, "{mode:?}");
                assert_eq!(&app.active_selection(0), selected, "{mode:?}");
            }
        }
    }
}

#[test]
fn link_prefix_input_restores_exact_source_and_selection() {
    for mode in [ViewMode::Hybrid, ViewMode::Edit, ViewMode::Split] {
        for (event, collapsed, destination) in [
            (command_key(Key::K), false, "https://"),
            (
                egui::Event::Paste("https://example.com".into()),
                true,
                "https://example.com",
            ),
        ] {
            for (original, selection) in [
                ("!x", 1..2),
                ("\\x", 1..2),
                ("前!甲🙂尾", 2..4),
                ("前\\甲🙂尾", 2..4),
            ] {
                let directory = tempfile::tempdir().unwrap();
                let mut app = isolated_app(directory.path());
                app.new_document();
                app.state.view_mode = mode;
                app.session[0].content = original.into();
                app.session[0].update_after_edit();
                app.queue_editor_selection(selection.clone());
                let ctx = Context::default();
                install_fonts(&ctx);
                shortcut_editor_frame(&mut app, &ctx, vec![]);
                let original_selection = app.active_selection(0);
                shortcut_editor_frame(&mut app, &ctx, vec![event.clone()]);
                drain_ordered_input(&mut app, &ctx);
                let source = app.session[0].content.clone();
                let after_selection = app.active_selection(0);
                let destinations: Vec<_> =
                    pulldown_cmark::Parser::new_ext(&source, crate::markdown::parser_options())
                        .filter_map(|event| match event {
                            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Link {
                                dest_url,
                                ..
                            }) => Some(dest_url.into_string()),
                            _ => None,
                        })
                        .collect();
                assert_eq!(destinations, [destination], "{mode:?}: {source}");
                let projection = crate::wysiwyg::VisualProjection::from_markdown(&source);
                assert_eq!(projection.text(), original, "{mode:?}: {source}");
                assert_eq!(
                    projection.visual_char_range(&source, after_selection.clone()),
                    if collapsed {
                        selection.end..selection.end
                    } else {
                        selection.clone()
                    }
                );
                for run in projection.runs_for(projection.text()) {
                    for i in run.range {
                        assert_eq!(run.style.link, selection.contains(&i), "{mode:?}: {source}");
                    }
                }
                app.undo_active();
                assert_eq!(app.session[0].content, original, "{mode:?}");
                assert_eq!(app.active_selection(0), original_selection, "{mode:?}");
                app.redo_active();
                assert_eq!(app.session[0].content, source, "{mode:?}");
                assert_eq!(app.active_selection(0), after_selection, "{mode:?}");
            }
        }
    }
}

#[test]
fn multiple_format_shortcuts_match_separate_frames() {
    let events = vec![
        egui::Event::Text("中".into()),
        command_key(Key::B),
        egui::Event::Text("文".into()),
        command_key(Key::I),
        egui::Event::Text("尾".into()),
    ];
    let mut outcomes = Vec::new();
    for batched in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.state.view_mode = ViewMode::Edit;
        app.session[0].content = "AB".into();
        app.session[0].update_after_edit();
        app.queue_editor_selection(1..1);
        let ctx = Context::default();
        install_fonts(&ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        if batched {
            shortcut_editor_frame(&mut app, &ctx, events.clone());
        } else {
            for event in events.clone() {
                shortcut_editor_frame(&mut app, &ctx, vec![event]);
            }
        }
        outcomes.push((app.session[0].content.clone(), app.active_selection(0)));
    }
    assert_eq!(
        outcomes[1], outcomes[0],
        "batching must preserve command order"
    );
}

fn drain_ordered_input(app: &mut RuporaApp, ctx: &Context) {
    for _ in 0..64 {
        if app.ordered_input_pass.is_none()
            && !app.ordered_shell_pending
            && app.ordered_raw_input.is_empty()
        {
            return;
        }
        shortcut_editor_frame(app, ctx, vec![]);
    }
    panic!("ordered input did not drain");
}

type ShortcutSnapshot = (String, std::ops::Range<usize>, Option<CCursorRange>);

fn shortcut_snapshot(app: &RuporaApp) -> ShortcutSnapshot {
    (
        app.session[0].content.clone(),
        app.active_selection(0),
        app.editor_surface.bookmark().cursor,
    )
}

fn shortcut_history(app: &mut RuporaApp) -> Vec<ShortcutSnapshot> {
    let mut history = vec![shortcut_snapshot(app)];
    while app.session[0].can_undo() {
        app.undo_active();
        history.push(shortcut_snapshot(app));
        assert!(history.len() < 100);
    }
    while app.session[0].can_redo() {
        app.redo_active();
        history.push(shortcut_snapshot(app));
        assert!(history.len() < 200);
    }
    history
}

#[test]
fn ordered_shortcuts_match_native_individual_commands_and_history() {
    let right = egui::Event::Key {
        key: Key::ArrowRight,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let scenarios = vec![
        vec![command_key(Key::B), command_key(Key::K)],
        vec![command_key(Key::K), command_key(Key::B)],
        vec![command_key(Key::B), command_key(Key::B)],
        vec![
            command_key(Key::B),
            command_key(Key::K),
            egui::Event::Text("中".into()),
        ],
        vec![
            egui::Event::Text("中".into()),
            command_key(Key::B),
            egui::Event::Text("文".into()),
            command_key(Key::Z),
        ],
        vec![
            command_key(Key::B),
            command_key(Key::Z),
            command_key(Key::Y),
        ],
        vec![
            right.clone(),
            command_key(Key::B),
            egui::Event::Text("中".into()),
            command_key(Key::I),
            egui::Event::Text("文".into()),
        ],
        vec![
            egui::Event::Text("中".into()),
            command_key(Key::B),
            egui::Event::Text("文".into()),
            egui::Event::PointerMoved(egui::pos2(900.0, 700.0)),
        ],
        vec![
            egui::Event::Ime(egui::ImeEvent::Commit("中".into())),
            command_key(Key::B),
            egui::Event::Ime(egui::ImeEvent::Commit("文".into())),
            command_key(Key::I),
            egui::Event::Text("尾".into()),
        ],
        vec![
            egui::Event::Text("北岸🙂".into()),
            egui::Event::Key {
                key: Key::ArrowLeft,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            },
            command_key(Key::Z),
            command_key(Key::Y),
        ],
        vec![
            egui::Event::Text("南岸".into()),
            egui::Event::Paste("新🙂".into()),
            egui::Event::Text("行".into()),
            command_key(Key::Z),
            command_key(Key::Y),
        ],
        vec![
            egui::Event::Text("甲乙丙".into()),
            egui::Event::Key {
                key: Key::ArrowLeft,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            panel_input::pressed(Key::Backspace),
            panel_input::pressed(Key::Delete),
            egui::Event::Text("稿".into()),
            command_key(Key::Z),
        ],
        vec![
            right,
            egui::Event::Key {
                key: Key::ArrowLeft,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            },
            command_key(Key::B),
            egui::Event::Key {
                key: Key::ArrowLeft,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            command_key(Key::I),
            egui::Event::Text("尾".into()),
        ],
    ];
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        for (case, events) in scenarios.iter().enumerate() {
            let mut results = Vec::new();
            for batched in [false, true] {
                let directory = tempfile::tempdir().unwrap();
                let mut app = isolated_app(directory.path());
                app.new_document();
                app.state.view_mode = mode;
                app.session[0].content = "AB".into();
                app.session[0].update_after_edit();
                app.queue_editor_selection(0..2);
                let ctx = Context::default();
                install_fonts(&ctx);
                ctx.options_mut(|options| options.max_passes = 1.try_into().unwrap());
                shortcut_editor_frame(&mut app, &ctx, vec![]);
                if batched {
                    shortcut_editor_frame(&mut app, &ctx, events.clone());
                } else {
                    for event in events.clone() {
                        shortcut_editor_frame(&mut app, &ctx, vec![event]);
                        drain_ordered_input(&mut app, &ctx);
                    }
                }
                drain_ordered_input(&mut app, &ctx);
                assert_eq!(ctx.options(|options| options.max_passes.get()), 1);
                if case == 0 {
                    assert_eq!(
                        app.session[0].content, "**[AB](https://)**",
                        "native Ctrl+K must insert a link, not delete the paragraph"
                    );
                }
                results.push(shortcut_history(&mut app));
            }
            assert_eq!(
                results[1], results[0],
                "mode={mode:?} case={case} events={events:?}"
            );
        }
    }
}

#[test]
fn ordered_shortcuts_bound_passes_and_preserve_new_input_after_overflow() {
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        let mut results = Vec::new();
        for batched in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let mut app = isolated_app(directory.path());
            app.new_document();
            app.state.view_mode = mode;
            app.session[0].content = "AB".into();
            app.session[0].update_after_edit();
            app.queue_editor_selection(1..1);
            let ctx = Context::default();
            install_fonts(&ctx);
            shortcut_editor_frame(&mut app, &ctx, vec![]);
            let events = (0..19)
                .flat_map(|_| [command_key(Key::B), egui::Event::Text("中".into())])
                .collect::<Vec<_>>();
            if batched {
                let output = shortcut_editor_frame(&mut app, &ctx, events);
                assert_eq!(
                    output.platform_output.num_completed_passes,
                    MAX_ORDERED_INPUT_PASSES
                );
                assert!(app.ordered_input_pass.is_some());
            } else {
                for event in events {
                    shortcut_editor_frame(&mut app, &ctx, vec![event]);
                }
            }
            shortcut_editor_frame(&mut app, &ctx, vec![egui::Event::Text("尾".into())]);
            drain_ordered_input(&mut app, &ctx);
            assert_eq!(app.session[0].content.matches('中').count(), 19);
            assert_eq!(app.session[0].content.matches('尾').count(), 1);
            results.push(shortcut_history(&mut app));
        }
        assert_eq!(results[1], results[0], "mode={mode:?}");
    }
}

fn shortcut_raw_frame(
    app: &mut RuporaApp,
    ctx: &Context,
    mut raw: egui::RawInput,
    visible: bool,
) -> egui::FullOutput {
    raw.viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .minimized = Some(!visible);
    raw.screen_rect = Some(egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(1000.0, 800.0),
    ));
    eframe::App::raw_input_hook(app, ctx, &mut raw);
    ctx.run_ui(raw, |ui| {
        let mut frame = Frame::_new_kittest();
        eframe::App::logic(app, ctx, &mut frame);
        if visible {
            eframe::App::ui(app, ui, &mut frame);
        }
    })
}

#[test]
fn ordered_shortcuts_wait_for_visible_editor_before_acknowledging_input() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    app.session[0].content = "AB".into();
    app.session[0].update_after_edit();
    app.queue_editor_selection(1..1);
    let ctx = Context::default();
    install_fonts(&ctx);
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    shortcut_raw_frame(
        &mut app,
        &ctx,
        egui::RawInput {
            events: vec![
                egui::Event::Text("中".into()),
                command_key(Key::B),
                egui::Event::Text("文".into()),
            ],
            ..Default::default()
        },
        false,
    );
    assert_eq!(app.session[0].content, "AB");
    assert!(app.ordered_input_pass.as_ref().unwrap().stage.is_some());
    // A loss of native focus is later than the already received editor input.
    shortcut_raw_frame(
        &mut app,
        &ctx,
        egui::RawInput {
            focused: false,
            events: vec![egui::Event::WindowFocused(false)],
            ..Default::default()
        },
        false,
    );
    assert_eq!(app.session[0].content, "AB");
    for _ in 0..100 {
        shortcut_raw_frame(
            &mut app,
            &ctx,
            egui::RawInput {
                focused: false,
                ..Default::default()
            },
            false,
        );
    }
    assert_eq!(
        app.ordered_raw_input.len(),
        1,
        "empty unfocused frames must not grow the queue"
    );
    for x in 0..100 {
        shortcut_raw_frame(
            &mut app,
            &ctx,
            egui::RawInput {
                focused: false,
                events: vec![egui::Event::PointerMoved(egui::pos2(x as f32, 700.0))],
                ..Default::default()
            },
            false,
        );
    }
    assert_eq!(
        app.ordered_raw_input.len(),
        2,
        "hover packets coalesce without dropping the focus transition"
    );
    for event in [
        egui::Event::PointerButton {
            pos: egui::pos2(900.0, 700.0),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::PointerMoved(egui::pos2(901.0, 701.0)),
        egui::Event::PointerMoved(egui::pos2(902.0, 702.0)),
        egui::Event::PointerButton {
            pos: egui::pos2(902.0, 702.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        },
    ] {
        shortcut_raw_frame(
            &mut app,
            &ctx,
            egui::RawInput {
                focused: false,
                events: vec![event],
                ..Default::default()
            },
            false,
        );
    }
    assert_eq!(
        app.ordered_raw_input.len(),
        6,
        "drag motion must retain its native packets"
    );
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session[0].content, "A中**文**B");
    drain_ordered_input(&mut app, &ctx);
    assert_eq!(app.session[0].content, "A中**文**B");
}

#[test]
fn ordered_shortcuts_do_not_drain_root_input_from_child_viewports() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.queue_editor_selection(0..0);
    let ctx = Context::default();
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    shortcut_editor_frame(&mut app, &ctx, vec![command_key(Key::Z); 12]);
    let remaining = app.ordered_input_pass.as_ref().unwrap().remaining.len();
    let mut child = egui::RawInput {
        viewport_id: egui::ViewportId::from_hash_of("child"),
        events: vec![egui::Event::Text("child".into())],
        ..Default::default()
    };
    eframe::App::raw_input_hook(&mut app, &ctx, &mut child);
    assert_eq!(child.events, vec![egui::Event::Text("child".into())]);
    assert_eq!(
        app.ordered_input_pass.as_ref().unwrap().remaining.len(),
        remaining
    );
    assert!(app.ordered_raw_input.is_empty());
}

#[test]
fn ordered_shortcuts_replay_close_once_after_pending_input_finishes() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.queue_editor_selection(0..0);
    let ctx = Context::default();
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    shortcut_editor_frame(&mut app, &ctx, vec![command_key(Key::Z); 12]);
    assert!(app.ordered_input_pass.is_some());
    let mut close = egui::RawInput::default();
    close
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    let output = shortcut_raw_frame(&mut app, &ctx, close, true);
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|command| matches!(command, ViewportCommand::CancelClose))
    );
    assert!(!app.allow_close);
    for expected in [
        ViewportCommand::Minimized(false),
        ViewportCommand::Visible(true),
        ViewportCommand::Focus,
    ] {
        assert!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&expected)
        );
    }
    let mut raw = egui::RawInput::default();
    eframe::App::raw_input_hook(&mut app, &ctx, &mut raw);
    let output = ctx.run_ui(raw, |ui| {
        let mut frame = Frame::_new_kittest();
        eframe::App::logic(&mut app, &ctx, &mut frame);
        eframe::App::ui(&mut app, ui, &mut frame);
        if ctx.current_pass_index() == 0 {
            ctx.request_discard("exercise close acknowledgement across passes");
        }
    });
    assert!(app.allow_close);
    assert_eq!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .filter(|command| matches!(command, ViewportCommand::Close))
            .count(),
        1
    );
    let output = shortcut_editor_frame(&mut app, &ctx, vec![]);
    assert!(
        !output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|command| matches!(command, ViewportCommand::Close))
    );
    assert!(app.ordered_raw_input.is_empty());
}

#[test]
fn ordered_shortcuts_shell_barriers_preserve_document_ownership() {
    let events = vec![
        egui::Event::Text("中".into()),
        command_key(Key::B),
        command_key(Key::N),
        egui::Event::Text("新".into()),
        command_key(Key::I),
        egui::Event::Text("尾".into()),
    ];
    let mut results = Vec::new();
    for batched in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.state.view_mode = ViewMode::Edit;
        app.session[0].content = "AB".into();
        app.session[0].update_after_edit();
        app.queue_editor_selection(1..1);
        let ctx = Context::default();
        install_fonts(&ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        if batched {
            shortcut_editor_frame(&mut app, &ctx, events.clone());
            drain_ordered_input(&mut app, &ctx);
        } else {
            for event in events.clone() {
                shortcut_editor_frame(&mut app, &ctx, vec![event]);
                drain_ordered_input(&mut app, &ctx);
            }
        }
        results.push(
            app.session
                .documents()
                .iter()
                .map(|document| document.content.clone())
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(results[1], results[0]);
    assert_eq!(results[1][0], "A中****B");
}

fn wheel_event() -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -5.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn mixed_order_conflict_action_cannot_follow_a_switch_to_a_different_file() {
    use egui::accesskit::{Action, ActionRequest, TreeId};
    for switch_first in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        for name in ["one.md", "two.md"] {
            let path = directory.path().join(name);
            fs::write(&path, name).unwrap();
            app.session.insert(Document::open(&path).unwrap());
            fs::write(&path, "external").unwrap();
            app.external_changes
                .mark_conflict(app.session.active_id().unwrap());
        }
        app.restore_active_view_state();
        let ctx = Context::default();
        ctx.enable_accesskit();
        install_fonts(&ctx);
        let tree = shortcut_editor_frame(&mut app, &ctx, vec![])
            .platform_output
            .accesskit_update
            .unwrap();
        let click = |label| {
            egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: tree
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label() == Some(label))
                    .unwrap()
                    .0,
                data: None,
            })
        };
        let mut events = vec![click("三方合并"), click("one.md")];
        if switch_first {
            events.reverse();
        }
        shortcut_editor_frame(&mut app, &ctx, events);
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(app.session.active_index(), Some(0));
        assert_eq!(app.session[0].content, "one.md");
        // Starting a review no longer commits a merge. A subsequent switch
        // invalidates it, and a stale action cannot open a review on one.md.
        assert_eq!(app.session[1].content, "two.md");
        assert!(!app.reviews.active(), "switch_first = {switch_first}");
        for document in app.session.documents() {
            assert!(app.external_changes.has_conflict(document.id()));
            assert_eq!(
                fs::read_to_string(document.path.as_ref().unwrap()).unwrap(),
                "external"
            );
        }
    }
}

#[test]
fn mixed_order_hidden_tail_waits_for_the_editor() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.queue_editor_selection(0..0);
    let ctx = Context::default();
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    shortcut_editor_frame(
        &mut app,
        &ctx,
        vec![wheel_event(), egui::Event::Text("尾".into())],
    );
    for _ in 0..3 {
        shortcut_raw_frame(&mut app, &ctx, egui::RawInput::default(), false);
        assert!(app.session[0].content.is_empty());
    }
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    drain_ordered_input(&mut app, &ctx);
    assert_eq!(app.session[0].content, "尾");
}

#[test]
fn mixed_order_hidden_close_resumes_before_closing_once() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.queue_editor_selection(0..0);
    let ctx = Context::default();
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    let mut raw = egui::RawInput {
        events: vec![egui::Event::Text("前".into())],
        ..Default::default()
    };
    raw.viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    let output = shortcut_raw_frame(&mut app, &ctx, raw, false);
    let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
    for expected in [
        ViewportCommand::CancelClose,
        ViewportCommand::Minimized(false),
        ViewportCommand::Visible(true),
        ViewportCommand::Focus,
    ] {
        assert!(commands.contains(&expected), "{expected:?}");
    }
    assert!(app.session[0].content.is_empty());
    app.allow_close = true;
    let mut count = 0;
    for _ in 0..5 {
        let output = shortcut_editor_frame(&mut app, &ctx, vec![]);
        for command in &output.viewport_output[&egui::ViewportId::ROOT].commands {
            if matches!(command, ViewportCommand::Close) {
                assert_eq!(app.session[0].content, "前");
                count += 1;
            }
        }
    }
    assert_eq!(count, 1);
}

#[test]
fn mixed_order_drop_opens_file_after_typing_once() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("dropped.md");
    fs::write(&path, "磁盘").unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.queue_editor_selection(0..0);
    let ctx = Context::default();
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    let raw = egui::RawInput {
        events: vec![egui::Event::Text("原文".into())],
        dropped_files: vec![egui::DroppedFile {
            path: Some(path.clone()),
            ..Default::default()
        }],
        ..Default::default()
    };
    shortcut_raw_frame(&mut app, &ctx, raw, true);
    drain_ordered_input(&mut app, &ctx);
    assert_eq!(app.session.active_index(), Some(1));
    assert_eq!(app.session[0].content, "原文");
    assert_eq!(app.session[1].content, "磁盘");
    assert_eq!(fs::read_to_string(&path).unwrap(), "磁盘");
    assert!(!app.session[1].can_undo());
    app.activate_document(0);
    assert_eq!(app.active_selection(0), 2..2);
    app.undo_active();
    assert!(app.session[0].content.is_empty());
}

#[test]
fn repeated_find_navigation_keeps_keyboard_input_out_of_the_document_until_escape() {
    let key = |key, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.state.view_mode = mode;
        app.session[0].content = "🙂甲乙\n\n甲乙".into();
        app.session[0].update_after_edit();
        let original = app.session[0].snapshot();
        app.queue_editor_selection(0..0);
        let ctx = Context::default();
        install_fonts(&ctx);
        let send = |app: &mut RuporaApp, events| {
            shortcut_editor_frame(app, &ctx, events);
            drain_ordered_input(app, &ctx);
        };
        send(&mut app, vec![]);
        send(&mut app, vec![command_key(Key::F)]);
        let field = ctx.memory(|mem| mem.focused()).expect("find field");
        send(&mut app, vec![egui::Event::Text("甲乙".into())]);
        for (trigger, expected) in [
            (key(Key::Enter, egui::Modifiers::NONE), 1..3),
            (key(Key::Enter, egui::Modifiers::NONE), 5..7),
            (key(Key::Enter, egui::Modifiers::SHIFT), 1..3),
            (key(Key::F3, egui::Modifiers::SHIFT), 5..7),
        ] {
            send(&mut app, vec![trigger]);
            assert_eq!(app.session[0].snapshot(), original, "{mode:?}");
            assert_eq!(app.active_selection(0), expected, "{mode:?}");
            assert_eq!(ctx.memory(|mem| mem.focused()), Some(field), "{mode:?}");
        }
        send(&mut app, vec![command_key(Key::H)]);
        send(&mut app, vec![egui::Event::Text("替换词".into())]);
        assert_eq!(app.replace_query, "替换词");
        assert_eq!(app.find_query, "甲乙");
        assert_eq!(app.session[0].snapshot(), original);
        send(&mut app, vec![key(Key::Escape, egui::Modifiers::NONE)]);
        assert!(!app.find_open);
        assert_eq!(
            ctx.memory(|mem| mem.focused()),
            app.editor_surface.widget_id()
        );
        assert_eq!(app.active_selection(0), 5..7);
        send(&mut app, vec![egui::Event::Text("新".into())]);
        assert_eq!(app.session[0].content, "🙂甲乙\n\n新", "{mode:?}");
        app.undo_active();
        assert_eq!(app.session[0].content, original.text());
        assert!(!app.session[0].can_undo());
    }
}

#[test]
fn enter_in_replace_field_does_one_edit_per_press_and_preserves_feedback() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.session[0].content = "书店🙂书店".into();
    app.session[0].update_after_edit();
    app.find_query = "书店".to_owned();
    app.replace_query = "书屋".to_owned();
    app.queue_editor_selection(0..2);
    app.open_find(FindField::Replacement);
    let ctx = Context::default();
    install_fonts(&ctx);
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    for repeat in [false, true] {
        let enter = egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            modifiers: egui::Modifiers::NONE,
            pressed: true,
            repeat,
        };
        shortcut_editor_frame(&mut app, &ctx, vec![enter]);
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(app.session[0].content, "书屋🙂书店");
        assert_eq!(app.active_selection(0), 3..5);
        assert_eq!(app.status, "已替换 1 处");
        assert!(ctx.memory(|mem| mem.has_focus(FindField::Replacement.id())));
    }
    app.undo_active();
    assert_eq!(app.session[0].content, "书店🙂书店");
    assert!(!app.session[0].can_undo());
}

#[test]
fn find_controls_fit_the_minimum_window_beside_a_wide_library() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.open_find(FindField::Replacement);
    app.find_query = "很长的查找词🙂".repeat(40);
    app.replace_query = "替换".repeat(40);
    let ctx = Context::default();
    ctx.enable_accesskit();
    install_fonts(&ctx);
    for dark in [false, true] {
        app.state.dark = dark;
        apply_theme(&ctx, dark);
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(820.0, 560.0),
                )),
                ..Default::default()
            },
            |ui| {
                Panel::left("wide-library")
                    .exact_size(320.0)
                    .show(ui, |_| {});
                app.find_bar(ui);
            },
        );
        let tree = output.platform_output.accesskit_update.unwrap();
        let mut bounds = Vec::new();
        for name in [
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
            let node = tree
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.label() == Some(name)
                        && (name != "替换" || node.role() == egui::accesskit::Role::Button)
                })
                .unwrap_or_else(|| panic!("missing {name}"));
            let rect = node.1.bounds().unwrap();
            assert!(rect.x0 >= 320.0 && rect.x1 <= 820.0, "{name}: {rect:?}");
            for previous in &bounds {
                assert!(
                    rect.intersect(*previous).area() <= 0.0,
                    "{name}: {rect:?} {previous:?}"
                );
            }
            bounds.push(rect);
        }
    }
}

#[test]
fn mixed_order_find_query_and_enter_do_not_replace_a_match() {
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.state.view_mode = mode;
        app.session[0].content = "A B".into();
        app.session[0].update_after_edit();
        app.queue_editor_selection(0..0);
        let ctx = Context::default();
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        shortcut_editor_frame(&mut app, &ctx, vec![command_key(Key::F)]);
        drain_ordered_input(&mut app, &ctx);
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Text("a".into()),
                egui::Event::Key {
                    key: Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(app.find_query, "a", "{mode:?}");
        assert_eq!(app.session[0].content, "A B", "{mode:?}");
        assert_eq!(app.active_selection(0), 0..1);
        assert!(!app.session[0].can_undo());
    }
}

#[test]
fn mixed_order_large_keyboard_run_after_scroll_stays_batched() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.queue_editor_selection(0..0);
    let ctx = Context::default();
    install_fonts(&ctx);
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    let mut events = vec![wheel_event()];
    for _ in 0..40 {
        events.extend([command_key(Key::B), egui::Event::Text("文".into())]);
    }
    shortcut_editor_frame(&mut app, &ctx, events);
    assert!(app.ordered_raw_input.len() < 8);
    drain_ordered_input(&mut app, &ctx);
    assert_eq!(app.session[0].content.matches('文').count(), 40);
}

#[test]
fn failed_draft_backup_survives_status_updates_and_can_be_retried_from_the_footer() {
    use egui::accesskit::{Action, ActionRequest, TreeId};

    let directory = tempfile::tempdir().unwrap();
    let blocked = directory.path().join("backup");
    fs::write(&blocked, "file, not directory").unwrap();
    let mut app = isolated_app(directory.path());
    app.recovery_store = RecoveryStore::at(blocked.join("recovery.json"));
    app.new_document();
    app.insert_text("仍在编辑🙂", EditKind::Typing);
    app.save_recovery_snapshot();
    assert!(app.recovery_error.is_some());
    app.new_document();
    let status = app.status.clone();
    let ctx = Context::default();
    ctx.enable_accesskit();
    install_fonts(&ctx);
    let frame = |app: &mut RuporaApp, events| {
        editor_frame_at_size(app, &ctx, events, egui::vec2(820.0, 560.0))
            .platform_output
            .accesskit_update
            .unwrap()
    };
    let tree = frame(&mut app, vec![]);
    let (id, node) = tree
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("草稿备份异常 · 重试"))
        .unwrap();
    assert!(node.description().unwrap().contains("手动保存"));
    assert!(node.bounds().unwrap().x1 <= 820.0);
    assert_eq!(app.status, status);
    let retry = egui::Event::AccessKitActionRequest(ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: *id,
        data: None,
    });
    frame(&mut app, vec![retry.clone()]);
    poll_timed_recovery(&mut app);
    assert!(app.recovery_error.is_some());
    assert_eq!(fs::read_to_string(&blocked).unwrap(), "file, not directory");
    fs::remove_file(&blocked).unwrap();
    fs::create_dir(&blocked).unwrap();
    frame(&mut app, vec![retry]);
    poll_timed_recovery(&mut app);
    assert!(app.recovery_error.is_none());
    assert!(
        !frame(&mut app, vec![])
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some("草稿备份异常 · 重试"))
    );
    assert_eq!(app.recovery_store.load().unwrap()[0].content, "仍在编辑🙂");
    assert!(app.session[0].dirty);
}

#[test]
fn an_explicit_checkpoint_is_retained_behind_an_older_background_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    app.new_document();
    app.insert_text("原稿", EditKind::Other);
    start_timed_recovery(&mut app);
    app.insert_text("修订", EditKind::Other);
    app.schedule_recovery_snapshot();
    // The previous job is still owned by the store. Do not wait in the UI.
    assert!(app.recovery_store.writing());
    poll_timed_recovery(&mut app);
    assert_eq!(app.recovery_store.load().unwrap()[0].content, "原稿修订");
    assert!(app.session[0].dirty);
}

#[test]
fn narrow_shelf_saves_both_edited_files_by_pointer_or_accessibility_action() {
    use egui::accesskit::{Action, ActionRequest, TreeId};

    for dark in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("编辑笔记.md");
        let second = directory.path().join("雨后散步.md");
        fs::write(&first, "甲").unwrap();
        fs::write(&second, "乙").unwrap();
        let mut app = isolated_app(directory.path());
        app.state.dark = dark;
        app.state.view_mode = ViewMode::Split;
        app.state.show_outline = true;
        app.open_paths([first.clone(), second.clone()]);
        let ctx = Context::default();
        ctx.enable_accesskit();
        install_fonts(&ctx);
        apply_theme(&ctx, dark);
        let frame = |app: &mut RuporaApp, events| {
            editor_frame_at_size(app, &ctx, events, egui::vec2(820.0, 560.0))
                .platform_output
                .accesskit_update
                .unwrap()
        };
        let save_button = |tree: &egui::accesskit::TreeUpdate| {
            tree.nodes
                .iter()
                .find(|(_, node)| node.label() == Some("全部保存 · 2"))
                .map(|(id, node)| (*id, node.bounds().unwrap()))
        };
        app.queue_editor_selection(1..1);
        frame(&mut app, vec![]);
        frame(&mut app, vec![egui::Event::Text("。".into())]);
        assert!(save_button(&frame(&mut app, vec![])).is_none());
        app.cycle_document(true);
        app.queue_editor_selection(1..1);
        frame(&mut app, vec![]);
        frame(&mut app, vec![egui::Event::Text("🙂".into())]);
        let tree = frame(&mut app, vec![]);
        let (target_node, bounds) = save_button(&tree).unwrap();
        let header = tree
            .nodes
            .iter()
            .find(|(_, n)| n.value() == Some("正在编辑"))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        assert!(
            header.x1 <= bounds.x0 && bounds.x1 <= 208.0,
            "{header:?} {bounds:?}"
        );
        let events = if dark {
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node,
                data: None,
            })]
        } else {
            let pos = egui::pos2(
                (bounds.x0 + bounds.x1) as f32 / 2.0,
                (bounds.y0 + bounds.y1) as f32 / 2.0,
            );
            let click = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            vec![egui::Event::PointerMoved(pos), click(true), click(false)]
        };
        frame(&mut app, events);
        drain_ordered_input(&mut app, &ctx);
        assert!(save_button(&frame(&mut app, vec![])).is_none());
        assert_eq!(app.session.active_index(), Some(0));
        assert_eq!(app.active_selection(0), 2..2);
        assert_eq!(fs::read_to_string(first).unwrap(), "甲🙂");
        assert_eq!(fs::read_to_string(second).unwrap(), "乙。");
        assert!(app.session.dirty_ids().is_empty());
        assert!(!directory.path().join("recovery.json").exists());
    }
}

#[test]
fn typing_before_sidebar_click_stays_in_the_original_document() {
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.new_document();
        app.state.view_mode = mode;
        app.session[1].content = "AB".into();
        app.session[1].update_after_edit();
        app.queue_editor_selection(1..1);
        let ctx = Context::default();
        ctx.enable_accesskit();
        install_fonts(&ctx);
        let output = shortcut_editor_frame(&mut app, &ctx, vec![]);
        let title = app.session[0].title();
        let tree = output.platform_output.accesskit_update.unwrap();
        let bounds = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(title.as_str()))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        let pos = egui::pos2(
            (bounds.x0 + bounds.x1) as f32 / 2.0,
            (bounds.y0 + bounds.y1) as f32 / 2.0,
        );
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Text("中".into()),
                egui::Event::PointerMoved(pos),
                click(true),
                click(false),
            ],
        );
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(app.session.active_index(), Some(0), "{mode:?}");
        assert_eq!(
            app.session[1].content, "A中B",
            "{mode:?} target {:?}",
            app.session[0].content
        );
        assert!(app.session[0].content.is_empty());
        assert!(!app.session[0].can_undo());
        app.activate_document(1);
        assert_eq!(app.active_selection(1), 2..2);
        app.undo_active();
        assert_eq!(app.session[1].content, "AB");
    }
}

#[test]
fn typing_before_save_with_scroll_reaches_disk() {
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("save.md");
        fs::write(&path, "AB").unwrap();
        let mut app = isolated_app(directory.path());
        app.session.insert(Document::open(&path).unwrap());
        app.restore_active_view_state();
        app.state.view_mode = mode;
        app.queue_editor_selection(1..1);
        let ctx = Context::default();
        install_fonts(&ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Text("中".into()),
                command_key(Key::S),
                wheel_event(),
            ],
        );
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(app.session[0].content, "A中B");
        assert_eq!(fs::read_to_string(&path).unwrap(), "A中B", "{mode:?}");
        assert!(!app.session[0].dirty);
    }
}

#[test]
fn mixed_order_click_and_save_target_the_document_at_the_time_of_the_command() {
    use egui::accesskit::{Action, ActionRequest, TreeId};
    for hide_at in [None, Some(0), Some(1)] {
        for by_keyboard in [false, true] {
            for save_first in [false, true] {
                let directory = tempfile::tempdir().unwrap();
                // Temp paths can be aliases (macOS /var, Windows short paths).
                let via = directory.path().join("alias");
                fs::create_dir(&via).unwrap();
                let paths = ["one.md", "two.md"].map(|p| via.join("..").join(p));
                let mut app = isolated_app(directory.path());
                for path in &paths {
                    fs::write(path, "disk").unwrap();
                    app.session.insert(Document::open(path).unwrap());
                }
                app.restore_active_view_state();
                for doc in app.session.documents_mut() {
                    doc.edit(EditKind::Other, None, |text| {
                        text.push_str("编辑");
                        None
                    });
                }
                let ctx = Context::default();
                ctx.enable_accesskit();
                install_fonts(&ctx);
                let tree = shortcut_editor_frame(&mut app, &ctx, vec![])
                    .platform_output
                    .accesskit_update
                    .unwrap();
                let (id, node) = tree
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label() == Some("one.md，未保存"))
                    .unwrap();
                let mut events = if by_keyboard {
                    let focus = egui::Event::AccessKitActionRequest(ActionRequest {
                        action: Action::Focus,
                        target_tree: TreeId::ROOT,
                        target_node: *id,
                        data: None,
                    });
                    let tree = shortcut_editor_frame(&mut app, &ctx, vec![focus])
                        .platform_output
                        .accesskit_update
                        .unwrap();
                    assert_eq!(tree.focus, *id);
                    vec![egui::Event::Key {
                        key: Key::Enter,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }]
                } else {
                    let b = node.bounds().unwrap();
                    let pos = egui::pos2((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5);
                    let button = |pressed| egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    };
                    vec![egui::Event::PointerMoved(pos), button(true), button(false)]
                };
                events.insert(
                    if save_first { 0 } else { events.len() },
                    command_key(Key::S),
                );
                if hide_at == Some(1) {
                    events.insert(0, wheel_event());
                }
                shortcut_raw_frame(
                    &mut app,
                    &ctx,
                    egui::RawInput {
                        events,
                        ..Default::default()
                    },
                    hide_at != Some(0),
                );
                if hide_at.is_some() {
                    for _ in 0..3 {
                        shortcut_raw_frame(&mut app, &ctx, egui::RawInput::default(), false);
                    }
                }
                shortcut_editor_frame(&mut app, &ctx, vec![]);
                drain_ordered_input(&mut app, &ctx);
                assert_eq!(
                    app.session.active_index(),
                    Some(0),
                    "keyboard={by_keyboard} save_first={save_first} hide_at={hide_at:?}"
                );
                // A checkpoint started on minimize can move even a tiny
                // save to the background. Check the target before polling.
                let target = usize::from(save_first);
                if app.saves.busy() {
                    assert!(app.saves.pending(app.session[target].id()));
                    assert!(!app.saves.pending(app.session[1 - target].id()));
                }
                save_tests::settle(&mut app);
                let drafts = app.recovery_store.load().unwrap();
                assert_eq!(drafts.len(), 1);
                let pending = 1 - target;
                assert_eq!(drafts[0].path, app.session[pending].path);
                assert_eq!(
                    drafts[0].path.as_ref().unwrap().canonicalize().unwrap(),
                    paths[pending].canonicalize().unwrap()
                );
                assert_eq!(drafts[0].content, "disk编辑");
                for (i, path) in paths.iter().enumerate() {
                    let saved = i == target;
                    assert_eq!(
                        fs::read_to_string(path).unwrap(),
                        if saved { "disk编辑" } else { "disk" },
                        "keyboard={by_keyboard} save_first={save_first} hide_at={hide_at:?} doc={i}"
                    );
                    assert_eq!(app.session[i].dirty, !saved);
                }
            }
        }
    }
}

#[test]
fn mixed_order_formatting_with_visible_find_bar_follows_editor_focus() {
    for mode in [ViewMode::Hybrid, ViewMode::Edit, ViewMode::Split] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.state.view_mode = mode;
        app.find_open = true;
        app.session[0].content = "AB".into();
        app.session[0].update_after_edit();
        app.queue_editor_selection(1..1);
        let ctx = Context::default();
        install_fonts(&ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Text("中".into()),
                command_key(Key::B),
                egui::Event::Text("文".into()),
            ],
        );
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(app.session[0].content, "A中**文**B", "{mode:?}");
        assert_eq!(app.active_selection(0), 5..5);
        assert!(app.find_query.is_empty());
    }
}

#[test]
fn literal_code_emphasis_keeps_reverse_selection_and_reading_mode() {
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.state.view_mode = mode;
        app.session[0].content = "a `abc` b".into();
        app.session[0].update_after_edit();
        app.editor_surface
            .select_cursor(CCursorRange::two(CCursor::new(6), CCursor::new(3)));
        let ctx = Context::default();
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        let cursor = app.editor_surface.cursor().unwrap();
        assert_eq!(cursor.primary.index, CCursor::new(3).index);
        for key in [Key::B, Key::I] {
            shortcut_editor_frame(&mut app, &ctx, vec![command_key(key)]);
            drain_ordered_input(&mut app, &ctx);
            assert_eq!(
                app.editor_surface.cursor(),
                Some(cursor),
                "{mode:?}, {key:?}"
            );
            assert_ne!(app.status, "已应用 Markdown 格式");
        }
        app.execute(AppCommand::SetView(ViewMode::Preview));
        app.execute(AppCommand::Format(MarkdownCommand::Bold));
        assert_eq!(app.state.view_mode, ViewMode::Preview);
        assert!(!app.session[0].can_undo());
    }
}

#[test]
fn literal_code_emphasis_shortcuts_preserve_cursor_and_history() {
    for mode in [ViewMode::Hybrid, ViewMode::Edit, ViewMode::Split] {
        for (text, at) in [("```\n****\n```", 6), ("中 `****` 末", 5)] {
            let directory = tempfile::tempdir().unwrap();
            let mut app = isolated_app(directory.path());
            app.new_document();
            app.state.view_mode = mode;
            app.session[0].content = text.into();
            app.session[0].update_after_edit();
            app.queue_editor_selection(at..at);
            let ctx = Context::default();
            install_fonts(&ctx);
            shortcut_editor_frame(&mut app, &ctx, vec![]);
            let before = app.session[0].snapshot_token();
            for key in [Key::B, Key::I] {
                shortcut_editor_frame(&mut app, &ctx, vec![command_key(key)]);
                drain_ordered_input(&mut app, &ctx);
                assert_eq!(app.session[0].content, text, "{mode:?}, {key:?}");
                assert_eq!(app.active_selection(0), at..at, "{mode:?}, {key:?}");
                assert_eq!(app.session[0].snapshot_token(), before);
                assert!(!app.session[0].can_undo());
            }
        }
    }
}

#[test]
fn ordered_shortcuts_undo_precedes_save() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("ordered-save.md");
    fs::write(&path, "AB").unwrap();
    let mut app = isolated_app(directory.path());
    app.session.insert(Document::open(&path).unwrap());
    app.restore_active_view_state();
    app.state.view_mode = ViewMode::Edit;
    app.queue_editor_selection(1..1);
    let ctx = Context::default();
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    shortcut_editor_frame(&mut app, &ctx, vec![egui::Event::Text("中".into())]);
    shortcut_editor_frame(
        &mut app,
        &ctx,
        vec![command_key(Key::Z), command_key(Key::S)],
    );
    drain_ordered_input(&mut app, &ctx);
    assert_eq!(app.session[0].content, "AB");
    assert_eq!(fs::read_to_string(&path).unwrap(), "AB");
    assert!(!app.session[0].dirty);
}

#[test]
fn ordered_save_never_persists_unconfirmed_ime_preedit() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ime-save.md");
        fs::write(&path, "A🙂B").unwrap();
        let mut app = isolated_app(directory.path());
        app.session.insert(Document::open(&path).unwrap());
        app.restore_active_view_state();
        app.state.view_mode = mode;
        app.queue_editor_selection(1..1);
        let ctx = Context::default();
        install_fonts(&ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);

        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                text: "ni".into(),
                active_range_chars: Some(0..2),
            })],
        );
        assert_eq!(app.session[0].content, "A🙂B", "{mode:?}");
        shortcut_editor_frame(&mut app, &ctx, vec![command_key(Key::S)]);
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(fs::read(&path).unwrap(), "A🙂B".as_bytes(), "{mode:?}");
        assert_eq!(app.session[0].content, "A🙂B", "{mode:?}");
        assert!(!app.session[0].can_undo(), "{mode:?}");

        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![egui::Event::Ime(egui::ImeEvent::Commit("你".into()))],
        );
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(app.session[0].content, "A你🙂B", "{mode:?}");
        assert_eq!(fs::read(&path).unwrap(), "A🙂B".as_bytes(), "{mode:?}");
        shortcut_editor_frame(&mut app, &ctx, vec![command_key(Key::S)]);
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(fs::read(&path).unwrap(), "A你🙂B".as_bytes(), "{mode:?}");
        app.undo_active();
        assert_eq!(app.session[0].content, "A🙂B", "{mode:?}");
        app.redo_active();
        assert_eq!(app.session[0].content, "A你🙂B", "{mode:?}");
    }
}

#[test]
fn ordered_shortcuts_preserve_composition_and_escape_or_find_barriers() {
    for mode in [ViewMode::Edit, ViewMode::Hybrid] {
        for (case, events) in [
            vec![
                egui::Event::Ime(egui::ImeEvent::Preedit {
                    text: "ni".into(),
                    active_range_chars: Some(0..2),
                }),
                command_key(Key::B),
                egui::Event::Ime(egui::ImeEvent::Commit("你".into())),
            ],
            vec![
                egui::Event::Ime(egui::ImeEvent::Preedit {
                    text: "ni".into(),
                    active_range_chars: Some(0..2),
                }),
                command_key(Key::B),
                egui::Event::Ime(egui::ImeEvent::Commit("".into())),
            ],
            vec![
                egui::Event::Key {
                    key: Key::F3,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
                command_key(Key::B),
                egui::Event::Text("你".into()),
            ],
            vec![
                egui::Event::Key {
                    key: Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
                command_key(Key::B),
                egui::Event::Text("你".into()),
            ],
        ]
        .into_iter()
        .enumerate()
        {
            let mut results = Vec::new();
            for batched in [false, true] {
                let directory = tempfile::tempdir().unwrap();
                let mut app = isolated_app(directory.path());
                app.new_document();
                app.state.view_mode = mode;
                app.find_query = "B".into();
                app.session[0].content = "AB".into();
                app.session[0].update_after_edit();
                app.queue_editor_selection(1..1);
                let ctx = Context::default();
                install_fonts(&ctx);
                shortcut_editor_frame(&mut app, &ctx, vec![]);
                if batched {
                    shortcut_editor_frame(&mut app, &ctx, events.clone());
                } else {
                    for event in events.clone() {
                        shortcut_editor_frame(&mut app, &ctx, vec![event]);
                        drain_ordered_input(&mut app, &ctx);
                    }
                }
                drain_ordered_input(&mut app, &ctx);
                let history = shortcut_history(&mut app);
                if mode == ViewMode::Hybrid && case < 2 {
                    assert!(
                        history.iter().all(|(source, _, _)| !source.contains("ni")),
                        "preedit is not document history: {history:?}"
                    );
                    assert_eq!(history[0].0.matches('你').count(), usize::from(case == 0));
                    assert!(history.iter().any(|(source, _, _)| source == "AB"));
                }
                results.push(history);
            }
            assert_eq!(results[1], results[0], "mode={mode:?} case={case}");
        }
    }
}

#[test]
fn ordered_shortcuts_respect_configured_f3_before_find_fallback() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    app.state.key_bindings.bold = "F3".into();
    app.find_query = "B".into();
    app.session[0].content = "AB".into();
    app.session[0].update_after_edit();
    app.queue_editor_selection(1..1);
    let ctx = Context::default();
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    shortcut_editor_frame(
        &mut app,
        &ctx,
        vec![
            egui::Event::Text("中".into()),
            egui::Event::Key {
                key: Key::F3,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::Text("文".into()),
        ],
    );
    drain_ordered_input(&mut app, &ctx);
    assert_eq!(app.session[0].content, "A中**文**B");
}

#[test]
fn middle_format_shortcut_keeps_input_order_in_the_same_context_run() {
    let mut failures = Vec::new();
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        for (key, expected, caret) in [
            (Key::B, "A中**文**B", 5),
            (Key::I, "A中*文*B", 4),
            (Key::K, "A中[文](https://)B", 4),
        ] {
            for prefix in [
                egui::Event::Text("中".into()),
                egui::Event::Paste("中".into()),
                egui::Event::Ime(egui::ImeEvent::Commit("中".into())),
            ] {
                for batched in [false, true] {
                    let directory = tempfile::tempdir().unwrap();
                    let mut app = isolated_app(directory.path());
                    app.new_document();
                    app.state.view_mode = mode;
                    app.session[0].content = "AB".into();
                    app.session[0].update_after_edit();
                    app.queue_editor_selection(1..1);
                    let ctx = Context::default();
                    install_fonts(&ctx);
                    shortcut_editor_frame(&mut app, &ctx, vec![]);
                    let events = vec![
                        prefix.clone(),
                        command_key(key),
                        egui::Event::Text("文".into()),
                    ];
                    if batched {
                        let output = shortcut_editor_frame(&mut app, &ctx, events);
                        // IME confirmation has its own transaction boundary
                        // before the format command; all stages still finish
                        // within this native frame.
                        let expected_passes = if matches!(prefix, egui::Event::Ime(_)) {
                            3
                        } else {
                            2
                        };
                        assert_eq!(output.platform_output.num_completed_passes, expected_passes);
                        assert!(app.ordered_input_pass.is_none());
                    } else {
                        for event in events {
                            shortcut_editor_frame(&mut app, &ctx, vec![event]);
                        }
                    }
                    let actual = (&app.session[0].content, app.active_selection(0));
                    if actual != (&expected.to_owned(), caret..caret) {
                        failures.push(format!("mode={mode:?} key={key:?} prefix={prefix:?} batched={batched} actual={actual:?} expected={expected:?}/{caret}"));
                    }
                    let edited = app.session[0].content.clone();
                    let selection = app.active_selection(0);
                    let mut undos = 0;
                    while app.session[0].can_undo() {
                        app.undo_active();
                        undos += 1;
                        assert!(undos <= 6);
                    }
                    assert_eq!(app.session[0].content, "AB");
                    for _ in 0..undos {
                        app.redo_active();
                    }
                    assert_eq!(app.session[0].content, edited);
                    assert_eq!(app.active_selection(0), selection);
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn middle_format_shortcuts_reserve_the_required_passes_even_with_budget_one() {
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        for multiple_commands in [false, true] {
            let mut outcomes = Vec::new();
            for max_passes in [1, 2] {
                let directory = tempfile::tempdir().unwrap();
                let mut app = isolated_app(directory.path());
                app.new_document();
                app.state.view_mode = mode;
                app.session[0].content = "AB".into();
                app.session[0].update_after_edit();
                app.queue_editor_selection(1..1);
                let ctx = Context::default();
                ctx.options_mut(|options| options.max_passes = max_passes.try_into().unwrap());
                install_fonts(&ctx);
                shortcut_editor_frame(&mut app, &ctx, vec![]);
                let mut events = vec![
                    egui::Event::Text("中".into()),
                    command_key(Key::B),
                    egui::Event::Text("文".into()),
                ];
                if multiple_commands {
                    events.extend([command_key(Key::I), egui::Event::Text("尾".into())]);
                }
                shortcut_editor_frame(&mut app, &ctx, events);
                assert!(app.ordered_input_pass.is_none());
                for character in if multiple_commands {
                    "中文尾"
                } else {
                    "中文"
                }
                .chars()
                {
                    assert_eq!(app.session[0].content.matches(character).count(), 1);
                }
                let source = app.session[0].content.clone();
                shortcut_editor_frame(&mut app, &ctx, vec![]);
                assert_eq!(app.session[0].content, source, "no next-frame replay");
                outcomes.push(source);
            }
            if multiple_commands {
                assert_eq!(
                    outcomes[0], outcomes[1],
                    "pass budget cannot change command semantics"
                );
            } else {
                assert_eq!(outcomes[0], "A中**文**B");
                assert_eq!(outcomes[1], "A中**文**B");
            }
        }
    }
}

#[test]
fn middle_format_shortcut_preserves_commit_and_following_ime_composition() {
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        for cancel in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let mut app = isolated_app(directory.path());
            app.new_document();
            app.state.view_mode = mode;
            app.session[0].content = "AB".into();
            app.session[0].update_after_edit();
            app.queue_editor_selection(1..1);
            let ctx = Context::default();
            install_fonts(&ctx);
            shortcut_editor_frame(&mut app, &ctx, vec![]);
            shortcut_editor_frame(
                &mut app,
                &ctx,
                vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                    text: "ni".into(),
                    active_range_chars: Some(0..2),
                })],
            );
            shortcut_editor_frame(
                &mut app,
                &ctx,
                vec![
                    egui::Event::Ime(egui::ImeEvent::Commit("中".into())),
                    command_key(Key::B),
                    egui::Event::Ime(egui::ImeEvent::Preedit {
                        text: "wen".into(),
                        active_range_chars: Some(0..3),
                    }),
                ],
            );
            assert!(app.ordered_input_pass.is_none());
            shortcut_editor_frame(
                &mut app,
                &ctx,
                vec![egui::Event::Ime(egui::ImeEvent::Commit(
                    if cancel { "" } else { "文" }.into(),
                ))],
            );
            assert_eq!(
                app.session[0].content,
                if cancel { "A中****B" } else { "A中**文**B" }
            );
        }
    }
}

#[test]
fn middle_format_shortcut_finishes_on_its_original_document() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.session[0].content = "AB".into();
    app.session[0].update_after_edit();
    app.new_document();
    app.session[1].content = "KEEP".into();
    app.session[1].update_after_edit();
    app.activate_document(0);
    app.queue_editor_selection(1..1);
    let ctx = Context::default();
    install_fonts(&ctx);
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 800.0),
            )),
            events: vec![
                egui::Event::Text("中".into()),
                command_key(Key::B),
                egui::Event::Text("文".into()),
            ],
            ..Default::default()
        },
        |ui| {
            let mut frame = Frame::_new_kittest();
            eframe::App::logic(&mut app, &ctx, &mut frame);
            eframe::App::ui(&mut app, ui, &mut frame);
            if ctx.current_pass_index() == 0 {
                assert!(app.ordered_input_pass.is_some());
                // Even an unexpected internal view change cannot redirect text.
                app.activate_document(1);
                app.close_document(0);
                app.next_recovery_write = Instant::now();
            }
        },
    );
    assert!(app.ordered_input_pass.is_none());
    assert_eq!(app.session[0].content, "A中**文**B");
    assert_eq!(app.session[1].content, "KEEP");
    assert_eq!(app.session.active_index(), Some(0));
    assert_eq!(app.active_selection(0), 5..5);
    assert!(
        app.next_recovery_write <= Instant::now(),
        "supplemental logic must not run recovery/background work"
    );
}

#[test]
fn trailing_format_shortcut_without_editor_focus_uses_immediate_route() {
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Preview] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.state.view_mode = ViewMode::Edit;
        app.session[0].content = "AB".into();
        app.session[0].update_after_edit();
        app.queue_editor_selection(1..1);
        let ctx = Context::default();
        install_fonts(&ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        app.state.view_mode = mode;
        ctx.memory_mut(|memory| memory.surrender_focus(app.editor_surface.widget_id().unwrap()));
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("中".into()), command_key(Key::B)],
        );
        assert_ne!(app.state.view_mode, ViewMode::Preview);
        assert_eq!(app.session[0].content, "A**中**B", "mode={mode:?}");
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        assert_eq!(
            app.session[0].content, "A**中**B",
            "no deferred command remains"
        );
    }
}

#[test]
fn middle_format_shortcut_keeps_window_and_pointer_events_on_the_original_route() {
    for scenario in [
        "popup",
        "find",
        "drag",
        "touch",
        "window-focus",
        "drop",
        "close",
    ] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.session[0].content = "AB".into();
        app.session[0].update_after_edit();
        app.queue_editor_selection(1..1);
        let ctx = Context::default();
        install_fonts(&ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        let mut input = egui::RawInput {
            events: vec![
                egui::Event::Text("中".into()),
                command_key(Key::B),
                egui::Event::Text("文".into()),
            ],
            ..Default::default()
        };
        match scenario {
            "popup" => egui::Popup::open_id(&ctx, egui::Id::new("existing-menu")),
            "find" => {
                app.open_find(FindField::Query);
            }
            "pointer" => input
                .events
                .push(egui::Event::PointerMoved(egui::pos2(900.0, 700.0))),
            "drag" => input.events.push(egui::Event::PointerButton {
                pos: egui::pos2(900.0, 700.0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }),
            "touch" => input.events.push(egui::Event::Touch {
                device_id: egui::TouchDeviceId(1),
                id: egui::TouchId(1),
                phase: egui::TouchPhase::Start,
                pos: egui::pos2(900.0, 700.0),
                force: None,
            }),
            "window-focus" => input.events.push(egui::Event::WindowFocused(false)),
            "drop" => input.dropped_files.push(egui::DroppedFile {
                path: Some(directory.path().join("drop.md")),
                ..Default::default()
            }),
            "close" => input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .events
                .push(egui::ViewportEvent::Close),
            _ => unreachable!(),
        }
        let output = ctx.run_ui(input, |_| {
            app.handle_shortcuts(&ctx);
            assert!(app.ordered_input_pass.is_none(), "scenario={scenario}");
            let text_events = ctx.input(|input| {
                input
                    .events
                    .iter()
                    .filter(|event| matches!(event, egui::Event::Text(_)))
                    .count()
            });
            assert_eq!(
                text_events, 2,
                "both text events must remain available: {scenario}"
            );
        });
        assert!(
            !output
                .platform_output
                .request_discard_reasons
                .iter()
                .any(|cause| cause.reason.contains("format shortcut"))
        );
    }
}

#[test]
fn trailing_format_does_not_replace_another_app_shortcut() {
    for new_document_position in [0, 1] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.session[0].content = "AB".into();
        app.session[0].update_after_edit();
        let mut events = vec![egui::Event::Text("中".into())];
        events.insert(
            new_document_position,
            egui::Event::Key {
                key: Key::N,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            },
        );
        events.push(egui::Event::Key {
            key: Key::B,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        });
        let ctx = Context::default();
        let _ = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |_| {
                app.handle_shortcuts(&ctx);
            },
        );
        assert_eq!(
            app.session.documents().len(),
            2,
            "earlier New command must retain its existing priority"
        );
        assert_eq!(app.session[0].content, "AB");
    }
}

#[test]
fn trailing_format_shortcuts_preserve_preceding_input_order() {
    fn draw(app: &mut RuporaApp, ctx: &Context, hybrid: bool, events: Vec<egui::Event>) {
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                app.handle_shortcuts(ctx);
                if hybrid {
                    app.hybrid_pane(ui, 0);
                } else {
                    app.edit_pane(ui, 0, None);
                }
            },
        );
    }
    let mut failures = Vec::new();
    for hybrid in [false, true] {
        for (key, wrapper) in [(Key::B, "****"), (Key::I, "**"), (Key::K, "[](https://)")] {
            for custom_binding in [false, true] {
                for prefix in [
                    egui::Event::Text("中".into()),
                    egui::Event::Paste("中".into()),
                    egui::Event::Ime(egui::ImeEvent::Commit("中".into())),
                    egui::Event::Key {
                        key: Key::ArrowRight,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ] {
                    let expected = if matches!(prefix, egui::Event::Key { .. }) {
                        format!("AB{wrapper}")
                    } else {
                        format!("A中{wrapper}B")
                    };
                    let mut outcomes = Vec::new();
                    for batched in [false, true] {
                        let directory = tempfile::tempdir().unwrap();
                        let mut app = isolated_app(directory.path());
                        app.new_document();
                        app.session[0].content = "AB".into();
                        app.session[0].update_after_edit();
                        app.queue_editor_selection(1..1);
                        if custom_binding {
                            app.state.key_bindings.bold = "Ctrl+Shift+B".into();
                            app.state.key_bindings.italic = "Ctrl+Shift+I".into();
                            app.state.key_bindings.link = "Ctrl+Shift+K".into();
                        }
                        let ctx = Context::default();
                        install_fonts(&ctx);
                        draw(&mut app, &ctx, hybrid, vec![]);
                        let events = vec![
                            prefix.clone(),
                            egui::Event::Key {
                                key,
                                physical_key: Some(key),
                                pressed: true,
                                repeat: false,
                                modifiers: egui::Modifiers {
                                    ctrl: true,
                                    command: true,
                                    shift: custom_binding,
                                    ..Default::default()
                                },
                            },
                        ];
                        if batched {
                            draw(&mut app, &ctx, hybrid, events);
                        } else {
                            for event in events {
                                draw(&mut app, &ctx, hybrid, vec![event]);
                            }
                        }
                        if app.session[0].content != expected {
                            failures.push(format!("hybrid={hybrid} key={key:?} custom_binding={custom_binding} prefix={prefix:?} batched={batched} expected={expected:?} actual={:?}", app.session[0].content));
                        }
                        let edited = app.session[0].content.clone();
                        let selection = app.active_selection(0);
                        let mut undo_count = 0;
                        while app.session[0].can_undo() {
                            app.undo_active();
                            undo_count += 1;
                            assert!(undo_count < 8);
                        }
                        assert_eq!(app.session[0].content, "AB");
                        for _ in 0..undo_count {
                            app.redo_active();
                        }
                        assert_eq!(app.session[0].content, edited);
                        assert_eq!(app.active_selection(0), selection);
                        outcomes.push((edited, selection));
                    }
                    if outcomes[0] != outcomes[1] {
                        failures.push(format!("hybrid={hybrid} key={key:?} prefix={prefix:?} separate={:?} batched={:?}", outcomes[0], outcomes[1]));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn document_canvases_keep_text_inside_narrow_panes_without_changing_source() {
    fn check(shape: &egui::Shape, clip: egui::Rect, mode: ViewMode, width: f32) {
        match shape {
            egui::Shape::Text(text) => {
                let bounds = text.galley.rect.translate(text.pos.to_vec2());
                assert!(
                    bounds.left() >= clip.left() - 1.0 && bounds.right() <= clip.right() + 1.0,
                    "{mode:?} width={width}: {:?} outside {clip:?}: {:?}",
                    bounds,
                    text.galley.job.text
                );
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    check(shape, clip, mode, width);
                }
            }
            _ => {}
        }
    }
    let source = "# 安静地写作\n\n中文 English 🙂 and a long paragraph which wraps across the available page width.\n\n```rust\nprintln!(\"中文代码 🙂\");\n```\n\nAFTER CODE";
    let context = Context::default();
    install_fonts(&context);
    apply_theme(&context, false);
    for mode in [ViewMode::Edit, ViewMode::Preview, ViewMode::Hybrid] {
        for width in [180.0, 340.0, 600.0] {
            let directory = tempfile::tempdir().unwrap();
            let mut app = isolated_app(directory.path());
            app.new_document();
            app.session[0].content = source.to_owned();
            app.session[0].update_after_edit();
            let output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 560.0),
                    )),
                    ..Default::default()
                },
                |ui| app.show_editor_pane(ui, 0, mode),
            );
            for shape in output.shapes {
                check(&shape.shape, shape.clip_rect, mode, width);
            }
            assert_eq!(app.session[0].content, source);
        }
    }
}

#[test]
fn split_document_surfaces_start_at_the_same_height() {
    fn collect(shape: &egui::Shape, tops: &mut [f32; 2]) {
        match shape {
            egui::Shape::Rect(rect) if rect.fill == app_palette(false).surface => {
                let column = usize::from(rect.rect.center().x > 450.0);
                tops[column] = tops[column].min(rect.rect.top());
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, tops);
                }
            }
            _ => {}
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.session[0].content = "# Heading\n\nText".to_owned();
    app.session[0].update_after_edit();
    let context = Context::default();
    install_fonts(&context);
    let output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 640.0),
            )),
            ..Default::default()
        },
        |ui| app.show_editor_pane(ui, 0, ViewMode::Split),
    );
    let mut tops = [f32::INFINITY; 2];
    for shape in output.shapes {
        collect(&shape.shape, &mut tops);
    }
    assert!(
        tops[0].is_finite() && tops[1].is_finite(),
        "both page surfaces must be painted"
    );
    assert!(
        (tops[0] - tops[1]).abs() <= 1.0,
        "split page tops differ: {tops:?}"
    );
}

#[test]
fn split_workspace_gives_space_back_to_text_without_forgetting_panel_widths() {
    use egui::containers::PanelState;

    for dark in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.state.dark = dark;
        app.state.view_mode = ViewMode::Split;
        app.state.show_sidebar = true;
        app.state.show_outline = true;
        let source = "# 河岸手记\n\nA**中文**🙂B\n\n## 傍晚\n\n灯光落在栏杆上。";
        app.insert_text(source, EditKind::Other);
        let at = source.split_once('中').unwrap().0.chars().count();
        app.queue_editor_selection(at..at + 2);
        let ctx = Context::default();
        ctx.enable_accesskit();
        install_fonts(&ctx);
        apply_theme(&ctx, dark);
        let frame = |app: &mut RuporaApp, width| {
            let size = egui::vec2(width, 560.0);
            editor_frame_at_size(app, &ctx, vec![], size);
            let output = editor_frame_at_size(app, &ctx, vec![], size);
            let tree = output.platform_output.accesskit_update.unwrap();
            for label in [
                "文稿架",
                "文档大纲",
                "分栏",
                "写作",
                "源码",
                "阅读",
                "保存",
                "更多操作",
            ] {
                let rect = tree
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        node.role() == egui::accesskit::Role::Button && node.label() == Some(label)
                    })
                    .unwrap_or_else(|| panic!("{width}: {label}"))
                    .1
                    .bounds()
                    .unwrap();
                assert!(
                    rect.x0 >= 0. && rect.x1 <= width as f64 && rect.y0 >= 0. && rect.y1 <= 560.,
                    "{label} {rect:?}"
                );
            }
            assert_eq!(app.active_selection(0), at..at + 2);
            let panel = |name: &str| {
                PanelState::load(&ctx, egui::Id::new(name))
                    .unwrap()
                    .outer_rect
            };
            let left = panel("documents");
            let right = panel("outline");
            (left.width(), right.width(), right.left() - left.right())
        };
        let wide = frame(&mut app, 1320.0);
        assert_eq!((wide.0, wide.1), (248.0, 208.0));
        for width in [1000.0, 900.0, 820.0, 880.0, 960.0, 1320.0] {
            let (shelf, outline, text) = frame(&mut app, width);
            assert!(shelf >= 192. && outline >= 160.);
            assert!(
                text >= 500.0_f32.min(width - 352.0),
                "{width}: {shelf}+{text}+{outline}"
            );
        }
        assert_eq!(frame(&mut app, 1320.0), wide);
        frame(&mut app, 820.0);
        editor_frame_at_size(
            &mut app,
            &ctx,
            vec![egui::Event::Text("新".into())],
            egui::vec2(820., 560.),
        );
        assert_eq!(app.session[0].content, source.replace("中文", "新"));
        app.undo_active();
        assert_eq!(app.session[0].content, source);
        assert_eq!(frame(&mut app, 1320.0), wide);
    }
}

#[test]
fn dragging_workspace_panels_keeps_the_released_width() {
    use egui::{Event, PointerButton, containers::PanelState};

    // Exercise individual events, motion batched with either button edge,
    // and a complete drag delivered in one native frame.
    for batch_size in 1..=4 {
        let source = if batch_size == 1 {
            ""
        } else {
            "# 中文标题🌿\n\n正文"
        };
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.session[0].content = source.into();
        app.session[0].update_after_edit();
        app.state.view_mode = ViewMode::Split;
        app.state.show_outline = true;
        let ctx = Context::default();
        install_fonts(&ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        for (name, sign) in [("documents", 1.0), ("outline", -1.0)] {
            let rect = || {
                PanelState::load(&ctx, egui::Id::new(name))
                    .unwrap()
                    .outer_rect
            };
            let panel = rect();
            let from = if sign > 0.0 {
                panel.right_center()
            } else {
                panel.left_center()
            };
            let to = from + egui::vec2(sign * 40.0, 0.0);
            let button = |pos, pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let events = [
                Event::PointerMoved(from),
                button(from, true),
                Event::PointerMoved(to),
                button(to, false),
            ];
            for batch in events.chunks(batch_size) {
                shortcut_editor_frame(&mut app, &ctx, batch.to_vec());
            }
            drain_ordered_input(&mut app, &ctx);
            shortcut_editor_frame(&mut app, &ctx, vec![]);
            assert_eq!(
                rect().width(),
                panel.width() + 40.0,
                "{name} batch_size={batch_size}"
            );
            // A window resize is not a second drag of the panel separator.
            editor_frame_at_size(&mut app, &ctx, vec![], egui::vec2(820.0, 560.0));
            assert_eq!(rect().width(), if sign > 0.0 { 192.0 } else { 160.0 });
            shortcut_editor_frame(&mut app, &ctx, vec![]);
            assert_eq!(
                rect().width(),
                panel.width() + 40.0,
                "{name} after restoring window, batch_size={batch_size}"
            );
            if name == "documents" {
                // A deliberate drag while clamped replaces the old preference.
                let narrow = egui::vec2(900., 560.);
                editor_frame_at_size(&mut app, &ctx, vec![], narrow);
                let start = rect().right_center();
                let end = start - egui::vec2(24., 0.);
                let drag = [
                    Event::PointerMoved(start),
                    button(start, true),
                    Event::PointerMoved(end),
                    button(end, false),
                ];
                for batch in drag.chunks(batch_size) {
                    editor_frame_at_size(&mut app, &ctx, batch.to_vec(), narrow);
                }
                drain_ordered_input(&mut app, &ctx);
                shortcut_editor_frame(&mut app, &ctx, vec![]);
                assert_eq!(rect().right(), end.x, "new width, batch_size={batch_size}");
            }
            assert_eq!(app.session[0].content, source);
        }
    }
}

#[test]
fn workspace_keeps_one_document_identity_and_one_switch_per_view() {
    use egui::accesskit::{Role, Toggled};

    for (width, dark) in [(520.0, false), (820.0, true), (1440.0, false)] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        let title = "长文稿标题与中文测试🙂边界上的文字不能挤掉关闭和视图按钮.md";
        let path = directory.path().join(title);
        app.session[0].path = Some(path.clone());
        app.session[0].dirty = true;
        app.state.recent_files.push(path.clone());
        let recent = ["甲", "乙"].map(|folder| directory.path().join(folder).join("README.md"));
        app.state.recent_files.extend(recent.clone());
        app.state.dark = dark;
        app.status = "已保存".to_owned();
        let context = Context::default();
        context.enable_accesskit();
        install_fonts(&context);
        apply_theme(&context, dark);
        let mut remaining = egui::Rect::NOTHING;
        let output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 560.0),
                )),
                ..Default::default()
            },
            |ui| {
                app.sidebar(ui);
                app.top_bar(ui);
                app.status_bar(ui);
                remaining = ui.available_rect_before_wrap();
            },
        );
        assert!(
            remaining.top() <= 61.0
                && remaining.height() >= 450.0
                && remaining.width() >= width - 322.0,
            "{remaining:?}"
        );
        let update = output.platform_output.accesskit_update.unwrap();
        let buttons = update
            .nodes
            .iter()
            .map(|(_, node)| node)
            .filter(|node| node.role() == Role::Button)
            .collect::<Vec<_>>();
        let button = |name: &str| {
            let matches = buttons
                .iter()
                .filter(|node| node.label() == Some(name))
                .collect::<Vec<_>>();
            assert_eq!(
                matches.len(),
                1,
                "{width} {name} {:?}",
                buttons.iter().map(|n| n.label()).collect::<Vec<_>>()
            );
            *matches[0]
        };
        for mode in ["写作", "源码", "分栏", "阅读"] {
            assert_eq!(
                button(mode).toggled(),
                Some(if mode == "写作" {
                    Toggled::True
                } else {
                    Toggled::False
                })
            );
        }
        assert_eq!(
            buttons
                .iter()
                .filter(|n| n.label().is_some_and(|l| l.starts_with(title)))
                .count(),
            1
        );
        for (folder, file) in ["甲", "乙"].into_iter().zip(recent) {
            let recent_file = button(&format!("README.md · {folder}"));
            assert_eq!(
                recent_file.description(),
                Some(file.to_string_lossy().as_ref())
            );
        }
        let active = button(&format!("{title}，未保存")).bounds().unwrap();
        let close = button(&format!("关闭 {}", path.display()))
            .bounds()
            .unwrap();
        let modes = button("写作").bounds().unwrap();
        assert!(
            active.x1 <= close.x0 && close.x1 <= modes.x0,
            "{width} {active:?}, {close:?}, {modes:?}"
        );
        assert!(button("更多操作").bounds().unwrap().x1 <= f64::from(width));
        assert!(
            !update
                .nodes
                .iter()
                .any(|(_, n)| n.value() == Some("开始新的文稿"))
        );
        let status = update
            .nodes
            .iter()
            .find_map(|(_, n)| (n.value() == Some("已保存")).then(|| n.bounds().unwrap()))
            .unwrap();
        assert!(
            status.x0 >= button("阅读").bounds().unwrap().x1
                && status.x1 <= f64::from(width)
                && status.y0 >= 512.0,
            "{status:?}"
        );
        assert!(active.y1 < 224.0, "library row expanded {active:?}");
        assert_eq!(button("文稿架").toggled(), Some(Toggled::True));
    }
}

#[test]
fn conflict_actions_fit_beside_the_widest_library() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("conflict.md");
    fs::write(&path, "original").unwrap();
    let mut app = isolated_app(directory.path());
    app.open_paths([path.clone()]);
    let id = app.session.active_id().unwrap();
    app.session[0].dirty = true;
    let ctx = Context::default();
    ctx.enable_accesskit();
    install_fonts(&ctx);
    apply_theme(&ctx, false);
    for missing in [false, true] {
        if missing {
            fs::remove_file(&path).unwrap();
        } else {
            fs::write(&path, "external change").unwrap();
        }
        app.external_changes = ExternalChanges::new(Instant::now() - Duration::from_secs(3));
        app.check_external_changes_if_due();
        assert!(app.external_changes.has_conflict(id));
        assert_eq!(app.external_changes.missing(id), missing);
        let mut remaining = egui::Rect::NOTHING;
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(820.0, 560.0),
                )),
                ..Default::default()
            },
            |ui| {
                Panel::left("wide-library")
                    .exact_size(320.0)
                    .show(ui, |_| {});
                app.external_change_bar(ui);
                remaining = ui.available_rect_before_wrap();
            },
        );
        let tree = output.platform_output.accesskit_update.unwrap();
        for name in ["从磁盘重新加载", "比较", "三方合并", "另存为…", "重新定位…"]
        {
            let button = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(name));
            if !missing && name == "重新定位…" {
                assert!(button.is_none());
                continue;
            }
            let node = &button.unwrap_or_else(|| panic!("missing {name}")).1;
            let needs_original = matches!(name, "从磁盘重新加载" | "比较" | "三方合并");
            assert_eq!(node.is_disabled(), missing && needs_original, "{name}");
            let rect = node.bounds().unwrap();
            assert!(
                rect.x0 >= 320.0 && rect.x1 <= 820.0 && rect.y1 <= f64::from(remaining.top()),
                "{name} {rect:?}"
            );
        }
        assert_eq!(app.session[0].content, "original");
    }
}

#[test]
fn library_keeps_focused_workspace_and_recent_file_visible_after_many_documents() {
    use egui::accesskit::{Action, ActionRequest, TreeId};
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    for _ in 0..15 {
        app.new_document();
    }
    app.activate_document(0);
    app.state.recent_files = vec![directory.path().join("recent.md")];
    let ctx = Context::default();
    ctx.enable_accesskit();
    install_fonts(&ctx);
    apply_theme(&ctx, false);
    let frame = |app: &mut RuporaApp, events| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(820.0, 560.0),
                )),
                events,
                ..Default::default()
            },
            |ui| app.sidebar(ui),
        )
        .platform_output
        .accesskit_update
        .unwrap()
    };
    let initial = frame(&mut app, vec![]);
    for label in ["打开文件夹", "recent.md"] {
        let (id, node) = initial
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .unwrap();
        assert!(node.bounds().unwrap().y0 > 560.0);
        frame(
            &mut app,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Focus,
                target_tree: TreeId::ROOT,
                target_node: *id,
                data: None,
            })],
        );
        let after = frame(&mut app, vec![]);
        assert_eq!(after.focus, *id);
        let bounds = after
            .nodes
            .iter()
            .find(|(i, _)| i == id)
            .unwrap()
            .1
            .bounds()
            .unwrap();
        assert!(
            bounds.y0 >= 130.0 && bounds.y1 <= 560.0,
            "{label} {bounds:?}"
        );
    }
}

#[test]
fn activating_a_format_button_does_not_type_into_the_selection() {
    use egui::accesskit::{Action, ActionRequest, TreeId};
    let directory = tempfile::tempdir().unwrap();
    for (key, typing) in [(Key::Enter, false), (Key::Space, false), (Key::Space, true)] {
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.session[0].content = "abc!".into();
        app.session[0].update_after_edit();
        app.state.view_mode = ViewMode::Edit;
        app.queue_editor_selection(0..3);
        let ctx = Context::default();
        ctx.enable_accesskit();
        install_fonts(&ctx);
        let frame = |app: &mut RuporaApp, events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.sidebar(ui);
                    app.top_bar(ui);
                    app.status_bar(ui);
                    app.editor(ui);
                },
            )
            .platform_output
            .accesskit_update
            .unwrap()
        };
        let tree = frame(&mut app, vec![]);
        let bold = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("粗体"))
            .unwrap()
            .0;
        let focused = frame(
            &mut app,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Focus,
                target_tree: TreeId::ROOT,
                target_node: bold,
                data: None,
            })],
        );
        assert_eq!(focused.focus, bold);
        assert_eq!(app.active_selection(0), 0..3);
        let mut events = vec![egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }];
        if key == Key::Space {
            events.push(egui::Event::Text(" ".into()));
        }
        if typing {
            events.push(egui::Event::Text("行文".into()));
        }
        frame(&mut app, events);
        if typing {
            assert_eq!(app.session[0].content, "**行文**!");
        } else {
            assert_eq!(app.session[0].content, "**abc**!", "{key:?}");
            assert_eq!(app.active_selection(0), 2..5);
        }
    }
}

#[test]
fn same_named_documents_show_the_distinguishing_folder_in_both_layouts() {
    use egui::accesskit::Role;
    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let paths = ["南区", "北区"].map(|area| dir.path().join(area).join("记录").join("README.md"));
    for path in &paths {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "正文🙂").unwrap();
    }
    app.open_paths(paths);
    app.activate_document(1);
    app.session[1].dirty = true;
    let ctx = Context::default();
    ctx.enable_accesskit();
    install_fonts(&ctx);
    for (dark, width) in [(false, 1000.0), (true, 720.0), (true, 480.0)] {
        app.state.dark = dark;
        apply_theme(&ctx, dark);
        for expanded in [true, false] {
            app.state.show_sidebar = expanded;
            let render = |app: &mut RuporaApp| {
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 560.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        app.sidebar(ui);
                        app.top_bar(ui);
                    },
                )
            };
            render(&mut app);
            let out = render(&mut app);
            let tree = out.platform_output.accesskit_update.unwrap();
            for (i, area) in ["南区", "北区"].into_iter().enumerate() {
                let folder = format!("{area} / 记录");
                let label = format!(
                    "README.md · {folder}{}",
                    if i == 1 { "，未保存" } else { "" }
                );
                let path = app.session[i].path.as_ref().unwrap().display().to_string();
                let button = |name: &str| {
                    tree.nodes
                        .iter()
                        .map(|(_, n)| n)
                        .find(|n| n.role() == Role::Button && n.label() == Some(name))
                };
                if !expanded && i == 0 {
                    assert!(button(&label).is_none());
                    continue;
                }
                let tab = button(&label)
                    .unwrap_or_else(|| panic!("missing {label} (expanded={expanded})"));
                assert_eq!(tab.description(), Some(path.as_str()));
                let bounds = tab.bounds().unwrap();
                let close = button(&format!("关闭 {path}")).unwrap().bounds().unwrap();
                assert!(bounds.x1 <= close.x0 && close.x1 <= f64::from(width));
                assert!(out.shapes.iter().any(|s|matches!(&s.shape,egui::Shape::Text(t)
                    if t.galley.job.text==folder && t.galley.rect.translate(t.pos.to_vec2()).right() <= close.x0 as f32)));
            }
        }
    }
    app.session[1].dirty = false;
    app.close_document(0);
    let out = ctx.run_ui(egui::RawInput::default(), |ui| app.top_bar(ui));
    let tree = out.platform_output.accesskit_update.unwrap();
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.label() == Some("README.md"))
    );
    assert!(
        !tree
            .nodes
            .iter()
            .any(|(_, n)| n.label().is_some_and(|s| s.contains("北区 / 记录")))
    );
}

#[test]
fn toolbar_switches_views_and_closes_only_the_intended_document() {
    use egui::accesskit::{Role, Toggled};
    fn frame(
        app: &mut RuporaApp,
        ctx: &Context,
        events: Vec<egui::Event>,
    ) -> egui::accesskit::TreeUpdate {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 560.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                app.sidebar(ui);
                app.top_bar(ui);
                app.status_bar(ui);
                app.editor(ui);
            },
        )
        .platform_output
        .accesskit_update
        .unwrap()
    }
    fn click(app: &mut RuporaApp, ctx: &Context, label: &str) {
        let tree = frame(app, ctx, vec![]);
        let bounds = tree
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.role() == Role::Button && node.label() == Some(label))
                    .then(|| node.bounds().unwrap())
            })
            .unwrap_or_else(|| panic!("missing {label}"));
        let pos = egui::pos2(
            (bounds.x0 + bounds.x1) as f32 / 2.0,
            (bounds.y0 + bounds.y1) as f32 / 2.0,
        );
        for pressed in [true, false] {
            frame(
                app,
                ctx,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let mut app = isolated_app(dir.path());
    let ctx = Context::default();
    ctx.enable_accesskit();
    install_fonts(&ctx);
    apply_theme(&ctx, false);
    let paths = ["甲", "乙"].map(|folder| dir.path().join(folder).join("README.md"));
    for path in &paths {
        fs::create_dir(path.parent().unwrap()).unwrap();
        fs::write(path, "正文🙂").unwrap();
    }
    let alias = dir
        .path()
        .join("乙")
        .join("..")
        .join("甲")
        .join("README.md");
    app.open_paths([alias, paths[1].clone()]);
    let paths = [0, 1].map(|index| app.session[index].path.clone().unwrap());
    assert_eq!(app.state.recent_files, [paths[1].clone(), paths[0].clone()]);
    app.activate_document(1);
    let id = app.session[1].id();
    for (label, mode) in [
        ("源码", ViewMode::Edit),
        ("分栏", ViewMode::Split),
        ("阅读", ViewMode::Preview),
        ("写作", ViewMode::Hybrid),
    ] {
        click(&mut app, &ctx, label);
        assert_eq!(app.state.view_mode, mode);
        let tree = frame(&mut app, &ctx, vec![]);
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.label() == Some(label)
                    && node.toggled() == Some(Toggled::True))
        );
        assert_eq!(app.session.active_id(), Some(id));
        assert_eq!(app.session[1].content, "正文🙂");
        assert_eq!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.label() == Some("粗体")),
            mode != ViewMode::Preview
        );
    }
    app.queue_editor_selection(0..2);
    for (label, text) in [
        ("粗体", "**正文**🙂"),
        ("撤销", "正文🙂"),
        ("重做", "**正文**🙂"),
        ("撤销", "正文🙂"),
    ] {
        click(&mut app, &ctx, label);
        assert_eq!(app.session[1].content, text, "{label}");
        assert_eq!(app.session[0].content, "正文🙂");
    }
    assert!(!app.session[1].dirty);
    click(&mut app, &ctx, &format!("关闭 {}", paths[0].display()));
    assert_eq!(app.session.documents().len(), 1);
    assert_eq!(app.session.active_id(), Some(id));
    click(&mut app, &ctx, &format!("关闭 {}", paths[1].display()));
    assert!(app.session.get(id).is_none());
    assert!(app.session.active().unwrap().path.is_none());
    for path in &paths {
        assert_eq!(fs::read_to_string(path).unwrap(), "正文🙂");
    }
    app.open_paths(paths.clone());
    for _ in 0..6 {
        app.new_document();
    }
    click(&mut app, &ctx, "文稿架");
    assert!(!app.state.show_sidebar);
    frame(&mut app, &ctx, vec![]);
    click(&mut app, &ctx, "所有文稿");
    frame(&mut app, &ctx, vec![]);
    click(&mut app, &ctx, "README.md    甲");
    assert_eq!(app.session.active().unwrap().path.as_ref(), Some(&paths[0]));
    click(&mut app, &ctx, "README.md · 甲");
    assert!(app.state.show_sidebar);
}

#[test]
fn tab_reveals_an_overflowed_close_button_before_enter_closes_its_document() {
    use egui::accesskit::{Role, TreeUpdate};

    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    for _ in 0..15 {
        app.new_document();
    }
    app.activate_document(0);
    app.execute(AppCommand::SetView(ViewMode::Preview));
    let active = app.session.active_id();
    app.session[0].dirty = true;
    let pinned = format!("未保存 · {}", app.session[0].title());
    let mut expected: Vec<_> = app.session.documents().iter().map(Document::id).collect();
    expected.remove(11);
    let title = app.session[11].title();
    let close = format!("关闭 {title}");
    let ctx = Context::default();
    ctx.enable_accesskit();
    install_fonts(&ctx);
    apply_theme(&ctx, false);
    let mut time = 0.0;
    let mut frame = |app: &mut RuporaApp, events| {
        time += 1.0; // Let animated scroll targets settle between keystrokes.
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(820.0, 560.0),
                )),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                app.sidebar(ui);
                app.top_bar(ui);
                app.status_bar(ui);
            },
        )
    };
    let key = |key, pressed| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let bounds = |tree: &TreeUpdate, label: &str| {
        tree.nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
            .unwrap_or_else(|| panic!("missing {label}"))
            .1
            .bounds()
            .unwrap()
    };
    let initial = frame(&mut app, vec![])
        .platform_output
        .accesskit_update
        .unwrap();
    assert!(bounds(&initial, &title).y0 > 560.0);
    assert!(
        !initial
            .nodes
            .iter()
            .any(|(_, n)| n.value() == Some(pinned.as_str()))
    );
    for _ in 0..48 {
        frame(&mut app, vec![key(Key::Tab, true)]);
        frame(&mut app, vec![key(Key::Tab, false)]);
        let output = frame(&mut app, vec![]);
        let tree = output.platform_output.accesskit_update.unwrap();
        if !tree
            .nodes
            .iter()
            .any(|(id, node)| *id == tree.focus && node.label() == Some(close.as_str()))
        {
            continue;
        }
        let name = bounds(&tree, &title);
        let button = bounds(&tree, &close);
        let pinned_rect = tree
            .nodes
            .iter()
            .find_map(|(_, n)| (n.value() == Some(pinned.as_str())).then(|| n.bounds().unwrap()))
            .expect("the scrolled-away document still needs an identity");
        assert!(pinned_rect.y1 < 150.0);
        let visible = output.shapes.iter().any(|shape| {
            let clip = shape.clip_rect;
            matches!(&shape.shape, egui::Shape::Text(t) if t.galley.job.text == title)
                && f64::from(clip.left()) <= name.x0
                && button.x1 <= f64::from(clip.right())
                && name.y0 >= f64::from(clip.top())
                && button.y1 <= f64::from(clip.bottom())
        });
        assert_eq!(app.session.active_id(), active);
        frame(&mut app, vec![key(Key::Enter, true)]);
        let mut repeated = key(Key::Enter, true);
        if let egui::Event::Key { repeat, .. } = &mut repeated {
            *repeat = true;
        }
        frame(&mut app, vec![repeated]);
        frame(&mut app, vec![key(Key::Enter, false)]);
        assert_eq!(app.session.active_id(), active);
        assert_eq!(
            app.session
                .documents()
                .iter()
                .map(Document::id)
                .collect::<Vec<_>>(),
            expected
        );
        assert!(visible, "Enter closed a hidden tab: {name:?}, {button:?}");
        return;
    }
    panic!("Tab never reached {close}");
}

fn start_timed_recovery(app: &mut RuporaApp) {
    app.next_recovery_write = Instant::now();
    app.save_recovery_snapshot_if_due();
    assert!(app.recovery_store.writing());
}

fn poll_timed_recovery(app: &mut RuporaApp) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.recovery_store.writing() {
        assert!(Instant::now() < deadline, "recovery worker did not finish");
        app.save_recovery_snapshot_if_due();
        std::thread::yield_now();
    }
}

#[test]
fn compact_footer_keeps_the_action_and_distinguishing_filename_visible() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.state.view_mode = ViewMode::Split;
    let ctx = panel_input::context();
    for area in ["南岸", "北岸"] {
        let name = format!(
            "湖岸记录·春季候鸟栖息地调查与周边环境变化·不同季节潮位及栖息地情况统计·{area}·跟踪笔记.md"
        );
        let path = directory.path().join(name);
        fs::write(&path, area).unwrap();
        assert!(app.open_paths_now([path]));
    }
    let draw = |app: &mut RuporaApp, width| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 560.),
            )),
            ..Default::default()
        };
        ctx.run_ui(input, |root| app.status_bar(root))
    };
    for (action, area) in [("已打开", "北岸"), ("已保存", "北岸"), ("1 / 2", "南岸")] {
        match action {
            "已保存" => app.note_saved(1),
            "1 / 2" => app.select_document(0),
            _ => {}
        }
        let path = app
            .session
            .active()
            .unwrap()
            .path
            .as_ref()
            .unwrap()
            .display()
            .to_string();
        for width in [628., 820.] {
            let out = draw(&mut app, width);
            let painted = shown_text(&out);
            assert!(
                painted.contains(action) && painted.contains(area),
                "{width} {painted}"
            );
            let tree = out.platform_output.accesskit_update.unwrap();
            assert!(
                tree.nodes.iter().any(|(_, node)| {
                    node.role() == egui::accesskit::Role::Label
                        && node.value().is_some_and(|s| s.contains(&path))
                }),
                "{action} {path}"
            );
        }
    }
    app.status = "仍有新修改未保存 · 已保存此前版本".to_owned();
    let out = draw(&mut app, 820.);
    assert!(shown_text(&out).contains("仍有新修改未保存"));
}

#[test]
fn compact_footer_names_the_saved_file_even_in_a_background_tab() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    let ctx = panel_input::context();
    for area in ["南岸", "北岸"] {
        let folder = directory
            .path()
            .join(format!("春季候鸟栖息地调查与周边环境变化·{area}"));
        fs::create_dir(&folder).unwrap();
        let path = folder.join("记录.md");
        fs::write(&path, area).unwrap();
        assert!(app.open_paths_now([path]));
    }
    let draw = |app: &mut RuporaApp| {
        ctx.run_ui(Default::default(), |ui| {
            ui.set_width(145.);
            app.footer_message(ui, egui::Color32::BLACK);
        })
    };
    app.note_saved(0);
    assert_eq!(app.session.active_index(), Some(1));
    let out = draw(&mut app);
    let painted = shown_text(&out);
    assert!(
        painted.contains("已保存") && painted.contains("南岸"),
        "{painted}"
    );
    assert!(!painted.contains("北岸"));
    let tree = out.platform_output.accesskit_update.unwrap();
    let path = app.session[0].path.as_ref().unwrap().display().to_string();
    assert!(app.status.contains(&path));
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.value() == Some(app.status.as_str()))
    );

    app.session[0].edit(EditKind::Typing, None, |text| {
        text.push('新');
        None
    });
    app.note_saved(0);
    assert!(shown_text(&draw(&mut app)).contains("仍有新修改未保存"));
}

#[test]
fn compact_footer_shows_one_complete_tooltip_when_truncated() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    let ctx = panel_input::context();
    app.status = "已保存完整草稿，请确认文件位置和文稿名称".to_owned();
    let mut draw = |time, events| {
        let input = egui::RawInput {
            time: Some(time),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            ui.set_width(90.);
            app.footer_message(ui, egui::Color32::BLACK);
        })
    };
    let initial = shown_text(&draw(0., vec![]));
    draw(0.1, vec![egui::Event::PointerMoved(egui::pos2(16., 8.))]);
    draw(1., vec![]);
    let hovered = shown_text(&draw(1.5, vec![]));
    assert!(
        initial.contains("已保存") && !initial.contains("文稿名称"),
        "{initial}"
    );
    assert_eq!(hovered.matches("已保存").count(), 2, "{hovered}");
    assert!(hovered.contains(&app.status), "{hovered}");
}

#[test]
fn footer_describes_the_last_completed_draft_without_claiming_a_file_save() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.insert_text("秋日的山林", EditKind::Other);
    let ctx = Context::default();
    install_fonts(&ctx);
    ctx.enable_accesskit();

    // Draw without a timer poll so that even a fast worker remains pending.
    let detail = |app: &mut RuporaApp, width| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 540.),
            )),
            ..Default::default()
        };
        let tree = ctx
            .run_ui(input, |root| app.status_bar(root))
            .platform_output
            .accesskit_update
            .unwrap();
        tree.nodes
            .iter()
            .filter_map(|(_, node)| node.description())
            .find(|description| description.contains("字符"))
            .unwrap()
            .to_owned()
    };
    let first = detail(&mut app, 820.);
    assert!(first.contains("等待草稿备份"));
    assert!(first.contains("1 词    5 字符    1 行"), "{first}");
    assert!(app.session[0].derived_state_is_stale());
    start_timed_recovery(&mut app);
    assert!(detail(&mut app, 510.).contains("正在备份草稿"));
    poll_timed_recovery(&mut app);
    let backed_up = detail(&mut app, 820.);
    assert!(backed_up.contains("已包含当前版本"));
    assert!(backed_up.contains("文稿尚未保存"));
    app.insert_text("，秋雨\n山 风🙂", EditKind::Other);
    let current = detail(&mut app, 510.);
    assert!(current.contains("等待草稿备份"));
    assert!(current.contains("3 词    11 字符    2 行"), "{current}");
    app.insert_text(&"山水\n".repeat(10000), EditKind::Other);
    let waiting = detail(&mut app, 820.);
    assert!(
        waiting.contains("正在统计") && !waiting.contains("11 字符"),
        "{waiting}"
    );
    app.session[0].refresh_derived_state();
    let updated = detail(&mut app, 820.);
    assert!(updated.contains("20011 字符    10002 行"), "{updated}");
    assert!(app.session[0].dirty);
}

#[test]
fn timed_recovery_keeps_edits_made_during_the_previous_checkpoint_dirty() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.insert_text("第一版🙂", EditKind::Other);
    start_timed_recovery(&mut app);
    app.insert_text("第二版", EditKind::Other);
    assert!(
        app.recovery_store
            .schedule(app.session.documents())
            .is_none()
    );
    poll_timed_recovery(&mut app);
    assert_eq!(app.recovery_store.load().unwrap()[0].content, "第一版🙂");
    assert_eq!(app.session[0].content, "第一版🙂第二版");
    assert!(app.session[0].dirty);

    // Periodic eframe settings persistence must not block on a fresh write.
    app.next_recovery_write = Instant::now();
    eframe::App::save(&mut app, &mut TestAppStorage::default());
    assert!(app.recovery_store.writing());
    poll_timed_recovery(&mut app);
    assert_eq!(
        app.recovery_store.load().unwrap()[0].content,
        "第一版🙂第二版"
    );
    assert!(app.recovery_error.is_none());
}

#[test]
fn timed_recovery_reports_io_errors_and_retries_the_same_version() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    let blocked = directory.path().join("missing");
    fs::write(&blocked, "not a directory").unwrap();
    app.recovery_store = RecoveryStore::at(blocked.join("recovery.json"));
    app.new_document();
    app.insert_text("保留这段正文", EditKind::Other);
    start_timed_recovery(&mut app);
    poll_timed_recovery(&mut app);
    assert_eq!(app.recovery_error.as_deref(), Some(app.status.as_str()));
    assert!(app.status.contains("无法创建恢复目录"));
    fs::remove_file(&blocked).unwrap();
    start_timed_recovery(&mut app);
    app.status = "已切换视图".into();
    poll_timed_recovery(&mut app);
    assert_eq!(app.status, "已切换视图");
    assert!(app.recovery_error.is_none());
    assert_eq!(
        app.recovery_store.load().unwrap()[0].content,
        "保留这段正文"
    );
}

#[test]
fn timed_recovery_cannot_restore_discarded_or_saved_tabs_after_exit_or_close() {
    for discard in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.insert_text("正在保存", EditKind::Other);
        start_timed_recovery(&mut app);
        app.insert_text("最后一笔", EditKind::Other);
        app.discard_recovery_on_exit = discard;
        app.finish_recovery_on_exit().unwrap();
        assert!(!app.recovery_store.writing());
        if discard {
            assert!(!directory.path().join("recovery.json").exists());
        } else {
            assert_eq!(
                app.recovery_store.load().unwrap()[0].content,
                "正在保存最后一笔"
            );
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.insert_text("上一个草稿", EditKind::Other);
    start_timed_recovery(&mut app);
    app.session[0].undo().unwrap();
    assert!(!app.session[0].dirty);
    app.close_document(0);
    assert!(!app.recovery_store.writing());
    assert!(!directory.path().join("recovery.json").exists());
}

#[test]
fn recovery_timer_skips_unchanged_drafts_and_repairs_a_missing_checkpoint() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    let path = directory.path().join("recovery.json");
    let timer = |app: &mut RuporaApp| {
        app.next_recovery_write = Instant::now();
        app.save_recovery_snapshot_if_due();
        if let Some(result) = app.recovery_store.finish_write() {
            result.unwrap();
        }
    };
    app.session[0].edit(EditKind::Other, None, |text| {
        *text = "草稿🙂abcdef".repeat(4096);
        None
    });
    timer(&mut app);
    let old = fs::read(&path).unwrap();
    for _ in 0..5 {
        timer(&mut app);
    }
    assert!(
        old == fs::read(&path).unwrap(),
        "rewrote an unchanged draft"
    );

    fs::remove_file(&path).unwrap();
    timer(&mut app);
    assert_eq!(
        app.recovery_store.load().unwrap()[0].content,
        app.session[0].content
    );
    app.session[0].edit(EditKind::Other, None, |text| {
        text.replace_range(..3, "文");
        None
    });
    timer(&mut app);
    assert_eq!(
        app.recovery_store.load().unwrap()[0].content,
        app.session[0].content
    );
    app.session[0].undo().unwrap();
    app.session[0].undo().unwrap();
    timer(&mut app);
    assert!(!path.exists());
}

#[test]
fn successful_save_retires_the_old_checkpoint_before_the_next_timer() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("文稿.md");
    fs::write(&path, "第一行\r\n第二行").unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.insert_text("继续保留🙂", EditKind::Typing);
    app.open_paths([path.clone()]);
    app.session[1].edit(EditKind::Typing, None, |text| {
        text.push_str("初稿");
        None
    });
    app.save_recovery_snapshot();
    assert_eq!(app.recovery_store.load().unwrap().len(), 2);
    app.session[1].edit(EditKind::Typing, None, |text| {
        text.push_str("修改中");
        None
    });
    start_timed_recovery(&mut app);
    app.session[1].edit(EditKind::Typing, None, |text| {
        *text = "第一行\n定稿🙂".into();
        None
    });

    app.save_active(false);

    assert_eq!(fs::read_to_string(&path).unwrap(), "第一行\r\n定稿🙂");
    assert!(!app.session[1].dirty);
    assert!(!app.recovery_store.writing());
    let recovery = app.recovery_store.load().unwrap();
    assert_eq!(recovery.len(), 1);
    assert_eq!(recovery[0].content, "继续保留🙂");
    assert!(recovery[0].path.is_none());
}

#[test]
fn find_match_count_reacts_to_query_case_replace_undo_and_active_document() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.insert_text("aA🙂Aa🙂aA", EditKind::Typing);
    app.open_find(FindField::Query);
    let ctx = Context::default();
    ctx.enable_accesskit();
    install_fonts(&ctx);
    let result = |app: &mut RuporaApp| {
        let tree = shortcut_editor_frame(app, &ctx, vec![])
            .platform_output
            .accesskit_update
            .unwrap();
        tree.nodes.iter().find_map(|(_, node)| {
            (node.role() == egui::accesskit::Role::Status)
                .then(|| node.label()?.strip_prefix("匹配结果：").map(str::to_owned))
                .flatten()
        })
    };
    assert_eq!(result(&mut app), None);
    app.find_query = "aA".into();
    assert_eq!(result(&mut app).as_deref(), Some("3 处"));
    app.find_match_case = true;
    assert_eq!(result(&mut app).as_deref(), Some("2 处"));
    app.replace_query = "新".into();
    app.replace_all_matches();
    assert_eq!(result(&mut app).as_deref(), Some("无匹配"));
    app.execute(AppCommand::Undo);
    assert_eq!(result(&mut app).as_deref(), Some("2 处"));
    app.new_document();
    assert_eq!(result(&mut app).as_deref(), Some("无匹配"));
    app.activate_document(0);
    app.find_query = "🙂".into();
    assert_eq!(result(&mut app).as_deref(), Some("2 处"));
    app.find_query = "长".repeat(32 * 1024);
    assert_eq!(result(&mut app), None);
}

#[test]
fn find_bar_disables_only_the_commands_that_need_a_query() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.open_find(FindField::Replacement);
    let ctx = Context::default();
    ctx.enable_accesskit();
    for query in ["", " ", "🙂", ""] {
        app.find_query = query.into();
        let frame = shortcut_editor_frame(&mut app, &ctx, vec![]);
        let tree = frame.platform_output.accesskit_update.unwrap();
        for label in ["上一个匹配项", "下一个匹配项", "替换", "全部替换"] {
            let (_, button) = tree
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.role() == egui::accesskit::Role::Button && node.label() == Some(label)
                })
                .unwrap_or_else(|| panic!("missing button {label}"));
            assert_eq!(button.is_disabled(), query.is_empty(), "{label} {query:?}");
        }
    }
}

#[test]
fn bulk_replace_refuses_oversized_output_without_touching_the_document_or_history() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.insert_text(&"a".repeat(8193), EditKind::Typing);
    app.insert_text("!", EditKind::Other);
    app.undo_active();
    app.queue_editor_selection(12..34);
    app.find_query = "a".into();
    app.replace_query = "🙂".repeat(2048);
    let snapshot = app.session[0].snapshot();
    assert!(app.session[0].can_redo());

    app.replace_all_matches();

    assert_eq!(app.session[0].snapshot(), snapshot);
    assert!(app.session[0].can_redo());
    assert!(app.session[0].can_undo());
    assert_eq!(app.active_selection(0), 12..34);
    assert!(app.status.contains("过大"));
}

#[test]
fn bulk_replace_is_one_undoable_edit_and_noops_preserve_selection_and_redo() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.insert_text("啊🙂aA🙂AA", EditKind::Typing);
    app.queue_editor_selection(2..4);
    app.find_query = "aa".into();
    app.replace_query = "猫".into();
    app.replace_all_matches();
    assert_eq!(app.session[0].content, "啊🙂猫🙂猫");
    assert_eq!(app.status, "已替换 2 处");
    app.undo_active();
    assert_eq!(app.session[0].content, "啊🙂aA🙂AA");
    assert_eq!(app.active_selection(0), 2..4);
    let snapshot = app.session[0].snapshot();
    for query in ["🙂", "没有匹配"] {
        app.find_query = query.to_owned();
        app.replace_query = query.to_owned();
        app.replace_all_matches();
        assert_eq!(app.session[0].snapshot(), snapshot);
        assert_eq!(app.active_selection(0), 2..4);
        assert!(app.session[0].can_redo());
    }
    app.redo_active();
    assert_eq!(app.session[0].content, "啊🙂猫🙂猫");
}

#[test]
fn empty_find_query_never_inserts_replacement_text() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.insert_text("甲🙂乙", EditKind::Typing);
    app.queue_editor_selection(2..2);
    app.replace_query = "不要插入".into();
    let before = app.session[0].snapshot();
    app.replace_current();
    assert_eq!(app.session[0].snapshot(), before);
    assert_eq!(app.active_selection(0), 2..2);
    app.replace_all_matches();
    assert_eq!(app.session[0].snapshot(), before);
    assert_eq!(app.status, "请输入查找内容");
}

#[test]
fn full_audit_closing_a_saved_document_removes_its_old_recovery_entry() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.session[0].edit(EditKind::Other, None, |content| {
        content.push_str("draft");
        None
    });
    app.recovery_store.save(app.session.documents()).unwrap();
    assert_eq!(app.recovery_store.load().unwrap().len(), 1);
    app.session[0]
        .save_as(directory.path().join("saved.md"), false)
        .unwrap();
    app.close_document(0);
    assert!(app.recovery_store.load().unwrap().is_empty());
}

#[test]
fn full_audit_generated_toc_links_navigate_to_literal_heading_ids() {
    for id in ["part)", "%61", "#part", "中文"] {
        let source = format!("[TOC]\n\n# Target {{#{id}}}\n\nEND");
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.session[0].content = source.clone();
        app.session[0].update_after_edit();
        let toc = markdown::toc_preview_markdown(&source);
        let destination = pulldown_cmark::Parser::new_ext(&toc, markdown::parser_options())
            .find_map(|event| match event {
                pulldown_cmark::Event::Start(pulldown_cmark::Tag::Link { dest_url, .. }) => {
                    Some(dest_url.into_string())
                }
                _ => None,
            })
            .unwrap();
        app.open_preview_destination(0, &destination);
        assert_eq!(
            app.editor_surface.cursor().unwrap().primary.index.0,
            source[..source.find("# Target").unwrap()].chars().count(),
            "id={id:?} destination={destination:?}"
        );
        assert_eq!(app.session[0].content, source);
    }
}

#[test]
fn full_audit_activating_an_overflowed_tab_reveals_its_title() {
    fn visible(shape: &egui::Shape, clip: egui::Rect, title: &str) -> bool {
        match shape {
            egui::Shape::Text(text) if text.galley.job.text == title => {
                clip.contains_rect(text.galley.rect.translate(text.pos.to_vec2()))
            }
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| visible(shape, clip, title)),
            _ => false,
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    for _ in 0..24 {
        app.new_document();
    }
    let ctx = Context::default();
    let mut time = 0.0;
    for index in [23, 0, 17] {
        app.activate_document(index);
        let title = app.session[index].title();
        let mut found = false;
        for _ in 0..8 {
            time += 1.0;
            let output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(500.0, 700.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    app.sidebar(ui);
                    app.top_bar(ui);
                    app.status_bar(ui);
                },
            );
            found |= output
                .shapes
                .iter()
                .any(|shape| visible(&shape.shape, shape.clip_rect, &title));
        }
        assert!(found, "active tab {title:?} is outside the visible strip");
    }
}

#[test]
fn extension_result_is_rejected_after_save_as_changes_document_context() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    let source = directory.path().join("first.md");
    fs::write(&source, "original").unwrap();
    let id = app.session.insert(Document::open(&source).unwrap());
    let job = ExtensionJobResult {
        token: app.session.get(id).unwrap().snapshot_token(),
        invocation: crate::extensions::ExtensionInvocation {
            replacement: Some("result based on the old path".to_owned()),
            message: None,
        },
    };
    app.session
        .get_mut(id)
        .unwrap()
        .save_as(directory.path().join("second.md"), false)
        .unwrap();
    app.apply_extension_result(Ok(job));
    assert_eq!(app.session.get(id).unwrap().content, "original");
    assert!(!app.session.get(id).unwrap().dirty);
    assert!(app.status.contains("过期"));
}

fn isolated_app(directory: &Path) -> RuporaApp {
    RuporaApp::from_state(
        PersistedState::default(),
        RecoveryStore::at(directory.join("recovery.json")),
        None,
        ExtensionRegistry::disabled(directory.join("extensions.json")),
        None,
    )
}

#[test]
fn table_snapshot_rejects_edits_even_after_the_original_text_is_restored() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.insert_text("| A |\n| --- |\n| B |\n", EditKind::Other);
    app.queue_editor_selection(2..2);
    app.open_table_editor();
    app.table_editor.as_mut().unwrap().table.headers[0] = "stale".to_owned();
    let before = app.session[0].content.clone();
    app.insert_text("edit", EditKind::Other);
    app.undo_active();
    assert_eq!(app.session[0].content, before);
    app.apply_table_editor();
    assert_eq!(app.session[0].content, before);
    assert!(app.status.contains("已发生变化"));
    assert!(app.session[0].can_redo());
    assert_eq!(app.table_editor.as_ref().unwrap().table.headers[0], "stale");
}

#[test]
fn table_snapshot_rejects_an_invalid_byte_range_without_mutating_document() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.insert_text("中文🙂", EditKind::Other);
    app.open_table_editor();
    app.table_editor.as_mut().unwrap().table.range = 1..2;
    app.apply_table_editor();
    assert_eq!(app.session[0].content, "中文🙂");
    assert!(app.status.contains("范围已失效"));
    assert!(app.table_editor.is_some());
}

#[test]
fn a_closed_table_target_keeps_the_draft_available_for_copying() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.open_table_editor();
    app.table_editor.as_mut().unwrap().table.headers[0] = "保留草稿🙂".to_owned();
    let id = app.session[0].id();
    app.session.remove(id);
    app.apply_table_editor();
    assert!(app.status.contains("已关闭"));
    assert_eq!(
        app.table_editor.as_ref().unwrap().table.headers[0],
        "保留草稿🙂"
    );
}

#[test]
fn successful_background_reload_does_not_hide_another_documents_scan_error() {
    for reverse in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        let id = app.session[0].id();
        let mut events = vec![
            ExternalEvent::Error {
                document_id: id,
                error: "无法读取文档".to_owned(),
            },
            ExternalEvent::Reloaded {
                document_id: id,
                path: directory.path().join("healthy.md"),
                edit: None,
            },
        ];
        if reverse {
            events.reverse();
        }
        app.apply_external_events(events);
        assert_eq!(app.status, "无法读取文档");
    }
}

#[test]
fn extension_commit_targets_its_original_tab_and_can_be_undone_once() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.insert_text("target", EditKind::Other);
    let token = app.session[0].snapshot_token();
    app.new_document();
    app.insert_text("keep", EditKind::Other);
    app.apply_extension_result(Ok(ExtensionJobResult {
        token,
        invocation: crate::extensions::ExtensionInvocation {
            replacement: Some("更新🙂".to_owned()),
            message: None,
        },
    }));
    assert_eq!(app.session.active_id(), Some(token.document_id()));
    assert_eq!(app.session[0].content, "更新🙂");
    assert_eq!(app.session[1].content, "keep");
    app.undo_active();
    assert_eq!(app.session[0].content, "target");
    app.redo_active();
    assert_eq!(app.session[0].content, "更新🙂");
}

fn hybrid_test_frame(
    app: &mut RuporaApp,
    context: &Context,
    events: Vec<egui::Event>,
    modifiers: egui::Modifiers,
) -> egui::FullOutput {
    context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 800.0),
            )),
            events,
            modifiers,
            ..Default::default()
        },
        |ui| app.hybrid_pane(ui, 0),
    )
}

#[test]
fn cjk_soft_wrap_preserves_source_through_copy_ime_and_undo() {
    let body = "周六的清晨，河道被夜雨洗得发亮。沿着石桥往东，穿过第一片芦苇，白鹭就站在浅滩边。";
    let selected = "往东，穿过第一片芦苇，白鹭就站在";
    for mode in [ViewMode::Hybrid, ViewMode::Edit, ViewMode::Split] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.state.view_mode = mode;
        let mut source = format!("# 今夏的湿地\n\n{body}\n\n渡口🙂");
        if mode == ViewMode::Split {
            source.push_str(&"\n\n河面波光粼粼，水草在风里起伏。".repeat(420));
        }
        app.session[0].content = source.clone();
        app.session[0].update_after_edit();
        let ctx = Context::default();
        install_fonts(&ctx);
        let start = source[..source.find(selected).unwrap()].chars().count();
        app.queue_editor_selection(start..start + selected.chars().count());
        let frame = |app: &mut RuporaApp, events| {
            editor_frame_at_size(app, &ctx, events, egui::vec2(825., 555.))
        };
        frame(&mut app, vec![]);
        let copy = frame(&mut app, vec![egui::Event::Copy]);
        assert!(
            copy.platform_output
                .commands
                .iter()
                .any(|cmd| matches!(cmd,egui::OutputCommand::CopyText(text) if text==selected)),
            "{mode:?}"
        );
        frame(
            &mut app,
            vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                text: "xiang".into(),
                active_range_chars: Some(0..5),
            })],
        );
        assert_eq!(app.session[0].content, source, "{mode:?}");
        frame(
            &mut app,
            vec![egui::Event::Ime(egui::ImeEvent::Commit(
                "向西，夜鹭飞到".into(),
            ))],
        );
        assert_eq!(
            app.session[0].content,
            source.replacen(selected, "向西，夜鹭飞到", 1),
            "{mode:?}"
        );
        app.undo_active();
        assert_eq!(app.session[0].content, source, "{mode:?}");
    }
}

#[test]
fn source_audit_cross_block_copy_then_type_and_cut_paste_keep_the_full_range() {
    for cut in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        let source = "one\n\ntwo  \n\nthree";
        let selected = "one\n\ntwo  \n\n";
        app.session[0].content = source.to_owned();
        app.session[0].update_after_edit();
        app.queue_editor_selection(0..selected.chars().count());
        let context = Context::default();
        hybrid_test_frame(&mut app, &context, vec![], egui::Modifiers::NONE);
        if cut {
            let frame = hybrid_test_frame(
                &mut app,
                &context,
                vec![egui::Event::Cut],
                egui::Modifiers::NONE,
            );
            let copied = frame
                .platform_output
                .commands
                .into_iter()
                .find_map(|command| match command {
                    egui::OutputCommand::CopyText(text) => Some(text),
                    _ => None,
                })
                .expect("cut must copy the selected Markdown");
            hybrid_test_frame(
                &mut app,
                &context,
                vec![egui::Event::Paste(copied)],
                egui::Modifiers::NONE,
            );
            assert_eq!(app.session[0].content, source);
        } else {
            hybrid_test_frame(
                &mut app,
                &context,
                vec![egui::Event::Copy, egui::Event::Text("X".to_owned())],
                egui::Modifiers::NONE,
            );
            assert_eq!(app.session[0].content, "Xthree");
        }
    }
}

#[test]
fn source_audit_pasted_line_endings_are_normalized_in_both_editors() {
    for hybrid in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.queue_editor_selection(0..0);
        let context = Context::default();
        for events in [vec![], vec![egui::Event::Paste("甲\r\n乙\r丙".to_owned())]] {
            let _ = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 800.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    if hybrid {
                        app.hybrid_pane(ui, 0);
                    } else {
                        app.edit_pane(ui, 0, None);
                    }
                },
            );
        }
        assert_eq!(app.session[0].content, "甲\n乙\n丙", "hybrid={hybrid}");
    }
}

#[test]
fn source_audit_batched_input_preserves_every_event_in_both_editors() {
    for hybrid in [false, true] {
        for (source, selection, events, expected) in [
            (
                "",
                0..0,
                vec![
                    egui::Event::Text("中文".to_owned()),
                    egui::Event::Text("(".to_owned()),
                ],
                "中文(",
            ),
            (
                "AB",
                2..2,
                vec![
                    egui::Event::Key {
                        key: Key::Backspace,
                        physical_key: Some(Key::Backspace),
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::Text("(".to_owned()),
                ],
                "A(",
            ),
            (
                "旧文🙂",
                0..3,
                vec![
                    egui::Event::Paste("https://example.com".to_owned()),
                    egui::Event::Text("!".to_owned()),
                ],
                "https://example.com!",
            ),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let mut app = isolated_app(directory.path());
            app.new_document();
            app.session[0].content = source.to_owned();
            app.session[0].update_after_edit();
            app.queue_editor_selection(selection);
            let context = Context::default();
            for events in [vec![], events] {
                let _ = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1000.0, 800.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        if hybrid {
                            app.hybrid_pane(ui, 0);
                        } else {
                            app.edit_pane(ui, 0, None);
                        }
                    },
                );
            }
            assert_eq!(
                app.session[0].content, expected,
                "hybrid={hybrid}, source={source:?}"
            );
            app.undo_active();
            assert_eq!(app.session[0].content, source);
        }
    }
}

#[test]
fn source_audit_source_enter_does_not_continue_markdown_inside_code() {
    for body in ["- literal", "1. literal", "> literal"] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        let before = format!("```text\n{body}");
        app.session[0].content = format!("{before}\n```");
        app.session[0].update_after_edit();
        let cursor = before.chars().count();
        app.queue_editor_selection(cursor..cursor);
        let context = Context::default();
        for events in [
            vec![],
            vec![egui::Event::Key {
                key: Key::Enter,
                physical_key: Some(Key::Enter),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ] {
            let _ = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 800.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.edit_pane(ui, 0, None);
                },
            );
        }
        assert_eq!(app.session[0].content, format!("{before}\n\n```"));
    }
}

#[test]
fn source_audit_programmatic_cross_block_selection_survives_rendering() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.session[0].content = "one\n\ntwo".to_owned();
    app.session[0].update_after_edit();
    app.queue_editor_selection(1..7);
    let context = Context::default();
    hybrid_test_frame(&mut app, &context, vec![], egui::Modifiers::NONE);
    hybrid_test_frame(
        &mut app,
        &context,
        vec![egui::Event::Text("X".to_owned())],
        egui::Modifiers::NONE,
    );
    assert_eq!(app.session[0].content, "oXo");
    app.undo_active();
    assert_eq!(app.session[0].content, "one\n\ntwo");
}

// Layout jobs retain the original text even after elision. Check the glyphs
// that egui actually laid out, independently from the spoken label.
pub(super) fn shown_text(out: &egui::FullOutput) -> String {
    glyphs_in(out, |_| true)
}

// A long title may also occur in the editor, the search field or the shelf.
// Only glyphs painted inside the accessible result rows count here.
fn picker_text(out: &egui::FullOutput) -> String {
    let tree = out.platform_output.accesskit_update.as_ref().unwrap();
    let rows: Vec<_> = tree
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == egui::accesskit::Role::ListBoxOption)
        .filter_map(|(_, node)| node.bounds())
        .collect();
    glyphs_in(out, |pos| {
        rows.iter().any(|r| {
            (r.x0..r.x1).contains(&(pos.x as f64)) && (r.y0..r.y1).contains(&(pos.y as f64))
        })
    })
}

fn glyphs_in(out: &egui::FullOutput, inside: impl Fn(egui::Pos2) -> bool) -> String {
    out.shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) if inside(t.pos) => Some(
                t.galley
                    .rows
                    .iter()
                    .flat_map(|r| r.glyphs.iter().map(|g| g.chr))
                    .collect::<String>(),
            ),
            _ => None,
        })
        .collect::<String>()
}

fn audit_painted_text(output: &egui::FullOutput) -> String {
    fn append(shape: &egui::Shape, text: &mut String) {
        match shape {
            egui::Shape::Text(shape) => {
                text.push_str(&shape.galley.job.text);
                text.push('\n');
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| append(shape, text)),
            _ => {}
        }
    }
    let mut text = String::new();
    output
        .shapes
        .iter()
        .for_each(|shape| append(&shape.shape, &mut text));
    text
}

#[test]
fn source_audit_auxiliary_text_input_undo_does_not_change_the_document() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.insert_text("Document content", EditKind::Typing);
    let context = Context::default();
    let id = egui::Id::new("audit-find-field");
    let mut query = String::from("query");
    for events in [
        vec![],
        vec![egui::Event::Text("X".to_owned())],
        vec![egui::Event::Key {
            key: Key::Z,
            physical_key: Some(Key::Z),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }],
    ] {
        let _ = context.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                app.handle_shortcuts(&context);
                ui.memory_mut(|memory| memory.request_focus(id));
                TextEdit::singleline(&mut query).id(id).show(ui);
            },
        );
    }
    assert_eq!(app.session[0].content, "Document content");
    assert_eq!(query, "query");
}

#[test]
fn source_audit_table_apply_after_switching_tabs_targets_the_original_document() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.insert_text("| A |\n| --- |\n| B |\n", EditKind::Typing);
    app.queue_editor_selection(2..2);
    app.open_table_editor();
    app.table_editor.as_mut().unwrap().table.headers[0] = "Edited".to_owned();
    app.new_document();
    app.insert_text("Keep this tab", EditKind::Typing);
    app.apply_table_editor();
    assert_eq!(app.session.active_index(), Some(0));
    assert!(app.session[0].content.contains("Edited"));
    let context = Context::default();
    install_fonts(&context);
    hybrid_test_frame(&mut app, &context, vec![], egui::Modifiers::NONE);
    hybrid_test_frame(
        &mut app,
        &context,
        vec![egui::Event::Text("More".to_owned())],
        egui::Modifiers::NONE,
    );
    assert_eq!(app.session[1].content, "Keep this tab");
    assert!(app.session[0].content.contains("More"));
}

#[test]
fn command_palette_scrolls_to_the_tail_and_returns_to_the_editor_on_escape() {
    let key = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    app.session[0].content = "前后".into();
    app.session[0].update_after_edit();
    app.queue_editor_selection(1..1);
    let ctx = Context::default();
    ctx.enable_accesskit();
    install_fonts(&ctx);
    let send = |app: &mut RuporaApp, events| {
        let output = editor_frame_at_size(app, &ctx, events, egui::vec2(820.0, 560.0));
        drain_ordered_input(app, &ctx);
        output.platform_output.accesskit_update.unwrap()
    };
    send(&mut app, vec![]);
    let mut open = command_key(Key::P);
    if let egui::Event::Key { modifiers, .. } = &mut open {
        modifiers.shift = true;
    }
    send(&mut app, vec![open]);
    send(&mut app, vec![key(Key::Enter)]);
    assert_eq!(app.session.documents().len(), 1);
    assert!(app.command_palette_open);
    send(&mut app, vec![key(Key::ArrowUp)]);
    let tree = send(&mut app, vec![]);
    let last = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("格式：代码块"))
        .unwrap();
    let bounds = last.1.bounds().unwrap();
    assert!(bounds.y0 > 100.0 && bounds.y1 < 550.0, "{bounds:?}");
    assert_eq!(last.1.is_selected(), Some(true));
    assert_eq!(
        ctx.memory(|m| m.focused()),
        Some(egui::Id::new("command-query"))
    );
    send(&mut app, vec![key(Key::ArrowDown)]);
    assert_eq!(app.command_selected, Some(0));
    send(&mut app, vec![egui::Event::Text("不会匹配的命令".into())]);
    send(&mut app, vec![key(Key::ArrowUp), key(Key::Enter)]);
    assert!(app.command_selected.is_none());
    assert!(app.command_palette_open);
    send(&mut app, vec![key(Key::Escape)]);
    assert!(!app.command_palette_open);
    assert!(app.command_query.is_empty());
    assert_eq!(app.active_selection(0), 1..1);
    send(&mut app, vec![egui::Event::Text("中".into())]);
    assert_eq!(app.session[0].content, "前中后");
}

#[test]
fn command_palette_and_find_preserve_same_packet_shortcuts_and_uncommitted_selection() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.insert_text("原文🙂", EditKind::Typing);
    app.queue_editor_selection(0..2);
    app.state.view_mode = ViewMode::Edit;
    let ctx = Context::default();
    install_fonts(&ctx);
    let send = |app: &mut RuporaApp, events| {
        shortcut_editor_frame(app, &ctx, events);
        drain_ordered_input(app, &ctx);
    };
    send(&mut app, vec![]);
    let mut palette = command_key(Key::P);
    if let egui::Event::Key { modifiers, .. } = &mut palette {
        modifiers.shift = true;
    }
    send(&mut app, vec![palette, egui::Event::Text("新建".into())]);
    assert_eq!(app.command_query, "新建");
    send(
        &mut app,
        vec![command_key(Key::F), egui::Event::Text("原".into())],
    );
    assert!(!app.command_palette_open && app.find_open);
    assert_eq!(app.find_query, "原");
    assert_eq!(ctx.memory(|mem| mem.focused()), Some(FindField::Query.id()));
    send(
        &mut app,
        vec![command_key(Key::H), egui::Event::Text("新".into())],
    );
    assert_eq!(app.replace_query, "新");
    assert_eq!(
        ctx.memory(|mem| mem.focused()),
        Some(FindField::Replacement.id())
    );
    assert_eq!(app.active_selection(0), 0..2);
    assert_eq!(app.session[0].content, "原文🙂");
}

#[test]
fn command_palette_find_actions_route_immediate_typing_to_the_requested_field() {
    for (command, field) in [("查找", FindField::Query), ("替换", FindField::Replacement)] {
        for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
            let directory = tempfile::tempdir().unwrap();
            let mut app = isolated_app(directory.path());
            app.new_document();
            app.state.view_mode = mode;
            app.insert_text("正文🙂", EditKind::Typing);
            app.queue_editor_selection(0..2);
            app.find_query = "原词".into();
            app.replace_query = "旧值".into();
            let ctx = Context::default();
            install_fonts(&ctx);
            let send = |app: &mut RuporaApp, events| {
                shortcut_editor_frame(app, &ctx, events);
                drain_ordered_input(app, &ctx);
            };
            send(&mut app, vec![]);
            app.execute(AppCommand::Palette);
            send(&mut app, vec![]);
            send(&mut app, vec![egui::Event::Text(command.into())]);
            send(
                &mut app,
                vec![
                    egui::Event::Key {
                        key: Key::Enter,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::Text("输入".into()),
                ],
            );
            assert!(!app.command_palette_open && app.find_open);
            assert_eq!(app.session[0].content, "正文🙂", "{command} {mode:?}");
            assert_eq!(
                ctx.memory(|mem| mem.focused()),
                Some(field.id()),
                "{command} {mode:?}"
            );
            assert_eq!(
                app.find_query,
                if field == FindField::Query {
                    "输入"
                } else {
                    "原词"
                },
                "{command} {mode:?}"
            );
            assert_eq!(
                app.replace_query,
                if field == FindField::Replacement {
                    "输入"
                } else {
                    "旧值"
                },
                "{command} {mode:?}"
            );
        }
    }
}

#[test]
fn command_palette_navigation_executes_the_highlighted_filtered_result_only_once() {
    let key = |key, pressed| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    app.open_command_palette();
    let ctx = Context::default();
    install_fonts(&ctx);
    let send = |app: &mut RuporaApp, events| {
        shortcut_editor_frame(app, &ctx, events);
        drain_ordered_input(app, &ctx);
    };
    send(&mut app, vec![]);
    send(&mut app, vec![]);
    // egui derives repeat from the currently held keys.
    send(&mut app, vec![key(Key::Enter, true)]);
    send(&mut app, vec![egui::Event::Text("切换到".into())]);
    assert_eq!(app.command_selected, Some(0));
    send(&mut app, vec![key(Key::ArrowDown, true)]);
    assert_eq!(app.command_selected, Some(1));
    send(&mut app, vec![key(Key::Enter, true)]);
    assert!(app.command_palette_open);
    send(
        &mut app,
        vec![key(Key::Enter, false), key(Key::Enter, true)],
    );
    assert_eq!(app.state.view_mode, ViewMode::Preview);
    assert!(!app.command_palette_open);
    assert!(app.session[0].content.is_empty());
}

#[test]
fn replacement_ime_confirmation_waits_for_a_separate_enter_before_changing_text() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.state.view_mode = ViewMode::Edit;
    app.insert_text("雨后", EditKind::Typing);
    app.queue_editor_selection(0..1);
    app.find_query = "雨".into();
    app.open_find(FindField::Replacement);
    let ctx = Context::default();
    install_fonts(&ctx);
    let enter = egui::Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    for events in [
        vec![],
        vec![],
        vec![
            egui::Event::Ime(egui::ImeEvent::Commit("雪".into())),
            enter.clone(),
        ],
    ] {
        shortcut_editor_frame(&mut app, &ctx, events);
        drain_ordered_input(&mut app, &ctx);
    }
    assert_eq!(app.replace_query, "雪");
    assert_eq!(app.session[0].content, "雨后");
    shortcut_editor_frame(&mut app, &ctx, vec![enter]);
    drain_ordered_input(&mut app, &ctx);
    assert_eq!(app.session[0].content, "雪后");
}

#[test]
fn command_palette_ime_commit_enter_does_not_trigger_an_action() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.open_command_palette();
    let ctx = Context::default();
    install_fonts(&ctx);
    let enter = egui::Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    for events in [
        vec![],
        vec![],
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "xin".into(),
            active_range_chars: None,
        })],
        vec![
            egui::Event::Ime(egui::ImeEvent::Commit("新建".into())),
            enter.clone(),
        ],
    ] {
        shortcut_editor_frame(&mut app, &ctx, events);
        drain_ordered_input(&mut app, &ctx);
    }
    assert_eq!(app.session.documents().len(), 1);
    assert_eq!(app.command_query, "新建");
    shortcut_editor_frame(&mut app, &ctx, vec![enter]);
    drain_ordered_input(&mut app, &ctx);
    assert_eq!(app.session.documents().len(), 2);
}

#[test]
fn source_audit_command_palette_enter_executes_the_selected_command() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.command_palette_open = true;
    app.command_focus_requested = true;
    app.command_query = "新建文档".to_owned();
    let context = Context::default();
    install_fonts(&context);
    for events in [
        vec![],
        vec![],
        vec![egui::Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    ] {
        let _ = context.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| app.command_palette(ui),
        );
    }
    assert_eq!(app.session.documents().len(), 2);
    assert!(!app.command_palette_open);
}

#[test]
fn source_audit_reading_anchor_navigation_scrolls_the_target_into_view() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.session[0].content = format!("{}\n# Target\n\nTail", "Paragraph\n\n".repeat(60));
    app.session[0].update_after_edit();
    app.state.view_mode = ViewMode::Preview;
    let context = Context::default();
    install_fonts(&context);
    let frame = |app: &mut RuporaApp, time: f64| {
        context.run_ui(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                app.preview_pane(ui, 0, None);
            },
        )
    };
    let _ = frame(&mut app, 0.0);
    app.jump_to_anchor(0, "target");
    let _ = frame(&mut app, 1.0);
    let _ = frame(&mut app, 10.0);
    let output = frame(&mut app, 11.0);
    assert!(
        output.shapes.iter().any(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == "Target" => shape
                .clip_rect
                .intersects(text.galley.rect.translate(text.pos.to_vec2())),
            _ => false,
        }),
        "anchor target must be inside the reading viewport"
    );
    assert_eq!(app.state.view_mode, ViewMode::Preview);
}

#[test]
fn source_audit_command_enter_is_not_replayed_in_the_newly_focused_editor() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.session[0].content = "KEEP".to_owned();
    app.session[0].update_after_edit();
    app.editor_surface
        .select_cursor(CCursorRange::one(CCursor::new(2)));
    app.state.view_mode = ViewMode::Preview;
    app.command_palette_open = true;
    app.command_focus_requested = true;
    app.command_query = "切换到源码模式".to_owned();
    let context = Context::default();
    install_fonts(&context);
    for events in [
        vec![],
        vec![],
        vec![egui::Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    ] {
        let _ = context.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                app.command_palette(ui);
                app.editor(ui);
            },
        );
    }
    assert_eq!(app.state.view_mode, ViewMode::Edit);
    assert_eq!(app.session[0].content, "KEEP");
}

#[test]
fn source_audit_find_enter_does_not_replace_the_match_with_a_newline() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.session[0].content = "KEEP".to_owned();
    app.session[0].update_after_edit();
    app.editor_surface
        .select_cursor(CCursorRange::one(CCursor::new(0)));
    app.state.view_mode = ViewMode::Edit;
    app.open_find(FindField::Query);
    app.find_query = "EP".to_owned();
    let context = Context::default();
    install_fonts(&context);
    for events in [
        vec![],
        vec![],
        vec![egui::Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    ] {
        let _ = context.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                app.find_bar(ui);
                app.editor(ui);
            },
        );
    }
    assert_eq!(app.session[0].content, "KEEP");
    assert_eq!(app.active_selection(0), 2..4);
}

#[test]
fn source_audit_toc_and_metadata_render_in_both_preview_modes() {
    for hybrid in [true, false] {
        for (source, expected) in [
            ("[TOC]\n\n# Heading", "• Heading"),
            ("---\ntitle: Sample\n---\n\n# Heading", "文档元数据"),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let mut app = isolated_app(directory.path());
            app.new_document();
            app.session[0].content = source.to_owned();
            app.session[0].update_after_edit();
            app.editor_surface.clear_selection();
            app.editor_surface.invalidate_content();
            let context = Context::default();
            install_fonts(&context);
            let output = context.run_ui(egui::RawInput::default(), |ui| {
                if hybrid {
                    app.hybrid_pane(ui, 0);
                } else {
                    app.preview_pane(ui, 0, None);
                }
            });
            let painted = audit_painted_text(&output);
            assert!(painted.contains(expected), "hybrid={hybrid}: {painted:?}");
        }
    }
}

#[test]
fn source_audit_drag_over_generated_toc_uses_original_source_boundaries() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.session[0].content = "Intro\n\n[TOC]\n\n# A considerably longer heading".to_owned();
    app.session[0].update_after_edit();
    app.editor_surface.clear_selection();
    app.editor_surface.invalidate_content();
    let context = Context::default();
    install_fonts(&context);
    let output = hybrid_test_frame(&mut app, &context, vec![], egui::Modifiers::NONE);
    let position = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.starts_with("• A considerably") => {
                Some(text.pos + text.galley.rect.right_center().to_vec2())
            }
            _ => None,
        })
        .expect("painted table of contents");
    hybrid_test_frame(
        &mut app,
        &context,
        vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        egui::Modifiers::NONE,
    );
    assert_eq!(
        app.session[0].content,
        "Intro\n\n[TOC]\n\n# A considerably longer heading"
    );
}

#[test]
fn extreme_backspace_at_code_start_moves_to_the_previous_paragraph() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    let source = "前文🙂\n\n```rust\ncode\n```\n\nKEEP";
    app.session[0].content = source.to_owned();
    app.session[0].update_after_edit();
    let cursor = "前文🙂\n\n```rust\n".chars().count();
    app.queue_editor_selection(cursor..cursor);
    let context = Context::default();
    hybrid_test_frame(&mut app, &context, Vec::new(), egui::Modifiers::NONE);
    hybrid_test_frame(
        &mut app,
        &context,
        vec![egui::Event::Key {
            key: Key::Backspace,
            physical_key: Some(Key::Backspace),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        egui::Modifiers::NONE,
    );
    assert_eq!(app.session[0].content, source);
    hybrid_test_frame(
        &mut app,
        &context,
        vec![egui::Event::Text("接续".to_owned())],
        egui::Modifiers::NONE,
    );
    assert_eq!(
        app.session[0].content,
        "前文🙂接续\n\n```rust\ncode\n```\n\nKEEP"
    );
}

#[test]
fn extreme_replacing_selected_separators_keeps_the_following_code_block() {
    for (event, replacement) in [
        (
            egui::Event::Key {
                key: Key::Delete,
                physical_key: Some(Key::Delete),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            "",
        ),
        (egui::Event::Cut, ""),
        (egui::Event::Paste("替换🙂".to_owned()), "替换🙂"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        let source = "正文🙂\n\n```rust\ncode\n```\n\nKEEP";
        app.session[0].content = source.to_owned();
        app.session[0].update_after_edit();
        app.queue_editor_selection(3..3);
        let context = Context::default();
        hybrid_test_frame(&mut app, &context, Vec::new(), egui::Modifiers::NONE);
        // Ctrl+Shift+End now intentionally selects to the document end.
        // Keep this regression focused on replacing only the separators.
        app.queue_editor_selection(3..5);
        hybrid_test_frame(&mut app, &context, vec![], egui::Modifiers::NONE);
        hybrid_test_frame(&mut app, &context, vec![event], egui::Modifiers::NONE);
        assert_eq!(
            app.session[0].content,
            format!("正文🙂{replacement}\n```rust\ncode\n```\n\nKEEP")
        );
        app.undo_active();
        assert_eq!(app.session[0].content, source);
    }
}

#[test]
fn extreme_backspace_after_a_code_block_preserves_its_fence_boundary() {
    for gap in ["\n", "\n\n"] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        let code = "```rust\ncode🙂\n```";
        let source = format!("{code}{gap}正文\n\nKEEP");
        app.session[0].content = source;
        app.session[0].update_after_edit();
        let cursor = code.chars().count() + gap.len();
        app.queue_editor_selection(cursor..cursor);
        let context = Context::default();
        hybrid_test_frame(&mut app, &context, Vec::new(), egui::Modifiers::NONE);
        for _ in 0..gap.len() {
            hybrid_test_frame(
                &mut app,
                &context,
                vec![egui::Event::Key {
                    key: Key::Backspace,
                    physical_key: Some(Key::Backspace),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                egui::Modifiers::NONE,
            );
        }
        assert_eq!(app.session[0].content, format!("{code}\n正文\n\nKEEP"));
        assert_eq!(
            app.editor_surface.cursor().unwrap().primary.index.0,
            "```rust\ncode🙂".chars().count()
        );
    }
}

#[test]
fn extreme_delete_before_a_code_block_preserves_its_fence_boundary() {
    for gap in ["\n", "\n\n"] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        let source = format!("正文🙂{gap}```rust\ncode\n```\n\nKEEP");
        app.session[0].content = source.clone();
        app.session[0].update_after_edit();
        app.queue_editor_selection(3..3);
        let context = Context::default();
        hybrid_test_frame(&mut app, &context, Vec::new(), egui::Modifiers::NONE);
        for _ in 0..gap.len() {
            hybrid_test_frame(
                &mut app,
                &context,
                vec![egui::Event::Key {
                    key: Key::Delete,
                    physical_key: Some(Key::Delete),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                egui::Modifiers::NONE,
            );
        }
        assert_eq!(app.session[0].content, "正文🙂\n```rust\ncode\n```\n\nKEEP");
        assert_eq!(
            app.editor_surface.cursor().unwrap().primary.index.0,
            "正文🙂\n```rust\n".chars().count()
        );
    }
}

#[test]
fn human_double_click_after_an_active_code_block_creates_a_paragraph() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    let source = "```text\ncode\n```";
    app.session[0].content = source.to_owned();
    app.session[0].update_after_edit();
    app.queue_editor_selection(10..10);
    let context = Context::default();
    let frame = hybrid_test_frame(&mut app, &context, Vec::new(), egui::Modifiers::NONE);
    let code_rect = frame
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect) if rect.fill == app_palette(false).code_bg => Some(rect.rect),
            _ => None,
        })
        .expect("code block must be rendered");
    let position = code_rect.center_bottom() + egui::vec2(0.0, 15.0);
    for pressed in [true, false, true, false] {
        hybrid_test_frame(
            &mut app,
            &context,
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            egui::Modifiers::NONE,
        );
    }
    assert_eq!(app.session[0].content, format!("{source}\n\n"));
    hybrid_test_frame(
        &mut app,
        &context,
        vec![egui::Event::Text("正文".to_owned())],
        egui::Modifiers::NONE,
    );
    assert_eq!(app.session[0].content, format!("{source}\n\n正文"));
}

#[test]
fn human_select_all_and_replace_a_paragraph_preserves_the_next_block() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    let source = "正文🙂\n\n- [ ] 后面的任务";
    app.session[0].content = source.to_owned();
    app.session[0].update_after_edit();
    app.queue_editor_selection(1..1);
    let context = Context::default();
    hybrid_test_frame(&mut app, &context, Vec::new(), egui::Modifiers::NONE);
    let modifiers = egui::Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    };
    hybrid_test_frame(
        &mut app,
        &context,
        vec![egui::Event::Key {
            key: Key::A,
            physical_key: Some(Key::A),
            pressed: true,
            repeat: false,
            modifiers,
        }],
        modifiers,
    );
    hybrid_test_frame(
        &mut app,
        &context,
        vec![egui::Event::Text("替换".to_owned())],
        egui::Modifiers::NONE,
    );
    assert_eq!(app.session[0].content, "替换\n\n- [ ] 后面的任务");
    app.undo_active();
    assert_eq!(app.session[0].content, source);
}

#[test]
fn human_typing_a_language_fence_then_enter_keeps_code_out_of_the_info_string() {
    for opener in ["```python", "~~~rust", "````text"] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.queue_editor_selection(0..0);
        let context = Context::default();
        hybrid_test_frame(&mut app, &context, Vec::new(), egui::Modifiers::NONE);
        for event in [
            egui::Event::Text(opener.to_owned()),
            egui::Event::Key {
                key: Key::Enter,
                physical_key: Some(Key::Enter),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::Text("print(\"你好🙂\")".to_owned()),
        ] {
            hybrid_test_frame(&mut app, &context, vec![event], egui::Modifiers::NONE);
        }
        let fence = opener
            .chars()
            .take_while(|c| *c == '`' || *c == '~')
            .collect::<String>();
        assert_eq!(
            app.session[0].content,
            format!("{opener}\nprint(\"你好🙂\")\n{fence}")
        );
    }
}

#[test]
fn human_clicking_an_active_task_checkbox_toggles_it_and_can_be_undone() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    let source = "- [ ] 第一项\n- [ ] 第二项";
    app.session[0].content = source.to_owned();
    app.session[0].update_after_edit();
    let cursor = source.chars().count();
    app.queue_editor_selection(cursor..cursor);
    let context = Context::default();
    let frame = hybrid_test_frame(&mut app, &context, Vec::new(), egui::Modifiers::NONE);
    let text = frame
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.starts_with('☐') => Some(text),
            _ => None,
        })
        .expect("active task list must be rendered");
    let position = text.pos
        + text
            .galley
            .pos_from_cursor(CCursor::new(0))
            .center()
            .to_vec2()
        + egui::vec2(3.0, 0.0);
    for pressed in [true, false] {
        hybrid_test_frame(
            &mut app,
            &context,
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            egui::Modifiers::NONE,
        );
    }
    assert_eq!(app.session[0].content, "- [x] 第一项\n- [ ] 第二项");
    app.undo_active();
    assert_eq!(app.session[0].content, source);
}

#[test]
fn fenced_code_arrow_navigation_never_inserts_lines_into_the_document() {
    for (key, tail) in [
        (Key::ArrowDown, "\n\nfollowing"),
        (Key::ArrowDown, "\nfollowing"),
        (Key::ArrowDown, "\n\n\n\nfollowing"),
        (Key::ArrowDown, ""),
        (Key::ArrowRight, "\n\nfollowing"),
        (Key::ArrowRight, ""),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        let source = format!("```\nfirst\nlast\n```{tail}");
        app.session[0].content = source.clone();
        app.session[0].update_after_edit();
        let code_end = "```\nfirst\nlast".chars().count();
        app.queue_editor_selection(code_end..code_end);
        let context = Context::default();
        hybrid_test_frame(&mut app, &context, Vec::new(), egui::Modifiers::NONE);
        for _ in 0..2 {
            hybrid_test_frame(
                &mut app,
                &context,
                vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                egui::Modifiers::NONE,
            );
            assert_eq!(app.session[0].content, source, "tail={tail:?}");
        }
        if !tail.is_empty() {
            assert!(
                app.editor_surface.cursor().unwrap().primary.index.0
                    >= source.find("following").unwrap(),
                "the arrow should move into the following paragraph: key={key:?}, tail={tail:?}, cursor={:?}",
                app.editor_surface.cursor()
            );
        }
    }
}

#[test]
fn wysiwyg_backspace_removes_extra_blank_lines_after_code_without_changing_code() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    let code = "```\nfirst\nlast\n```";
    app.session[0].content = format!("{code}\n\n\n\n正文");
    app.session[0].update_after_edit();
    let cursor = code.chars().count() + 4;
    app.queue_editor_selection(cursor..cursor);
    let context = Context::default();
    hybrid_test_frame(&mut app, &context, Vec::new(), egui::Modifiers::NONE);
    for gap in ["\n\n", "\n"] {
        hybrid_test_frame(
            &mut app,
            &context,
            vec![egui::Event::Key {
                key: Key::Backspace,
                physical_key: Some(Key::Backspace),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            egui::Modifiers::NONE,
        );
        assert_eq!(app.session[0].content, format!("{code}{gap}正文"));
    }
}

#[test]
fn fenced_code_enter_preserves_literal_text_without_markdown_continuations() {
    for (body, modifiers) in [
        ("- item", egui::Modifiers::NONE),
        ("1. item", egui::Modifiers::NONE),
        ("> item", egui::Modifiers::NONE),
        ("value", egui::Modifiers::SHIFT),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        let source = format!("```text\n{body}\n```");
        app.session[0].content = source.clone();
        app.session[0].update_after_edit();
        let cursor = "```text\n".chars().count() + body.chars().count();
        app.queue_editor_selection(cursor..cursor);
        let context = Context::default();
        hybrid_test_frame(&mut app, &context, Vec::new(), egui::Modifiers::NONE);
        hybrid_test_frame(
            &mut app,
            &context,
            vec![egui::Event::Key {
                key: Key::Enter,
                physical_key: Some(Key::Enter),
                pressed: true,
                repeat: false,
                modifiers,
            }],
            modifiers,
        );
        assert_eq!(
            app.session[0].content,
            format!("```text\n{body}\n\n```"),
            "body={body:?}, modifiers={modifiers:?}"
        );
        app.undo_active();
        assert_eq!(app.session[0].content, source);
    }
}

#[test]
fn fenced_code_paste_replaces_selection_with_literal_url() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    let source = "```text\nreplace me\n```";
    app.session[0].content = source.to_owned();
    app.session[0].update_after_edit();
    let start = "```text\n".chars().count();
    app.queue_editor_selection(start..start + "replace me".len());
    let context = Context::default();
    hybrid_test_frame(&mut app, &context, Vec::new(), egui::Modifiers::NONE);
    hybrid_test_frame(
        &mut app,
        &context,
        vec![egui::Event::Paste("https://example.com/path".to_owned())],
        egui::Modifiers::NONE,
    );
    assert_eq!(
        app.session[0].content,
        "```text\nhttps://example.com/path\n```"
    );
}

#[test]
fn fenced_code_surface_never_overlaps_the_following_paragraph() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.session[0].content = "```\nddwadada\nadawd\n```\n\nwdadawd".to_owned();
    app.session[0].update_after_edit();
    let context = Context::default();
    for editing in [false, true, false] {
        if editing {
            app.queue_editor_selection(7..7);
        } else {
            app.editor_surface.invalidate_content();
        }
        let (code, paragraph) = code_and_following_paragraph_rects(&mut app, &context);
        assert!(
            paragraph.top() >= code.bottom(),
            "editing={editing}: code={code:?}, paragraph={paragraph:?}"
        );
    }
}

#[test]
fn fenced_code_keeps_its_size_when_switching_between_preview_and_editing() {
    for (body, separator) in [
        ("", "\n\n"),
        ("line", "\n\n"),
        ("ddwadada\nadawd", "\n\n"),
        ("line\n\n", "\n\n"),
        ("line", "\n\n\n\n"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.session[0].content = format!("```\n{body}\n```{separator}wdadawd");
        app.session[0].update_after_edit();
        let context = Context::default();
        let (preview, paragraph_before) = code_and_following_paragraph_rects(&mut app, &context);
        app.queue_editor_selection(4..4);
        let (editor, paragraph_after) = code_and_following_paragraph_rects(&mut app, &context);
        assert!(
            (preview.height() - editor.height()).abs() <= 1.0,
            "body={body:?}: preview={preview:?}, editor={editor:?}"
        );
        assert!(
            (preview.width() - editor.width()).abs() <= 1.0,
            "code width must remain stable"
        );
        assert!(
            (preview.top() - editor.top()).abs() <= 1.0,
            "code position must remain stable"
        );
        assert!(
            (paragraph_before.top() - paragraph_after.top()).abs() <= 1.0,
            "the following paragraph must not jump: before={paragraph_before:?}, after={paragraph_after:?}"
        );
    }
}

#[test]
fn audit_cross_block_input_preserves_all_text_events_and_normalizes_pasted_newlines() {
    for (events, expected) in [
        (
            vec![
                egui::Event::Text("你".to_owned()),
                egui::Event::Text("🙂".to_owned()),
            ],
            "你🙂",
        ),
        (
            vec![egui::Event::Paste("甲\r\n乙\r丙".to_owned())],
            "甲\n乙\n丙",
        ),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.session[0].content = "first\n\nsecond".to_owned();
        app.session[0].update_after_edit();
        let cursor = CCursorRange::two(CCursor::new(0), CCursor::new(13));
        app.editor_surface.select_cursor(cursor);
        let context = Context::default();
        let _ = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ui| app.hybrid_pane(ui, 0),
        );
        assert_eq!(app.session[0].content, expected);
        app.undo_active();
        assert_eq!(app.session[0].content, "first\n\nsecond");
    }
}

#[test]
fn audit_source_editor_pastes_plain_text_over_a_unicode_selection() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.session[0].content = "前中文🙂后".to_owned();
    app.session[0].update_after_edit();
    app.queue_editor_selection(1..4);
    let context = Context::default();
    for events in [vec![], vec![egui::Event::Paste("替换".to_owned())]] {
        let _ = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                app.edit_pane(ui, 0, None);
            },
        );
    }
    assert_eq!(app.session[0].content, "前替换后");
    app.undo_active();
    assert_eq!(app.session[0].content, "前中文🙂后");
}

#[test]
fn audit_switching_untitled_tabs_restores_each_selection() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.session[0].content = "甲乙🙂".to_owned();
    app.queue_editor_selection(1..3);
    app.new_document();
    app.session[1].content = "第二篇".to_owned();
    app.queue_editor_selection(0..2);
    app.activate_document(0);
    assert_eq!(app.active_selection(0), 1..3);
    app.activate_document(1);
    assert_eq!(app.active_selection(1), 0..2);
}

#[test]
fn audit_closing_an_inactive_tab_preserves_the_active_selection() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.new_document();
    app.session[1].content = "正文🙂".to_owned();
    app.queue_editor_selection(0..2);
    app.close_document(0);
    assert_eq!(app.session.active_index(), Some(0));
    assert_eq!(app.active_selection(0), 0..2);
}

fn queue_disk_reload(app: &mut RuporaApp, path: &Path) {
    fs::write(path, "external text arrived").unwrap();
    let now = Instant::now();
    app.external_changes = ExternalChanges::new(now - Duration::from_secs(3));
    let (tx, rx) = std::sync::mpsc::channel();
    let result = app.external_changes.poll(&mut app.session, now, move || {
        let _ = tx.send(());
    });
    assert!(result.is_empty());
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
}

#[test]
fn disk_reload_never_invalidates_an_open_table_draft() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("table.md");
    let saved = "| Old |\n| --- |\n| Row |\n";
    fs::write(&path, saved).unwrap();
    let mut app = isolated_app(dir.path());
    app.open_paths([path.clone()]);
    let id = app.session[0].id();
    app.queue_editor_selection(2..2);
    let ctx = Context::default();
    install_fonts(&ctx);
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    app.open_table_editor();
    app.table_editor.as_mut().unwrap().table.headers[0] = "本地表头".into();
    queue_disk_reload(&mut app, &path);
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session[0].content, saved);
    app.apply_table_editor();
    assert!(app.table_editor.is_none());
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    assert!(app.session[0].content.contains("本地表头"));
    assert!(app.session[0].dirty);
    assert!(app.external_changes.has_conflict(id));
    assert_eq!(fs::read_to_string(&path).unwrap(), "external text arrived");
}

#[test]
fn disk_reload_waits_for_the_same_input_frame_and_for_ime_commit() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        for ime in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("external.md");
            fs::write(&path, "AB").unwrap();
            let mut app = isolated_app(dir.path());
            app.state.view_mode = mode;
            app.open_paths(vec![path.clone()]);
            let id = app.session[0].id();
            app.queue_editor_selection(1..1);
            let ctx = Context::default();
            install_fonts(&ctx);
            shortcut_editor_frame(&mut app, &ctx, vec![]);
            queue_disk_reload(&mut app, &path);
            let input = if ime {
                shortcut_editor_frame(
                    &mut app,
                    &ctx,
                    vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                        text: "hao".into(),
                        active_range_chars: Some(0..3),
                    })],
                );
                shortcut_editor_frame(&mut app, &ctx, vec![]);
                assert!(app.editor_surface.composing(), "{mode:?}");
                assert_eq!(app.session[0].content, "AB");
                egui::Event::Ime(egui::ImeEvent::Commit("好".into()))
            } else {
                egui::Event::Text("好".into())
            };
            shortcut_editor_frame(&mut app, &ctx, vec![input]);
            shortcut_editor_frame(&mut app, &ctx, vec![]);
            assert_eq!(app.session[0].content, "A好B", "mode={mode:?} ime={ime}");
            assert!(app.session[0].dirty);
            assert!(app.external_changes.has_conflict(id));
            app.undo_active();
            assert_eq!(app.session[0].content, "AB");
            assert_eq!(fs::read_to_string(&path).unwrap(), "external text arrived");
        }
    }
}

#[test]
fn disk_reload_applies_to_an_idle_occluded_window_without_changing_tab_or_lock() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("idle.md");
    fs::write(&path, "AB").unwrap();
    let mut app = isolated_app(dir.path());
    app.open_paths(vec![path.clone()]);
    let id = app.session[0].id();
    let ctx = Context::default();
    install_fonts(&ctx);
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    queue_disk_reload(&mut app, &path);
    shortcut_raw_frame(&mut app, &ctx, egui::RawInput::default(), false);
    assert_eq!(app.session[0].content, "external text arrived");
    assert!(app.status.starts_with("已重载 idle.md · "));
    assert_eq!(app.session.active_id(), Some(id));
    assert!(!app.session[0].dirty);
    assert!(!app.external_changes.has_conflict(id));
    assert!(Document::open(&path).is_err());
}

#[test]
fn audit_reloading_multiple_files_resets_the_active_editor_even_when_it_is_not_last() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    for name in ["first.md", "second.md"] {
        let path = directory.path().join(name);
        fs::write(&path, "original").unwrap();
        app.session.insert(Document::open(&path).unwrap());
        fs::write(path, "changed 中文🙂").unwrap();
    }
    app.session.activate(app.session[0].id());
    app.queue_editor_selection(0..8);
    app.external_changes = ExternalChanges::new(Instant::now() - Duration::from_secs(3));
    app.check_external_changes_if_due();
    assert_eq!(app.session[0].content, "changed 中文🙂");
    assert!(app.editor_surface.cursor().is_none());
    assert!(app.editor_surface.bookmark().cursor.is_none());
}

#[test]
fn accepts_supported_document_extensions_case_insensitively() {
    assert!(is_markdown_path(Path::new("README.MD")));
    assert!(is_markdown_path(Path::new("notes.markdown")));
    assert!(!is_markdown_path(Path::new("image.png")));
}

#[test]
fn decodes_unicode_local_link_fragments_without_form_semantics() {
    assert_eq!(
        decode_uri_fragment("%E4%B8%AD%E6%96%87%20%E6%A0%87%E9%A2%98"),
        Some("中文 标题".to_owned())
    );
    assert_eq!(decode_uri_fragment("c%2B%2B"), Some("c++".to_owned()));
    assert_eq!(decode_uri_fragment("a+b"), Some("a+b".to_owned()));
    assert_eq!(decode_uri_fragment("%ZZ"), None);
    assert_eq!(decode_uri_fragment("%E4%B8"), None);
}

#[test]
fn extension_results_follow_document_identity_after_tabs_shift() {
    let first = Document::untitled(1);
    let target = Document::untitled(2);
    let target_id = target.id();
    let trailing = Document::untitled(3);
    let first_id = first.id();
    let mut session = DocumentSession::default();
    session.insert(first);
    session.insert(target);
    session.insert(trailing);
    session.remove(first_id);
    assert_eq!(session.index_of(target_id), Some(0));
    session.remove(target_id);
    assert_eq!(session.index_of(target_id), None);
}

#[test]
fn clean_session_documents_are_restored_alongside_recovered_tabs() {
    let directory = tempfile::tempdir().unwrap();
    let recovered_path = directory.path().join("recovered.md");
    let clean_path = directory.path().join("clean.md");
    fs::write(&recovered_path, "recovered").unwrap();
    fs::write(&clean_path, "clean").unwrap();
    let recovered = Document::open(&recovered_path).unwrap();

    let mut session = DocumentSession::default();
    session.insert(recovered);
    let paths = session.restorable_files([recovered_path.clone(), clean_path.clone()]);
    assert_eq!(paths, vec![clean_path]);
}

#[test]
fn allocates_the_first_unused_numeric_footnote() {
    assert_eq!(next_footnote_number("plain"), 1);
    assert_eq!(next_footnote_number("[^1] and [^3]"), 2);
    assert_eq!(next_footnote_number("[^2]: definition"), 1);
    assert_eq!(next_footnote_number("[^1][^2]"), 3);
    assert_eq!(next_footnote_number("[^[^1][^2]"), 3);
}

#[test]
fn creates_relative_encoded_resource_destinations() {
    let directory = tempfile::tempdir().unwrap();
    let notes = directory.path().join("notes");
    let assets = directory.path().join("assets");
    fs::create_dir_all(&notes).unwrap();
    fs::create_dir_all(&assets).unwrap();
    let image = assets.join("diagram one.png");
    fs::write(&image, b"image").unwrap();

    assert_eq!(
        markdown_resource_destination(&image, &notes),
        "../assets/diagram%20one.png"
    );
    assert!(is_image_path(&image));
    assert!(!is_image_path(Path::new("attachment.pdf")));
}

#[test]
fn new_and_reselected_documents_take_typing_without_an_extra_click() {
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.state.view_mode = mode;
        app.new_document();
        app.execute(AppCommand::New);
        let ctx = Context::default();
        install_fonts(&ctx);
        let send = |app: &mut RuporaApp, events| {
            shortcut_editor_frame(app, &ctx, events);
            drain_ordered_input(app, &ctx);
        };
        send(&mut app, vec![]);
        send(&mut app, vec![egui::Event::Text("第二篇".into())]);
        assert_eq!(app.session[1].content, "第二篇", "{mode:?}");
        app.select_document(0);
        send(&mut app, vec![]);
        send(&mut app, vec![egui::Event::Text("第一篇".into())]);
        app.select_document(1);
        send(&mut app, vec![]);
        assert!(
            app.status.contains(&app.session[1].title()),
            "{mode:?} {}",
            app.status
        );
        send(&mut app, vec![egui::Event::Text("🙂".into())]);
        assert_eq!(app.session[0].content, "第一篇", "{mode:?}");
        assert_eq!(app.session[1].content, "第二篇🙂", "{mode:?}");
    }
}

#[test]
fn switching_tabs_between_keystrokes_preserves_document_ownership_and_undo_boundaries() {
    let tab = |shift| egui::Event::Key {
        key: Key::Tab,
        physical_key: Some(Key::Tab),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            ctrl: true,
            command: !cfg!(target_os = "macos"),
            shift,
            ..Default::default()
        },
    };
    for mode in [ViewMode::Edit, ViewMode::Hybrid, ViewMode::Split] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.state.view_mode = mode;
        app.state.show_sidebar = false;
        for value in ["A", "B", "C"] {
            app.new_document();
            let doc = app.session.active_mut().unwrap();
            doc.content = value.into();
            doc.update_after_edit();
            app.queue_editor_selection(1..1);
        }
        let ctx = Context::default();
        install_fonts(&ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Text("甲🙂".into()),
                tab(false),
                egui::Event::Text("乙".into()),
                tab(true),
                egui::Event::Text("丙".into()),
            ],
        );
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(app.session.active_index(), Some(2), "{mode:?}");
        assert_eq!(app.session[0].content, "A乙", "{mode:?}");
        assert_eq!(app.session[1].content, "B", "{mode:?}");
        assert_eq!(app.session[2].content, "C甲🙂丙", "{mode:?}");
        assert_eq!(app.active_selection(2), 4..4);
        app.undo_active();
        assert_eq!(app.session[2].content, "C甲🙂", "{mode:?}");
        app.execute(AppCommand::NextDocument);
        assert_eq!(app.active_selection(0), 2..2);
        app.undo_active();
        assert_eq!(app.session[0].content, "A");
        app.execute(AppCommand::PreviousDocument);
        assert_eq!(app.active_selection(2), 3..3);
    }
}

#[test]
fn close_shortcut_targets_only_one_clean_document_and_ignores_repeats_or_modals() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    for name in ["a.md", "b.md", "c.md"] {
        let path = directory.path().join(name);
        fs::write(&path, name).unwrap();
        app.open_paths([path]);
    }
    app.activate_document(1);
    app.queue_editor_selection(1..1);
    let ctx = Context::default();
    shortcut_editor_frame(&mut app, &ctx, vec![]);
    shortcut_editor_frame(&mut app, &ctx, vec![command_key(Key::W)]);
    drain_ordered_input(&mut app, &ctx);
    assert_eq!(app.session.documents().len(), 2);
    assert_eq!(app.session.active().unwrap().title(), "c.md");
    let mut repeat = command_key(Key::W);
    if let egui::Event::Key { repeat, .. } = &mut repeat {
        *repeat = true;
    }
    shortcut_editor_frame(&mut app, &ctx, vec![repeat]);
    drain_ordered_input(&mut app, &ctx);
    assert_eq!(app.session.documents().len(), 2);
    app.execute(AppCommand::ShortcutSettings);
    assert!(matches!(
        app.input_shortcut_action(&command_key(Key::W), false),
        Some(InputShortcut::Consumed)
    ));
    app.shortcut_draft = None;
    app.state.key_bindings.close_document = "Ctrl+Q".into();
    assert!(
        app.input_shortcut_action(&command_key(Key::W), true)
            .is_none()
    );
    shortcut_editor_frame(&mut app, &ctx, vec![command_key(Key::Q)]);
    drain_ordered_input(&mut app, &ctx);
    assert_eq!(app.session.documents().len(), 1);
    assert_eq!(app.session.active().unwrap().title(), "a.md");
}

#[test]
fn parses_configurable_cross_platform_shortcuts() {
    let shortcut = parse_shortcut("Ctrl+Shift+P").unwrap();
    assert!(shortcut.modifiers.command);
    assert!(shortcut.modifiers.shift);
    assert_eq!(shortcut.logical_key, Key::P);
    assert!(parse_shortcut("Ctrl+NoSuchKey").is_none());
    assert!(parse_shortcut("Ctrl++K").is_none());
    assert!(parse_shortcut("Shift+Ctrl+Shift+K").is_none());
    assert!(parse_shortcut("Ctrl+W+").is_none());
    assert!(parse_shortcut("Ctrl+K+W").is_none());
    assert!(parse_shortcut("W").is_none());
    assert!(parse_shortcut("Shift+W").is_none());
    assert!(parse_shortcut("Tab").is_none());
    assert!(parse_shortcut("Ctrl+Shift+Tab").is_some());
    let mut extra_modifier = command_key(Key::W);
    if let egui::Event::Key { modifiers, .. } = &mut extra_modifier {
        modifiers.alt = true;
    }
    assert!(!event_matches_shortcut(&extra_modifier, "Ctrl+W"));
    assert!(event_matches_shortcut(&extra_modifier, "Ctrl+Alt+W"));
}

#[test]
fn detects_duplicate_shortcuts() {
    let mut bindings = KeyBindings::default();
    assert!(shortcuts::shortcut_error(&mut bindings).is_none());
    bindings.link.clone_from(&bindings.bold);
    assert!(shortcuts::shortcut_error(&mut bindings).is_some());
    let mut alternate = KeyBindings {
        previous_document: "shift + Cmd + tab".into(),
        ..Default::default()
    };
    assert!(shortcuts::shortcut_error(&mut alternate).is_none());
    alternate.link = "Ctrl+Shift+Tab".into();
    assert!(shortcuts::shortcut_error(&mut alternate).is_some());
    for fixed in [
        "F3",
        "Shift+F3",
        "Ctrl+Y",
        "Cmd+A",
        "Ctrl+X",
        "Cmd+Shift+C",
        "Ctrl+Alt+V",
    ] {
        alternate.link = fixed.into();
        assert!(shortcuts::shortcut_error(&mut alternate).is_some());
    }
}

#[test]
fn shortcut_settings_validate_and_apply_or_discard_the_entire_draft() {
    use egui::accesskit::{Action, ActionRequest, TreeId};
    let directory = tempfile::tempdir().unwrap();
    let mut app = isolated_app(directory.path());
    app.new_document();
    app.state.key_bindings.save = "F7".into();
    app.state.view_mode = ViewMode::Edit;
    app.queue_editor_selection(0..0);
    let ctx = Context::default();
    ctx.enable_accesskit();
    install_fonts(&ctx);
    apply_theme(&ctx, false);
    let frame = |app: &mut RuporaApp, events| {
        let out = editor_frame_at_size(app, &ctx, events, egui::vec2(820.0, 560.0));
        drain_ordered_input(app, &ctx);
        out.platform_output.accesskit_update.unwrap()
    };
    let click = |app: &mut RuporaApp, label: &str| {
        let tree = frame(app, vec![]);
        let (target_node, node) = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .unwrap();
        assert!(node.bounds().unwrap().y1 <= 560.0, "{label}");
        assert!(!node.is_disabled(), "{label}");
        frame(
            app,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                target_tree: TreeId::ROOT,
                target_node: *target_node,
                action: Action::Click,
                data: None,
            })],
        );
    };
    frame(&mut app, vec![]);
    app.execute(AppCommand::ShortcutSettings);
    frame(&mut app, vec![]);
    app.shortcut_draft.as_mut().unwrap().save = "Ctrl+N".into();
    frame(&mut app, vec![command_key(Key::N)]);
    let tree = frame(&mut app, vec![]);
    let apply = &tree
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("应用"))
        .unwrap()
        .1;
    assert!(apply.is_disabled());
    assert!(apply.bounds().unwrap().y1 <= 560.0);
    assert_eq!(app.state.key_bindings.save, "F7");
    assert_eq!(app.session.documents().len(), 1);
    click(&mut app, "恢复默认");
    assert_eq!(app.shortcut_draft.as_ref().unwrap().save, "Ctrl+S");
    assert_eq!(app.state.key_bindings.save, "F7");
    click(&mut app, "取消");
    assert!(app.shortcut_draft.is_none());
    assert_eq!(app.state.key_bindings.save, "F7");
    frame(&mut app, vec![]);
    app.execute(AppCommand::ShortcutSettings);
    frame(&mut app, vec![]);
    app.shortcut_draft.as_mut().unwrap().save = "F8".into();
    click(&mut app, "应用");
    assert!(app.shortcut_draft.is_none());
    assert_eq!(app.state.key_bindings.save, "F8");
    frame(&mut app, vec![]);
    app.execute(AppCommand::ShortcutSettings);
    frame(&mut app, vec![]);
    app.shortcut_draft.as_mut().unwrap().save = "F9".into();
    assert!(app.session[0].content.is_empty());
    frame(
        &mut app,
        vec![
            egui::Event::Key {
                key: Key::Escape,
                pressed: true,
                physical_key: None,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::Text("继续".into()),
        ],
    );
    assert!(app.shortcut_draft.is_none());
    assert_eq!(app.state.key_bindings.save, "F8");
    assert_eq!(app.session[0].content, "继续");
    frame(&mut app, vec![egui::Event::Text("编辑".into())]);
    assert_eq!(app.session[0].content, "继续编辑");
}

#[test]
fn local_path_policy_blocks_workspace_escape() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path().join("workspace");
    let outside = directory.path().join("outside.txt");
    fs::create_dir(&workspace).unwrap();
    fs::write(&outside, "secret").unwrap();
    let inside = workspace.join("note.md");
    fs::write(&inside, "safe").unwrap();

    assert!(path_is_within(&inside, &workspace));
    assert!(!path_is_within(&outside, &workspace));
}

#[test]
fn heading_line_navigation_handles_unicode_and_out_of_range_lines() {
    let source = "标题\r\n第二行\nthird";
    let line_start_byte =
        |text: &str, line| char_to_byte(text, editing::char_index_for_line(text, line));
    assert_eq!(line_start_byte(source, 1), 0);
    assert_eq!(&source[line_start_byte(source, 2)..], "第二行\nthird");
    assert_eq!(&source[line_start_byte(source, 3)..], "third");
    assert_eq!(line_start_byte(source, 99), source.len());
}

#[test]
fn confirmation_never_authorizes_a_later_disk_version() {
    for removed in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("并发.md");
        fs::write(&path, "原文").unwrap();
        let mut app = isolated_app(directory.path());
        app.open_paths([path.clone()]);
        app.insert_text("草稿🙂", EditKind::Typing);
        app.save_recovery_snapshot();
        let before = app.session[0].snapshot();
        if removed {
            fs::remove_file(&path).unwrap();
        } else {
            fs::write(&path, "外部甲").unwrap();
        }
        let result = app.save_current_path(0, |target, exists| {
            assert_eq!(exists, !removed);
            let timestamp = fs::metadata(target).and_then(|m| m.modified()).ok();
            fs::write(target, "外部乙").unwrap();
            if let Some(modified) = timestamp {
                fs::File::options()
                    .write(true)
                    .open(target)
                    .unwrap()
                    .set_modified(modified)
                    .unwrap();
            }
            true
        });
        assert_eq!(fs::read_to_string(&path).unwrap(), "外部乙");
        assert!(result.unwrap_err().contains("保存期间发生变化"));
        assert_eq!(app.session[0].snapshot(), before);
        assert!(app.session[0].dirty);
        assert!(app.session[0].can_undo());
        assert!(app.external_changes.has_conflict(app.session[0].id()));
        assert_eq!(app.recovery_store.load().unwrap()[0].content, before.text());

        assert!(!app.save_current_path(0, |_, _| false).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), "外部乙");
        assert!(app.save_current_path(0, |_, _| true).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), before.text());
        assert!(!app.session[0].dirty);
    }
}

#[test]
fn selected_save_path_does_not_overwrite_a_concurrent_creator() {
    for encoding in [None, Some(TextEncoding::Utf8)] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        let original = directory.path().join("utf16-original.md");
        let original_bytes = [0xff, 0xfe]
            .into_iter()
            .chain(
                "original\r\n内容\r\n"
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes),
            )
            .collect::<Vec<_>>();
        fs::write(&original, &original_bytes).unwrap();
        app.open_paths([original.clone()]);
        assert_eq!(app.session[0].encoding, TextEncoding::Utf16Le);
        assert_eq!(
            app.session[0].line_ending,
            crate::document::LineEnding::CrLf
        );
        app.session[0].edit(EditKind::Typing, None, |text| {
            *text = "local draft\n修改\n".to_owned();
            None
        });
        let snapshot = app.session[0].snapshot();
        let path = directory.path().join("new.md");
        assert!(!path.exists());
        app.save_recovery_snapshot();
        crate::document::CREATE_TARGET_BEFORE_ATOMIC_PERSIST.with(|create| create.set(true));

        let result = app.save_to_selected_path(0, path.clone(), encoding);

        assert_eq!(fs::read_to_string(path).unwrap(), "concurrent creator");
        assert!(result.is_err());
        assert_eq!(app.session[0].snapshot(), snapshot);
        let recovery = app.recovery_store.load().unwrap();
        assert_eq!(recovery.len(), 1);
        assert_eq!(recovery[0].content, app.session[0].content);
        // Opening resolves short paths and symlinks before saving starts.
        assert_eq!(app.session[0].path.as_deref(), snapshot.path());
        assert_eq!(app.session[0].encoding, TextEncoding::Utf16Le);
        assert_eq!(
            app.session[0].line_ending,
            crate::document::LineEnding::CrLf
        );
        assert_eq!(fs::read(&original).unwrap(), original_bytes);
        assert!(app.session[0].dirty);
        assert!(app.session[0].can_undo());
        assert!(Document::open(&original).is_err());
    }
}

#[test]
fn selected_save_path_preserves_confirmed_existing_target_semantics() {
    for encoding in [None, Some(TextEncoding::Utf8)] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.session[0].edit(EditKind::Typing, None, |text| {
            *text = "confirmed replacement".to_owned();
            None
        });
        let path = directory.path().join("existing.md");
        fs::write(&path, "old target").unwrap();

        app.save_to_selected_path(0, path.clone(), encoding)
            .unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "confirmed replacement");
        assert!(!app.session[0].dirty);
        assert!(Document::open(&path).is_err());
    }
}

#[test]
fn editor_ime_candidate_area_tracks_the_caret_in_a_tall_editor() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.session[0].content = "A🙂B".into();
        app.session[0].update_after_edit();
        app.queue_editor_selection(1..1);
        app.state.view_mode = mode;
        let ctx = Context::default();
        install_fonts(&ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        let output = shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                text: "zhong'wen".into(),
                active_range_chars: Some(0..8),
            })],
        );
        let ime = output
            .platform_output
            .ime
            .expect("focused editor enables IME");
        assert!(
            (ime.rect.bottom() - ime.cursor_rect.bottom()).abs() <= 1.0,
            "mode={mode:?}: candidate area {:?} must end at caret {:?}, not at the bottom of the editor",
            ime.rect,
            ime.cursor_rect,
        );
    }
}

#[test]
fn styled_quick_link_retains_bold_italic_selection_and_history_in_every_editor() {
    for mode in [ViewMode::Hybrid, ViewMode::Edit, ViewMode::Split] {
        let directory = tempfile::tempdir().unwrap();
        let mut app = isolated_app(directory.path());
        app.new_document();
        app.state.view_mode = mode;
        let before = "A中文🙂B\n\n甲🙂\n乙\n";
        app.session[0].content = before.into();
        app.session[0].update_after_edit();
        app.queue_editor_selection(1..3);
        let ctx = Context::default();
        install_fonts(&ctx);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        for key in [Key::B, Key::I, Key::K] {
            shortcut_editor_frame(&mut app, &ctx, vec![command_key(key)]);
            drain_ordered_input(&mut app, &ctx);
        }
        let linked = "A[***中文***](https://)🙂B\n\n甲🙂\n乙\n";
        assert_eq!(app.session[0].content, linked, "{mode:?}");
        assert_eq!(app.active_selection(0), 5..7, "{mode:?}");
        let html = markdown::render_html_fragment(linked);
        for tag in ["<strong>", "<em>", "<a "] {
            assert!(html.contains(tag), "{html}");
        }
        for expected in ["A***中文***🙂B", "A**中文**🙂B", "A中文🙂B"] {
            app.undo_active();
            shortcut_editor_frame(&mut app, &ctx, vec![]);
            assert_eq!(app.session[0].content, format!("{expected}\n\n甲🙂\n乙\n"));
        }
        assert_eq!(app.active_selection(0), 1..3);
        for _ in 0..3 {
            app.redo_active();
            shortcut_editor_frame(&mut app, &ctx, vec![]);
        }
        assert_eq!(app.session[0].content, linked);
        assert_eq!(app.active_selection(0), 5..7);
    }
}
