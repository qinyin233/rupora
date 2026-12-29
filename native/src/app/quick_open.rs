//! A keyboard-first file picker. Tab targets use document identity, including
//! untitled drafts. Other targets open through the normal document session.
use super::*;
use crate::{document::SnapshotToken, workspace::FileQuery};

const LIMIT: usize = 50;

pub(super) fn query_id() -> egui::Id {
    egui::Id::new("quick-open-query")
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
enum Target {
    Document(u64),
    File(PathBuf),
}

// Computed once per result set. The original text remains available for
// accessibility, links and tooltips regardless of the width of a row.
pub(super) struct TargetLabel {
    pub title: String,
    pub subtitle: String,
    title_prefix: usize,
    subtitle_prefix: usize,
}

impl TargetLabel {
    pub fn new(title: String, subtitle: String) -> Self {
        Self {
            title,
            subtitle,
            title_prefix: 0,
            subtitle_prefix: 0,
        }
    }

    pub fn prepare<'a>(labels: impl Iterator<Item = &'a mut Self>, query: &FileQuery) {
        let mut labels: Vec<_> = labels.collect();
        // With no neighbour to distinguish, keep the actual search hit in view.
        if let [label] = labels.as_mut_slice() {
            label.title_prefix = query.matching_grapheme(&label.title).unwrap_or(0);
            if let Some(hit) = query.matching_grapheme(&label.subtitle) {
                label.subtitle_prefix = hit;
            }
            return;
        }
        mark_label_prefixes(
            labels
                .iter_mut()
                .map(|label| (label.title.as_str(), &mut label.title_prefix)),
        );
        mark_label_prefixes(
            labels
                .into_iter()
                .map(|label| (label.subtitle.as_str(), &mut label.subtitle_prefix)),
        );
    }
}

struct Item {
    target: Target,
    label: TargetLabel,
    detail: String,
    badge: &'static str,
}

impl Item {
    fn from_path(path: &Path, root: Option<&Path>, badge: &'static str) -> Self {
        let title = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let parent = path.parent().unwrap_or_else(|| Path::new(""));
        let folder = match root.and_then(|base| parent.strip_prefix(base).ok()) {
            Some(relative) if relative.as_os_str().is_empty() => parent
                .file_name()
                .unwrap_or(parent.as_os_str())
                .to_string_lossy()
                .into_owned(),
            Some(relative) => relative.display().to_string(),
            None => parent.display().to_string(),
        };
        // If a filename alone matched, show its enclosing folder instead of
        // just the beginning of an absolute path. A hit or sibling takes priority.
        let mut label = TargetLabel::new(title, folder);
        if let Some(at) = label.subtitle.rfind(std::path::is_separator) {
            label.subtitle_prefix = at + 1;
        }
        Self {
            target: Target::File(path.to_owned()),
            label,
            detail: path.display().to_string(),
            badge,
        }
    }
}

#[derive(Default)]
pub(super) struct QuickOpen {
    items: Vec<Item>,
    total: usize,
    documents: Vec<(SnapshotToken, bool)>,
    recent: Vec<PathBuf>,
    active: Option<u64>,
    pub(super) invalidated: bool,
}

impl QuickOpen {
    fn stale(&self, app: &RuporaApp) -> bool {
        self.invalidated
            || self.active != app.session.active_id()
            || self.recent != app.state.recent_files
            || !self.documents.iter().copied().eq(app
                .session
                .documents()
                .iter()
                .map(|doc| (doc.snapshot_token(), doc.dirty)))
    }

