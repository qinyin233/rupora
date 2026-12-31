//! Workspace browsing lives alongside the document shelf. Only successful
//! scans replace the active root, which also bounds local preview links.
use super::*;
use crate::workspace::{FileIndex, WorkspaceLoader};

mod tree;

#[derive(Default)]
pub(super) struct Library {
    pub(super) loader: WorkspaceLoader,
    pub(super) files: std::sync::Arc<FileIndex>,
    failure: Option<(PathBuf, String)>,
    pending_status: Option<String>,
    tree: tree::WorkspaceTree,
}

pub(super) enum WorkspaceAction {
    Search,
    Pick,
    Load(PathBuf),
    File(PathBuf),
    Cancel,
    Close,
}

impl RuporaApp {
    pub(super) fn open_workspace(&mut self, root: PathBuf) {
        self.state.show_sidebar = true;
        self.request_workspace(root);
    }

    pub(super) fn workspace_refresh_failed(&self) -> bool {
        self.library
            .failure
            .as_ref()
            .is_some_and(|(root, _)| self.workspace.as_ref().is_some_and(|ws| *root == ws.root))
    }

    pub(super) fn request_workspace(&mut self, root: PathBuf) {
        self.library.failure = None;
        self.status = format!("正在读取工作区：{}", root.display());
        self.library.pending_status = Some(self.status.clone());
        self.library.loader.request(root);
        self.poll_workspace();
    }

    pub(super) fn poll_workspace(&mut self) {
        let Some((root, result)) = self.library.loader.poll() else {
            return;
        };
        // Restoring a workspace or finishing a slow scan must not hide a
        // newer save, conflict or recovery message.
        let announce = self.library.pending_status.take().as_ref() == Some(&self.status);
        match result {
            Ok((workspace, files)) => {
                let refreshing = self.workspace.as_ref().is_some_and(|old| old.root == root);
                if announce {
                    let action = if refreshing {
                        "已刷新工作区"
                    } else {
                        "已打开工作区"
                    };
                    self.status = format!("{action}：{}", root.display());
                }
                self.library.tree.refresh(&workspace, refreshing);
                self.library.files = files.into();
                if let Some(picker) = self.quick_open.as_mut() {
                    picker.invalidated = true;
                }
                self.state.workspace_root = Some(root);
                self.workspace = Some(workspace);
            }
            Err(error) => {
                if announce {
                    self.status = format!("无法读取工作区：{error}");
                }
                self.library.failure = Some((root, error));
            }
        }
    }

    pub(super) fn handle_workspace_action(&mut self, action: WorkspaceAction) {
        match action {
            WorkspaceAction::Pick => self.execute(AppCommand::OpenFolder),
            WorkspaceAction::Search => self.execute(AppCommand::WorkspaceSearch),
            WorkspaceAction::Load(root) => self.open_workspace(root),
            WorkspaceAction::File(path) => self.open_paths([path]),
            WorkspaceAction::Cancel | WorkspaceAction::Close => {
                self.library.loader.cancel();
                self.library.failure = None;
                self.library.pending_status = None;
                if matches!(action, WorkspaceAction::Close) {
                    self.workspace = None;
                    self.library.tree = tree::WorkspaceTree::default();
                    self.library.files = Default::default();
                    if let Some(picker) = self.quick_open.as_mut() {
                        picker.invalidated = true;
                    }
                    self.status = "已关闭工作区".to_owned();
                } else {
                    self.status = "已取消读取工作区".to_owned();
                }
                self.state.workspace_root = self.workspace.as_ref().map(|w| w.root.clone());
            }
        }
    }

