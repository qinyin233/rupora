//! Find and run any command with the keyboard or a pointing device.
use super::*;

pub(super) fn query_id() -> egui::Id {
    egui::Id::new("command-query")
}

const COMMANDS: &[(&str, AppCommand)] = &[
    ("新建文档", AppCommand::New),
    ("打开文件", AppCommand::Open),
    ("快速打开", AppCommand::QuickOpen),
    ("打开工作区", AppCommand::OpenFolder),
    ("保存", AppCommand::Save),
    ("全部保存", AppCommand::SaveAll),
    ("下一篇文稿", AppCommand::NextDocument),
    ("上一篇文稿", AppCommand::PreviousDocument),
    ("关闭当前文稿", AppCommand::CloseDocument),
    ("另存为", AppCommand::SaveAs),
    ("另存为 UTF-8…", AppCommand::SaveAsUtf8),
    ("按编码重新打开…", AppCommand::ReopenEncoding),
    ("撤销", AppCommand::Undo),
    ("重做", AppCommand::Redo),
    ("查找", AppCommand::Find),
    ("搜索工作区", AppCommand::WorkspaceSearch),
    ("转到行", AppCommand::GoToLine),
    ("返回上一位置", AppCommand::NavigateBack),
    ("前进到下一位置", AppCommand::NavigateForward),
    ("替换", AppCommand::Replace),
    ("导出 HTML", AppCommand::ExportHtml),
    ("导出 PDF", AppCommand::ExportPdf),
    ("打印", AppCommand::Print),
    ("编辑表格", AppCommand::EditTable),
    ("插入目录", AppCommand::InsertToc),
    ("插入脚注", AppCommand::InsertFootnote),
    ("粘贴剪贴板图片", AppCommand::PasteImage),
    ("快捷键设置", AppCommand::ShortcutSettings),
    ("检查更新", AppCommand::CheckUpdates),
    ("打开诊断日志目录", AppCommand::OpenDiagnostics),
    ("关于 RUPORA", AppCommand::About),
    ("切换到分栏模式", AppCommand::SetView(ViewMode::Split)),
    ("切换到阅读模式", AppCommand::SetView(ViewMode::Preview)),
    ("切换到源码模式", AppCommand::SetView(ViewMode::Edit)),
    (
        "切换到所见即所得模式",
        AppCommand::SetView(ViewMode::Hybrid),
    ),
    ("格式：粗体", AppCommand::Format(MarkdownCommand::Bold)),
    ("格式：斜体", AppCommand::Format(MarkdownCommand::Italic)),
    ("插入或编辑链接", AppCommand::EditLink),
    ("快速插入链接", AppCommand::Format(MarkdownCommand::Link)),
    (
        "格式：代码块",
        AppCommand::Format(MarkdownCommand::CodeBlock),
    ),
];

pub(super) fn shortcut_label(command: AppCommand, bindings: &KeyBindings) -> Option<&str> {
    Some(match command {
        AppCommand::New => &bindings.new_document,
        AppCommand::Open => &bindings.open_file,
        AppCommand::QuickOpen => &bindings.quick_open,
        AppCommand::Palette => &bindings.command_palette,
        AppCommand::OpenFolder => &bindings.open_folder,
        AppCommand::Save => &bindings.save,
        AppCommand::SaveAs => &bindings.save_as,
        AppCommand::CloseDocument => &bindings.close_document,
        AppCommand::NextDocument => &bindings.next_document,
        AppCommand::PreviousDocument => &bindings.previous_document,
        AppCommand::Undo => &bindings.undo,
        AppCommand::Redo => &bindings.redo,
        AppCommand::Find => &bindings.find,
        AppCommand::WorkspaceSearch => &bindings.workspace_search,
        AppCommand::GoToLine => &bindings.go_to_line,
        AppCommand::NavigateBack => &bindings.navigate_back,
        AppCommand::NavigateForward => &bindings.navigate_forward,
        AppCommand::Replace => &bindings.replace,
        AppCommand::Format(MarkdownCommand::Bold) => &bindings.bold,
        AppCommand::Format(MarkdownCommand::Italic) => &bindings.italic,
        AppCommand::Format(MarkdownCommand::Link) => &bindings.link,
        AppCommand::EditLink => &bindings.edit_link,
        _ => return None,
    })
}

/// Claim list keys before TextEdit treats arrows as Home/End. Apply them
/// after filtering so text plus Down in one native packet uses the new list.
pub(super) struct Navigation(Vec<Key>);

