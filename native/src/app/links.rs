//! Single-link sheet shared by the toolbar, format menu and keyboard.
use super::*;
mod picker;
use crate::editing::link::LinkDraft;
use picker::{Picker, Targets};

fn modal_id() -> egui::Id {
    egui::Id::new("edit-link")
}
pub(super) fn modal_layer() -> egui::LayerId {
    egui::LayerId::new(egui::Order::Foreground, modal_id())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Field {
    Address,
    Label,
    Title,
}

impl Field {
    pub(super) fn id(self) -> egui::Id {
        modal_id().with(self)
    }
    fn show(self, ui: &mut Ui, value: &mut String, opening: bool, palette: AppPalette) -> bool {
        let (name, hint) = match self {
            Self::Address => ("链接地址", "https://、相对路径或 #标题"),
            Self::Label => ("显示文字", "留空时使用链接地址"),
            Self::Title => ("链接说明", "可选，补充链接用途"),
        };
        ui.label(RichText::new(name).size(13.).color(palette.secondary));
        let id = self.id();
        if opening {
            // A fresh undo stack for each field on every invocation.
            let mut edit = egui::text_edit::TextEditState::default();
            if self == Self::Address {
                ui.memory_mut(|m| m.request_focus(id));
                edit.cursor.set_char_range(Some(CCursorRange::two(
                    CCursor::new(0),
                    CCursor::new(value.chars().count()),
                )));
            }
            edit.store(ui.ctx(), id);
        }
        let width = ui.available_width();
        let response = fields::edit(ui, id, value, |ui, value| {
            ui.add_sized(
                [width, 34.],
                TextEdit::singleline(value)
                    .id(id)
                    .background_color(palette.code_bg)
                    .desired_width(width - 22.)
                    .margin(Margin::symmetric(10, 6))
                    .char_limit(LinkDraft::FIELD_LIMIT)
                    .return_key(None)
                    .hint_text(hint),
            )
            .reveal_on_focus()
        });
        if opening && self == Self::Address {
            response.request_focus();
        }
        crate::editor_buffer::set_accessible_label(ui.ctx(), id, name);
        response.changed()
    }
}

pub(super) struct LinkEditor {
    pub(super) draft: LinkDraft,
    opening: bool,
    picker: Option<Picker>,
    close_requested: bool,
    error: Option<&'static str>,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Action {
    Apply,
    Remove,
    Headings,
    Files,
    Back,
    Cancel,
}

// Holding Enter while choosing a target must not submit the sheet.
fn confirm_pressed(ui: &Ui) -> bool {
    ui.input_mut(|input| {
        let mut confirm = false;
        input.events.retain(|event| {
            if let egui::Event::Key {
                key: Key::Enter,
                pressed: true,
                modifiers,
                repeat,
                ..
            } = event
                && modifiers.is_none()
            {
                confirm |= !*repeat;
                return false;
            }
            true
        });
        confirm
    })
}

impl LinkEditor {
    pub(super) fn defer_exit(&mut self) {
        self.close_requested = true;
        if self.picker.take().is_some() {
            self.opening = true;
        }
    }
    pub(super) fn editing_field(&self, id: egui::Id) -> bool {
        id == picker::query_id()
            || [Field::Address, Field::Label, Field::Title]
                .into_iter()
                .any(|field| field.id() == id)
    }

    fn heading(
        &self,
        ui: &mut Ui,
        palette: AppPalette,
        workspace: bool,
        stale: bool,
    ) -> Option<Action> {
        let compact = ui.available_width() < 336.;
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(26.), egui::Sense::hover());
            ui.painter().rect_filled(rect, 6., palette.accent_soft);
            paint_app_icon(ui.painter(), rect.shrink(4.), AppIcon::Link, palette.accent);
            ui.heading(if self.draft.existing() {
                "编辑链接"
            } else {
                "插入链接"
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.;
                let files = ui
                    .add_enabled(
                        workspace && !stale,
                        Button::new(if compact { "文稿" } else { "工作区文稿" }),
                    )
                    .on_disabled_hover_text("打开工作区后可选择文稿");
                let headings = ui.add_enabled(
                    !stale,
                    Button::new(if compact { "标题" } else { "本篇标题" }),
                );
                if files.command_clicked() {
                    Some(Action::Files)
                } else if headings.command_clicked() {
                    Some(Action::Headings)
                } else {
                    None
                }
            })
            .inner
        })
        .inner
    }

    fn content(
        &mut self,
        ui: &mut Ui,
        palette: AppPalette,
        stale: bool,
        workspace: bool,
    ) -> Option<Action> {
        let screen = ui.ctx().content_rect();
        let width = (screen.width() - 64.).clamp(230., 438.);
        ui.set_width(width);
        let opening = std::mem::take(&mut self.opening);
        let existing = self.draft.existing();
        let mut action = self.heading(ui, palette, workspace, stale);
        ui.add_space(6.);
        let compact = screen.height() < 366.;
        let height = (screen.height() - 164.).max(74.);
        dialog_scroll(ui, height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (field, value) in [
                    (Field::Address, &mut self.draft.destination),
                    (Field::Label, &mut self.draft.label),
                    (Field::Title, &mut self.draft.title),
                ] {
                    let show = |ui: &mut Ui| field.show(ui, value, opening, palette);
                    let changed = if compact {
                        ui.horizontal(show).inner
                    } else {
                        ui.scope(show).inner
                    };
                    if changed {
                        self.error = None;
                    }
                    if !compact {
                        ui.add_space(4.);
                    }
                }
            });
        let error = if stale {
            Some("文稿已更改，请取消并重新选择链接")
        } else {
            self.error.or_else(|| self.draft.validate().err())
        };
        let empty = self.draft.destination.trim().is_empty();
        let composing = fields::busy(ui.ctx());
        let notice = composing
            .then_some("请先确认输入法候选字，或按 Esc 取消输入")
            .or(error
                .filter(|_| !empty || stale || self.error.is_some())
                .or(self
                    .close_requested
                    .then_some("请先应用或取消链接编辑，再退出")));
        let hint = if existing {
            "移除链接会保留原来的显示文字"
        } else {
            "显示文字支持 Markdown 格式"
        };
        ui.label(
            RichText::new(notice.unwrap_or(hint))
                .size(13.)
                .color(if notice.is_some() {
                    palette.accent
                } else {
                    palette.secondary
                }),
        );
        ui.add_space(6.);
        if ui.memory(|m| m.focused().is_some_and(|id| self.editing_field(id)))
            && confirm_pressed(ui)
            && !stale
            && !composing
        {
            if error.is_some() {
                self.error = error;
                ui.memory_mut(|m| m.request_focus(Field::Address.id()));
            } else {
                action = Some(Action::Apply);
            }
        }
        ui.horizontal(|ui| {
            if existing
                && ui
                    .add_enabled(
                        !stale && !composing,
                        Button::new(RichText::new("移除链接").color(palette.accent))
                            .frame(false)
                            .min_size(Vec2::new(72., 32.)),
                    )
                    .command_clicked()
            {
                action = Some(Action::Remove);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if existing { "应用" } else { "插入" };
                if ui
                    .add_enabled(
                        error.is_none() && !composing,
                        Button::new(RichText::new(label).strong().color(palette.surface))
                            .fill(palette.accent)
                            .min_size(Vec2::new(72., 32.)),
                    )
                    .command_clicked()
                {
                    action = Some(Action::Apply);
                }
                if ui
                    .add_sized([60., 32.], Button::new("取消"))
                    .command_clicked()
                {
                    action = Some(Action::Cancel);
                }
            });
        });
        action
    }
}

