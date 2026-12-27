use super::pane::Pane;
use super::*;
use crate::document::review::Changes;
use egui::accesskit::{Live, Role};

fn status(ui: &mut Ui, value: &str) {
    let response = ui.label(RichText::new(value).size(14.).strong());
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_role(Role::Status);
        node.set_label(value);
        node.set_live(Live::Polite);
    });
}

fn primary(ui: &mut Ui, label: &str, palette: AppPalette) -> bool {
    let response = ui.add(
        Button::new(RichText::new(label).strong().color(palette.surface))
            .fill(palette.accent)
            .min_size(Vec2::new(96., 32.)),
    );
    // Preview and apply can occupy the same spot on successive screens.
    response.command_clicked() && !response.double_clicked() && !response.triple_clicked()
}

fn counter(ui: &mut Ui, palette: AppPalette, index: &mut usize, count: usize, conflict: bool) {
    let name = if conflict { "冲突" } else { "改动" };
    let mut step = 0;
    if count > 1 {
        ui.input_mut(|input| {
            if input.consume_key(egui::Modifiers::SHIFT, Key::F7) {
                step = -1;
            } else if input.consume_key(egui::Modifiers::NONE, Key::F7) {
                step = 1;
            }
        });
    }
    if step_button(
        ui,
        false,
        count > 1,
        &format!("上一处{name}（Shift+F7）"),
        palette,
    ) {
        step = -1;
    }
    if step != 0 {
        *index = (*index as isize + step).rem_euclid(count as isize) as usize;
    }
    status(ui, &format!("{name} {} / {count}", *index + 1));
    if step_button(ui, true, count > 1, &format!("下一处{name}（F7）"), palette) {
        *index = (*index + 1) % count;
    }
}

fn changes_bar(ui: &mut Ui, changes: Option<&Changes>, index: &mut usize, palette: AppPalette) {
    let Some(changes) = changes else {
        status(ui, "整篇比较");
        return;
    };
    if changes.hunks.is_empty() {
        status(ui, "正文相同");
        return;
    }
    counter(ui, palette, index, changes.hunks.len(), false);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.label(RichText::new(format!("+{} 行", changes.added)).color(palette.code_string));
        ui.label(RichText::new(format!("−{} 行", changes.removed)).color(palette.accent));
    });
}

