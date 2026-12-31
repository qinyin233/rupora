use super::*;

fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} 字节"),
        1024..1_048_576 => format!("{:.1} KiB", bytes as f64 / 1024.),
        _ => format!("{:.1} MiB", bytes as f64 / 1_048_576.),
    }
}

impl Picker {
    fn choices(&self, ui: &mut Ui, height: f32, opening: bool, ready: bool) -> Option<Action> {
        let mut key = None;
        let mut enter = false;
        ui.input_mut(|input| {
            input.events.retain(|event| {
                if let egui::Event::Key {
                    key: pressed,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } = event
                    && modifiers.is_none()
                {
                    let index = key.unwrap_or(self.choice);
                    match pressed {
                        Key::ArrowUp => key = Some(index.saturating_sub(1)),
                        Key::ArrowDown => key = Some((index + 1).min(CHOICES.len() - 1)),
                        Key::Enter => {
                            enter = !repeat;
                            return !repeat;
                        }
                        _ => return true,
                    }
                    return false;
                }
                true
            });
        });
        if key.is_some() {
            ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        }
        let mut action = key.filter(|i| *i != self.choice).map(Action::Select);
        dialog_scroll(ui, height)
            .id_salt("encodings")
            .animated(false)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.ctx().accesskit_node_builder(ui.id(), |node| {
                    node.set_role(egui::accesskit::Role::ListBox);
                    node.set_label("文件编码");
                });
                for (i, choice) in CHOICES.iter().enumerate() {
                    let name = choice.as_ref().map_or("自动识别", display_name);
                    let selected = self.choice == i;
                    let row = ui
                        .add_sized(
                            [ui.available_width(), 25.],
                            Button::selectable(
                                selected,
                                RichText::new(name).size(if ui.available_width() < 127. {
                                    13.
                                } else {
                                    15.
                                }),
                            )
                            .truncate(),
                        )
                        .reveal_on_focus();
                    ui.ctx().accesskit_node_builder(row.id, |node| {
                        node.set_role(egui::accesskit::Role::ListBoxOption);
                        node.set_label(name);
                        node.set_selected(selected);
                    });
                    if (opening && selected) || key == Some(i) {
                        row.request_focus();
                        row.scroll_to_me(None);
                    }
                    if row.command_clicked() {
                        row.request_focus();
                        row.scroll_to_me(None);
                        if !selected || matches!(self.state, State::Failed(_)) {
                            action = Some(Action::Select(i));
                        } else if !opening
                            && ready
                            && key.is_none()
                            && enter
                            && !row.clicked_by(egui::PointerButton::Primary)
                        {
                            action = Some(Action::Confirm);
                        }
                    }
                }
            });
        action
    }

    fn sample(&self, ui: &mut Ui, palette: AppPalette, height: f32) {
        let bg = egui::Frame::new()
            .fill(palette.code_bg)
            .stroke(egui::Stroke::new(1., palette.border))
            .corner_radius(8.)
            .inner_margin(12.);
        bg.show(ui, |ui| {
            let height = height - 26.;
            ui.set_min_size(Vec2::new(ui.available_width(), height));
            if let State::Preview(preview) = &self.state {
                let divider = if ui.available_width() < 330. {
                    " · "
                } else {
                    "    ·    "
                };
                let detail = format!(
                    "{}{divider}{}{divider}{}",
                    display_name(&preview.encoding),
                    preview.ending.label(),
                    size(preview.bytes())
                );
                ui.add(
                    egui::Label::new(RichText::new(&detail).size(13.).color(palette.secondary))
                        .truncate(),
                )
                .on_hover_text(&detail);
                ui.add_space(4.);
                ui.separator();
                ui.add_space(4.);
                dialog_scroll(ui, (height - 42.).max(50.))
                    .id_salt(("excerpt", self.choice))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if preview.excerpt.is_empty() {
                            ui.weak("空白文稿");
                        } else {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&preview.excerpt)
                                        .size(15.)
                                        .color(palette.text),
                                )
                                .wrap()
                                .selectable(true),
                            );
                        }
                        if preview.clipped {
                            ui.weak("仅预览开头部分");
                        }
                    });
            } else {
                let (text, color) = match &self.state {
                    State::Failed(error) => (error.as_str(), palette.accent),
                    State::Applying => ("正在核对并打开文稿…", palette.secondary),
                    _ => ("正在读取预览…", palette.secondary),
                };
                dialog_scroll(ui, height)
                    .id_salt("message")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(text).size(14.).color(color)).wrap());
                    });
            }
        });
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        palette: AppPalette,
        current: Option<&Document>,
        problem: Option<&str>,
    ) -> Option<Action> {
        let screen = ui.ctx().content_rect();
        let width = (screen.width() - 64.).clamp(282., 656.);
        let height = (screen.height() - 220.).clamp(110., 314.);
        ui.set_width(width);
        let opening = std::mem::take(&mut self.opening);
        let ready = problem.is_none() && matches!(self.state, State::Preview(_));
        let applying = matches!(self.state, State::Applying);
        let reopen = self.token.is_some();
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(26.), egui::Sense::hover());
            ui.painter().rect_filled(rect, 6., palette.accent_soft);
            paint_app_icon(ui.painter(), rect.shrink(4.), AppIcon::File, palette.accent);
            ui.heading(if reopen {
                "按编码重新打开"
            } else {
                "指定编码打开"
            });
            let name = self.path.file_name().unwrap_or_default().to_string_lossy();
            let label = ui.add(
                egui::Label::new(RichText::new(name).color(palette.secondary))
                    .truncate()
                    .show_tooltip_when_elided(false),
            );
            ui.ctx().accesskit_node_builder(label.id, |node| {
                node.set_description(self.path.display().to_string());
            });
            path_tooltip(&label, || self.path.display().to_string());
        });
        ui.add_space(10.);
        let mut action = None;
        ui.horizontal_top(|ui| {
            let left = (width * 0.25).clamp(126., 154.);
            ui.allocate_ui_with_layout(
                Vec2::new(left, height),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.set_width(left);
                    ui.spacing_mut().item_spacing.y = 3.;
                    ui.spacing_mut().interact_size.y = 25.;
                    ui.spacing_mut().button_padding.y = 2.;
                    ui.add_enabled_ui(!applying, |ui| {
                        action = self.choices(ui, height, opening, ready);
                    });
                },
            );
            ui.add_space(4.);
            ui.vertical(|ui| self.sample(ui, palette, height));
        });
        ui.add_space(6.);
        let notice = if let Some(problem) = problem {
            problem
        } else if reopen
            && let State::Preview(preview) = &self.state
            && current.is_some_and(|doc| doc.encoding != preview.encoding)
        {
            "仅在此标签页更换编码，将清空撤销记录，原文件不变。"
        } else {
            "仅对此标签页生效，不会写入原文件。"
        };
        ui.label(RichText::new(notice).size(13.).color(if problem.is_some() {
            palette.accent
        } else {
            palette.secondary
        }));
        ui.add_space(6.);
        ui.horizontal(|ui| {
            if width >= 450. {
                ui.weak("↑ ↓ 选择    Enter 打开    Esc 取消");
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let name = if reopen {
                    "重新打开"
                } else {
                    "按此编码打开"
                };
                if ui
                    .add_enabled(
                        ready,
                        Button::new(RichText::new(name).strong().color(palette.surface))
                            .fill(palette.accent)
                            .min_size(Vec2::new(86., 32.)),
                    )
                    .command_clicked()
                    && !opening
                    && action.is_none()
                {
                    action = Some(Action::Confirm);
                }
                if ui
                    .add_sized([66., 32.], Button::new("取消"))
                    .command_clicked()
                {
                    action = Some(Action::Cancel);
                }
            });
        });
        action
    }
}
