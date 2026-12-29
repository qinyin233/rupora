//! Undo boundaries are the same for individual events and native input batches.
use super::*;
use egui::Event::{Cut, Paste, Text, WindowFocused};

fn history_editor(root: &Path, mode: ViewMode) -> (RuporaApp, Context) {
    let mut app = isolated_app(root);
    app.new_document();
    app.state.view_mode = mode;
    app.queue_editor_selection(0..0);
    let ctx = panel_input::context();
    ctx.options_mut(|o| o.max_passes = 1.try_into().unwrap());
    (app, ctx)
}

#[test]
fn editing_back_to_the_original_content_clears_the_modified_notice() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        for (initial, clean) in [("", "空白文稿"), ("甲", "与上次保存一致")] {
            let directory = tempfile::tempdir().unwrap();
            let (mut app, ctx) = history_editor(directory.path(), mode);
            if !initial.is_empty() {
                let path = directory.path().join("观察.md");
                fs::write(&path, initial).unwrap();
                app.open_paths([path]);
                app.state.view_mode = mode;
                app.queue_editor_selection(1..1);
            }
            shortcut_editor_frame(&mut app, &ctx, vec![]);
            shortcut_editor_frame(&mut app, &ctx, vec![Text("新".into())]);
            drain_ordered_input(&mut app, &ctx);
            assert!(app.session.active().unwrap().dirty);
            assert_eq!(app.status, "已修改", "{mode:?}");
            shortcut_editor_frame(&mut app, &ctx, vec![panel_input::pressed(Key::Backspace)]);
            drain_ordered_input(&mut app, &ctx);
            let doc = app.session.active().unwrap();
            assert_eq!(doc.content, initial);
            assert!(!doc.dirty && doc.can_undo());
            assert_eq!(app.status, clean, "{mode:?}");
        }
    }
}

#[test]
fn typing_deleting_and_pasting_have_distinct_undo_steps_even_in_one_batch() {
    let key = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        for batched in [false, true] {
            for (events, states) in [
                (
                    vec![
                        Text("甲".into()),
                        Text("新".into()),
                        key(Key::Backspace),
                        Text("乙".into()),
                    ],
                    vec!["", "甲新", "甲", "甲乙"],
                ),
                (
                    vec![Text("甲".into()), Paste("🙂乙".into()), Text("新".into())],
                    vec!["", "甲", "甲🙂乙", "甲🙂乙新"],
                ),
                (
                    vec![
                        Text("甲".into()),
                        Paste("乙".into()),
                        Paste("丙".into()),
                        key(Key::Backspace),
                    ],
                    vec!["", "甲", "甲乙", "甲乙丙", "甲乙"],
                ),
                (
                    vec![
                        Text("甲".into()),
                        Text("乙".into()),
                        key(Key::Backspace),
                        key(Key::Backspace),
                    ],
                    vec!["", "甲乙", ""],
                ),
                (
                    vec![
                        Text("甲".into()),
                        command_key(Key::A),
                        Cut,
                        Text("乙".into()),
                    ],
                    vec!["", "甲", "", "乙"],
                ),
            ] {
                let directory = tempfile::tempdir().unwrap();
                let (mut app, ctx) = history_editor(directory.path(), mode);
                shortcut_editor_frame(&mut app, &ctx, vec![]);
                let label = format!("{mode:?} batched={batched} {events:?}");
                if batched {
                    shortcut_editor_frame(&mut app, &ctx, events);
                    drain_ordered_input(&mut app, &ctx);
                } else {
                    for event in events {
                        shortcut_editor_frame(&mut app, &ctx, vec![event]);
                        drain_ordered_input(&mut app, &ctx);
                    }
                }
                let expected: Vec<_> = states
                    .iter()
                    .rev()
                    .chain(states.iter().skip(1))
                    .copied()
                    .collect();
                let history = shortcut_history(&mut app);
                let actual: Vec<_> = history.iter().map(|s| s.0.as_str()).collect();
                assert_eq!(actual, expected, "{label}");
            }
        }
    }
}

#[test]
fn typed_and_pasted_packets_with_focus_events_preserve_each_undo_step() {
    for mode in [ViewMode::Hybrid, ViewMode::Edit, ViewMode::Split] {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, ctx) = history_editor(directory.path(), mode);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        // A native focus transition takes the raw packet path. Commands
        // before the first focus change still belong to this editor.
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![
                Text("甲".into()),
                Paste("🙂".into()),
                Text("乙".into()),
                WindowFocused(false),
                WindowFocused(true),
            ],
        );
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(app.session[0].content, "甲🙂乙");
        app.undo_active();
        assert_eq!(app.session[0].content, "甲🙂", "{mode:?}");
        app.undo_active();
        assert_eq!(app.session[0].content, "甲");
        app.undo_active();
        assert_eq!(app.session[0].content, "");
        assert_eq!(ctx.options(|o| o.max_passes.get()), 1);
    }
}

#[test]
fn adjacent_pastes_survive_the_pass_limit_and_switching_tabs() {
    for mode in [ViewMode::Hybrid, ViewMode::Edit, ViewMode::Split] {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, ctx) = history_editor(directory.path(), mode);
        shortcut_editor_frame(&mut app, &ctx, vec![]);
        let mut events = vec![Paste("甲".into()); MAX_ORDERED_INPUT_PASSES + 2];
        events.extend([command_key(Key::N), Text("新".into()), Paste("稿".into())]);
        shortcut_editor_frame(&mut app, &ctx, events);
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(app.session.active_index(), Some(1), "{mode:?}");
        assert_eq!(app.session[1].content, "新稿");
        app.undo_active();
        assert_eq!(app.session[1].content, "新");
        app.cycle_document(false);
        for count in (1..=MAX_ORDERED_INPUT_PASSES + 2).rev() {
            assert_eq!(app.session[0].content, "甲".repeat(count));
            app.undo_active();
            assert_eq!(app.active_selection(0), count - 1..count - 1);
        }
        assert!(app.session[0].content.is_empty() && !app.session[0].dirty);
        assert_eq!(ctx.options(|o| o.max_passes.get()), 1);
    }
}

#[test]
fn edits_that_arrive_on_the_first_frame_keep_their_undo_boundaries() {
    for mode in [ViewMode::Edit, ViewMode::Split, ViewMode::Hybrid] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx) = history_editor(dir.path(), mode);
        shortcut_editor_frame(
            &mut app,
            &ctx,
            vec![Text("首".into()), Paste("🙂".into()), Text("尾".into())],
        );
        drain_ordered_input(&mut app, &ctx);
        assert_eq!(app.session[0].content, "首🙂尾", "{mode:?}");
        app.undo_active();
        assert_eq!(app.session[0].content, "首🙂", "{mode:?}");
        app.undo_active();
        assert_eq!(app.session[0].content, "首", "{mode:?}");
    }
}
