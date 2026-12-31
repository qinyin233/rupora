//! Parse native shortcuts and edit the entire configuration as a draft.
use super::*;

fn settings_id() -> egui::Id {
    egui::Id::new("shortcut-settings")
}

pub(super) fn settings_layer() -> egui::LayerId {
    egui::LayerId::new(egui::Order::Foreground, settings_id())
}

pub(super) fn event_matches_shortcut(event: &egui::Event, binding: &str) -> bool {
    if let egui::Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = event
    {
        parse_shortcut(binding).is_some_and(|shortcut| {
            *key == shortcut.logical_key && modifiers.matches_exact(shortcut.modifiers)
        })
    } else {
        false
    }
}

pub(super) fn display_shortcut(ui: &Ui, binding: &str) -> String {
    parse_shortcut(binding)
        .map(|key| ui.ctx().format_shortcut(&key))
        .unwrap_or_default()
}

pub(super) fn parse_shortcut(specification: &str) -> Option<egui::KeyboardShortcut> {
    let mut modifiers = egui::Modifiers::default();
    let mut key = None;
    let mut letter = false;
    for part in specification.split('+').map(str::trim) {
        match part.to_ascii_uppercase().as_str() {
            "CTRL" | "CMD" | "COMMAND" if !modifiers.command => modifiers.command = true,
            "SHIFT" if !modifiers.shift => modifiers.shift = true,
            "ALT" | "OPTION" if !modifiers.alt => modifiers.alt = true,
            token => {
                if key.is_some() {
                    return None;
                }
                letter = token.len() == 1;
                key = Some(match token {
                    "TAB" => Key::Tab,
                    "LEFT" | "ARROWLEFT" => Key::ArrowLeft,
                    "RIGHT" | "ARROWRIGHT" => Key::ArrowRight,
                    "[" => Key::OpenBracket,
                    "]" => Key::CloseBracket,
                    "A" => Key::A,
                    "B" => Key::B,
                    "C" => Key::C,
                    "D" => Key::D,
                    "E" => Key::E,
                    "F" => Key::F,
                    "G" => Key::G,
                    "H" => Key::H,
                    "I" => Key::I,
                    "J" => Key::J,
                    "K" => Key::K,
                    "L" => Key::L,
                    "M" => Key::M,
                    "N" => Key::N,
                    "O" => Key::O,
                    "P" => Key::P,
                    "Q" => Key::Q,
                    "R" => Key::R,
                    "S" => Key::S,
                    "T" => Key::T,
                    "U" => Key::U,
                    "V" => Key::V,
                    "W" => Key::W,
                    "X" => Key::X,
                    "Y" => Key::Y,
                    "Z" => Key::Z,
                    "F1" => Key::F1,
                    "F2" => Key::F2,
                    "F3" => Key::F3,
                    "F4" => Key::F4,
                    "F5" => Key::F5,
                    "F6" => Key::F6,
                    "F7" => Key::F7,
                    "F8" => Key::F8,
                    "F9" => Key::F9,
                    "F10" => Key::F10,
                    "F11" => Key::F11,
                    "F12" => Key::F12,
                    _ => return None,
                });
            }
        }
    }
    let key = key?;
    if letter && !(modifiers.command || modifiers.alt) {
        return None;
    }
    // Keep unmodified and word-selection arrows in the editor.
    if matches!(key, Key::ArrowLeft | Key::ArrowRight)
        && (!modifiers.alt || (cfg!(target_os = "macos") && !modifiers.command))
    {
        return None;
    }
    if key == Key::Tab {
        if !modifiers.command {
            return None;
        }
        // macOS reserves Command+Tab for switching applications.
        if cfg!(target_os = "macos") {
            modifiers.command = false;
            modifiers.ctrl = true;
        }
    }
    Some(egui::KeyboardShortcut {
        modifiers,
        logical_key: key,
    })
}