fn draw_pair(
    ui: &mut Ui,
    panes: [Pane<'_>; 2],
    positions: &mut [pane::Position; 2],
    palette: AppPalette,
    height: f32,
) {
    if ui.available_width() < 530. {
        for (pane, pos) in panes.iter().zip(positions) {
            pane.show(ui, palette, (height - 6.) / 2., pos);
        }
    } else {
        ui.columns(2, |cols| {
            for ((col, pane), pos) in cols.iter_mut().zip(panes).zip(positions) {
                pane.show(col, palette, height, pos);
            }
        });
    }
}

impl Sheet {
    fn merging_conflicts(&self, page: Page) -> bool {
        page == Page::Merge && !self.choices.is_empty()
    }

    fn controls(&mut self, ui: &mut Ui, palette: AppPalette, page: Page) {
        ui.horizontal(|ui| {
            ui.set_height(30.);
            if self.merging_conflicts(page) {
                counter(ui, palette, &mut self.conflict, self.choices.len(), true);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(Button::selectable(
                            self.base,
                            if self.base {
                                "返回对照"
                            } else {
                                "查看原文"
                            },
                        ))
                        .on_hover_text("查看双方修改前的共同版本")
                        .command_clicked()
                    {
                        self.base = !self.base;
                    }
                });
            } else {
                let (_, changes) = self.review.comparison(page != Page::Compare);
                let index = if page == Page::Compare {
                    &mut self.hunk
                } else {
                    &mut self.preview
                };
                changes_bar(ui, changes, index, palette);
            }
        });
    }

    fn panes(&mut self, ui: &mut Ui, palette: AppPalette, page: Page, height: f32) {
        let index = match page {
            Page::Compare => self.hunk,
            Page::Merge if !self.choices.is_empty() => self.conflict,
            _ => self.preview,
        };
        let show_base = self.merging_conflicts(page) && self.base;
        let key = (page, index, show_base);
        let refresh = self.last != Some(key);
        if refresh {
            self.positions = Default::default();
            self.last = Some(key);
        }
        let panes = if self.merging_conflicts(page) {
            let (local, base, disk) = self.review.sides(index).expect("valid conflict");
            if show_base {
                let pane = Pane {
                    title: "共同原文",
                    text: base,
                    passage: None,
                    snippet: !self.review.whole(),
                    side: None,
                    selected: false,
                };
                pane.show(ui, palette, height, &mut self.positions[0]);
                return;
            }
            let choice = self.choices[index];
            [
                Pane {
                    title: "当前文稿",
                    text: local,
                    passage: None,
                    snippet: !self.review.whole(),
                    side: Some(Side::Local),
                    selected: matches!(choice, Some(Side::Local | Side::Both)),
                },
                Pane {
                    title: "磁盘版本",
                    text: disk,
                    passage: None,
                    snippet: !self.review.whole(),
                    side: Some(Side::Disk),
                    selected: matches!(choice, Some(Side::Disk | Side::Both)),
                },
            ]
        } else {
            let preview = page != Page::Compare;
            let local = &self.review.local;
            let (other, changes) = self.review.comparison(preview);
            let hunk = changes.and_then(|c| c.hunks.get(index));
            let marks = hunk.is_some();
            [
                Pane {
                    title: "当前文稿",
                    text: hunk.map_or(local.as_str(), |h| &local[h.local.bytes.clone()]),
                    passage: hunk.map(|h| &h.local),
                    snippet: false,
                    side: marks.then_some(Side::Local),
                    selected: false,
                },
                Pane {
                    title: if preview {
                        "合并预览"
                    } else {
                        "磁盘版本"
                    },
                    text: hunk.map_or(other, |h| &other[h.disk.bytes.clone()]),
                    passage: hunk.map(|h| &h.disk),
                    snippet: false,
                    side: marks.then_some(Side::Disk),
                    selected: false,
                },
            ]
        };
        if refresh {
            pane::emphasize(&panes, &mut self.positions);
            self.anchors
                .reveal(page, index, &panes, &mut self.positions);
        }
        draw_pair(ui, panes, &mut self.positions, palette, height);
    }

    fn choices(&mut self, ui: &mut Ui, palette: AppPalette, page: Page) {
        if self.merging_conflicts(page) {
            ui.horizontal_wrapped(|ui| {
                let selected = &mut self.choices[self.conflict];
                ui.add_enabled_ui(!self.base, |ui| {
                    for (side, name) in [
                        (Side::Local, "保留当前"),
                        (Side::Disk, "采用磁盘"),
                        (Side::Both, "都保留"),
                    ] {
                        if self.review.whole() && side == Side::Both {
                            continue;
                        }
                        let active = *selected == Some(side);
                        let r = ui.add(
                            Button::selectable(active, name)
                                .stroke(egui::Stroke::new(
                                    1.,
                                    if active {
                                        palette.accent
                                    } else {
                                        palette.border
                                    },
                                ))
                                .min_size(Vec2::new(70., 29.)),
                        );
                        if side == Side::Both {
                            r.clone()
                                .on_hover_text("先插入当前文稿，再另起一行插入磁盘版本");
                        }
                        if r.command_clicked() {
                            *selected = Some(side);
                        }
                    }
                });
                let n = self.choices.iter().flatten().count();
                ui.label(
                    RichText::new(format!("已处理 {n} / {}", self.choices.len()))
                        .size(13.)
                        .color(palette.secondary),
                );
            });
        }
        let note = match page {
            Page::Compare if self.review.changes.is_none() => {
                "差异较大，已改用整篇对照。可逐页查看全文。"
            }
            Page::Compare if self.review.needs_plan() => {
                "减号标记当前文稿中的改动，加号标记磁盘版本中的改动。"
            }
            Page::Compare if self.review.whole() => "差异较大，请在合并时选择要保留的整篇文稿。",
            Page::Compare if self.choices.is_empty() => "可以自动合并。请先查看合并预览。",
            Page::Compare => "部分行有冲突。请在合并时逐处选择要保留的内容。",
            Page::Merge if self.review.whole() && !self.base => {
                "改动过多，请选择要保留的整篇文稿，再查看预览。"
            }
            Page::Merge if self.base => "这是双方修改前的原文。返回对照后可选择保留的版本。",
            Page::Preview => self.preview_notice(),
            Page::Merge if self.choices.is_empty() => self.preview_notice(),
            Page::Merge => "只需选择有冲突的片段，其他改动会自动合并。可在预览时检查结果。",
        };
        ui.label(RichText::new(note).size(13.).color(palette.secondary));
    }

    fn preview_notice(&self) -> &'static str {
        let same = self
            .review
            .comparison(true)
            .1
            .is_some_and(|changes| changes.hunks.is_empty());
        match (same, self.review.preview_dirty()) {
            (true, false) => "正文已经一致。确认后采用磁盘的编码和换行格式。",
            (true, true) => "保留当前正文。确认后仍有未保存的修改，保存时会覆盖磁盘版本。",
            (false, false) => "应用后与磁盘版本一致。可撤销正文修改。",
            (false, true) => "应用后可撤销正文修改，保存时才写入磁盘。",
        }
    }

    fn next_unresolved(&self) -> Option<usize> {
        (1..self.choices.len())
            .map(|n| (self.conflict + n) % self.choices.len())
            .find(|&i| self.choices[i].is_none())
    }

    fn footer(
        &mut self,
        ui: &mut Ui,
        palette: AppPalette,
        page: &mut Page,
        operation: &Operation,
    ) -> Option<Action> {
        let mut response = None;
        let conflict = self.merging_conflicts(*page);
        let multiple = if conflict {
            self.choices.len() > 1
        } else {
            self.review
                .comparison(*page != Page::Compare)
                .1
                .is_some_and(|changes| changes.hunks.len() > 1)
        };
        ui.horizontal(|ui| {
            if ui.available_width() >= 566. {
                ui.weak(if multiple {
                    "F7 下一处    Shift+F7 上一处    Esc 取消"
                } else {
                    "Esc 取消"
                });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if matches!(operation, Operation::Reload) {
                    if primary(ui, "载入磁盘版本", palette) {
                        response = Some(Action::Apply);
                    }
                } else if *page == Page::Compare {
                    let name = if self.review.needs_plan() {
                        "查看合并"
                    } else if self.choices.is_empty() {
                        "预览合并"
                    } else {
                        "处理冲突"
                    };
                    if primary(ui, name, palette) {
                        if self.review.needs_plan() {
                            response = Some(Action::Plan);
                        } else {
                            *page = Page::Merge;
                        }
                    }
                } else if conflict {
                    if self.base {
                        if primary(ui, "继续处理", palette) {
                            self.base = false;
                        }
                    } else if let Some(next) = self.next_unresolved() {
                        if primary(ui, "下一处未处理", palette) {
                            self.conflict = next;
                        }
                    } else if self.choices[self.conflict].is_none() {
                        ui.add_enabled(
                            false,
                            Button::new("预览合并").min_size(Vec2::new(96., 32.)),
                        )
                        .on_disabled_hover_text("先选择要保留的版本");
                    } else if primary(ui, "预览合并", palette) {
                        response = Some(Action::Preview);
                    }
                } else {
                    let label = if matches!(operation, Operation::Relink(_)) {
                        "确认关联"
                    } else {
                        "应用合并"
                    };
                    if primary(ui, label, palette) {
                        response = Some(Action::Apply);
                    }
                    if !self.choices.is_empty()
                        && ui
                            .add_sized([86., 32.], Button::new("调整选择"))
                            .command_clicked()
                    {
                        *page = Page::Merge;
                    }
                }
                if ui
                    .add_sized([66., 32.], Button::new("取消"))
                    .command_clicked()
                {
                    response = Some(Action::Cancel);
                }
            });
        });
        response
    }
}