impl RuporaApp {
    pub(super) fn open_link_editor(&mut self) {
        self.start_link(false);
    }

    pub(super) fn start_link(&mut self, quick: bool) {
        if self.dialog_open() {
            return;
        }
        if self.state.view_mode == ViewMode::Preview {
            self.status = "请切换到写作、源码或分栏模式后编辑链接".into();
            return;
        }
        let Some(document) = self.session.active_mut() else {
            self.status = "请先打开文稿".into();
            return;
        };
        let selection = self.editor_surface.selection(document);
        match LinkDraft::open(document, self.editor_surface.history_selection(selection)) {
            Ok(draft) if quick && !draft.existing() => match draft.insert_placeholder(document) {
                Ok(selection) => {
                    self.editor_surface
                        .document_edited(document, Some(selection));
                    self.status = "已插入链接".into();
                }
                Err(message) => {
                    self.status = message.into();
                    self.refocus_editor();
                }
            },
            Ok(draft) => {
                self.editor_surface.cancel_focus_request();
                self.find_focus_requested = None;
                self.link_editor = Some(LinkEditor {
                    draft,
                    opening: true,
                    picker: None,
                    close_requested: false,
                    error: None,
                });
            }
            Err(message) => {
                self.status = message.into();
                self.refocus_editor();
            }
        }
    }