    pub(super) fn workspace_section(
        &mut self,
        ui: &mut Ui,
        palette: AppPalette,
    ) -> Option<WorkspaceAction> {
        let shortcut = shortcuts::display_shortcut(ui, &self.state.key_bindings.quick_open);
        if library_section_action(
            ui,
            "工作区",
            "快速打开",
            &format!("搜索文稿和文件  {shortcut}"),
            palette,
        ) {
            self.execute(AppCommand::QuickOpen);
        }
        let mut action = None;
        let pending = self.library.loader.target();
        if let Some(root) = pending {
            ui.push_id("workspace-loading", |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0).color(palette.secondary));
                    title(
                        ui,
                        &format!("读取中 · {}", folder_name(root)),
                        &root.display().to_string(),
                        1,
                    );
                    if control(ui, AppIcon::Close, "取消读取工作区", palette) {
                        action = Some(WorkspaceAction::Cancel);
                    }
                });
            });
        } else if let Some((path, error)) = &self.library.failure {
            ui.push_id("workspace-error", |ui| {
                ui.horizontal(|ui| {
                    title(ui, &format!("读取失败 · {}", folder_name(path)), error, 2);
                    if control(ui, AppIcon::Refresh, "重试读取工作区", palette) {
                        action = Some(WorkspaceAction::Load(path.clone()));
                    }
                    if control(ui, AppIcon::Close, "关闭错误提示", palette) {
                        action = Some(WorkspaceAction::Cancel);
                    }
                });
            });
        }

        let Some(workspace) = &self.workspace else {
            if pending.is_none()
                && app_action_button(
                    ui,
                    AppIcon::Folder,
                    "打开文件夹",
                    false,
                    palette,
                    ui.available_width(),
                )
                .on_hover_text(shortcuts::display_shortcut(
                    ui,
                    &self.state.key_bindings.open_folder,
                ))
                .reveal_on_focus()
                .command_clicked()
            {
                action = Some(WorkspaceAction::Pick);
            }
            return action;
        };

        ui.push_id(&workspace.root, |ui| {
            ui.horizontal(|ui| {
                title(
                    ui,
                    &folder_name(&workspace.root),
                    &workspace.root.display().to_string(),
                    if pending.is_none() { 3 } else { 2 },
                );
                if control(ui, AppIcon::WorkspaceSearch, "搜索工作区", palette) {
                    action = Some(WorkspaceAction::Search);
                }
                if pending.is_none() && control(ui, AppIcon::Refresh, "刷新工作区", palette) {
                    action = Some(WorkspaceAction::Load(workspace.root.clone()));
                }
                if control(ui, AppIcon::Close, "关闭工作区", palette) {
                    action = Some(WorkspaceAction::Close);
                }
            });
            if workspace.truncated {
                note(ui, "已到扫描上限，仅显示部分文件", palette);
            }
            if workspace.skipped_directories > 0 {
                note(
                    ui,
                    &format!("已跳过 {} 个不可读目录", workspace.skipped_directories),
                    palette,
                );
            }
            if workspace.entries.is_empty() {
                note(ui, "未找到 Markdown 或文本文件", palette);
            }
            let active_path = self
                .session
                .active()
                .and_then(|doc| doc.path.as_deref())
                .map(|path| self.library.files.workspace_path(path));
            if let Some(path) =
                self.library
                    .tree
                    .show(ui, workspace, active_path.as_deref(), palette)
            {
                action = Some(WorkspaceAction::File(path));
            }
        });
        action
    }
}

fn folder_name(path: &Path) -> std::borrow::Cow<'_, str> {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
}

fn title(ui: &mut Ui, label: &str, detail: &str, controls: u8) {
    let width = ui.available_width() - f32::from(controls) * (24.0 + ui.spacing().item_spacing.x);
    let response = ui
        .allocate_ui_with_layout(
            Vec2::new(width.max(24.0), 28.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_width(width.max(24.0));
                let title = RichText::new(label)
                    .size(13.0)
                    .strong()
                    .color(ui.visuals().text_color());
                ui.add_space(3.0);
                ui.add(egui::Label::new(title).truncate())
            },
        )
        .inner;
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_description(detail.to_owned()));
    response.on_hover_text(detail);
}

fn control(ui: &mut Ui, icon: AppIcon, label: &str, palette: AppPalette) -> bool {
    let response = ui.add(AppIconButton {
        icon,
        selected: false,
        palette,
        size: 24.0,
    });
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(label));
    response
        .on_hover_text(label)
        .reveal_on_focus()
        .command_clicked()
}

fn note(ui: &mut Ui, label: &str, palette: AppPalette) {
    ui.add(egui::Label::new(RichText::new(label).size(12.0).color(palette.secondary)).wrap());
}