impl Dialog {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        palette: AppPalette,
        doc: &Document,
    ) -> Option<Action> {
        let screen = ui.ctx().content_rect();
        let width = (screen.width() - 72.).clamp(284., 960.);
        let short = width < 530.;
        let moving = matches!(self.operation, Operation::Relink(_));
        let reload = matches!(self.operation, Operation::Reload);
        let height =
            (screen.height() - if moving { 26. } else { 0. } - if short { 326. } else { 292. })
                .clamp(if short { 222. } else { 118. }, 402.);
        ui.set_width(width);
        // Keep the footer still while a worker runs. Modal uses the previous
        // frame's size to center its content, including on the first ready frame.
        let footer_y = ui.next_widget_position().y
            + height
            + if short { 230. } else { 192. }
            + if moving { 26. } else { 0. };
        let mut cancel = false;
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(26.), egui::Sense::hover());
            ui.painter().rect_filled(rect, 6., palette.accent_soft);
            paint_app_icon(
                ui.painter(),
                rect.shrink(4.),
                AppIcon::Split,
                palette.accent,
            );
            ui.heading(if moving {
                "重新定位"
            } else if reload {
                "重新加载"
            } else {
                "外部修改"
            });
            let available = (ui.available_width() - 44.).max(40.);
            ui.add_sized(
                [available, 28.],
                egui::Label::new(RichText::new(&self.title).color(palette.secondary)).truncate(),
            )
            .on_hover_text(
                doc.path
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default(),
            );
            cancel =
                app_icon_button(ui, AppIcon::Close, false, "关闭比较", palette).command_clicked();
        });
        if let Operation::Relink(path) = &self.operation {
            let target = format!("关联到  {}", path.display());
            ui.add(
                egui::Label::new(RichText::new(&target).size(13.).color(palette.secondary))
                    .truncate(),
            )
            .on_hover_text(&target);
        }
        ui.add_space(5.);
        let mut plan = false;
        let action = if let State::Ready(sheet) = &mut self.state {
            ui.horizontal_wrapped(|ui| {
                if reload {
                    ui.strong("载入前核对");
                } else {
                    for (page, label) in [(Page::Compare, "比较改动"), (Page::Merge, "三方合并")]
                    {
                        if ui
                            .add(
                                Button::selectable(
                                    self.page == page
                                        || (self.page == Page::Preview && page == Page::Merge),
                                    label,
                                )
                                .min_size(Vec2::new(86., 30.)),
                            )
                            .command_clicked()
                        {
                            if page == Page::Merge && sheet.review.needs_plan() {
                                plan = true;
                            } else {
                                self.page = page;
                            }
                        }
                    }
                }
                let (encoding, ending) = sheet.review.encoding();
                let detail = format!("磁盘  {encoding}  ·  {ending}");
                if short {
                    ui.weak(detail);
                } else {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.weak(detail);
                    });
                }
            });
            sheet.controls(ui, palette, self.page);
            let extra = if sheet.merging_conflicts(self.page) {
                0.
            } else {
                36.
            };
            sheet.panes(ui, palette, self.page, height + extra);
            ui.add_space(4.);
            if reload {
                ui.label(
                    RichText::new("载入后磁盘版本会替换当前正文。可撤销这次修改。")
                        .size(13.)
                        .color(palette.accent),
                );
            } else {
                sheet.choices(ui, palette, self.page);
            }
            ui.add_space((footer_y - ui.next_widget_position().y).max(4.));
            sheet.footer(ui, palette, &mut self.page, &self.operation)
        } else {
            let mut retry = false;
            ui.add_space(((footer_y - ui.next_widget_position().y) * 0.5 - 42.).max(0.));
            dialog_scroll(ui, height.min(126.))
                .id_salt("review-message")
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        if let State::Failed(message) = &self.state {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(36.), egui::Sense::hover());
                            ui.painter().rect_filled(rect, 9., palette.accent_soft);
                            paint_app_icon(
                                ui.painter(),
                                rect.shrink(7.),
                                AppIcon::Refresh,
                                palette.accent,
                            );
                            status(ui, "当前文稿未更改");
                            ui.colored_label(palette.secondary, message.as_str());
                        } else {
                            ui.add(egui::Spinner::new().size(28.).color(palette.accent));
                            status(
                                ui,
                                match self.state {
                                    State::Planning => "正在核对双方的改动…",
                                    State::Previewing => "正在生成合并预览…",
                                    State::Applying => "正在核对磁盘版本并准备更新…",
                                    _ => "正在比较当前文稿和磁盘版本…",
                                },
                            );
                        }
                    });
                });
            ui.add_space((footer_y - ui.next_widget_position().y).max(4.));
            ui.horizontal(|ui| {
                if !matches!(self.state, State::Failed(_)) {
                    cancel |= ui
                        .add_sized([66., 32.], Button::new("取消"))
                        .command_clicked();
                    return;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    retry = primary(ui, "重新比较", palette);
                    cancel |= ui
                        .add_sized([66., 32.], Button::new("取消"))
                        .command_clicked();
                });
            });
            retry.then_some(Action::Retry)
        };
        if cancel {
            Some(Action::Cancel)
        } else if plan {
            Some(Action::Plan)
        } else {
            action
        }
    }
}
