//! Keep single-line IME previews out of drafts, actions and field undo stacks.
use super::*;
use egui::{Event, Id, ImeEvent, text_edit::TextEditState};

#[derive(Clone, Copy, Default)]
struct Composition {
    owner: Option<Id>,
    pointer: bool,
}

#[derive(Clone, Default)]
struct Preview {
    value: String,
    state: TextEditState,
}

fn key() -> Id {
    Id::new("field-composition")
}

fn current(ctx: &Context) -> Composition {
    ctx.data(|data| data.get_temp(key())).unwrap_or_default()
}

pub(super) fn busy(ctx: &Context) -> bool {
    let active = current(ctx);
    active.owner.is_some() || active.pointer
}

// The native input hook already separates each preedit, candidate and pointer
// gesture. Handle interruptions before shortcuts or dialogs can consume Escape.
pub(super) fn begin_pass(ctx: &Context) {
    let mut active = current(ctx);
    let Some(id) = active.owner else {
        if active.pointer && !ctx.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
            ctx.data_mut(|data| data.remove::<Composition>(key()));
        }
        return;
    };
    let focused = ctx.memory(|m| m.has_focus(id));
    let (done, interrupt, cancel, pointer) = ctx.input_mut(|i| {
        let mut done = false;
        let mut interrupt = !focused || !i.focused;
        let mut cancel = false;
        let mut pointer = i.pointer.any_pressed();
        i.events.retain(|event| {
            match event {
                Event::Ime(ImeEvent::Commit(_)) => done = true,
                Event::Ime(ImeEvent::Preedit { text, .. }) => done = text.is_empty(),
                Event::Key {
                    key: Key::Escape,
                    pressed: true,
                    ..
                } => {
                    cancel = true;
                    return false;
                }
                Event::Key {
                    key: Key::Z | Key::Y,
                    modifiers,
                    pressed: true,
                    ..
                } if modifiers.command || modifiers.ctrl => {
                    cancel = true;
                    return false;
                }
                Event::Key {
                    key: Key::Enter,
                    pressed: true,
                    ..
                } => return false,
                Event::Key {
                    key: Key::Tab,
                    pressed: true,
                    ..
                }
                | Event::Text(_)
                | Event::Paste(_)
                | Event::Cut => interrupt = true,
                Event::AccessKitActionRequest(action)
                    if action.action == egui::accesskit::Action::Click =>
                {
                    pointer = true
                }
                _ => {}
            }
            true
        });
        (done, interrupt, cancel, pointer)
    });
    if done || interrupt || cancel || pointer {
        // A button can take focus on press but run its command on release.
        active.owner = None;
        active.pointer = pointer;
        ctx.data_mut(|data| {
            data.remove::<Preview>(key());
            data.insert_temp(key(), active);
        });
        if !done {
            ctx.memory_mut(|m| {
                m.interrupt_ime();
                if cancel {
                    m.request_focus(id);
                }
            });
        }
    }
}

pub(super) fn edit(
    ui: &mut Ui,
    id: Id,
    value: &mut String,
    show: impl FnOnce(&mut Ui, &mut String) -> egui::Response,
) -> egui::Response {
    if !ui.memory(|m| m.owns_ime_events(id)) {
        return show(ui, value);
    }
    let start = ui.input_mut(|i| {
        if !i.focused {
            // A platform can finish sending IME events after the window blurred.
            i.events.retain(|e| !matches!(e, Event::Ime(_)));
            return false;
        }
        i.events
            .iter()
            .any(|e| matches!(e, Event::Ime(ImeEvent::Preedit { text, .. }) if !text.is_empty()))
    });
    let mut active = current(ui.ctx());
    if !start && active.owner != Some(id) {
        return show(ui, value);
    }
    // egui's TextEdit replaces the selection on each preedit. Let it render
    // the native candidate underline and caret using a temporary edit state.
    // Cloning the original would share its undoer, so copy only the cursor.
    let original = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    let mut preview = ui
        .data_mut(|data| data.remove_temp::<Preview>(key()))
        .unwrap_or_else(|| {
            let mut state = TextEditState::default();
            state.cursor = original.cursor;
            Preview {
                value: value.clone(),
                state,
            }
        });
    preview.state.store(ui.ctx(), id);
    let mut response = show(ui, &mut preview.value);
    preview.state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    original.store(ui.ctx(), id);
    response.flags.remove(egui::response::Flags::CHANGED);
    if response.has_focus() {
        active.owner = Some(id);
        ui.data_mut(|data| {
            data.insert_temp(key(), active);
            data.insert_temp(key(), preview);
        });
    }
    response
}
