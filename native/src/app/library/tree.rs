//! Fixed-height rows share the shelf scroll area. Keep paths as widget
//! identities so that scrolling, expanding or refreshing cannot retarget a click.
use super::*;
use std::cell::OnceCell;

const HEIGHT: f32 = 30.0;
const OVERSCAN: usize = 2;

#[derive(Default)]
pub(super) struct WorkspaceTree {
    expanded: HashSet<PathBuf>,
    // Rebuild on a new scan or expansion, never on an editor repaint.
    // Slots refer to the current workspace only. No second copy of its paths.
    rows: Vec<Row>,
}

struct Row {
    parent: Option<usize>,
    slot: usize,
    depth: usize,
    open: bool,
    prefix: OnceCell<usize>,
}

impl WorkspaceTree {
    pub fn refresh(&mut self, workspace: &Workspace, same_root: bool) {
        self.rows.clear();
        if !same_root {
            self.expanded.clear();
        } else if !self.expanded.is_empty() {
            let mut kept = HashSet::new();
            keep_directories(&workspace.entries, &self.expanded, &mut kept);
            self.expanded = kept;
        }
    }

    fn collect(&mut self, entries: &[WorkspaceEntry], parent: Option<usize>, depth: usize) {
        for (slot, entry) in entries.iter().enumerate() {
            let open = entry.is_dir && self.expanded.contains(&entry.path);
            let index = self.rows.len();
            self.rows.push(Row {
                parent,
                slot,
                depth,
                open,
                prefix: OnceCell::new(),
            });
            if open {
                self.collect(&entry.children, Some(index), depth + 1);
            }
        }
    }

    // Only resolve viewport rows and the keyboard target. The workspace
    // scanner bounds this walk by its directory depth limit.
    fn siblings<'a>(&self, workspace: &'a Workspace, row: &Row) -> &'a [WorkspaceEntry] {
        match row.parent {
            Some(parent) => &self.entry(workspace, parent).children,
            None => &workspace.entries,
        }
    }

    fn entry<'a>(&self, workspace: &'a Workspace, index: usize) -> &'a WorkspaceEntry {
        let row = &self.rows[index];
        &self.siblings(workspace, row)[row.slot]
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
        if self.rows.is_empty() {
            self.rows.reserve(workspace.entries.len());
            self.collect(&workspace.entries, None, 0);
        }
        let rows = &self.rows;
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
        let mut toggle = None;
        for (i, row) in rows.iter().enumerate().take(end).skip(start) {
            let siblings = self.siblings(workspace, row);
            let entry = &siblings[row.slot];
            // Scans group directories and sort siblings by name. Compare only
            // nearby labels, and only once a row enters the viewport.
            let prefix = *row.prefix.get_or_init(|| {
                let shared = [row.slot.checked_sub(1), Some(row.slot + 1)]
                    .into_iter()
                    .flatten()
                    .filter_map(|i| siblings.get(i))
                    .map(|other| common_prefix(&entry.name, &other.name))
                    .max()
                    .unwrap_or(0);
                break_before_difference(&entry.name, shared)
            });
            let path = &entry.path;
            let icon = if row.open {
                AppIcon::ChevronDown
            } else if entry.is_dir {
                AppIcon::ChevronRight
            } else {
                AppIcon::File
            };
            let current = active == Some(path.as_path());
            let id = ui.make_persistent_id(("file", path));
            let response = ui.interact(row_rect(i), id, egui::Sense::click());
            let response =
                paint_action_button(ui, response, icon, &entry.name, prefix, current, palette)
                    .reveal_on_focus();
            path_tooltip(&response, || path.display().to_string());
            ui.ctx().accesskit_node_builder(id, |node| {
                node.set_description(path.display().to_string());
                node.set_level(row.depth + 1);
                if entry.is_dir {
                    node.set_expanded(row.open);
                } else {
                    node.set_selected(current);
                }
            });
            if response.command_clicked() {
                if entry.is_dir {
                    toggle = Some(i);
                    response.request_focus();
                    ui.ctx().request_repaint();
                } else {
                    selected = Some(path.clone());
                }
            } else if response.has_focus() && response.enabled() {
                let page = ((clip.height() / stride).floor() as usize).max(1);
                if let Some(next) = self.navigate(ui, i, page, entry.is_dir, &mut toggle) {
                    focus = Some(next);
                }
            }
        }
        if let Some(i) = focus {
            let id = ui.make_persistent_id(("file", &self.entry(workspace, i).path));
            ui.memory_mut(|memory| memory.request_focus(id));
            ui.scroll_to_rect_animation(row_rect(i), None, egui::style::ScrollAnimation::none());
            ui.ctx().request_repaint();
        }
        if let Some(i) = toggle {
            let path = &self.entry(workspace, i).path;
            if rows[i].open {
                self.expanded.remove(path);
            } else {
                self.expanded.insert(path.clone());
            }
            self.rows.clear();
        }
        selected
    }

    fn navigate(
        &self,
        ui: &Ui,
        i: usize,
        page: usize,
        is_dir: bool,
        toggle: &mut Option<usize>,
    ) -> Option<usize> {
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
        let row = &self.rows[i];
        let last = self.rows.len() - 1;
        Some(match key {
            ArrowDown => (i + 1).min(last),
            ArrowUp => i.saturating_sub(1),
            Home => 0,
            End => last,
            PageUp => i.saturating_sub(page),
            PageDown => (i + page).min(last),
            ArrowLeft if !row.open => row.parent.unwrap_or(i),
            ArrowRight if row.open => (i + 1).min(last),
            ArrowLeft | ArrowRight if is_dir => {
                *toggle = Some(i);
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
