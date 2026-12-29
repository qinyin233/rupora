//! Native workspace controls. Document edits and persistence stay in RuporaApp.

mod keyboard;
mod menu;
mod names;
mod navigation;
pub(super) use keyboard::MenuKeys;
pub(super) use names::FileNotice;
use names::document_names;
use navigation::Navigation;

use super::*;

// Reserve 250 points per split pane when possible. The side panels keep
// their usable minimums even at the smallest supported desktop size.
pub(super) const SPLIT_WIDTH: f32 = 500.0;
pub(super) const OUTLINE_MIN: f32 = 160.0;
const SHELF_MIN: f32 = 192.0;

/// egui persists the clamped panel size even when only the window shrank.
/// Remember the chosen width until a real resize overrides it, without
/// changing panel or child widget IDs (scroll position and keyboard focus).
pub(super) fn panel_width(ui: &Ui, id: egui::Id, default: f32, maximum: f32) -> f32 {
    use egui::containers::PanelState;
    let previous = PanelState::load(ui.ctx(), id).map_or(default, |state| state.size().x);
    let key = id.with("unconstrained-width");
    ui.data_mut(|data| {
        let preferred = data
            .get_persisted::<(f32, f32)>(key)
            .filter(|(_, applied)| (previous - applied).abs() < 0.5)
            .map_or(previous, |(width, _)| width);
        let width = preferred.min(maximum);
        if width < preferred {
            data.insert_persisted(key, (preferred, width));
        } else {
            data.remove::<(f32, f32)>(key);
        }
        if width > previous {
            // A remembered size takes precedence over Panel::default_size.
            data.remove::<PanelState>(id);
        }
        width
    })
}

