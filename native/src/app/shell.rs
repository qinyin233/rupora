//! Native workspace controls. Document edits and persistence stay in RuporaApp.

use super::*;

impl RuporaApp {
    pub(super) fn top_bar(&mut self, root: &mut Ui) {
        let palette = app_palette(self.state.dark);
        Panel::top("writing-tools")
            .exact_size(60.0)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(palette.surface)
                    .inner_margin(Margin::symmetric(16, 10)),
            )
            .show(root, |ui| {
                let width = ui.available_width();
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let expanded = self.state.show_sidebar;
                    if app_icon_button(ui, AppIcon::Sidebar, expanded, "显示或隐藏文稿架", palette)
                        .command_clicked()
                    {
                        self.state.show_sidebar = !expanded;
                    }
                    if !expanded && self.session.active_id().is_some() {
                        if width >= 645.0 {
                            if app_icon_button(ui, AppIcon::New, false, "新建文稿", palette)
                                .command_clicked()
                            {
                                self.execute(AppCommand::New);
                            }
                            if app_icon_button(ui, AppIcon::Folder, false, "打开文件", palette)
                                .command_clicked()
                            {
                                self.execute(AppCommand::Open);
                            }
                        }
                        if let Some(document) = self.session.active() {
                            let size = (width * 0.24).clamp(116.0, 210.0);
                            let tab = document_tab(
                                ui,
                                &document.title(),
                                document.path.as_deref(),
                                document.dirty,
                                true,
                                palette,
                                size,
                            );
                            if tab.activate {
                                self.state.show_sidebar = true;
                            }
                            if tab.close
                                && let Some(index) = self.session.active_index()
                            {
                                self.close_document(index);
                            }
                        }
                        if self.session.documents().len() > 1 {
                            self.document_menu(ui, palette);
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        self.more_menu(ui);
                        if self.session.active_id().is_none() {
                            return;
                        }
                        if width >= 375.0
                            && app_icon_button(
                                ui,
                                AppIcon::Outline,
                                self.state.show_outline,
                                "文档大纲",
                                palette,
                            )
                            .command_clicked()
                        {
                            self.state.show_outline = !self.state.show_outline;
                        }
                        if width >= 335.0
                            && app_icon_button(
                                ui,
                                AppIcon::Search,
                                self.find_open,
                                &format!("查找  {}", self.state.key_bindings.find),
                                palette,
                            )
                            .command_clicked()
                        {
                            if self.find_open {
                                self.close_find();
                            } else {
                                self.open_find(FindField::Query);
                            }
                        }
                        let tooltip = format!("保存  {}", self.state.key_bindings.save);
                        let save = if width >= 640.0 {
                            app_action_button(ui, AppIcon::Save, "保存", true, palette, 74.0)
                                .on_hover_text(tooltip)
                        } else {
                            app_icon_button(ui, AppIcon::Save, false, &tooltip, palette)
                        };
                        if save.command_clicked() {
                            self.execute(AppCommand::Save);
                        }
                        if self.state.view_mode == ViewMode::Preview {
                            return;
                        }
                        ui.add_space(12.0);
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            self.format_tools(ui, palette)
                        });
                    });
                });
            });
    }

    fn format_tools(&mut self, ui: &mut Ui, palette: AppPalette) {
        let width = ui.available_width();
        if width < 76.0 {
            return;
        }
        let mut command = None;
        if width >= 254.0 {
            let keys = &self.state.key_bindings;
            if let Some(doc) = self.session.active() {
                for (icon, label, shortcut, enabled, action) in [
                    (
                        AppIcon::Undo,
                        "撤销",
                        &keys.undo,
                        doc.can_undo(),
                        AppCommand::Undo,
                    ),
                    (
                        AppIcon::Redo,
                        "重做",
                        &keys.redo,
                        doc.can_redo(),
                        AppCommand::Redo,
                    ),
                ] {
                    if ui
                        .add_enabled(enabled, icon_button_widget(icon, false, palette))
                        .on_hover_text(format!("{label}  {shortcut}"))
                        .command_clicked()
                    {
                        command = Some(action);
                    }
                }
            }
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);
        }
        if ui.available_width() > 135.0 {
            let header = app_icon_button(ui, AppIcon::Heading, false, "标题级别", palette);
            egui::Popup::menu(&header).show(|ui| {
                for level in 1..=6 {
                    if ui.button(format!("标题 {level}")).command_clicked() {
                        command = Some(AppCommand::Format(MarkdownCommand::Heading(level)));
                        ui.close();
                    }
                }
            });
        }
        let keys = &self.state.key_bindings;
        for (icon, label, shortcut, action) in [
            (
                AppIcon::Bold,
                "粗体",
                keys.bold.as_str(),
                MarkdownCommand::Bold,
            ),
            (
                AppIcon::Italic,
                "斜体",
                keys.italic.as_str(),
                MarkdownCommand::Italic,
            ),
            (
                AppIcon::Strike,
                "删除线",
                "",
                MarkdownCommand::Strikethrough,
            ),
            (
                AppIcon::Link,
                "链接",
                keys.link.as_str(),
                MarkdownCommand::Link,
            ),
            (AppIcon::Quote, "引用", "", MarkdownCommand::Quote),
            (AppIcon::Code, "行内代码", "", MarkdownCommand::InlineCode),
        ] {
            if ui.available_width() < 34.0 {
                break;
            }
            if app_icon_button(
                ui,
                icon,
                false,
                format!("{label}  {shortcut}").trim_end(),
                palette,
            )
            .command_clicked()
            {
                command = Some(AppCommand::Format(action));
            }
        }
        if let Some(command) = command {
            self.execute(command);
        }
    }

    fn more_menu(&mut self, ui: &mut Ui) {
        let extension_names = self
            .background
            .extensions()
            .services()
            .iter()
            .map(|service| service.name.clone())
            .collect::<Vec<_>>();
        let palette = app_palette(self.state.dark);
        let response = app_icon_button(ui, AppIcon::More, false, "更多操作与设置", palette);
        egui::Popup::menu(&response).width(248.0).show(|ui| {
            Self::compact_menu_contents(ui, "more-menu-scroll", |ui| {
                if ui
                    .button("新建")
                    .on_hover_text(&self.state.key_bindings.new_document)
                    .command_clicked()
                {
                    self.execute(AppCommand::New);
                }
                if ui
                    .button("打开")
                    .on_hover_text(&self.state.key_bindings.open_file)
                    .command_clicked()
                {
                    self.execute(AppCommand::Open);
                }
                if ui
                    .button("文件夹")
                    .on_hover_text(&self.state.key_bindings.open_folder)
                    .command_clicked()
                {
                    self.execute(AppCommand::OpenFolder);
                }
                if ui
                    .button("保存")
                    .on_hover_text(&self.state.key_bindings.save)
                    .command_clicked()
                {
                    self.execute(AppCommand::Save);
                }
                if ui
                    .button("另存为")
                    .on_hover_text(&self.state.key_bindings.save_as)
                    .command_clicked()
                {
                    self.execute(AppCommand::SaveAs);
                }
                if ui.button("另存为 UTF-8…").command_clicked() {
                    self.execute(AppCommand::SaveAsUtf8);
                }
                let can_undo = self.session.active().is_some_and(Document::can_undo);
                if ui
                    .add_enabled(can_undo, Button::new("撤销"))
                    .on_hover_text(&self.state.key_bindings.undo)
                    .command_clicked()
                {
                    self.execute(AppCommand::Undo);
                }
                let can_redo = self.session.active().is_some_and(Document::can_redo);
                if ui
                    .add_enabled(can_redo, Button::new("重做"))
                    .on_hover_text(&self.state.key_bindings.redo)
                    .command_clicked()
                {
                    self.execute(AppCommand::Redo);
                }
                ui.menu_button("导出", |ui| {
                    Self::compact_menu_contents(ui, "export-menu-scroll", |ui| {
                        if ui.button("HTML…").command_clicked() {
                            self.execute(AppCommand::ExportHtml);
                            ui.close();
                        }
                        if ui.button("PDF…").command_clicked() {
                            self.execute(AppCommand::ExportPdf);
                            ui.close();
                        }
                        if ui.button("打印…").command_clicked() {
                            self.execute(AppCommand::Print);
                            ui.close();
                        }
                    });
                });
                ui.menu_button("扩展", |ui| {
                    Self::compact_menu_contents(ui, "extensions-menu-scroll", |ui| {
                        if !self.background.extensions().is_enabled() {
                            ui.label("扩展默认关闭");
                        } else if extension_names.is_empty() {
                            ui.label("没有已配置的扩展服务");
                        }
                        for (index, name) in extension_names.iter().enumerate() {
                            if ui
                                .add_enabled(
                                    !self.background.extension_running()
                                        && self.session.active_id().is_some(),
                                    Button::new(name),
                                )
                                .command_clicked()
                            {
                                self.execute(AppCommand::RunExtension(index));
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui.button("打开扩展配置").command_clicked() {
                            self.execute(AppCommand::OpenExtensionConfig);
                            ui.close();
                        }
                        if ui.button("重新加载扩展配置").command_clicked() {
                            self.execute(AppCommand::ReloadExtensions);
                            ui.close();
                        }
                    });
                });
                ui.menu_button("帮助", |ui| {
                    Self::compact_menu_contents(ui, "help-menu-scroll", |ui| {
                        if ui
                            .add_enabled(
                                !self.background.update_check_running(),
                                Button::new("检查更新…"),
                            )
                            .command_clicked()
                        {
                            self.execute(AppCommand::CheckUpdates);
                            ui.close();
                        }
                        if self.background.available_update().is_some()
                            && ui.button("打开新版本发布页").command_clicked()
                        {
                            self.execute(AppCommand::OpenReleasePage);
                            ui.close();
                        }
                        if ui.button("所有版本与校验信息").command_clicked() {
                            self.execute(AppCommand::OpenReleasePage);
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("打开诊断日志目录").command_clicked() {
                            self.execute(AppCommand::OpenDiagnostics);
                            ui.close();
                        }
                        if ui.button("关于 RUPORA").command_clicked() {
                            self.execute(AppCommand::About);
                            ui.close();
                        }
                    });
                });

                ui.separator();
                ui.menu_button("格式", |ui| {
                    Self::compact_menu_contents(ui, "format-menu-scroll", |ui| {
                        if ui
                            .button(format!("粗体    {}", self.state.key_bindings.bold))
                            .command_clicked()
                        {
                            self.execute(AppCommand::Format(MarkdownCommand::Bold));
                            ui.close();
                        }
                        if ui
                            .button(format!("斜体    {}", self.state.key_bindings.italic))
                            .command_clicked()
                        {
                            self.execute(AppCommand::Format(MarkdownCommand::Italic));
                            ui.close();
                        }
                        if ui.button("删除线").command_clicked() {
                            self.execute(AppCommand::Format(MarkdownCommand::Strikethrough));
                            ui.close();
                        }
                        if ui.button("行内代码").command_clicked() {
                            self.execute(AppCommand::Format(MarkdownCommand::InlineCode));
                            ui.close();
                        }
                        if ui
                            .button(format!("链接    {}", self.state.key_bindings.link))
                            .command_clicked()
                        {
                            self.execute(AppCommand::Format(MarkdownCommand::Link));
                            ui.close();
                        }
                        ui.separator();
                        for level in 1..=6 {
                            if ui.button(format!("标题 {level}")).command_clicked() {
                                self.execute(AppCommand::Format(MarkdownCommand::Heading(level)));
                                ui.close();
                            }
                        }
                        if ui.button("引用").command_clicked() {
                            self.execute(AppCommand::Format(MarkdownCommand::Quote));
                            ui.close();
                        }
                        if ui.button("无序列表").command_clicked() {
                            self.execute(AppCommand::Format(MarkdownCommand::BulletList));
                            ui.close();
                        }
                        if ui.button("有序列表").command_clicked() {
                            self.execute(AppCommand::Format(MarkdownCommand::OrderedList));
                            ui.close();
                        }
                        if ui.button("代码块").command_clicked() {
                            self.execute(AppCommand::Format(MarkdownCommand::CodeBlock));
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("目录 [TOC]").command_clicked() {
                            self.execute(AppCommand::InsertToc);
                            ui.close();
                        }
                        if ui.button("脚注").command_clicked() {
                            self.execute(AppCommand::InsertFootnote);
                            ui.close();
                        }
                        if ui.button("可视化表格…").command_clicked() {
                            self.execute(AppCommand::EditTable);
                            ui.close();
                        }
                        let anchors = self
                            .session
                            .active()
                            .map(|document| markdown::heading_anchors(&document.content))
                            .unwrap_or_default();
                        ui.menu_button("交叉引用", |ui| {
                            Self::compact_menu_contents(ui, "references-menu-scroll", |ui| {
                                if anchors.is_empty() {
                                    ui.label("当前文档没有标题");
                                }
                                for anchor in &anchors {
                                    let label = format!(
                                        "H{}  {}",
                                        anchor.heading.level, anchor.heading.text
                                    );
                                    if ui.button(label).command_clicked() {
                                        self.insert_cross_reference(
                                            &anchor.heading.text,
                                            &anchor.id,
                                        );
                                        ui.close();
                                    }
                                }
                            });
                        });
                    });
                });
                if ui
                    .button("查找")
                    .on_hover_text(&self.state.key_bindings.find)
                    .command_clicked()
                {
                    self.open_find(FindField::Query);
                }
                if ui
                    .button("命令")
                    .on_hover_text(&self.state.key_bindings.command_palette)
                    .command_clicked()
                {
                    self.command_palette_open = true;
                    self.command_focus_requested = true;
                }
                ui.separator();
                ui.menu_button("外观与导航", |ui| {
                    Self::compact_menu_contents(ui, "appearance-menu-scroll", |ui| {
                        let theme_label = if self.state.dark { "浅色" } else { "深色" };
                        if ui.button(theme_label).command_clicked() {
                            self.state.dark = !self.state.dark;
                            apply_theme(ui.ctx(), self.state.dark);
                        }
                        ui.checkbox(&mut self.state.show_outline, "大纲");
                        ui.checkbox(&mut self.state.show_sidebar, "文稿架");
                    });
                });
            });
        });
    }

    /// Menus keep their own width and scrolling budget instead of inheriting
    /// the application's horizontal toolbar layout or the popup's area width.
    fn compact_menu_contents<R>(
        ui: &mut Ui,
        scroll_id: &'static str,
        contents: impl FnOnce(&mut Ui) -> R,
    ) -> R {
        const MENU_WIDTH: f32 = 248.0;
        ui.set_width(MENU_WIDTH);
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 2.0);
        ui.spacing_mut().interact_size.y = 26.0;
        let maximum_height = (ui.ctx().content_rect().height() - 140.0).clamp(120.0, 440.0);
        ScrollArea::vertical()
            .id_salt(scroll_id)
            .animated(false)
            .max_height(maximum_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_max_width(MENU_WIDTH);
                contents(ui)
            })
            .inner
    }

    fn find_field(&mut self, ui: &mut Ui, field: FindField, width: f32) -> egui::Response {
        let (value, hint) = match field {
            FindField::Query => (&mut self.find_query, "查找内容"),
            FindField::Replacement => (&mut self.replace_query, "替换为"),
        };
        let response = ui.add_sized(
            [width, 30.0],
            TextEdit::singleline(value)
                .id(field.id())
                .hint_text(hint)
                .return_key(None),
        );
        crate::editor_buffer::set_accessible_label(ui.ctx(), field.id(), hint);
        if self.find_focus_requested == Some(field) {
            self.find_focus_requested = None;
            response.request_focus();
            let mut state = TextEdit::load_state(ui.ctx(), field.id()).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0),
                CCursor::new(value.chars().count()),
            )));
            state.store(ui.ctx(), field.id());
        }
        // Keep the text field focused. Forwarding Enter to the newly selected
        // document range would replace a match with a newline.
        if response.has_focus()
            && let Some((modifiers, repeat)) = ui.input_mut(|input| {
                let (modifiers, repeat) = input.events.iter().find_map(|event| match event {
                    egui::Event::Key {
                        key: Key::Enter,
                        pressed: true,
                        modifiers,
                        repeat,
                        ..
                    } => Some((*modifiers, *repeat)),
                    _ => None,
                })?;
                input.consume_key(modifiers, Key::Enter);
                Some((modifiers, repeat))
            })
            && !modifiers.command
            && !modifiers.ctrl
            && !modifiers.alt
        {
            if field == FindField::Replacement && !modifiers.shift {
                if !repeat {
                    self.replace_current();
                }
            } else {
                self.find_match(!modifiers.shift);
            }
        }
        response
    }

    pub(super) fn find_bar(&mut self, root: &mut Ui) {
        if !self.find_open {
            return;
        }
        let palette = app_palette(self.state.dark);
        Panel::top("find-and-replace")
            .frame(
                egui::Frame::new()
                    .fill(palette.canvas)
                    .inner_margin(Margin::symmetric(20, 10)),
            )
            .show(root, |ui| {
                let field_width = (ui.available_width() - 278.0).clamp(110.0, 360.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("查找").size(13.0));
                    let query = self.find_field(ui, FindField::Query, field_width);
                    for (icon, forward, label) in [
                        (AppIcon::ArrowUp, false, "上一个匹配项 · Shift+Enter"),
                        (AppIcon::ArrowDown, true, "下一个匹配项 · Enter"),
                    ] {
                        if ui
                            .add_enabled(
                                !self.find_query.is_empty(),
                                icon_button_widget(icon, false, palette),
                            )
                            .on_hover_text(label)
                            .command_clicked()
                        {
                            self.find_match(forward);
                            query.request_focus();
                        }
                    }
                    ui.checkbox(&mut self.find_match_case, "区分大小写");
                    if app_icon_button(ui, AppIcon::Close, false, "关闭查找", palette)
                        .command_clicked()
                    {
                        self.close_find();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("替换").size(13.0));
                    let replacement = self.find_field(ui, FindField::Replacement, field_width);
                    let can_replace = !self.find_query.is_empty();
                    if ui
                        .add_enabled(
                            can_replace,
                            Button::new("替换").min_size(Vec2::new(64.0, 30.0)),
                        )
                        .command_clicked()
                    {
                        self.replace_current();
                        replacement.request_focus();
                    }
                    if ui
                        .add_enabled(
                            can_replace,
                            Button::new("全部替换").min_size(Vec2::new(88.0, 30.0)),
                        )
                        .command_clicked()
                    {
                        self.replace_all_matches();
                        replacement.request_focus();
                    }
                });
            });
    }

    pub(super) fn sidebar(&mut self, root: &mut Ui) {
        let reveal_key = root.id().with("visible-document");
        if !self.state.show_sidebar {
            root.data_mut(|data| data.remove::<(Option<u64>, usize, u32)>(reveal_key));
            return;
        }
        let palette = library_palette(self.state.dark);
        let editor_width = if self.state.view_mode == ViewMode::Split {
            400.0
        } else {
            380.0
        };
        let outline_width = if self.state.show_outline { 160.0 } else { 0.0 };
        let maximum_width =
            (root.available_width() - editor_width - outline_width).clamp(192.0, 320.0);
        let mut open_path = None;
        let mut refresh_workspace = false;
        let mut close_workspace = false;
        let mut open_folder = false;
        Panel::left("documents")
            .default_size(if root.available_width() < 960.0 {
                208.0
            } else {
                248.0
            })
            .show_separator_line(false)
            .size_range(192.0..=maximum_width)
            .resizable(true)
            .frame(
                egui::Frame::new()
                    .fill(palette.sidebar)
                    .inner_margin(Margin::symmetric(16, 14)),
            )
            .show(root, |ui| {
                let visuals = ui.visuals_mut();
                visuals.override_text_color = Some(palette.text);
                visuals.weak_text_color = Some(palette.secondary);
                visuals.widgets.hovered.weak_bg_fill = palette.hover;
                visuals.widgets.hovered.bg_stroke = egui::Stroke::NONE;
                visuals.selection.bg_fill = palette.accent_soft;
                visuals.selection.stroke.color = palette.accent;
                ui.horizontal(|ui| {
                    ui.set_height(42.0);
                    let (mark, _) = ui.allocate_exact_size(Vec2::splat(30.0), egui::Sense::hover());
                    paint_app_icon(ui.painter(), mark, AppIcon::Brand, palette.accent);
                    ui.label(
                        RichText::new("Rupora")
                            .font(egui::FontId::new(23.0, display_family(ui)))
                            .color(palette.text),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (icon, label) = if self.state.dark {
                            (AppIcon::Sun, "切换浅色主题")
                        } else {
                            (AppIcon::Moon, "切换深色主题")
                        };
                        if app_icon_button(ui, icon, false, label, palette).command_clicked() {
                            self.state.dark = !self.state.dark;
                            apply_theme(ui.ctx(), self.state.dark);
                        }
                    });
                });
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let width = ui.available_width() - 40.0;
                    if app_action_button(ui, AppIcon::New, "新建文稿", true, palette, width)
                        .on_hover_text(&self.state.key_bindings.new_document)
                        .command_clicked()
                    {
                        self.execute(AppCommand::New);
                    }
                    if app_icon_button(
                        ui,
                        AppIcon::Folder,
                        false,
                        &format!("打开文件  {}", self.state.key_bindings.open_file),
                        palette,
                    )
                    .command_clicked()
                    {
                        self.execute(AppCommand::Open);
                    }
                });
                let (caption, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 18.0),
                    egui::Sense::hover(),
                );
                let mut active_clipped = false;
                let mut activate = None;
                let mut close = None;
                ScrollArea::vertical()
                    .id_salt("document-shelf")
                    // Commit focus scrolls before the next frame accepts Enter.
                    .animated(false)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        if !self.session.documents().is_empty() {
                            library_section(ui, "正在编辑", palette);
                            let layout = (
                                self.session.active_id(),
                                self.session.documents().len(),
                                ui.clip_rect().height().to_bits(),
                            );
                            let changed = ui.data_mut(|data| {
                                let prev = data.get_temp::<(Option<u64>, usize, u32)>(reveal_key);
                                data.insert_temp(reveal_key, layout);
                                prev != Some(layout)
                            });
                            for (index, doc) in self.session.documents().iter().enumerate() {
                                let selected = self.session.active_id() == Some(doc.id());
                                let tab = ui
                                    .push_id(doc.id(), |ui| {
                                        document_tab(
                                            ui,
                                            &doc.title(),
                                            doc.path.as_deref(),
                                            doc.dirty,
                                            selected,
                                            palette,
                                            ui.available_width(),
                                        )
                                    })
                                    .inner;
                                if tab.activate {
                                    activate = Some(index);
                                }
                                if tab.close {
                                    close = Some(index);
                                }
                                if selected {
                                    active_clipped = tab.response.rect.top() < ui.clip_rect().top()
                                        || tab.response.rect.bottom() > ui.clip_rect().bottom();
                                    if changed {
                                        tab.response.scroll_to_me_animation(
                                            None,
                                            egui::style::ScrollAnimation::none(),
                                        );
                                    }
                                }
                            }
                            ui.add_space(22.0);
                        }
                        library_section(ui, "工作区", palette);
                        if let Some(workspace) = self.workspace.as_ref() {
                            ui.horizontal(|ui| {
                                let root_name = workspace
                                    .root
                                    .file_name()
                                    .map(|name| name.to_string_lossy())
                                    .unwrap_or_else(|| {
                                        workspace.root.as_os_str().to_string_lossy()
                                    });
                                ui.add_sized(
                                    [(ui.available_width() - 64.0).max(24.0), 28.0],
                                    egui::Label::new(RichText::new(root_name).strong().size(13.0))
                                        .halign(Align::Min)
                                        .truncate(),
                                )
                                .on_hover_text(workspace.root.display().to_string());
                                if ui
                                    .add(AppIconButton {
                                        icon: AppIcon::Refresh,
                                        selected: false,
                                        palette,
                                        size: 24.0,
                                    })
                                    .on_hover_text("刷新工作区")
                                    .reveal_on_focus()
                                    .command_clicked()
                                {
                                    refresh_workspace = true;
                                }
                                if ui
                                    .add(AppIconButton {
                                        icon: AppIcon::Close,
                                        selected: false,
                                        palette,
                                        size: 24.0,
                                    })
                                    .on_hover_text("关闭工作区")
                                    .reveal_on_focus()
                                    .command_clicked()
                                {
                                    close_workspace = true;
                                }
                            });
                            let active_path = self
                                .session
                                .active()
                                .and_then(|document| document.path.as_deref());
                            open_path = workspace_entries_ui(ui, &workspace.entries, active_path);
                        } else if app_action_button(
                            ui,
                            AppIcon::Folder,
                            "打开文件夹",
                            false,
                            palette,
                            ui.available_width(),
                        )
                        .on_hover_text(&self.state.key_bindings.open_folder)
                        .reveal_on_focus()
                        .command_clicked()
                        {
                            open_folder = true;
                        }
                        let mut recent = self
                            .state
                            .recent_files
                            .iter()
                            .filter(|path| {
                                !self
                                    .session
                                    .documents()
                                    .iter()
                                    .any(|open| open.path.as_ref() == Some(*path))
                            })
                            .take(6)
                            .peekable();
                        if recent.peek().is_some() {
                            ui.add_space(22.0);
                            library_section(ui, "最近打开", palette);
                            for path in recent {
                                let name = path
                                    .file_name()
                                    .map(|name| name.to_string_lossy())
                                    .unwrap_or_else(|| path.as_os_str().to_string_lossy());
                                let recent_file = app_action_button(
                                    ui,
                                    AppIcon::File,
                                    &name,
                                    false,
                                    palette,
                                    ui.available_width(),
                                );
                                ui.ctx().accesskit_node_builder(recent_file.id, |node| {
                                    node.set_description(path.display().to_string());
                                });
                                if recent_file
                                    .on_hover_text(path.display().to_string())
                                    .reveal_on_focus()
                                    .command_clicked()
                                {
                                    open_path = Some(path.clone());
                                }
                            }
                        }
                    });
                // Use the fixed gap above the list without moving its scroll origin.
                if active_clipped && let Some(doc) = self.session.active() {
                    let label = if doc.dirty {
                        format!("未保存 · {}", doc.title())
                    } else {
                        format!("正在编辑 · {}", doc.title())
                    };
                    let text = RichText::new(label).size(12.0).color(palette.accent);
                    let response = ui.place(
                        caption,
                        egui::Label::new(text).truncate().halign(Align::Min),
                    );
                    if let Some(path) = &doc.path {
                        response.on_hover_text(path.display().to_string());
                    }
                }
                if let Some(index) = activate {
                    self.activate_document(index);
                }
                if let Some(index) = close {
                    self.close_document(index);
                }
            });
        if close_workspace {
            self.workspace = None;
            self.state.workspace_root = None;
            self.status = "已关闭工作区".to_owned();
        } else if refresh_workspace && let Some(workspace) = self.workspace.as_mut() {
            self.status = match workspace.refresh() {
                Ok(()) => "工作区已刷新".to_owned(),
                Err(error) => error,
            };
        }
        if open_folder {
            self.execute(AppCommand::OpenFolder);
        }
        if let Some(path) = open_path {
            self.open_paths([path]);
        }
    }

    pub(super) fn outline(&mut self, root: &mut Ui) {
        if !self.state.show_outline {
            return;
        }
        let headings = self
            .session
            .active()
            .map(|document| document.analysis.headings.as_slice())
            .unwrap_or_default();

        let mut jump_to_line = None;
        let palette = app_palette(self.state.dark);
        let editor_width = if self.state.view_mode == ViewMode::Split {
            380.0
        } else {
            340.0
        };
        let maximum_width = (root.available_width() - editor_width).clamp(160.0, 300.0);
        Panel::right("outline")
            .show_separator_line(false)
            .default_size(if root.available_width() < 768.0 {
                168.0
            } else {
                208.0
            })
            .size_range(160.0..=maximum_width)
            .resizable(true)
            .frame(
                egui::Frame::new()
                    .fill(palette.surface)
                    .inner_margin(Margin::symmetric(16, 32)),
            )
            .show(root, |ui| {
                // Preserve the chosen panel width even when there are no heading rows.
                ui.set_min_width(ui.available_width());
                let edge = ui.max_rect().left() - 16.0;
                ui.painter().vline(
                    edge,
                    ui.max_rect().y_range(),
                    egui::Stroke::new(1.0, palette.border),
                );
                ui.horizontal(|ui| {
                    let (mark, _) = ui.allocate_exact_size(Vec2::splat(17.0), egui::Sense::hover());
                    paint_app_icon(ui.painter(), mark, AppIcon::Outline, palette.accent);
                    ui.label(
                        RichText::new("文档大纲")
                            .size(13.0)
                            .strong()
                            .color(palette.text),
                    );
                });
                ui.add_space(10.0);
                if headings.is_empty() {
                    ui.label(
                        RichText::new("添加标题后可在这里跳转")
                            .small()
                            .color(palette.secondary),
                    );
                } else {
                    ScrollArea::vertical().animated(false).show(ui, |ui| {
                        for heading in headings {
                            if outline_row(ui, heading, palette) {
                                jump_to_line = Some(heading.line);
                            }
                        }
                    });
                }
            });
        if let Some(line) = jump_to_line {
            self.jump_to_line(line);
        }
    }

    fn document_menu(&mut self, ui: &mut Ui, palette: AppPalette) {
        let response = app_icon_button(ui, AppIcon::ChevronDown, false, "所有文稿", palette);
        ui.ctx()
            .accesskit_node_builder(response.id, |node| node.set_label("所有文稿"));
        let mut activate = None;
        egui::Popup::menu(&response).width(248.0).show(|ui| {
            Self::compact_menu_contents(ui, "document-menu-scroll", |ui| {
                for (index, document) in self.session.documents().iter().enumerate() {
                    let selected = self.session.active_id() == Some(document.id());
                    let mut label = document.title();
                    if document.dirty {
                        label.push_str("  •");
                    }
                    let path = document.path.as_deref();
                    if let Some(folder) = path.and_then(Path::parent).and_then(Path::file_name) {
                        label.push_str("    ");
                        label.push_str(&folder.to_string_lossy());
                    }
                    let item = ui
                        .add(Button::selectable(selected, label))
                        .reveal_on_focus();
                    if item.command_clicked() {
                        activate = Some(index);
                        ui.close();
                    }
                    if let Some(path) = path {
                        ui.ctx().accesskit_node_builder(item.id, |node| {
                            node.set_description(path.display().to_string());
                        });
                        item.on_hover_ui(|ui| {
                            ui.label(path.display().to_string());
                        });
                    }
                }
            });
        });
        if let Some(index) = activate {
            self.activate_document(index);
        }
    }

    pub(super) fn status_bar(&mut self, root: &mut Ui) {
        let palette = app_palette(self.state.dark);
        Panel::bottom("view-and-status")
            .exact_size(48.0)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(palette.canvas)
                    .inner_margin(Margin::symmetric(16, 5)),
            )
            .show(root, |ui| {
                let width = ui.available_width();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let caption =
                        |text: &str| RichText::new(text).size(12.0).color(palette.secondary);
                    if self.session.active_id().is_some() {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        for (mode, icon, label) in [
                            (ViewMode::Hybrid, AppIcon::Write, "写作"),
                            (ViewMode::Edit, AppIcon::Source, "源码"),
                            (ViewMode::Split, AppIcon::Split, "分栏"),
                            (ViewMode::Preview, AppIcon::Read, "阅读"),
                        ] {
                            let selected = self.state.view_mode == mode;
                            let response = if width >= 560.0 {
                                app_action_button(ui, icon, label, selected, palette, 74.0)
                                    .on_hover_text(format!("切换到{label}视图"))
                            } else {
                                app_icon_button(ui, icon, selected, label, palette)
                            };
                            if response.command_clicked() {
                                self.execute(AppCommand::SetView(mode));
                            }
                        }
                        ui.add_space(16.0);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(doc) = self.session.active() {
                            let a = &doc.analysis;
                            let info = format!(
                                "{} 字符    {} 行    {}    {}",
                                a.characters,
                                a.lines,
                                doc.encoding.label(),
                                doc.line_ending.label()
                            );
                            let compact = format!("{} 字符", a.characters);
                            if width >= 390.0 {
                                ui.add(
                                    egui::Label::new(caption(if width >= 670.0 {
                                        &info
                                    } else {
                                        &compact
                                    }))
                                    .truncate(),
                                )
                                .on_hover_text(format!("{} 词    {info}", a.words));
                                ui.add_space(16.0);
                            }
                        }
                        ui.add(egui::Label::new(caption(&self.status)).truncate())
                            .on_hover_text(&self.status);
                    });
                });
            });
    }
}

