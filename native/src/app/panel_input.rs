//! Shared inputs for keyboard and accessibility tests of navigation panels.
use super::*;
use egui::accesskit::{Action, ActionRequest, NodeId, TreeId, TreeUpdate};

pub(super) fn context() -> Context {
    let ctx = Context::default();
    ctx.enable_accesskit();
    install_fonts(&ctx);
    apply_theme(&ctx, false);
    ctx
}

pub(super) fn node(tree: &TreeUpdate, name: &str) -> NodeId {
    tree.nodes
        .iter()
        .find(|(_, node)| node.label() == Some(name))
        .unwrap_or_else(|| {
            panic!(
                "missing {name}, labels {:?}",
                tree.nodes
                    .iter()
                    .filter_map(|(_, node)| node.label())
                    .take(32)
                    .collect::<Vec<_>>()
            )
        })
        .0
}

pub(super) fn target(tree: &TreeUpdate, name: &str, action: Action) -> egui::Event {
    egui::Event::AccessKitActionRequest(ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: node(tree, name),
        data: None,
    })
}

pub(super) fn pressed(key: Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

pub(super) fn send(app: &mut RuporaApp, ctx: &Context, events: Vec<egui::Event>) -> TreeUpdate {
    let size = egui::vec2(820., 560.);
    let mut frame = editor_frame_at_size(app, ctx, events, size);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !app.ordered_raw_input.is_empty()
        || app.ordered_shell_pending
        || app.ordered_input_pass.is_some()
    {
        frame = editor_frame_at_size(app, ctx, vec![], size);
        assert!(Instant::now() < deadline);
    }
    frame.platform_output.accesskit_update.unwrap()
}

pub(super) fn wait_for(app: &mut RuporaApp, ctx: &Context, label: &str) -> TreeUpdate {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let tree = send(app, ctx, vec![]);
        if label.is_empty() && !app.dialog_open()
            || !label.is_empty()
                && tree
                    .nodes
                    .iter()
                    .any(|(_, n)| n.label().or(n.value()).is_some_and(|s| s.contains(label)))
        {
            return tree;
        }
        assert!(
            Instant::now() < deadline,
            "waiting for {label}, {:?}",
            tree.nodes
                .iter()
                .filter_map(|(_, n)| n.label().or(n.value()))
                .take(60)
                .collect::<Vec<_>>()
        );
        std::thread::yield_now();
    }
}
