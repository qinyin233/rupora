//! The small desktop window should show every group without scrolling.
//! Share shortcut labels with the command palette so remapped keys stay visible.
use super::*;

impl RuporaApp {
    pub(in crate::app) fn handle_popup_keys(&mut self, ctx: &Context) {
        let open = egui::Popup::is_any_open(ctx);
        self.menu_keys.guard_activation(ctx, open);
        if !open {
            self.prior_find_field = self
                .find_open
                .then(|| {
                    ctx.memory(|m| {
                        [FindField::Query, FindField::Replacement]
                            .into_iter()
                            .find(|field| m.has_focus(field.id()))
                    })
                })
                .flatten();
            return;
        }
        // Escape belongs to the popup, even if a find field or background
        // file open would normally handle it before the menu is painted.
        if !ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            self.menu_keys.navigate(ctx);
            return;
        }
        egui::Popup::close_all(ctx);
        self.restore_text_focus();
    }

    // Menu commands and direct appearance controls both move focus away
    // from the active text field when the user clicks a button.
    pub(in crate::app) fn restore_text_focus(&mut self) {
        if self.dialog_open() {
            return;
        }
        if let Some(field) = self.prior_find_field.take().filter(|_| self.find_open) {
            // Reopening the bar would select all and discard the find caret.
            self.find_focus_requested = Some(FindFocus::Restore(field));
        } else {
            self.refocus_editor();
        }
    }

    // Closing a menu by clicking its trigger again does not dispatch a
    // command or an Escape key. Keep the text selection in that case too.
    pub(super) fn toolbar_popup(&mut self, trigger: &egui::Response) -> egui::Popup<'static> {
        let popup = egui::Popup::menu(trigger);
        if trigger.clicked() && popup.is_open() {
            self.restore_text_focus();
        }
        popup
    }

    pub(super) fn more_menu(&mut self, ui: &mut Ui) {
        let palette = app_palette(self.state.dark);
        let response = app_icon_button(ui, AppIcon::More, false, "更多操作与设置", palette);
        self.toolbar_popup(&response).width(248.0).show(|ui| {
            Self::compact_menu_contents(ui, "more-menu-scroll", |ui| {
                self.menu_command(ui, "新建文稿", AppCommand::New);
                self.menu_command(ui, "打开文件…", AppCommand::Open);
                self.menu_command(ui, "快速打开…", AppCommand::QuickOpen);
                self.menu_command(ui, "打开文件夹…", AppCommand::OpenFolder);
                ui.separator();
                self.command_group(ui, "保存与编码", Self::save_menu);
                self.command_group(ui, "导出", Self::export_menu);
                ui.separator();
                self.command_group(ui, "编辑与查找", Self::edit_menu);
                self.command_group(ui, "插入", Self::insert_menu);
                self.command_group(ui, "格式", Self::format_menu);
                self.menu_command(ui, "命令面板…", AppCommand::Palette);
                ui.separator();
                self.command_group(ui, "外观与导航", Self::appearance_menu);
                self.command_group(ui, "扩展", Self::extensions_menu);
                self.command_group(ui, "帮助", Self::help_menu);
            });
        });
    }

    fn menu_command(&mut self, ui: &mut Ui, label: &str, command: AppCommand) {
        let current = self.session.active();
        let enabled = match command {
            AppCommand::SaveAll => self.session.documents().iter().any(|doc| doc.dirty),
            AppCommand::Undo => current.is_some_and(Document::can_undo),
            AppCommand::Redo => current.is_some_and(Document::can_redo),
            AppCommand::ReopenEncoding => current.is_some_and(|doc| doc.path.is_some()),
            AppCommand::GoToLine => current.is_some(),
            AppCommand::RunExtension(_) => {
                !self.background.extension_running() && current.is_some()
            }
            AppCommand::CheckUpdates => !self.background.update_check_running(),
            _ => true,
        };
        let mut button = Button::new(label);
        if let Some(binding) = palette::shortcut_label(command, &self.state.key_bindings) {
            button = button.shortcut_text(shortcuts::display_shortcut(ui, binding));
        }
        if self
            .menu_keys
            .row(ui.add_enabled(enabled, button))
            .command_clicked()
        {
            ui.close();
            self.execute_button_command(command);
        }
    }

    pub(super) fn execute_button_command(&mut self, command: AppCommand) {
        let active = self.session.active_id();
        self.execute(command);
        // A cancelled or failed Save All can select a different document.
        // Never carry the previous tab's focus request across that switch.
        if self.session.active_id() == active
            && matches!(
                command,
                AppCommand::Save
                    | AppCommand::SaveAs
                    | AppCommand::SaveAsUtf8
                    | AppCommand::SaveAll
                    | AppCommand::CheckUpdates
            )
        {
            self.restore_text_focus();
        }
    }

    fn save_menu(&mut self, ui: &mut Ui) {
        self.menu_command(ui, "保存", AppCommand::Save);
        self.menu_command(ui, "全部保存", AppCommand::SaveAll);
        self.menu_command(ui, "另存为…", AppCommand::SaveAs);
        ui.separator();
        self.menu_command(ui, "另存为 UTF-8…", AppCommand::SaveAsUtf8);
        self.menu_command(ui, "按编码重新打开…", AppCommand::ReopenEncoding);
    }

    fn export_menu(&mut self, ui: &mut Ui) {
        if self.exporting.busy() {
            ui.label("导出或打印进行中");
            return;
        }
        self.menu_command(ui, "HTML…", AppCommand::ExportHtml);
        self.menu_command(ui, "PDF…", AppCommand::ExportPdf);
        self.menu_command(ui, "打印…", AppCommand::Print);
    }

    fn edit_menu(&mut self, ui: &mut Ui) {
        self.menu_command(ui, "撤销", AppCommand::Undo);
        self.menu_command(ui, "重做", AppCommand::Redo);
        ui.separator();
        self.menu_command(ui, "查找", AppCommand::Find);
        self.menu_command(ui, "替换", AppCommand::Replace);
        self.menu_command(ui, "搜索工作区…", AppCommand::WorkspaceSearch);
        self.menu_command(ui, "转到行…", AppCommand::GoToLine);
    }

    fn insert_menu(&mut self, ui: &mut Ui) {
        self.menu_command(ui, "粘贴剪贴板图片", AppCommand::PasteImage);
        self.menu_command(ui, "可视化表格…", AppCommand::EditTable);
        ui.separator();
        self.menu_command(ui, "插入或编辑链接…", AppCommand::EditLink);
        self.menu_command(
            ui,
            "快速插入链接",
            AppCommand::Format(MarkdownCommand::Link),
        );
        if self.menu_keys.row(ui.button("交叉引用…")).command_clicked() {
            ui.close();
            self.open_heading_picker();
        }
        ui.separator();
        self.menu_command(ui, "目录 [TOC]", AppCommand::InsertToc);
        self.menu_command(ui, "脚注", AppCommand::InsertFootnote);
    }

    fn format_menu(&mut self, ui: &mut Ui) {
        use MarkdownCommand::*;
        for (label, command) in [
            ("粗体", Bold),
            ("斜体", Italic),
            ("删除线", Strikethrough),
            ("行内代码", InlineCode),
        ] {
            self.menu_command(ui, label, AppCommand::Format(command));
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            ui.label("标题");
            for level in 1..=6 {
                let response = self
                    .menu_keys
                    .row(ui.add_sized([29., 26.], Button::new(level.to_string())));
                let label = format!("标题 {level}");
                ui.ctx()
                    .accesskit_node_builder(response.id, |node| node.set_label(label.clone()));
                if response.on_hover_text(label).command_clicked() {
                    ui.close();
                    self.execute(AppCommand::Format(Heading(level)));
                }
            }
        });
        ui.separator();
        for (label, command) in [
            ("引用", Quote),
            ("无序列表", BulletList),
            ("有序列表", OrderedList),
            ("代码块", CodeBlock),
        ] {
            self.menu_command(ui, label, AppCommand::Format(command));
        }
    }

    fn appearance_menu(&mut self, ui: &mut Ui) {
        self.history_controls(ui, app_palette(self.state.dark), true);
        ui.separator();
        let theme_label = if self.state.dark { "浅色" } else { "深色" };
        let theme = self.menu_keys.row(ui.button(theme_label)).command_clicked();
        if theme {
            self.state.dark = !self.state.dark;
            apply_theme(ui.ctx(), self.state.dark);
            ui.close();
            self.restore_text_focus();
        }
        for (panel, label) in [(Navigation::Outline, "大纲"), (Navigation::Shelf, "文稿架")] {
            let action = if self.compact_navigation {
                ui.button(label)
            } else {
                let mut visible = panel.visible(self, ui.ctx());
                ui.checkbox(&mut visible, label)
            };
            if self.menu_keys.row(action).command_clicked() {
                ui.close();
                panel.toggle(self, ui.ctx());
            }
        }
        ui.separator();
        self.menu_command(ui, "快捷键设置…", AppCommand::ShortcutSettings);
    }

    fn extensions_menu(&mut self, ui: &mut Ui) {
        let extensions = self.background.extensions();
        if !extensions.is_enabled() {
            ui.label("扩展默认关闭");
        } else if extensions.services().is_empty() {
            ui.label("没有已配置的扩展服务");
        }
        for index in 0..extensions.services().len() {
            let name = self.background.extensions().services()[index].name.clone();
            self.menu_command(ui, &name, AppCommand::RunExtension(index));
        }
        ui.separator();
        self.menu_command(ui, "打开扩展配置", AppCommand::OpenExtensionConfig);
        self.menu_command(ui, "重新加载扩展配置", AppCommand::ReloadExtensions);
    }

    fn help_menu(&mut self, ui: &mut Ui) {
        if let Some(label) = self.update_retry_label(ui.ctx()) {
            ui.add_enabled(false, Button::new(label))
                .on_disabled_hover_text(updater::LIMIT_HINT);
        } else {
            self.menu_command(ui, "检查更新…", AppCommand::CheckUpdates);
        }
        if self.background.available_update().is_some() {
            self.menu_command(
                ui,
                "打开新版本发布页",
                AppCommand::OpenReleasePage(ReleasePage::Update),
            );
        }
        self.menu_command(
            ui,
            "所有版本与校验信息",
            AppCommand::OpenReleasePage(ReleasePage::All),
        );
        ui.separator();
        self.menu_command(ui, "打开诊断日志目录", AppCommand::OpenDiagnostics);
        self.menu_command(ui, "关于 RUPORA", AppCommand::About);
    }
}