fn workspace_entries_ui(
    ui: &mut Ui,
    entries: &[WorkspaceEntry],
    active_path: Option<&Path>,
) -> Option<PathBuf> {
    let mut selected = None;
    for entry in entries {
        if entry.is_dir {
            let mut job = egui::text::LayoutJob::simple_singleline(
                entry.name.clone(),
                egui::FontId::proportional(13.0),
                ui.visuals().text_color(),
            );
            job.wrap.max_width =
                (ui.available_width() - ui.spacing().indent - 2.0 * ui.spacing().button_padding.x)
                    .max(1.0);
            job.wrap.max_rows = 1;
            let label = ui.fonts_mut(|fonts| fonts.layout_job(job));
            let response = egui::CollapsingHeader::new(label)
                .id_salt(&entry.path)
                .default_open(false)
                .icon(|ui, openness, response| {
                    paint_app_icon(
                        ui.painter(),
                        response.rect.shrink(1.0),
                        if openness > 0.5 {
                            AppIcon::ChevronDown
                        } else {
                            AppIcon::ChevronRight
                        },
                        ui.visuals().weak_text_color(),
                    );
                })
                .show(ui, |ui| {
                    workspace_entries_ui(ui, &entry.children, active_path)
                });
            response
                .header_response
                .reveal_on_focus()
                .on_hover_text(entry.path.display().to_string());
            if let Some(path) = response.body_returned.flatten() {
                selected = Some(path);
            }
        } else if ui
            .add_sized(
                [ui.available_width(), 28.0],
                Button::new("")
                    .left_text(&entry.name)
                    .selected(active_path == Some(entry.path.as_path()))
                    .frame(false)
                    .truncate(),
            )
            .on_hover_text(entry.path.display().to_string())
            .reveal_on_focus()
            .command_clicked()
        {
            selected = Some(entry.path.clone());
        }
    }
    selected
}