    fn search(&mut self, app: &RuporaApp) {
        let query = FileQuery::new(&app.command_query);
        let root = app.workspace.as_ref().map(|ws| ws.root.as_path());
        let rank_path = |path: &Path| {
            let key = root.and_then(|r| path.strip_prefix(r).ok()).unwrap_or(path);
            query.rank(&key.to_string_lossy())
        };
        let mut known = HashSet::new();
        let mut candidates = Vec::new();
        self.invalidated = false;
        self.active = app.session.active_id();
        self.documents.clear();
        self.recent.clone_from(&app.state.recent_files);
        for doc in app.session.documents() {
            self.documents.push((doc.snapshot_token(), doc.dirty));
            let active = Some(doc.id()) == self.active;
            let badge = match (active, doc.dirty) {
                (true, true) => "当前 · 未保存",
                (true, false) => "当前",
                (false, true) => "未保存",
                (false, false) => "已打开",
            };
            let (score, mut item) = if let Some(path) = doc.path.as_deref() {
                let path = app.library.files.workspace_path(path);
                let score = rank_path(&path);
                let item = Item::from_path(&path, root, badge);
                known.insert(path);
                (score, item)
            } else {
                let title = doc.title();
                (
                    query.rank(&title),
                    Item {
                        detail: title.clone(),
                        label: TargetLabel::new(title, "尚未保存到磁盘".into()),
                        target: Target::Document(doc.id()),
                        badge,
                    },
                )
            };
            item.target = Target::Document(doc.id());
            if let Some(score) = score {
                candidates.push(((score, u8::from(active)), item));
            }
        }
        for path in &app.state.recent_files {
            let path = app.library.files.workspace_path(path);
            if is_markdown_path(&path)
                && let Some(score) = rank_path(&path)
                && known.insert(path.clone())
            {
                candidates.push(((score, 2), Item::from_path(&path, root, "最近打开")));
            }
        }
        let (count, files) = app.library.files.search(&query, &known, LIMIT);
        self.total = candidates.len() + count;
        for (score, path) in files {
            candidates.push(((score, 3), Item::from_path(path, root, "工作区")));
        }
        candidates.sort_by_key(|(key, _)| *key);
        self.items = candidates
            .into_iter()
            .take(LIMIT)
            .map(|(_, item)| item)
            .collect();
        TargetLabel::prepare(self.items.iter_mut().map(|item| &mut item.label), &query);
    }
}

impl RuporaApp {
    pub(super) fn open_quick_open(&mut self) {
        self.workspace_search.close();
        self.line_jump = None;
        if self.quick_open.is_none() {
            self.command_query.clear();
            self.command_selected = None;
            self.quick_open = Some(QuickOpen::default());
        }
        self.command_palette_open = true;
        self.command_focus_requested = true;
    }

    pub(super) fn quick_open_window(&mut self, root: &mut Ui) {
        let mut picker = self.quick_open.take().expect("quick open is active");
        let mut open = true;
        let mut choose = None;
        let max_height = (root.ctx().content_rect().height() - 228.0).clamp(94.0, 404.0);
        let palette = app_palette(self.state.dark);
        egui::Window::new("快速打开")
            .id(egui::Id::new("quick-open"))
            .anchor(egui::Align2::CENTER_TOP, [0., 40.])
            .default_width((root.ctx().content_rect().width() - 80.0).clamp(240., 510.))
            .collapsible(false)
            .resizable(false)
            .fade_in(false)
            .open(&mut open)
            .show(root.ctx(), |ui| {
                let id = query_id();
                let opening = std::mem::take(&mut self.command_focus_requested);
                if opening {
                    self.editor_surface.cancel_focus_request();
                    ui.memory_mut(|memory| memory.request_focus(id));
                }
                let navigation = palette::Navigation::take(ui, id);
                let response = fields::edit(ui, id, &mut self.command_query, |ui, value| {
                    ui.add_sized(
                        [ui.available_width(), 32.0],
                        TextEdit::singleline(value)
                            .id(id)
                            .char_limit(1024)
                            .return_key(None)
                            .hint_text("输入文件名或目录，空格分隔关键词"),
                    )
                });
                crate::editor_buffer::set_accessible_label(ui.ctx(), id, "搜索文稿和文件");
                if opening {
                    // An egui window can start with an invisible sizing pass.
                    // Its TextEdit drops any focus acquired before layout.
                    response.request_focus();
                }
                let mut reveal = opening || response.changed();
                if reveal || picker.stale(self) {
                    let previous = self
                        .command_selected
                        .and_then(|i| picker.items.get(i))
                        .map(|item| item.target.clone());
                    picker.search(self);
                    self.command_selected = match previous {
                        Some(target) if !reveal => {
                            picker.items.iter().position(|item| item.target == target)
                        }
                        _ => (!picker.items.is_empty()).then_some(0),
                    };
                    reveal = true;
                }
                let count = picker.items.len();
                if response.has_focus() {
                    choose = navigation.choose(count, &mut self.command_selected, &mut reveal);
                }
                ui.separator();
                if count == 0 {
                    ui.weak(if self.library.loader.target().is_some() {
                        "正在读取工作区…"
                    } else if self.workspace.is_none() {
                        "没有匹配项。打开文件夹后可搜索整个工作区。"
                    } else {
                        "没有匹配项，试试更短的文件名或目录名。"
                    });
                    return;
                }
                dialog_scroll(ui, max_height)
                    .id_salt("file-results")
                    .animated(false)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.ctx().accesskit_node_builder(ui.id(), |node| {
                            node.set_role(egui::accesskit::Role::ListBox);
                            node.set_label("匹配文件");
                        });
                        for (i, item) in picker.items.iter().enumerate() {
                            let active = self.command_selected == Some(i);
                            let row = item_row(ui, item, active, palette).reveal_on_focus();
                            if active {
                                ui.ctx().accesskit_node_builder(id, |node| {
                                    node.set_active_descendant(row.id.accesskit_id())
                                });
                                if reveal {
                                    row.scroll_to_me(None);
                                }
                            }
                            if row.command_clicked() {
                                choose = Some(i);
                            }
                        }
                    });
                ui.separator();
                let counts = if picker.total > count {
                    format!("前 {count} 项，共 {} 项", picker.total)
                } else {
                    format!("{count} 项")
                };
                ui.weak(format!(
                    "↑ ↓ 选择    Enter 打开    Esc 关闭    ·    {counts}"
                ));
            });
        if !open || choose.is_some() {
            self.close_command_palette();
            if let Some(item) = choose.and_then(|i| picker.items.get(i)) {
                self.editor_surface.cancel_focus_request();
                match &item.target {
                    Target::Document(id) => {
                        if let Some(index) = self.session.index_of(*id) {
                            self.visit_document(index);
                        }
                    }
                    Target::File(path) => {
                        self.open_paths([path.clone()]);
                        self.refocus_editor();
                    }
                }
            }
        } else {
            self.quick_open = Some(picker);
        }
    }
}

