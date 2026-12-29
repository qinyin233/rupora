//! Resolve an address from current headings or the workspace's existing
//! filename index. Filtering and selecting rows never read the filesystem.
use super::*;
use crate::app::quick_open::TargetLabel;
use crate::workspace::{FileIndex, FileQuery};
use std::sync::Arc;

const LIMIT: usize = 50;

pub(super) fn query_id() -> egui::Id {
    modal_id().with("target-query")
}

pub(super) enum Targets {
    Headings(Vec<markdown::HeadingAnchor>),
    Files {
        files: Arc<FileIndex>,
        root: PathBuf,
        current: Option<PathBuf>,
    },
}

struct Choice {
    label: TargetLabel,
    badge: String,
    url: String,
}

pub(super) struct Picker {
    source: Targets,
    query: String,
    items: Vec<Choice>,
    count: usize,
    selected: Option<usize>,
    opening: bool,
}

fn fragment(id: &str) -> String {
    // Percent decoding happens once at navigation time. Do not decode an
    // existing %xx inside an explicit id as if it were already a URL.
    let id = id
        .replace('%', "%25")
        .replace('#', "%23")
        .replace('<', "%3C")
        .replace('>', "%3E");
    format!("#{id}")
}

impl Picker {
    pub(super) fn new(source: Targets) -> Self {
        Self {
            source,
            query: String::new(),
            items: Vec::new(),
            count: 0,
            selected: None,
            opening: true,
        }
    }

    fn search(&mut self) {
        self.items.clear();
        let text = match &self.source {
            Targets::Headings(_) => self.query.trim().trim_start_matches('#'),
            Targets::Files { .. } => self.query.as_str(),
        };
        let query = FileQuery::new(text);
        match &self.source {
            Targets::Headings(headings) => {
                let mut results = Vec::new();
                if text.is_empty() {
                    self.count = headings.len();
                    results.extend((0..self.count.min(LIMIT)).map(|i| (0, i)));
                } else {
                    for (i, anchor) in headings.iter().enumerate() {
                        if let Some(rank) = query
                            .rank(&anchor.heading.text)
                            .or_else(|| query.rank(&anchor.id))
                        {
                            results.push((rank, i));
                        }
                    }
                    self.count = results.len();
                    if results.len() > LIMIT {
                        results.select_nth_unstable(LIMIT);
                        results.truncate(LIMIT);
                    }
                    results.sort_unstable();
                }
                for (_, i) in results {
                    let anchor = &headings[i];
                    let h = &anchor.heading;
                    self.items.push(Choice {
                        label: TargetLabel::new(
                            if h.text.is_empty() {
                                anchor.id.clone()
                            } else {
                                h.text.clone()
                            },
                            format!("第 {} 行 · #{}", h.line, anchor.id),
                        ),
                        badge: format!("H{}", h.level),
                        url: fragment(&anchor.id),
                    });
                }
            }
            Targets::Files {
                files,
                root,
                current,
            } => {
                let exclude = current
                    .iter()
                    .map(|p| std::borrow::Cow::Borrowed(p.as_path()))
                    .collect();
                let (count, results) = files.search(&query, &exclude, LIMIT);
                self.count = count;
                let base = current.as_deref().and_then(Path::parent).unwrap_or(root);
                for (_, path) in results {
                    let Some(relative) = pathdiff::diff_paths(path, base)
                        .filter(|p| p.is_relative() && p.to_str().is_some())
                    else {
                        continue;
                    };
                    self.items.push(Choice {
                        label: TargetLabel::new(
                            path.file_stem()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned(),
                            path.strip_prefix(root)
                                .unwrap_or(path)
                                .display()
                                .to_string(),
                        ),
                        badge: path
                            .extension()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned(),
                        url: resource_url(&relative),
                    });
                }
            }
        }
        TargetLabel::prepare(self.items.iter_mut().map(|item| &mut item.label), &query);
        self.selected = (!self.items.is_empty()).then_some(0);
    }