impl Navigation {
    pub(super) fn take(ui: &Ui, id: egui::Id) -> Self {
        let mut keys = Vec::new();
        if ui.memory(|m| m.has_focus(id)) {
            ui.input_mut(|input| {
                input.events.retain(|event| {
                    if let egui::Event::Key {
                        key,
                        modifiers,
                        pressed: true,
                        repeat,
                        ..
                    } = event
                        && modifiers.is_none()
                        && matches!(key, Key::ArrowUp | Key::ArrowDown | Key::Enter)
                    {
                        if *key != Key::Enter || !repeat {
                            keys.push(*key);
                        }
                        return false;
                    }
                    true
                })
            });
            if keys
                .iter()
                .any(|key| matches!(key, Key::ArrowUp | Key::ArrowDown))
            {
                // Focus traversal is planned before widgets run, even on the
                // first pass before a newly opened field has a keyboard lock.
                ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            }
        }
        Self(keys)
    }

    pub(super) fn choose(
        self,
        count: usize,
        selected: &mut Option<usize>,
        reveal: &mut bool,
    ) -> Option<usize> {
        if count == 0 {
            return None;
        }
        for key in self.0 {
            *reveal = true;
            match key {
                Key::ArrowDown => *selected = Some(selected.map_or(0, |i| (i + 1) % count)),
                Key::ArrowUp => {
                    *selected = Some(selected.map_or(count - 1, |i| (i + count - 1) % count))
                }
                Key::Enter => return selected.filter(|i| *i < count),
                _ => {}
            }
        }
        None
    }
}

/// One scroll model for the command, file, link and body search lists.
/// Only build rows in view. An offscreen accessibility target can otherwise
/// land on the editor behind the dialog when activated by coordinates.
pub(super) struct Results {
    pub label: &'static str,
    pub field: egui::Id,
    pub max_height: f32,
    pub row_height: f32,
    pub fixed_height: bool,
    pub selected: Option<usize>,
    pub reveal: bool,
}

impl Results {
    pub fn show(
        self,
        ui: &mut Ui,
        count: usize,
        mut draw: impl FnMut(&mut Ui, egui::Rect, usize, bool) -> egui::Response,
    ) -> Option<usize> {
        let gap = ui.spacing().item_spacing.y;
        let step = self.row_height + gap;
        let height = ((self.max_height + gap) / step).floor().max(1.) * step - gap;
        // egui's default 64-point minimum can expose a blank sliver of
        // the next result in a one-row viewport, including to AccessKit.
        let mut scroll = dialog_scroll(ui, height)
            .min_scrolled_height(self.row_height)
            .id_salt(self.label)
            .animated(false)
            .auto_shrink([false, !self.fixed_height]);
        if self.reveal {
            let previous =
                egui::scroll_area::State::load(ui.ctx(), ui.make_persistent_id(self.label))
                    .map_or(0., |s| s.offset.y);
            let top = self.selected.unwrap_or_default() as f32 * step;
            let offset = previous.clamp((top + self.row_height - height).max(0.), top);
            scroll = scroll.vertical_scroll_offset(offset);
        }
        let mut clicked = None;
        scroll.show_rows(ui, self.row_height, count, |ui, visible| {
            ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
                node.set_role(egui::accesskit::Role::ListBox);
                node.set_label(self.label);
                node.set_size_of_set(count);
            });
            for i in visible {
                let (_, rect) = ui.allocate_space(Vec2::new(ui.available_width(), self.row_height));
                // show_rows overscans. A partially visible row is clickable
                // only inside the viewport, including for assistive technology.
                let hit = rect.intersect(ui.clip_rect());
                if !hit.is_positive() || !ui.is_rect_visible(rect) {
                    continue;
                }
                let active = self.selected == Some(i);
                let row = draw(ui, rect, i, active).reveal_on_focus();
                ui.ctx().accesskit_node_builder(row.id, |node| {
                    node.set_role(egui::accesskit::Role::ListBoxOption);
                    node.set_selected(active);
                    node.set_position_in_set(i + 1);
                    node.set_bounds(egui::accesskit::Rect {
                        x0: hit.min.x.into(),
                        y0: hit.min.y.into(),
                        x1: hit.max.x.into(),
                        y1: hit.max.y.into(),
                    });
                });
                if active {
                    ui.ctx().accesskit_node_builder(self.field, |node| {
                        node.set_active_descendant(row.id.accesskit_id());
                    });
                }
                if row.command_clicked() {
                    clicked = Some(i);
                }
            }
        });
        clicked
    }
}

