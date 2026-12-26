//! Fixed-height rows share the shelf scroll area. Keep paths as widget
//! identities so that scrolling, expanding or refreshing cannot retarget a click.
use super::*;

const HEIGHT: f32 = 30.0;
const OVERSCAN: usize = 2;

#[derive(Default)]
pub(super) struct WorkspaceTree {
    expanded: HashSet<PathBuf>,
}

struct Row<'a> {
    entry: &'a WorkspaceEntry,
    depth: usize,
    open: bool,
}

impl WorkspaceTree {
    pub fn refresh(&mut self, workspace: &Workspace, same_root: bool) {
        if !same_root {
            self.expanded.clear();
        } else if !self.expanded.is_empty() {
            let mut kept = HashSet::new();
            keep_directories(&workspace.entries, &self.expanded, &mut kept);
            self.expanded = kept;
        }
    }

    fn collect<'a>(&self, entries: &'a [WorkspaceEntry], depth: usize, rows: &mut Vec<Row<'a>>) {
        for entry in entries {
            let open = entry.is_dir && self.expanded.contains(&entry.path);
            rows.push(Row { entry, depth, open });
            if open {
                self.collect(&entry.children, depth + 1, rows);
            }
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        workspace: &Workspace,
        active: Option<&Path>,
        palette: AppPalette,
    ) -> Option<PathBuf> {
        if workspace.entries.is_empty() {
            return None;
        }
        let mut rows = Vec::with_capacity(workspace.entries.len());
        self.collect(&workspace.entries, 0, &mut rows);
        let gap = ui.spacing().item_spacing.y;
        let stride = HEIGHT + gap;
        let size = egui::vec2(ui.available_width(), stride * rows.len() as f32 - gap);
        let (_, rect) = ui.allocate_space(size);
        let clip = ui.clip_rect();
        let first = ((clip.top() - rect.top()) / stride).floor() as usize;
        let end = ((clip.bottom() - rect.top()) / stride).ceil() as usize;
        let start = first.saturating_sub(OVERSCAN).min(rows.len());
        let end = end.saturating_add(OVERSCAN).min(rows.len());
        let row_rect = |i: usize| {
            // Keep space for a readable name even at the maximum supported depth.
            let indent = (rows[i].depth as f32 * 14.0).min((rect.width() - 108.0).max(0.0));
            egui::Rect::from_min_size(
                rect.min + egui::vec2(indent, stride * i as f32),
                egui::vec2(rect.width() - indent, HEIGHT),
            )
        };
        let mut selected = None;
        let mut focus = None;
        for i in start..end {
            let row = &rows[i];
            let path = &row.entry.path;
            let icon = if row.open {
                AppIcon::ChevronDown
            } else if row.entry.is_dir {
                AppIcon::ChevronRight
            } else {
                AppIcon::File
            };
            let current = active == Some(path.as_path());
            let id = ui.make_persistent_id(("file", path));
            let response = ui.interact(row_rect(i), id, egui::Sense::click());
            let response =
                paint_action_button(ui, response, icon, &row.entry.name, current, palette)
                    .reveal_on_focus()
                    .on_hover_text(path.display().to_string());
            ui.ctx().accesskit_node_builder(id, |node| {
                node.set_description(path.display().to_string());
                node.set_level(row.depth + 1);
                if row.entry.is_dir {
                    node.set_expanded(row.open);
                } else {
                    node.set_selected(current);
                }
            });
            if response.command_clicked() {
                if row.entry.is_dir {
                    self.toggle(row);
                    response.request_focus();
                    ui.ctx().request_repaint();
                } else {
                    selected = Some(path.clone());
                }
            } else if response.has_focus() && response.enabled() {
                let page = ((clip.height() / stride).floor() as usize).max(1);
                if let Some(next) = self.navigate(ui, &rows, i, page) {
                    focus = Some(next);
                }
            }
        }
        if let Some(i) = focus {
            let id = ui.make_persistent_id(("file", &rows[i].entry.path));
            ui.memory_mut(|memory| memory.request_focus(id));
            ui.scroll_to_rect_animation(row_rect(i), None, egui::style::ScrollAnimation::none());
            ui.ctx().request_repaint();
        }
        selected
    }

    fn toggle(&mut self, row: &Row<'_>) {
        if row.open {
            self.expanded.remove(&row.entry.path);
        } else {
            self.expanded.insert(row.entry.path.clone());
        }
    }

    fn navigate(&mut self, ui: &Ui, rows: &[Row<'_>], i: usize, page: usize) -> Option<usize> {
        use Key::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp, End, Home, PageDown, PageUp};
        let key = ui.input_mut(|input| {
            [
                ArrowDown, ArrowUp, ArrowLeft, ArrowRight, Home, End, PageUp, PageDown,
            ]
            .into_iter()
            .find(|key| input.consume_key(egui::Modifiers::NONE, *key))
        })?;
        // The tree owns unmodified navigation while one of its rows is focused.
        ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        let row = &rows[i];
        let last = rows.len() - 1;
        Some(match key {
            ArrowDown => (i + 1).min(last),
            ArrowUp => i.saturating_sub(1),
            Home => 0,
            End => last,
            PageUp => i.saturating_sub(page),
            PageDown => (i + page).min(last),
            ArrowLeft if !row.open => (0..i)
                .rev()
                .find(|&n| rows[n].depth < row.depth)
                .unwrap_or(i),
            ArrowRight if row.open => (i + 1).min(last),
            ArrowLeft | ArrowRight if row.entry.is_dir => {
                self.toggle(row);
                i
            }
            _ => i,
        })
    }
}

fn keep_directories(
    entries: &[WorkspaceEntry],
    expanded: &HashSet<PathBuf>,
    kept: &mut HashSet<PathBuf>,
) {
    for dir in entries.iter().filter(|entry| entry.is_dir) {
        if expanded.contains(&dir.path) {
            kept.insert(dir.path.clone());
        }
        keep_directories(&dir.children, expanded, kept);
    }
}