    pub(super) fn current(&self, files: &Arc<FileIndex>) -> bool {
        match &self.source {
            Targets::Files {
                files: original, ..
            } => Arc::ptr_eq(original, files),
            Targets::Headings(_) => true,
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, draft: &mut LinkDraft, palette: AppPalette) -> bool {
        let screen = ui.ctx().content_rect();
        ui.set_width((screen.width() - 64.).clamp(230., 438.));
        let (heading, hint) = match &self.source {
            Targets::Headings(_) => ("本篇标题", "搜索标题或锚点"),
            Targets::Files { .. } => ("工作区文稿", "搜索文件名或目录"),
        };
        let mut back = false;
        ui.horizontal(|ui| {
            ui.heading(heading);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                back = ui.button("返回").command_clicked();
            });
        });
        ui.add_space(4.);
        let opening = std::mem::take(&mut self.opening);
        let id = query_id();
        if opening {
            egui::text_edit::TextEditState::default().store(ui.ctx(), id);
            ui.memory_mut(|m| m.request_focus(id));
        }
        let navigation = palette::Navigation::take(ui, id);
        let response = fields::edit(ui, id, &mut self.query, |ui, value| {
            ui.add_sized(
                [ui.available_width(), 34.],
                TextEdit::singleline(value)
                    .id(id)
                    .hint_text(hint)
                    .return_key(None)
                    .char_limit(256)
                    .background_color(palette.code_bg)
                    .margin(Margin::symmetric(10, 6)),
            )
        });
        crate::editor_buffer::set_accessible_label(ui.ctx(), id, hint);
        if opening {
            response.request_focus();
        }
        let mut reveal = opening || response.changed();
        if reveal {
            self.search();
        }
        let mut pick = None;
        if response.has_focus() {
            pick = navigation.choose(self.items.len(), &mut self.selected, &mut reveal);
        }

        let row_height = quick_open::ROW_HEIGHT + ui.spacing().item_spacing.y;
        let rows = ((screen.height() - 174.) / row_height)
            .floor()
            .clamp(2., 6.);
        // Keep the centered modal and search caret fixed while filtering,
        // including when the query matches just one item or none at all.
        let list_height = rows * row_height - ui.spacing().item_spacing.y;
        ui.add_space(2.);
        if self.items.is_empty() {
            let message = if self.count > 0 {
                "目标在其他盘符或路径无法表示，请手动输入地址"
            } else if self.query.is_empty() {
                match self.source {
                    Targets::Headings(_) => "当前文稿没有标题",
                    Targets::Files { .. } => "工作区内没有其他文稿",
                }
            } else {
                "未找到匹配项"
            };
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), list_height),
                Layout::centered_and_justified(egui::Direction::LeftToRight),
                |ui| ui.weak(message),
            );
        } else {
            dialog_scroll(ui, list_height)
                .id_salt("link-targets")
                .animated(false)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.ctx().accesskit_node_builder(ui.id(), |node| {
                        node.set_role(egui::accesskit::Role::ListBox);
                        node.set_label(heading);
                    });
                    for (i, item) in self.items.iter().enumerate() {
                        let active = Some(i) == self.selected;
                        let icon = match &self.source {
                            Targets::Headings(_) => AppIcon::Heading,
                            Targets::Files { .. } => AppIcon::File,
                        };
                        let row_id = ui.make_persistent_id(("link-target", &item.url));
                        let row = quick_open::target_row(
                            ui,
                            row_id,
                            quick_open::TargetRow {
                                label: &item.label,
                                detail: &item.label.subtitle,
                                badge: &item.badge,
                                icon,
                            },
                            active,
                            palette,
                        )
                        .reveal_on_focus();
                        if active {
                            ui.ctx().accesskit_node_builder(id, |node| {
                                node.set_active_descendant(row.id.accesskit_id())
                            });
                            if reveal {
                                row.scroll_to_me(None);
                            }
                        }
                        if row.command_clicked() {
                            pick = Some(i);
                        }
                    }
                });
        }
        ui.separator();
        let count = if self.count > self.items.len() {
            format!("前 {} 项，共 {} 项", self.items.len(), self.count)
        } else {
            format!("{} 项", self.count)
        };
        ui.weak(format!("↑ ↓ 选择   Enter 填入  ·  {count}"));
        if let Some(item) = pick.and_then(|i| self.items.get(i)) {
            draft.destination.clone_from(&item.url);
            if draft.label.is_empty() {
                for ch in item.label.title.chars() {
                    if ch.is_ascii_punctuation() {
                        draft.label.push('\\');
                    }
                    draft.label.push(ch);
                }
            }
            back = true;
        }
        back
    }
}