    pub(super) fn open_heading_picker(&mut self) {
        if self.dialog_open() {
            return;
        }
        self.open_link_editor();
        if let Some(editor) = &mut self.link_editor
            && let Some(doc) = self.session.active_mut()
        {
            editor.picker = Some(Picker::new(Targets::Headings(doc.heading_anchors())));
        }
    }

    pub(super) fn link_window(&mut self, root: &mut Ui) {
        let Some(editor) = self.link_editor.as_mut() else {
            return;
        };
        let stale = self
            .session
            .active()
            .is_none_or(|doc| doc.snapshot_token() != editor.draft.token);
        let palette = app_palette(self.state.dark);
        let modal = egui::Modal::new(modal_id())
            .frame(
                egui::Frame::window(root.style())
                    .inner_margin(18.)
                    .corner_radius(12.)
                    .fill(palette.surface),
            )
            .show(root.ctx(), |ui| {
                if let Some(picker) = &mut editor.picker {
                    if stale || !picker.current(&self.library.files) {
                        return Some(Action::Back);
                    }
                    return picker
                        .show(ui, &mut editor.draft, palette)
                        .then_some(Action::Back);
                }
                editor.content(ui, palette, stale, self.workspace.is_some())
            });
        let close = modal.should_close() || modal.inner == Some(Action::Cancel);
        if modal.inner == Some(Action::Back) || (close && editor.picker.is_some()) {
            editor.picker = None;
            editor.opening = true;
            editor.error = None;
            self.ordered_shell_pending = true;
            root.ctx().request_discard("restore link fields");
            root.ctx().request_repaint();
            return;
        }
        if close {
            if !stale {
                self.editor_surface
                    .restore_selection(editor.draft.selection.clone());
            }
            self.link_editor = None;
            return;
        }
        if let Some(action) = modal.inner
            && let Some(doc) = self.session.active_mut()
        {
            if matches!(action, Action::Headings | Action::Files) {
                let targets = if action == Action::Headings {
                    Targets::Headings(doc.heading_anchors())
                } else {
                    let Some(workspace) = &self.workspace else {
                        return;
                    };
                    let files = self.library.files.clone();
                    let current = doc
                        .path
                        .as_ref()
                        .map(|path| files.workspace_path(path).into_owned());
                    Targets::Files {
                        root: workspace.root.clone(),
                        files,
                        current,
                    }
                };
                editor.picker = Some(Picker::new(targets));
                self.ordered_shell_pending = true;
                root.ctx().request_discard("focus link target picker");
                root.ctx().request_repaint();
                return;
            }
            let remove = action == Action::Remove;
            match editor.draft.apply(doc, remove) {
                Ok(selection) => {
                    let changed = doc.snapshot_token() != editor.draft.token;
                    if changed {
                        self.editor_surface.document_edited(doc, Some(selection));
                    } else {
                        self.editor_surface
                            .restore_selection(editor.draft.selection.clone());
                    }
                    self.status = if !changed {
                        "链接未更改"
                    } else if remove {
                        "已移除链接"
                    } else if editor.draft.existing() {
                        "已更新链接"
                    } else {
                        "已插入链接"
                    }
                    .into();
                    self.link_editor = None;
                }
                Err(error) => editor.error = Some(error),
            }
        }
    }
}