fn item_row(ui: &mut Ui, item: &Item, active: bool, palette: AppPalette) -> egui::Response {
    let id = ui.make_persistent_id(("quick-file", &item.target));
    target_row(
        ui,
        id,
        TargetRow {
            label: &item.label,
            detail: &item.detail,
            badge: item.badge,
            icon: AppIcon::File,
        },
        active,
        palette,
    )
}

pub(super) const ROW_HEIGHT: f32 = 46.;

pub(super) struct TargetRow<'a> {
    pub label: &'a TargetLabel,
    pub detail: &'a str,
    pub badge: &'a str,
    pub icon: AppIcon,
}

/// Keyboard selection, pointer hit area and spoken description stay together.
pub(super) fn target_row(
    ui: &mut Ui,
    id: egui::Id,
    item: TargetRow<'_>,
    active: bool,
    palette: AppPalette,
) -> egui::Response {
    let (_, rect) = ui.allocate_space(Vec2::new(ui.available_width(), ROW_HEIGHT));
    let response = ui.interact(rect, id, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if active || response.hovered() {
            painter.rect_filled(
                rect,
                5.,
                if active {
                    palette.accent_soft
                } else {
                    palette.hover
                },
            );
        }
        if response.has_focus() {
            painter.rect_stroke(
                rect,
                5.,
                egui::Stroke::new(1.5, palette.accent),
                egui::StrokeKind::Inside,
            );
        }
        let color = if active { palette.accent } else { palette.text };
        paint_app_icon(
            painter,
            egui::Rect::from_center_size(
                egui::pos2(rect.left() + 18., rect.center().y),
                Vec2::splat(19.),
            ),
            item.icon,
            color,
        );
        let badge = painter.text(
            egui::pos2(rect.right() - 10., rect.center().y),
            egui::Align2::RIGHT_CENTER,
            item.badge,
            egui::FontId::proportional(12.),
            palette.secondary,
        );
        let x = rect.left() + 36.;
        let name = item.label;
        let width = badge.left() - x - 10.;
        for (label, prefix, y, size, ink) in [
            (&name.title, name.title_prefix, 13., 14., color),
            (
                &name.subtitle,
                name.subtitle_prefix,
                32.,
                12.,
                palette.secondary,
            ),
        ] {
            let text = document_line(ui, label, prefix, width, size, ink);
            painter.galley(
                egui::pos2(x, rect.top() + y - text.size().y * 0.5),
                text,
                ink,
            );
        }
    }
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_role(egui::accesskit::Role::ListBoxOption);
        node.set_label(item.label.title.as_str());
        node.set_description(format!("{} · {}", item.badge, item.detail));
        node.set_selected(active);
    });
    response.on_hover_text(item.detail)
}