impl RuporaApp {
    pub(super) fn top_bar(&mut self, root: &mut Ui) {
        self.menu_keys.begin();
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
                    let expanded = !self.compact_navigation && self.state.show_sidebar;
                    let shelf = Navigation::Shelf.visible(self, ui.ctx());
                    if app_icon_button(ui, AppIcon::Sidebar, shelf, "显示或隐藏文稿架", palette)
                        .command_clicked()
                    {
                        Navigation::Shelf.toggle(self, ui.ctx());
                    }
                    // Keep the pair in a fixed place, even at the beginning
                    // of a session. Smaller windows use the navigation menu.
                    if self.session.active_id().is_some()
                        && width >= if expanded { 466. } else { 720. }
                    {
                        self.history_controls(ui, palette, false);
                        ui.add_space(4.);
                        ui.separator();
                        ui.add_space(4.);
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
                        if let Some(index) = self.session.active_index() {
                            let document = &self.session[index];
                            let labels = document_names(
                                ui,
                                self.session.documents(),
                                &self.state.recent_files,
                            );
                            let size = (width * 0.24).clamp(116.0, 210.0);
                            let tab = document_tab(
                                ui,
                                &labels.open[index],
                                document.path.as_deref(),
                                document.dirty,
                                true,
                                palette,
                                size,
                            );
                            if tab.activate {
                                Navigation::Shelf.toggle(self, ui.ctx());
                            }
                            if tab.close {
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
                                Navigation::Outline.visible(self, ui.ctx()),
                                "文档大纲",
                                palette,
                            )
                            .command_clicked()
                        {
                            Navigation::Outline.toggle(self, ui.ctx());
                        }
                        if width >= 335.0
                            && app_icon_button(
                                ui,
                                AppIcon::Search,
                                self.find_open,
                                &format!(
                                    "查找  {}",
                                    shortcuts::display_shortcut(ui, &self.state.key_bindings.find)
                                ),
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
                        let tooltip = format!(
                            "保存  {}",
                            shortcuts::display_shortcut(ui, &self.state.key_bindings.save)
                        );
                        let save = if width >= 640.0 {
                            app_action_button(ui, AppIcon::Save, "保存", true, palette, 74.0)
                                .on_hover_text(tooltip)
                        } else {
                            app_icon_button(ui, AppIcon::Save, false, &tooltip, palette)
                        };
                        if save.command_clicked() {
                            self.execute_button_command(AppCommand::Save);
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

    fn history_controls(&mut self, ui: &mut Ui, palette: AppPalette, menu: bool) {
        for (forward, icon, label) in [
            (false, AppIcon::Back, "返回上一位置"),
            (true, AppIcon::Forward, "前进到下一位置"),
        ] {
            let keys = &self.state.key_bindings;
            let shortcut = shortcuts::display_shortcut(
                ui,
                if forward {
                    &keys.navigate_forward
                } else {
                    &keys.navigate_back
                },
            );
            let destination = self
                .trail
                .destination(forward)
                .and_then(|id| self.session.get(id));
            let enabled =
                destination.is_some() && !self.dialog_open() && !self.editor_surface.composing();
            let button = if menu {
                self.menu_keys
                    .row(ui.add_enabled(enabled, Button::new(label).shortcut_text(shortcut)))
            } else {
                ui.add_enabled(enabled, icon_button_widget(icon, false, palette))
                    .on_hover_ui(|ui| {
                        ui.label(format!("{label}  {shortcut}"));
                        if let Some(doc) = destination {
                            ui.weak(doc.title());
                        }
                    })
            };
            if button.command_clicked() {
                self.follow_history(forward);
                if menu {
                    ui.close();
                }
            }
        }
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
                        .on_hover_text(format!(
                            "{label}  {}",
                            shortcuts::display_shortcut(ui, shortcut)
                        ))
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
        // Keep bold, italic, strike and link reachable together at the
        // minimum desktop width, including with the document shelf closed.
        if ui.available_width() >= 178.0 {
            let header = app_icon_button(ui, AppIcon::Heading, false, "标题级别", palette);
            self.toolbar_popup(&header).show(|ui| {
                for level in 1..=6 {
                    if self
                        .menu_keys
                        .row(ui.button(format!("标题 {level}")))
                        .command_clicked()
                    {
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
                AppCommand::Format(MarkdownCommand::Bold),
            ),
            (
                AppIcon::Italic,
                "斜体",
                keys.italic.as_str(),
                AppCommand::Format(MarkdownCommand::Italic),
            ),
            (
                AppIcon::Strike,
                "删除线",
                "",
                AppCommand::Format(MarkdownCommand::Strikethrough),
            ),
            (
                AppIcon::Link,
                "插入或编辑链接",
                keys.edit_link.as_str(),
                AppCommand::EditLink,
            ),
            (
                AppIcon::Quote,
                "引用",
                "",
                AppCommand::Format(MarkdownCommand::Quote),
            ),
            (
                AppIcon::Code,
                "行内代码",
                "",
                AppCommand::Format(MarkdownCommand::InlineCode),
            ),
        ] {
            if ui.available_width() < 34.0 {
                break;
            }
            if app_icon_button(
                ui,
                icon,
                false,
                format!("{label}  {}", shortcuts::display_shortcut(ui, shortcut)).trim_end(),
                palette,
            )
            .command_clicked()
            {
                command = Some(action);
            }
        }
        if let Some(command) = command {
            self.execute(command);
        }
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

    fn open_documents_header(&mut self, ui: &mut Ui, palette: AppPalette) {
        let dirty = self
            .session
            .documents()
            .iter()
            .filter(|doc| doc.dirty)
            .count();
        if dirty < 2 {
            library_section(ui, "正在编辑", palette);
            return;
        }
        if library_section_action(
            ui,
            "正在编辑",
            &format!("全部保存 · {dirty}"),
            &format!("保存全部 {dirty} 篇已修改的文稿"),
            palette,
        ) {
            self.execute_button_command(AppCommand::SaveAll);
        }
    }

    fn theme_button(&mut self, ui: &mut Ui, palette: AppPalette) {
        let (icon, label) = if self.state.dark {
            (AppIcon::Sun, "切换浅色主题")
        } else {
            (AppIcon::Moon, "切换深色主题")
        };
        if app_icon_button(ui, icon, false, label, palette).command_clicked() {
            self.state.dark = !self.state.dark;
            apply_theme(ui.ctx(), self.state.dark);
            if self.compact_navigation {
                ui.close();
            }
            self.restore_text_focus();
        }
    }

    pub(super) fn sidebar(&mut self, root: &mut Ui) {
        let reveal_key = root.id().with("visible-document");
        if !self.compact_navigation && !self.state.show_sidebar {
            root.data_mut(|data| data.remove::<(Option<u64>, usize, u32)>(reveal_key));
            return;
        }
        let palette = library_palette(self.state.dark);
        let mut open_path = None;
        let mut workspace_action = None;
        let panel = if self.compact_navigation {
            Panel::left("floating-shelf")
                .exact_size(root.available_width())
                .resizable(false)
        } else {
            let editor_width = if self.state.view_mode == ViewMode::Split {
                SPLIT_WIDTH
            } else {
                380.0
            };
            let outline_width = if self.state.show_outline {
                OUTLINE_MIN
            } else {
                0.0
            };
            let reserved = (editor_width + outline_width).max(find::BAR_MIN);
            let maximum_width = (root.available_width() - reserved).clamp(SHELF_MIN, 320.0);
            let id = egui::Id::new("documents");
            let default = if root.available_width() < 960.0 {
                208.0
            } else {
                248.0
            };
            Panel::left(id)
                .default_size(panel_width(root, id, default, maximum_width))
                .size_range(SHELF_MIN..=maximum_width)
                .resizable(maximum_width > SHELF_MIN)
        };
        panel
            .show_separator_line(false)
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
                if !self.compact_navigation {
                    ui.horizontal(|ui| {
                        ui.set_height(42.0);
                        let (mark, _) =
                            ui.allocate_exact_size(Vec2::splat(30.0), egui::Sense::hover());
                        paint_app_icon(ui.painter(), mark, AppIcon::Brand, palette.accent);
                        ui.label(
                            RichText::new("Rupora")
                                .font(egui::FontId::new(23.0, display_family(ui)))
                                .color(palette.text),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            self.theme_button(ui, palette);
                        });
                    });
                    ui.add_space(12.0);
                }
                ui.horizontal(|ui| {
                    let width =
                        ui.available_width() - if self.compact_navigation { 80.0 } else { 40.0 };
                    if app_action_button(ui, AppIcon::New, "新建文稿", true, palette, width)
                        .on_hover_text(shortcuts::display_shortcut(
                            ui,
                            &self.state.key_bindings.new_document,
                        ))
                        .command_clicked()
                    {
                        self.execute(AppCommand::New);
                    }
                    if app_icon_button(
                        ui,
                        AppIcon::Folder,
                        false,
                        &format!(
                            "打开文件  {}",
                            shortcuts::display_shortcut(ui, &self.state.key_bindings.open_file)
                        ),
                        palette,
                    )
                    .command_clicked()
                    {
                        self.execute(AppCommand::Open);
                    }
                    if self.compact_navigation {
                        self.theme_button(ui, palette);
                    }
                });
                let (caption, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 18.0),
                    egui::Sense::hover(),
                );
                let labels = document_names(ui, self.session.documents(), &self.state.recent_files);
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
                            self.open_documents_header(ui, palette);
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
                                            &labels.open[index],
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
                        workspace_action = self.workspace_section(ui, palette);
                        if !labels.recent.is_empty() {
                            ui.add_space(22.0);
                            library_section(ui, "最近打开", palette);
                            for (path, name) in &labels.recent {
                                let recent_file = ui
                                    .push_id(path, |ui| recent_file_button(ui, name, palette))
                                    .inner;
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
                if active_clipped && let Some(index) = self.session.active_index() {
                    let doc = &self.session[index];
                    let state = if doc.dirty {
                        "未保存"
                    } else {
                        "正在编辑"
                    };
                    let name = &labels.open[index];
                    let (text, prefix) = if let Some(folder) = &name.folder {
                        (format!("{folder} · {}", name.title), name.folder_prefix)
                    } else {
                        (name.title.clone(), name.title_prefix)
                    };
                    let lead = format!("{state} · ");
                    let width = ui
                        .painter()
                        .layout_no_wrap(
                            lead.clone(),
                            egui::FontId::proportional(12.),
                            palette.accent,
                        )
                        .size()
                        .x;
                    let line = document_line(
                        ui,
                        &text,
                        prefix,
                        caption.width() - width,
                        12.,
                        palette.accent,
                    );
                    let shown = RichText::new(format!("{lead}{}", line.job.text))
                        .size(12.)
                        .color(palette.accent);
                    let response = ui.place(
                        caption,
                        egui::Label::new(shown)
                            .truncate()
                            .show_tooltip_when_elided(doc.path.is_none())
                            .halign(Align::Min),
                    );
                    ui.ctx().accesskit_node_builder(response.id, |node| {
                        node.set_value(format!("{lead}{text}"))
                    });
                    if let Some(path) = &doc.path {
                        response.on_hover_text(path.display().to_string());
                    }
                }
                if let Some(index) = activate {
                    if self.compact_navigation {
                        ui.close();
                        if self.session.active_index() == Some(index) {
                            self.restore_text_focus();
                        }
                    }
                    self.visit_document(index);
                }
                if let Some(index) = close {
                    self.close_document(index);
                }
            });
        if let Some(action) = workspace_action {
            self.handle_workspace_action(action);
        }
        if let Some(path) = open_path {
            self.open_paths([path]);
        }
    }

    fn document_menu(&mut self, ui: &mut Ui, palette: AppPalette) {
        let response = app_icon_button(ui, AppIcon::ChevronDown, false, "所有文稿", palette);
        ui.ctx()
            .accesskit_node_builder(response.id, |node| node.set_label("所有文稿"));
        let mut activate = None;
        self.toolbar_popup(&response).width(248.0).show(|ui| {
            Self::compact_menu_contents(ui, "document-menu-scroll", |ui| {
                let labels = document_names(ui, self.session.documents(), &self.state.recent_files);
                for (index, document) in self.session.documents().iter().enumerate() {
                    let selected = self.session.active_id() == Some(document.id());
                    let name = &labels.open[index];
                    let path = document.path.as_deref();
                    let mut label = name.title.clone();
                    let parent = path.and_then(Path::parent).and_then(Path::file_name);
                    if let Some(folder) = &name.folder {
                        label.push_str("    ");
                        label.push_str(folder);
                    } else if let Some(parent) = parent {
                        label.push_str("    ");
                        label.push_str(&parent.to_string_lossy());
                    }
                    let height = if name.folder.is_some() { 36. } else { 28. };
                    let button = ui.add_sized(
                        [ui.available_width(), height],
                        Button::selectable(selected, ""),
                    );
                    let mut rect = button.rect.shrink2(Vec2::new(4., 0.));
                    if document.dirty {
                        ui.painter().circle_filled(
                            egui::pos2(rect.left() + 6., rect.center().y),
                            3.,
                            palette.accent,
                        );
                        rect.min.x += 12.;
                    }
                    let title = if name.folder.is_some() {
                        &name.title
                    } else {
                        &label
                    };
                    paint_document_label(ui, rect, title, name, selected, palette);
                    ui.ctx().accesskit_node_builder(button.id, |node| {
                        if document.dirty {
                            label.push_str("，未保存");
                        }
                        node.set_label(label);
                    });
                    let item = self.menu_keys.row(button);
                    // Selection identifies the open document. A separate
                    // outline shows where Enter will go during navigation.
                    if item.has_focus() {
                        ui.painter().rect_stroke(
                            item.rect.shrink(1.0),
                            4.0,
                            egui::Stroke::new(1.5, palette.accent),
                            egui::StrokeKind::Inside,
                        );
                    }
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
            self.visit_document(index);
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
                                // A document first opened in reading mode can have no caret yet.
                                self.refocus_editor();
                            }
                        }
                        ui.add_space(16.0);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(error) = &self.recovery_error {
                            // Keep the warning visible across ordinary status
                            // updates, even if there is no room for statistics.
                            let pending = self.recovery_store.writing() || self.saves.busy();
                            let protected = self.recovery_store.protected();
                            let (label, hint) = if protected {
                                (
                                    "未能恢复 · 原备份已保护 · 请手动保存",
                                    "自动备份已暂停。请手动保存本次修改后再重启。",
                                )
                            } else if self.saves.busy() {
                                ("草稿备份待重试", "当前保存结束后，会用最新的文稿重试备份。")
                            } else if pending {
                                ("正在重试草稿备份…", "正在重试。请手动保存重要修改。")
                            } else {
                                (
                                    "草稿备份异常 · 重试",
                                    "请手动保存文稿。点击重试更新恢复记录。",
                                )
                            };
                            let detail = format!("{error}\n{hint}");
                            let message = RichText::new(label)
                                .size(12.0)
                                .color(ui.visuals().warn_fg_color);
                            let response = if pending || protected {
                                ui.add(egui::Label::new(message).selectable(false).truncate())
                            } else {
                                ui.add(Button::new(message).truncate())
                            }
                            .on_hover_text(&detail);
                            ui.ctx().accesskit_node_builder(response.id, |node| {
                                node.set_label(label);
                                node.set_description(detail);
                            });
                            if !pending && !protected && response.command_clicked() {
                                self.schedule_recovery_snapshot();
                            }
                            ui.add_space(12.0);
                        }
                        if self.save_status(ui, palette)
                            || self.exporting.show(
                                ui,
                                palette,
                                &mut self.status,
                                &mut self.waiting_to_exit,
                            )
                            || self.opening_status(ui, palette)
                        {
                            return;
                        }
                        let before = ui.available_width();
                        if self.recovery_error.is_none()
                            && before >= 84.
                            && let Some((next, count)) =
                                self.external_changes.next_conflict(&self.session)
                        {
                            let doc = &self.session[next];
                            let label = format!("待核对 {count}");
                            let detail = format!(
                                "转到下一篇有外部修改的文稿\n{}",
                                doc.path
                                    .as_ref()
                                    .map(|p| p.display().to_string())
                                    .unwrap_or_else(|| doc.title())
                            );
                            let response = ui
                                .push_id(("next-file-change", doc.id()), |ui| {
                                    ui.add(
                                        Button::new(
                                            RichText::new(&label)
                                                .size(13.)
                                                .strong()
                                                .color(palette.accent),
                                        )
                                        .fill(palette.accent_soft)
                                        .truncate(),
                                    )
                                })
                                .inner
                                .on_hover_text(&detail);
                            ui.ctx().accesskit_node_builder(response.id, |node| {
                                node.set_label(label);
                                node.set_description(detail);
                            });
                            if response.command_clicked() && !self.dialog_open() {
                                if self.editor_surface.composing() {
                                    self.status = "请先完成输入法选字，再切换文稿".into();
                                } else {
                                    self.visit_document(next);
                                }
                            }
                            ui.add_space(8.);
                        }
                        let width = width - (before - ui.available_width());
                        let mut reopen = false;
                        if self.recovery_error.is_none()
                            && let Some(doc) = self.session.active()
                        {
                            if width >= 390.0 {
                                let counts = doc.display_counts();
                                let (compact, full) = if let Some(a) = counts {
                                    let compact = format!("{} 字符", a.characters);
                                    let full = format!("{compact}    {} 行", a.lines);
                                    (compact, full)
                                } else {
                                    ("统计中…".into(), "正在统计…".into())
                                };
                                let info = format!(
                                    "{full}    {}    {}",
                                    doc.encoding.label(),
                                    doc.line_ending.label()
                                );
                                let mut detail = if let Some(a) = counts {
                                    format!(
                                        "{} 词    {info}\n字符数不含空白，词数按空白分隔。",
                                        a.words
                                    )
                                } else {
                                    format!("{info}\n停止输入后会更新字符、词和行数。")
                                };
                                if doc.dirty {
                                    let hint = if self
                                        .recovery_store
                                        .last_write_included(doc.snapshot_token())
                                    {
                                        "上次草稿备份已包含当前版本。文稿尚未保存。"
                                    } else if self.recovery_store.writing() {
                                        "正在备份草稿。新修改会在下一轮备份。文稿尚未保存。"
                                    } else {
                                        "最新修改正在等待草稿备份。文稿尚未保存。"
                                    };
                                    detail.push('\n');
                                    detail.push_str(hint);
                                }
                                let full = if doc.path.is_some() {
                                    let name = codecs::display_name(&doc.encoding);
                                    if width >= 670. {
                                        ui.label(caption(doc.line_ending.label()));
                                        ui.add_space(6.);
                                    }
                                    let mode = if doc.encoding_override().is_some() {
                                        "手动指定"
                                    } else {
                                        "自动识别"
                                    };
                                    let hint = format!("按编码重新打开 · {mode}为 {name}");
                                    let encoding = ui
                                        .add(Button::new(caption(name)).frame(false))
                                        .on_hover_text(&hint);
                                    ui.ctx().accesskit_node_builder(encoding.id, |node| {
                                        node.set_label("按编码重新打开");
                                        node.set_description(hint);
                                    });
                                    reopen = encoding.command_clicked();
                                    ui.add_space(6.);
                                    full
                                } else {
                                    info
                                };
                                let stats = ui
                                    .add(
                                        egui::Label::new(caption(if width >= 670.0 {
                                            &full
                                        } else {
                                            &compact
                                        }))
                                        .truncate(),
                                    )
                                    .on_hover_text(&detail);
                                ui.ctx().accesskit_node_builder(stats.id, |node| {
                                    node.set_description(detail);
                                });
                                ui.add_space(16.0);
                            }
                            if matches!(self.state.view_mode, ViewMode::Edit | ViewMode::Split)
                                && ui.available_width() >= 144.
                            {
                                let position = self.editor_surface.source_location(doc);
                                let label =
                                    format!("行 {}  ·  列 {}", position.line, position.column);
                                let jump = ui
                                    .add(Button::new(caption(&label)).frame(false).truncate())
                                    .on_hover_text(format!(
                                        "转到行  {}",
                                        shortcuts::display_shortcut(
                                            ui,
                                            &self.state.key_bindings.go_to_line
                                        )
                                    ));
                                ui.ctx().accesskit_node_builder(jump.id, |node| {
                                    node.set_label("转到行");
                                    node.set_description(format!(
                                        "当前第 {} 行，第 {} 列",
                                        position.line, position.column
                                    ));
                                });
                                ui.add_space(12.);
                                if jump.command_clicked() {
                                    self.execute(AppCommand::GoToLine);
                                }
                            }
                        }
                        if reopen {
                            self.execute(AppCommand::ReopenEncoding);
                        }
                        self.footer_message(ui, palette.secondary);
                    });
                });
            });
    }
}
