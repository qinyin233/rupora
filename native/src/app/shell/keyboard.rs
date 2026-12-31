//! Limit keyboard navigation to enabled items in the current popup. Keep
//! only egui IDs from the previous pass. Commands still use normal buttons.
use super::*;
use egui::{
    Id, Response,
    menu::{MenuState, SubMenu, SubMenuButton},
};

#[derive(Default)]
pub(in crate::app) struct MenuKeys {
    rows: Vec<Id>,
    nested: Vec<Id>,
    parent: Option<Id>,
    enter: Option<Id>,
    deferred: Option<Id>,
    keyboard: bool,
    pinned: Option<Id>,
    held: Option<Key>,
}

impl MenuKeys {
    pub(super) fn row(&mut self, response: Response) -> Response {
        if response.enabled() {
            self.rows.push(response.id);
        }
        response.clip_accessible_bounds().reveal_on_focus()
    }

    pub(super) fn begin(&mut self) {
        self.rows.clear();
        self.nested.clear();
        self.parent = None;
    }

    // Holding Enter to open a submenu must not also run its first command.
    // Keep guarding that key after a command hands focus back to the text.
    pub(super) fn guard_activation(&mut self, ctx: &Context, open: bool) {
        if !open {
            self.enter = None;
            self.deferred = None;
            self.keyboard = false;
            self.pinned = None;
        }
        let menu = open && !self.rows.is_empty();
        if !menu && self.held.is_none() {
            return;
        }
        ctx.input_mut(|input| {
            let mut skip_space = false;
            input.events.retain(|event| {
                if std::mem::take(&mut skip_space)
                    && matches!(event, egui::Event::Text(text) if text == " ")
                {
                    return false;
                }
                if let egui::Event::Key {
                    key: key @ (Key::Enter | Key::Space),
                    pressed,
                    repeat,
                    ..
                } = event
                {
                    if *pressed && *repeat && (menu || self.held == Some(*key)) {
                        skip_space = *key == Key::Space;
                        return false;
                    }
                    if *pressed && menu {
                        self.held = Some(*key);
                    } else if self.held == Some(*key) {
                        self.held = None;
                    }
                }
                true
            });
        });
    }

    pub(super) fn navigate(&mut self, ctx: &Context) {
        self.enter = self.deferred.take();
        if ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO || i.pointer.any_pressed()) {
            self.keyboard = false;
            self.pinned = None;
            self.enter = None;
        }
        if self.rows.is_empty() {
            return;
        }
        let mut focus = ctx.memory(|m| m.focused());
        let mut handled = false;
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                else {
                    return true;
                };
                if !(modifiers.is_none() || *key == Key::Tab && modifiers.shift_only()) {
                    return true;
                }
                let nested =
                    self.parent.is_some() && focus.is_none_or(|id| !self.rows.contains(&id));
                let rows = if nested { &self.nested } else { &self.rows };
                let current = focus.and_then(|id| rows.iter().position(|item| *item == id));
                let n = rows.len();
                focus = match key {
                    Key::ArrowLeft if nested => self.parent,
                    Key::ArrowRight if !nested => {
                        self.enter = focus;
                        focus
                    }
                    Key::Home => rows.first().copied(),
                    Key::End => rows.last().copied(),
                    Key::Tab | Key::ArrowDown | Key::ArrowUp if n > 0 => {
                        let i = if modifiers.shift || *key == Key::ArrowUp {
                            (current.unwrap_or(0) + n - 1) % n
                        } else {
                            current.map_or(0, |i| (i + 1) % n)
                        };
                        Some(rows[i])
                    }
                    Key::ArrowLeft | Key::ArrowRight | Key::Tab | Key::ArrowDown | Key::ArrowUp => {
                        focus
                    }
                    _ => return true,
                };
                handled = true;
                false
            })
        });
        self.keyboard |= handled || self.enter.is_some();
        if self.keyboard {
            self.pinned = self.enter.or_else(|| {
                self.parent
                    .filter(|_| focus.is_none_or(|id| !self.rows.contains(&id)))
            });
        }
        if handled {
            ctx.memory_mut(|m| {
                m.move_focus(egui::FocusDirection::None);
                if let Some(id) = focus {
                    m.request_focus(id);
                }
            });
            ctx.request_repaint();
        }
    }
}

impl RuporaApp {
    // A hidden frame skips App::ui and egui forgets the popup at its end.
    // Restore the text target before that happens, without asking the OS
    // to activate the window or affecting unrelated status popups.
    pub(in crate::app) fn dismiss_inactive_menu(&mut self, ctx: &Context) {
        if egui::Popup::is_any_open(ctx)
            && (!self.menu_keys.rows.is_empty() || Navigation::active(ctx).is_some())
        {
            egui::Popup::close_all(ctx);
            self.resume_focus = None;
            self.restore_text_focus();
        }
    }

    pub(super) fn command_group(
        &mut self,
        ui: &mut Ui,
        label: &'static str,
        contents: fn(&mut Self, &mut Ui),
    ) {
        let id = ui.next_auto_id();
        let enter = self.menu_keys.enter == Some(id);
        // A stationary pointer can reopen a submenu on every repaint, even
        // after Left. Only the chosen group gets hover handling until the
        // pointer moves again. Keep real buttons for keyboard and AT clicks.
        let pinned = self.menu_keys.pinned == Some(id);
        let keyboard = self.menu_keys.keyboard;
        if pinned {
            let sub = SubMenu::id_from_widget_id(id);
            MenuState::mark_shown(ui.ctx(), sub);
            MenuState::from_ui(ui, |state, _| state.open_item = Some(sub));
        }
        let first = self.menu_keys.rows.len();
        let group = SubMenuButton::new(label);
        let show = |ui: &mut Ui| {
            Self::compact_menu_contents(ui, label, |ui| contents(self, ui));
            ui.is_sizing_pass()
        };
        let (response, inner) = if keyboard && !pinned {
            let response = ui.add(group.button);
            let inner = if response.clicked() {
                MenuState::from_ui(ui, |state, _| state.open_item = None);
                group.sub_menu.show(ui, &response, show)
            } else {
                None
            };
            (response, inner)
        } else {
            group.ui(ui, show)
        };
        let activated =
            response.command_clicked() && !response.clicked_by(egui::PointerButton::Primary);
        if let Some(measuring) = inner.map(|v| v.inner) {
            // egui measures a new submenu with all of its widgets disabled.
            // Request keyboard focus once, when it becomes interactive.
            if (enter || activated) && measuring {
                self.menu_keys.deferred = Some(response.id);
                ui.ctx().request_repaint();
            }
            self.menu_keys.parent = Some(response.id);
            self.menu_keys.nested = self.menu_keys.rows.split_off(first);
            if (enter || activated)
                && let Some(child) = self.menu_keys.nested.first()
            {
                ui.memory_mut(|m| m.request_focus(*child));
                ui.ctx().request_repaint();
            }
        }
        self.menu_keys.row(response);
    }
}
