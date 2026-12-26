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