impl RuporaApp {
    pub(super) fn open_command_palette(&mut self) {
        if self.quick_open.is_some() || self.line_jump.is_some() || self.workspace_search.open {
            self.quick_open = None;
            self.line_jump = None;
            self.workspace_search.close();
            self.command_selected = None;
            self.command_query.clear();
        }
        self.command_palette_open = true;
        self.command_focus_requested = true;
    }

    pub(super) fn close_command_palette(&mut self) {
        self.quick_open = None;
        self.line_jump = None;
        self.workspace_search.close();
        self.command_palette_open = false;
        self.command_focus_requested = false;
        self.command_query.clear();
        self.command_selected = None;
        self.refocus_editor();
    }

    pub(super) fn command_palette(&mut self, root: &mut Ui) {
        if !self.command_palette_open {
            return;
        }
        if self.workspace_search.open {
            self.workspace_search_window(root);
            return;
        }
        if self.line_jump.is_some() {
            self.line_jump_window(root);
            return;
        }
        if self.quick_open.is_some() {
            self.quick_open_window(root);
            return;
        }
        let mut open = true;
        let mut command = None;
        let screen = root.ctx().content_rect();
        let max_height = (screen.height() - 220.).clamp(78., 360.);
        let top = if screen.height() < 450. { 8. } else { 40. };
        let width = (screen.width() - 66.).clamp(220., 430.);
        egui::Window::new("命令面板")
            .id(egui::Id::new("command-palette"))
            .anchor(egui::Align2::CENTER_TOP, [0., top])
            .fade_in(false)
            .default_width(width)
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(root.ctx(), |ui| {
                ui.set_width(width);
                let id = query_id();
                let navigation = Navigation::take(ui, id);
                let response = fields::edit(ui, id, &mut self.command_query, |ui, value| {
                    ui.add_sized(
                        [ui.available_width(), 30.0],
                        TextEdit::singleline(value)
                            .id(id)
                            .return_key(None)
                            .hint_text("搜索命令，例如：全部保存、阅读、粗体"),
                    )
                });
                crate::editor_buffer::set_accessible_label(ui.ctx(), id, "搜索命令");
                let opening = std::mem::take(&mut self.command_focus_requested);
                if opening {
                    self.editor_surface.cancel_focus_request();
                    response.request_focus();
                }
                let query = self.command_query.trim().to_ascii_lowercase();
                let filtered: Vec<_> = COMMANDS
                    .iter()
                    .copied()
                    .filter(|(label, _)| {
                        query.is_empty() || label.to_ascii_lowercase().contains(&query)
                    })
                    .collect();
                let mut reveal = opening || response.changed();
                if reveal {
                    self.command_selected =
                        (!query.is_empty() && !filtered.is_empty()).then_some(0);
                }
                let count = filtered.len();
                if response.has_focus()
                    && let Some(i) =
                        navigation.choose(count, &mut self.command_selected, &mut reveal)
                {
                    command = Some(filtered[i].1);
                }
                ui.separator();
                if count == 0 {
                    ui.label(RichText::new("没有匹配命令").weak());
                    return;
                }
                let click = Results {
                    label: "匹配命令",
                    field: id,
                    max_height,
                    row_height: ui.spacing().interact_size.y.max(26.),
                    fixed_height: false,
                    selected: self.command_selected,
                    reveal,
                }
                .show(ui, count, |ui, rect, i, active| {
                    let (name, action) = filtered[i];
                    let retry = match action {
                        AppCommand::CheckUpdates => self.update_retry_label(ui.ctx()),
                        _ => None,
                    };
                    let label = retry.as_deref().unwrap_or(name);
                    let shortcut = shortcut_label(action, &self.state.key_bindings)
                        .map(|binding| shortcuts::display_shortcut(ui, binding))
                        .unwrap_or_default();
                    // Use the command's identity, not its filtered position.
                    let mut slot = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt(("palette-row", name))
                            .max_rect(rect)
                            .layout(Layout::centered_and_justified(egui::Direction::TopDown)),
                    );
                    let row = slot.add(
                        Button::selectable(active, label)
                            .shortcut_text(shortcut)
                            .truncate(),
                    );
                    ui.ctx()
                        .accesskit_node_builder(row.id, |node| node.set_label(label));
                    row
                });
                if let Some(i) = click {
                    command = Some(filtered[i].1);
                }
                ui.separator();
                ui.weak(format!(
                    "↑ ↓ 选择    Enter 执行    Esc 关闭    ·    {count} 项"
                ));
            });
        if !open || command.is_some() {
            self.close_command_palette();
        }
        if let Some(command) = command {
            self.execute(command);
        }
    }
}