fn shortcut_rows(keys: &mut KeyBindings) -> [(&'static str, &mut String); 22] {
    [
        ("新建", &mut keys.new_document),
        ("关闭当前文稿", &mut keys.close_document),
        ("下一篇文稿", &mut keys.next_document),
        ("上一篇文稿", &mut keys.previous_document),
        ("打开", &mut keys.open_file),
        ("打开工作区", &mut keys.open_folder),
        ("快速打开", &mut keys.quick_open),
        ("转到行", &mut keys.go_to_line),
        ("返回上一位置", &mut keys.navigate_back),
        ("前进到下一位置", &mut keys.navigate_forward),
        ("保存", &mut keys.save),
        ("另存为", &mut keys.save_as),
        ("撤销", &mut keys.undo),
        ("重做", &mut keys.redo),
        ("查找", &mut keys.find),
        ("搜索工作区", &mut keys.workspace_search),
        ("替换", &mut keys.replace),
        ("命令面板", &mut keys.command_palette),
        ("粗体", &mut keys.bold),
        ("斜体", &mut keys.italic),
        ("快速插入链接", &mut keys.link),
        ("编辑链接", &mut keys.edit_link),
    ]
}

/// Older profiles may already assign a new default to an existing command.
pub(super) fn preserve_existing_bindings(keys: &mut KeyBindings) {
    let mut bindings: Vec<_> = shortcut_rows(keys)
        .into_iter()
        .filter_map(|(_, value)| parse_shortcut(value))
        .collect();
    for (value, default) in [
        (&mut keys.quick_open, "Ctrl+P"),
        (&mut keys.go_to_line, "Ctrl+G"),
        (&mut keys.workspace_search, "Ctrl+Shift+F"),
        (&mut keys.edit_link, "Ctrl+Shift+K"),
    ] {
        if value != default {
            continue;
        }
        let shortcut = parse_shortcut(default).unwrap();
        if bindings
            .iter()
            .filter(|candidate| **candidate == shortcut)
            .count()
            < 2
        {
            continue;
        }
        // There are fewer configurable commands than available Shift bindings.
        if let Some(free) = ('A'..='Z')
            .filter(|c| !matches!(c, 'C' | 'V' | 'X'))
            .map(|letter| format!("Ctrl+Shift+{letter}"))
            .find(|binding| !bindings.contains(&parse_shortcut(binding).unwrap()))
        {
            bindings.push(parse_shortcut(&free).unwrap());
            *value = free;
        }
    }
}

pub(super) fn shortcut_error(keys: &mut KeyBindings) -> Option<String> {
    let mut used = std::collections::HashMap::new();
    for (label, value) in shortcut_rows(keys) {
        let Some(shortcut) = parse_shortcut(value) else {
            return Some(format!(
                "「{label}」的快捷键无效，请使用 Ctrl+S 或 F8 等组合。"
            ));
        };
        let modifiers = shortcut.modifiers;
        let key = shortcut.logical_key;
        // egui-winit converts these to Cut, Copy or Paste before key
        // dispatch, including combinations with Shift and Alt.
        if modifiers.command && matches!(key, Key::X | Key::C | Key::V) {
            return Some(format!("「{label}」与剪切、复制或粘贴快捷键冲突。"));
        }
        if key == Key::A && modifiers == egui::Modifiers::COMMAND {
            return Some(format!("「{label}」与全选快捷键冲突。"));
        }
        if key == Key::F3 && (modifiers.is_none() || modifiers == egui::Modifiers::SHIFT) {
            return Some(format!("「{label}」与查找上一个或下一个匹配项冲突。"));
        }
        if key == Key::Y && modifiers == egui::Modifiers::COMMAND && label != "重做" {
            return Some(format!("「{label}」与重做快捷键冲突。"));
        }
        if let Some(previous) = used.insert((modifiers, key), label) {
            return Some(format!("「{label}」与「{previous}」使用了相同的快捷键。"));
        }
    }
    None
}

impl RuporaApp {
    pub(super) fn shortcut_settings(&mut self, root: &mut Ui) {
        let Some(draft) = self.shortcut_draft.as_mut() else {
            return;
        };
        let palette = app_palette(self.state.dark);
        let row_height = root.spacing().interact_size.y + root.spacing().item_spacing.y;
        let rows = ((root.ctx().content_rect().height() - 226.0) / row_height)
            .floor()
            .clamp(3.0, 17.0);
        let max_height = rows * row_height - root.spacing().item_spacing.y;
        let mut apply = false;
        let modal = egui::Modal::new(settings_id())
            .frame(egui::Frame::window(root.style()))
            .show(root.ctx(), |ui| {
                let width = (ui.ctx().content_rect().width() - 44.0).clamp(266.0, 404.0);
                ui.set_width(width);
                ui.heading("快捷键设置");
                ui.weak(if cfg!(target_os = "macos") {
                    "用 + 连接按键，例如 Ctrl+S。除 Ctrl+Tab 外，Ctrl 表示 Command。"
                } else {
                    "用 + 连接按键，例如 Ctrl+S。也可使用 F1 到 F12。"
                });
                ui.separator();
                dialog_scroll(ui, max_height).show(ui, |ui| {
                    egui::Grid::new("shortcut-grid")
                        .num_columns(2)
                        .spacing([16.0, 6.0])
                        .show(ui, |ui| {
                            for (label, value) in shortcut_rows(draft) {
                                ui.allocate_ui_with_layout(
                                    egui::vec2(114.0, 30.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| ui.label(label).clip_accessible_bounds(),
                                );
                                let id = settings_id().with(label);
                                let response = fields::edit(ui, id, value, |ui, value| {
                                    let edit = TextEdit::singleline(value)
                                        .id(id)
                                        .char_limit(40)
                                        .margin(Margin::symmetric(8, 5))
                                        .background_color(palette.code_bg);
                                    ui.add_sized([width - 134.0, 30.0], edit)
                                        .clip_accessible_bounds()
                                        .reveal_on_focus()
                                });
                                crate::editor_buffer::set_accessible_label(
                                    ui.ctx(),
                                    response.id,
                                    format!("{label}快捷键"),
                                );
                                ui.end_row();
                            }
                        });
                });
                ui.separator();
                let error = shortcut_error(draft);
                if let Some(message) = &error {
                    ui.colored_label(palette.accent, message);
                }
                ui.horizontal(|ui| {
                    if ui.button("恢复默认").command_clicked() {
                        *draft = KeyBindings::default();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                error.is_none() && !fields::busy(ui.ctx()),
                                Button::new("应用").fill(palette.accent_soft),
                            )
                            .command_clicked()
                        {
                            apply = true;
                        }
                        if ui.button("取消").command_clicked() {
                            ui.close();
                        }
                    });
                });
            });
        if apply {
            self.state.key_bindings = self.shortcut_draft.take().expect("settings are open");
            self.status = "快捷键已更新".to_owned();
        } else if modal.should_close() {
            self.shortcut_draft = None;
        }
    }
}
