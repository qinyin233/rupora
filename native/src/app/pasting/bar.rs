use super::*;

enum Action {
    Cancel,
    Place,
    Back(u64),
    Stay,
}

impl RuporaApp {
    pub(in crate::app) fn image_bar(&mut self, root: &mut Ui) {
        match &self.paste {
            Paste::Idle => return,
            Paste::Writing { started, .. } => {
                root.ctx().request_repaint_after(Duration::from_millis(16));
                if !self.waiting_to_exit && started.elapsed() < Duration::from_millis(150) {
                    return;
                }
            }
            _ => {}
        }

        let palette = app_palette(self.state.dark);
        let mut action = None;
        Panel::bottom("paste-image")
            .frame(
                egui::Frame::new()
                    .fill(palette.accent_soft)
                    .inner_margin(Margin::symmetric(14, 6)),
            )
            .show_separator_line(false)
            .show(root, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (label, detail) = match &self.paste {
                        Paste::Idle => return,

                        Paste::Writing {
                            discard, manual, ..
                        } => {
                            if self.waiting_to_exit {
                                if ui.button("继续编辑").command_clicked() {
                                    action = Some(Action::Stay);
                                }
                                ("完成后退出".into(), "点击继续编辑可撤回退出请求。".into())
                            } else if *discard {
                                ("正在取消…".into(), "不会插入图片。".into())
                            } else if *manual {
                                (
                                    "正在保存图片…".into(),
                                    "保存到选定位置后，可选择是否插入链接。".into(),
                                )
                            } else {
                                if ui.button("取消粘贴").command_clicked() {
                                    action = Some(Action::Cancel);
                                }
                                (
                                    "正在准备图片…".into(),
                                    "可以继续写作，完成后可选择插入位置。".into(),
                                )
                            }
                        }

                        Paste::Ready { at, image, .. } => {
                            ui.push_id(
                                (
                                    "image-choice",
                                    at.token.document_id(),
                                    self.session.active_id(),
                                ),
                                |ui| self.ready_actions(ui, at, image, palette, &mut action),
                            )
                            .inner
                        }
                        Paste::Notice { label, detail } => {
                            if notice_controls(ui, label, detail) {
                                action = Some(Action::Cancel);
                            }
                            (label.clone(), detail.clone())
                        }
                    };
                    ui.add_space(8.);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.set_min_height(32.);
                        match &self.paste {
                            Paste::Ready {
                                preview: Some(tex), ..
                            } if ui.available_width() >= 190. => {
                                let size = tex.size_vec2();
                                let scale = (48. / size.x).min(28. / size.y).min(1.);
                                ui.add(
                                    egui::Image::new((tex.id(), size * scale)).corner_radius(3.),
                                );
                            }
                            Paste::Writing { .. } => {
                                ui.add(egui::Spinner::new().size(15.).color(palette.accent));
                            }
                            _ => {}
                        }
                        let response = ui
                            .add(
                                egui::Label::new(
                                    RichText::new(&label).size(13.).color(palette.accent),
                                )
                                .truncate(),
                            )
                            .on_hover_text(&detail);
                        ui.ctx().accesskit_node_builder(response.id, |n| {
                            n.set_label(label);
                            n.set_description(detail);
                            n.set_live(egui::accesskit::Live::Polite);
                        });
                    });
                });
            });
        match action {
            Some(Action::Cancel) => self.cancel_image(),
            Some(Action::Stay) => self.waiting_to_exit = false,
            Some(Action::Place | Action::Back(_))
                if root.ctx().input(|input| {
                    input.events.iter().any(|event| {
                        matches!(
                            event,
                            egui::Event::Text(_)
                                | egui::Event::Paste(_)
                                | egui::Event::Cut
                                | egui::Event::Ime(_)
                                | egui::Event::Key { pressed: true, .. }
                        )
                    })
                }) =>
            {
                return;
            }
            Some(Action::Place) => self.place_image(),
            Some(Action::Back(id)) => {
                if let Some(index) = self.session.index_of(id) {
                    self.visit_document(index);
                }
            }
            None => return,
        }
        root.ctx().request_repaint();
    }

    fn ready_actions(
        &self,
        ui: &mut Ui,
        at: &Place,
        image: &Prepared,
        palette: AppPalette,
        action: &mut Option<Action>,
    ) -> (String, String) {
        let id = at.token.document_id();
        let can_act = self.can_place_image();
        let saved = image.saved();
        let active = self.session.active_id() == Some(id);
        let unanchored = active
            && self.session.active().is_some_and(|doc| doc.path.is_none())
            && self.workspace.is_none();
        let button = if !active {
            "返回原稿"
        } else if self.editor_surface.cursor().is_some_and(|c| !c.is_empty()) {
            "替换选区"
        } else {
            "插入此处"
        };
        if ui
            .add_enabled(
                can_act,
                Button::new(RichText::new(button).color(palette.accent)).fill(palette.surface),
            )
            .command_clicked()
        {
            *action = Some(if active {
                Action::Place
            } else {
                Action::Back(id)
            });
        }
        let cancel = if saved.is_some() {
            "不插入"
        } else {
            "取消粘贴"
        };
        if ui
            .add_enabled(can_act, Button::new(cancel).frame(false))
            .command_clicked()
        {
            *action = Some(Action::Cancel);
        }
        let title = self.session.get(id).map(|d| d.title()).unwrap_or_default();
        let detail = if let Some(path) = saved {
            format!(
                "已保存到 {}。不插入也会保留文件。可先保存文稿，再插入相对路径。",
                path.display()
            )
        } else {
            format!("选择「{title}」中的插入位置。取消后会丢弃临时图片。")
        };
        let label = if self.editor_surface.composing() {
            "图片已就绪 · 请先完成选字".into()
        } else if !active {
            format!("图片待插入 · {title}")
        } else if unanchored {
            "未保存文稿将使用本机绝对路径".into()
        } else {
            format!("请选择插入位置 · {} × {}", image.width, image.height)
        };

        (label, detail)
    }
}

fn notice_controls(ui: &mut Ui, label: &str, detail: &str) -> bool {
    let close = ui.add(Button::new("关闭").frame(false));
    ui.ctx()
        .accesskit_node_builder(close.id, |n| n.set_label("关闭图片提示"));
    let dismiss = close.command_clicked();
    let more = ui.button("详情");
    more.command_clicked();
    ui.ctx().accesskit_node_builder(more.id, |n| {
        n.set_label("查看图片详情");
        n.set_description(detail.to_owned());
    });
    let width = (ui.ctx().content_rect().width() - 64.).clamp(150., 380.);
    egui::Popup::from_toggle_button_response(&more)
        .id(egui::Id::new("image-paste-details"))
        .layout(Layout::top_down(Align::Min))
        .width(width)
        .show(|ui| {
            ui.set_max_width(width);
            ui.strong(label);
            ui.add(egui::Label::new(detail).wrap().selectable(true));
            if ui.button("复制详情").command_clicked() {
                ui.ctx().copy_text(detail.to_owned());
                ui.close();
            }
        });

    dismiss
}
