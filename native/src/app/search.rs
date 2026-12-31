//! Workspace content search. Retain the last query only in this window's
//! lifetime. Search text and excerpts never enter persisted app state.
use super::*;
use crate::{
    document::SnapshotToken,
    workspace::{
        FileIndex, FileQuery,
        content::{Hit, LIMIT, MAX_QUERY, Progress, SearchOptions, TabSnapshots, Target, Worker},
    },
};
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation as _;

const DEBOUNCE: Duration = Duration::from_millis(160);
const HEIGHT: f32 = 54.;

pub(super) fn query_id() -> egui::Id {
    egui::Id::new("workspace-content-query")
}

pub(super) fn filter_id() -> egui::Id {
    egui::Id::new("workspace-file-filter")
}

fn active_field(ui: &Ui) -> egui::Id {
    if ui.memory(|memory| memory.has_focus(filter_id())) {
        filter_id()
    } else {
        query_id()
    }
}

// Store two offsets per row, never a copy of the path per match. Results
// arrive in batches and visible rows can change without a new search.
#[derive(Clone, Copy, Default)]
struct Heading {
    title: usize,
    folder: usize,
}

impl Heading {
    fn prepare(hits: &[Hit], filter: &str) -> Vec<Self> {
        let mut headings = vec![Self::default(); hits.len()];
        let Some(first) = hits.first().map(|hit| &hit.source) else {
            return headings;
        };
        if hits.iter().all(|hit| Arc::ptr_eq(first, &hit.source)) {
            let query = FileQuery::new(filter);
            let folder = query
                .matching_grapheme(&first.folder)
                .or_else(|| first.folder.rfind(std::path::is_separator).map(|at| at + 1));
            headings.fill(Self {
                title: query.matching_grapheme(&first.title).unwrap_or(0),
                folder: folder.unwrap_or(0),
            });
        } else {
            mark_label_prefixes(
                hits.iter()
                    .zip(&mut headings)
                    .map(|(hit, h)| (hit.source.title.as_str(), &mut h.title)),
            );
            mark_label_prefixes(
                hits.iter()
                    .zip(&mut headings)
                    .map(|(hit, h)| (hit.source.folder.as_str(), &mut h.folder)),
            );
        }
        headings
    }

    fn paint(self, ui: &Ui, area: egui::Rect, hit: &Hit, active: bool, palette: AppPalette) {
        if area.width() <= 0. {
            return;
        }
        let painter = ui.painter_at(area);
        let title = &hit.source.title;
        let folder = &hit.source.folder;
        let color = if active { palette.accent } else { palette.text };
        let paint = |left: f32, line: Arc<egui::Galley>| {
            painter.galley(
                egui::pos2(left, area.center().y - line.size().y * 0.5),
                line,
                palette.text,
            );
        };
        if folder.is_empty() {
            paint(
                area.left(),
                document_line(ui, title, self.title, area.width(), 14., color),
            );
            return;
        }

        // Fit both when possible. Even a very long title must leave room
        // for the directory when several files share a name.
        let available = (area.width() - 10.).max(1.);
        let path = document_line(ui, folder, 0, available, 12., palette.secondary);
        let budget = available - path.size().x.min(available * 0.4);
        let name = document_line(ui, title, self.title, budget, 14., color);
        let left = area.left() + name.size().x + 10.;
        paint(area.left(), name);
        let remaining = area.right() - left;
        if remaining > 0. {
            let path = if path.elided || path.size().x > remaining {
                document_line(ui, folder, self.folder, remaining, 12., palette.secondary)
            } else {
                path
            };
            paint(left, path);
        }
    }
}

#[derive(Default)]
pub(super) struct WorkspaceSearch {
    pub(super) open: bool,
    query: String,
    editing_filter: bool,
    options: SearchOptions,
    index: Option<Arc<FileIndex>>,
    tabs: Vec<(SnapshotToken, bool)>,
    active: Option<u64>,
    worker: Worker,
    snapshots: TabSnapshots,
    start: Option<Instant>,
    pub(super) hits: Vec<Hit>,
    headings: Vec<Heading>,
    pub(super) progress: Progress,
    error: Option<String>,
    generation: u64,
}

impl WorkspaceSearch {
    pub(super) fn close(&mut self) {
        self.open = false;
        self.worker.cancel();
        self.snapshots.clear();
        self.hits.clear();
        self.headings.clear();
        self.tabs.clear();
        self.index = None;
        self.start = None;
    }

    fn stale(&self, app: &RuporaApp) -> bool {
        self.query != app.command_query
            || self
                .index
                .as_ref()
                .is_none_or(|files| !Arc::ptr_eq(files, &app.library.files))
            || app.session.active_id() != self.active
            || !self.tabs.iter().copied().eq(app
                .session
                .documents()
                .iter()
                .map(|doc| (doc.snapshot_token(), doc.dirty)))
    }

    fn update(&mut self, app: &mut RuporaApp, ctx: &Context, changed: bool, refresh: bool) -> bool {
        // A manual refresh includes files added or renamed since the last
        // scan. Keep the shelf hidden if the user hid it, and never interrupt
        // a directory change that's already in progress.
        if refresh
            && !self.options.open_only
            && app.library.loader.target().is_none()
            && let Some(workspace) = &app.workspace
        {
            app.request_workspace(workspace.root.clone());
        }
        let reset = changed || refresh || self.stale(app);
        if reset {
            self.worker.cancel();
            self.query.clone_from(&app.command_query);
            if self.query.is_empty() {
                self.snapshots.clear();
            }
            self.index = Some(app.library.files.clone());
            self.active = app.session.active_id();
            self.tabs.clear();
            self.tabs.extend(
                app.session
                    .documents()
                    .iter()
                    .map(|doc| (doc.snapshot_token(), doc.dirty)),
            );
            self.progress = Progress::default();
            self.hits.clear();
            self.headings.clear();
            self.generation = self.generation.wrapping_add(1);
            self.error = None;
            app.command_selected = None;
            self.start = (!self.query.is_empty()).then(|| {
                if refresh {
                    Instant::now()
                } else {
                    Instant::now() + DEBOUNCE
                }
            });
        }
        let empty = self.hits.is_empty();
        loop {
            match self.worker.poll() {
                Ok(Some(batch)) => {
                    self.hits.extend(batch.hits);
                    self.progress = batch.progress;
                }
                Ok(None) => break,
                Err(error) => {
                    self.error = Some(error);
                    break;
                }
            }
        }
        if self.headings.len() != self.hits.len() {
            self.headings = Heading::prepare(&self.hits, &self.options.file_filter);
        }
        let incoming = empty && !self.hits.is_empty();
        if incoming {
            app.command_selected = Some(0);
        }
        if let Some(start) = self.start {
            let now = Instant::now();
            if now < start {
                ctx.request_repaint_after(start - now);
            } else if !self.worker.running()
                && (self.options.open_only
                    || app.library.loader.target().is_none()
                    || app.workspace.is_none())
            {
                self.start = None;
                let request = self.snapshots.capture(
                    &self.query,
                    &self.options,
                    &app.library.files,
                    app.session.documents(),
                    self.active,
                );
                let wake = ctx.clone();
                self.error = request
                    .and_then(|request| self.worker.start(request, move || wake.request_repaint()))
                    .err();
            }
        }
        if self.worker.running() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        reset || incoming
    }

    fn summary(&self, app: &RuporaApp) -> String {
        let workspace = app.workspace.as_ref().filter(|_| !self.options.open_only);
        let scope = if workspace.is_some() {
            "工作区和已打开文稿"
        } else {
            "仅搜索已打开文稿"
        };
        let mut label = if let Some(error) = &self.error {
            error.clone()
        } else if self.query.is_empty() {
            format!("{scope}，包括未保存的内容")
        } else if self.progress.limited {
            format!("仅显示前 {LIMIT} 处，请缩小搜索范围")
        } else if !self.progress.done {
            format!(
                "搜索中…  已查 {} 篇，找到 {} 处",
                self.progress.scanned,
                self.hits.len()
            )
        } else if self.progress.scanned == 0
            && self.progress.skipped == 0
            && !self.options.file_filter.trim().is_empty()
        {
            "没有符合文件筛选条件的文稿".into()
        } else if self.hits.is_empty() {
            format!("已查 {} 篇，未找到匹配内容", self.progress.scanned)
        } else {
            format!(
                "{} 篇文稿中找到 {} 处",
                self.progress.matched_files,
                self.hits.len()
            )
        };
        if self.progress.skipped > 0 {
            label.push_str(&format!("  ·  已跳过 {} 篇", self.progress.skipped));
        }
        if !self.options.open_only && app.library.loader.target().is_some() {
            label.push_str("  ·  工作区读取中");
        } else if workspace.is_some() && app.workspace_refresh_failed() {
            label.push_str("  ·  刷新失败，使用上次的文件列表");
        } else if workspace.is_some_and(|ws| ws.truncated || ws.skipped_directories > 0) {
            label.push_str("  ·  目录未完整读取");
        }
        label
    }

    fn controls(&mut self, app: &mut RuporaApp, ui: &mut Ui, palette: AppPalette) -> (bool, bool) {
        let id = query_id();
        let opening = std::mem::take(&mut app.command_focus_requested);
        let show_filters = app.workspace.is_some()
            || app.session.documents().len() > 1
            || !self.options.file_filter.is_empty();
        // Press and release can span frames. Tab may move through several
        // buttons. Keep the last text field and its TextEdit selection.
        let focus = ui.memory(|m| m.focused());
        if opening || !show_filters || focus == Some(id) {
            self.editing_filter = false;
        } else if focus == Some(filter_id()) {
            self.editing_filter = true;
        }
        if opening {
            ui.memory_mut(|memory| memory.request_focus(id));
            let mut edit = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            edit.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0),
                CCursor::new(app.command_query.chars().count()),
            )));
            edit.store(ui.ctx(), id);
        }
        let (response, changed, refresh) = ui
            .horizontal(|ui| {
                let width = ui.available_width() - 2. * ui.spacing().item_spacing.x - 64.;
                let field = fields::edit(ui, id, &mut app.command_query, |ui, value| {
                    ui.add_sized(
                        [width, 32.],
                        TextEdit::singleline(value)
                            .id(id)
                            .desired_width(width - 12.)
                            .char_limit(MAX_QUERY + 1)
                            .return_key(None)
                            .hint_text("搜索正文"),
                    )
                });
                crate::editor_buffer::set_accessible_label(ui.ctx(), id, "搜索正文");
                if opening {
                    field.request_focus();
                }
                let case = ui
                    .add_sized(
                        [34., 30.],
                        Button::new("Aa").selected(self.options.match_case),
                    )
                    .on_hover_text("区分英文字母大小写");
                ui.ctx().accesskit_node_builder(case.id, |node| {
                    node.set_label("区分英文字母大小写");
                    node.set_selected(self.options.match_case);
                });
                let changed = case.command_clicked();
                if changed {
                    self.options.match_case = !self.options.match_case;
                }
                let refresh = ui
                    .add(AppIconButton {
                        icon: AppIcon::Refresh,
                        selected: false,
                        palette,
                        size: 30.,
                    })
                    .on_hover_text(if app.workspace.is_some() && !self.options.open_only {
                        "刷新工作区文件列表并重新搜索"
                    } else {
                        "重新搜索已打开的文稿"
                    });
                ui.ctx()
                    .accesskit_node_builder(refresh.id, |node| node.set_label("重新搜索"));
                let retry = refresh.command_clicked();
                (field, changed, retry)
            })
            .inner;
        let open_only = self.options.open_only;
        let filters = show_filters && self.filters(ui, palette, app.workspace.is_some());
        if changed || refresh || open_only != self.options.open_only {
            let resume = if self.editing_filter { filter_id() } else { id };
            ui.memory_mut(|m| m.request_focus(resume));
        }
        (changed || response.changed() || filters, refresh)
    }

    fn filters(&mut self, ui: &mut Ui, palette: AppPalette, workspace: bool) -> bool {
        ui.horizontal(|ui| {
            let spacing = ui.spacing().item_spacing.x;
            let scope_width = if workspace { 92. + spacing } else { 0. };
            let width = ui.available_width() - scope_width - 30. - spacing;
            let id = filter_id();
            let filter = fields::edit(ui, id, &mut self.options.file_filter, |ui, value| {
                ui.add_sized(
                    [width, 30.],
                    TextEdit::singleline(value)
                        .id(id)
                        .desired_width(width - 12.)
                        .char_limit(MAX_QUERY + 1)
                        .return_key(None)
                        .hint_text("文件名或路径（可选）"),
                )
            });
            ui.ctx().accesskit_node_builder(id, |node| {
                node.set_label("筛选文件名或路径");
                node.set_description("用空格分隔多个关键词，文件路径需包含全部关键词");
            });
            let clear = ui
                .add_enabled(
                    !self.options.file_filter.is_empty(),
                    AppIconButton {
                        icon: AppIcon::Close,
                        selected: false,
                        palette,
                        size: 30.,
                    },
                )
                .on_hover_text("清除文件筛选");
            crate::editor_buffer::set_accessible_label(ui.ctx(), clear.id, "清除文件筛选");
            let mut changed = filter.changed();
            if clear.command_clicked() {
                self.options.file_filter.clear();
                filter.request_focus();
                changed = true;
            }
            if workspace {
                let scope = ui
                    .add_sized(
                        [92., 30.],
                        Button::selectable(self.options.open_only, "仅已打开"),
                    )
                    .on_hover_text("只搜索已打开的文稿，包括未保存的修改");
                if scope.command_clicked() {
                    self.options.open_only = !self.options.open_only;
                    changed = true;
                }
            }
            changed
        })
        .inner
    }

    fn status(&self, app: &RuporaApp, ui: &mut Ui, palette: AppPalette) {
        ui.add_space(4.);
        let summary = self.summary(app);
        let warning = self.error.is_some()
            || self.progress.limited
            || self.progress.skipped > 0
            || (!self.options.open_only && app.workspace_refresh_failed());
        let feedback = ui.add(
            egui::Label::new(RichText::new(&summary).size(13.).color(if warning {
                palette.accent
            } else {
                palette.secondary
            }))
            .wrap(),
        );
        ui.ctx().accesskit_node_builder(feedback.id, |node| {
            node.set_role(egui::accesskit::Role::Status);
            node.set_label(summary);
            if self.progress.done || self.error.is_some() {
                node.set_live(egui::accesskit::Live::Polite);
            }
        });
        if self.progress.skipped > 0 {
            feedback.on_hover_text(
                "文件未能读取、解码或确认路径，或达到本次搜索的大小限制。可打开对应文稿后重试。",
            );
        }
        ui.separator();
    }

    fn list(
        &self,
        ui: &mut Ui,
        palette: AppPalette,
        selected: Option<usize>,
        reveal: bool,
    ) -> Option<usize> {
        palette::Results {
            label: "正文搜索结果",
            field: active_field(ui),
            max_height: (ui.ctx().content_rect().bottom() - ui.cursor().top() - 62.)
                .clamp(HEIGHT, 426.),
            row_height: HEIGHT,
            fixed_height: false,
            selected,
            reveal,
        }
        .show(ui, self.hits.len(), |ui, rect, i, active| {
            result_row(
                ui,
                rect,
                (self.generation, i),
                &self.hits[i],
                self.headings[i],
                active,
                palette,
            )
        })
    }

    fn tip(&self, workspace: bool) -> &'static str {
        if !self.hits.is_empty() {
            "↑ ↓ 选择    Enter 定位    Esc 关闭"
        } else if self.error.is_some() {
            "更改关键词后重试，或按 Esc 关闭"
        } else if workspace && self.progress.done && self.options.open_only {
            "关闭「仅已打开」以搜索整个工作区"
        } else if self.progress.done && !self.options.file_filter.trim().is_empty() {
            "试试清除文件筛选，或更改关键词"
        } else if !workspace {
            "打开文件夹后可搜索整个工作区"
        } else if self.query.is_empty() {
            "输入文字查找，支持中文和符号"
        } else if self.progress.done && self.options.match_case {
            "试试更短的关键词，或关闭大小写匹配"
        } else if self.progress.done {
            "试试更短的关键词，或刷新工作区"
        } else {
            "Esc 取消搜索"
        }
    }
}

impl RuporaApp {
    /// Widen a document search without reusing stale path or tab limits.
    /// Leave replacement text in the local bar, never in the workspace query.
    pub(super) fn search_from_find(&mut self) {
        if !self.find_open || self.dialog_open() {
            return;
        }
        if self.find_query.chars().nth(MAX_QUERY).is_some()
            || self.find_query.contains(['\r', '\n'])
        {
            self.status = format!("工作区搜索最多支持 {MAX_QUERY} 个字符，请先缩短为单行查找词");
            self.find_focus_requested = Some(FindFocus::Restore(FindField::Query));
            return;
        }
        self.close_find();
        self.command_query.clone_from(&self.find_query);
        self.workspace_search.options = SearchOptions {
            match_case: self.find_match_case,
            ..Default::default()
        };
        self.command_selected = None;
        self.show_workspace_search();
    }

    pub(super) fn open_workspace_search(&mut self) {
        if self.dialog_open() && !self.command_palette_open {
            return;
        }
        self.line_jump = None;
        self.quick_open = None;
        if !self.workspace_search.open {
            let selection = self.session.active_index().and_then(|index| {
                if self.state.view_mode == ViewMode::Preview {
                    return None;
                }
                let range = self.active_selection(index);
                if range.is_empty() || range.len() > MAX_QUERY {
                    return None;
                }
                let text = &self.session[index].content;
                let start = char_to_byte(text, range.start);
                let end = start + char_to_byte(&text[start..], range.len());
                let value = &text[start..end];
                (!value.contains(['\r', '\n'])).then(|| value.to_owned())
            });
            self.command_query = selection.unwrap_or_else(|| self.workspace_search.query.clone());
            self.command_selected = None;
        }
        self.show_workspace_search();
    }

    fn show_workspace_search(&mut self) {
        self.workspace_search.open = true;
        self.command_palette_open = true;
        self.command_focus_requested = true;
        self.editor_surface.cancel_focus_request();
    }

    fn choose_search_hit(&mut self, hit: Hit) {
        match hit.source.target {
            Target::Tab(token) => {
                if let Some(index) = self.session.index_of(token.document_id())
                    && hit.source.matches(&self.session[index])
                {
                    self.navigate(|app| {
                        app.select_document(index);
                        app.reveal_search_hit(&hit);
                    });
                } else {
                    self.status = "文稿已更改或关闭，请重新搜索".into();
                }
            }
            Target::File(..) => self.open_search_hit(hit),
        }
    }

    pub(super) fn reveal_search_hit(&mut self, hit: &Hit) {
        let Some(doc) = self
            .session
            .active_mut()
            .filter(|doc| hit.source.matches(doc))
        else {
            return;
        };
        if self.state.view_mode == ViewMode::Preview
            || (self.state.view_mode == ViewMode::Hybrid
                && (EditorSurface::jump_needs_source(doc, hit.selection.start)
                    || EditorSurface::jump_needs_source(doc, hit.selection.end)))
        {
            self.execute(AppCommand::SetView(ViewMode::Edit));
        }
        self.queue_editor_selection(hit.selection.clone());
        self.status = format!(
            "{} · 第 {} 行，第 {} 列",
            hit.source.title, hit.line, hit.column
        );
    }

    pub(super) fn workspace_search_window(&mut self, root: &mut Ui) {
        let mut state = std::mem::take(&mut self.workspace_search);
        let mut open = true;
        let mut choose = None;
        let palette = app_palette(self.state.dark);
        let screen = root.ctx().content_rect();
        let width = (screen.width() - 66.).clamp(220., 606.);
        let top = if screen.height() < 450. { 8. } else { 40. };
        egui::Window::new("搜索工作区")
            .id(egui::Id::new("search-workspace"))
            .anchor(egui::Align2::CENTER_TOP, [0., top])
            .default_width(width)
            .collapsible(false)
            .resizable(false)
            .fade_in(false)
            .open(&mut open)
            .show(root.ctx(), |ui| {
                ui.set_width(width);
                // Reserve ↑ and ↓ for the list before TextEdit interprets
                // them as Home and End in a single-line field.
                let mut reveal = false;
                choose = palette::Navigation::take(ui, active_field(ui)).choose(
                    state.hits.len(),
                    &mut self.command_selected,
                    &mut reveal,
                );
                let (changed, refresh) = state.controls(self, ui, palette);
                if state.update(self, ui.ctx(), changed, refresh) {
                    choose = None;
                    reveal = true;
                }
                state.status(self, ui, palette);
                if !state.hits.is_empty() {
                    let click = state.list(ui, palette, self.command_selected, reveal);
                    choose = click.or(choose);
                    ui.separator();
                }
                let tip = state.tip(self.workspace.is_some());
                ui.add(
                    egui::Label::new(RichText::new(tip).size(12.).color(palette.secondary)).wrap(),
                );
            });
        let hit = choose
            .filter(|&i| open && i < state.hits.len())
            .map(|i| state.hits.swap_remove(i));
        self.workspace_search = state;
        if !open || hit.is_some() {
            self.close_command_palette();
            if let Some(hit) = hit {
                self.editor_surface.cancel_focus_request();
                self.choose_search_hit(hit);
            }
        }
    }
}

fn result_row(
    ui: &mut Ui,
    rect: egui::Rect,
    key: (u64, usize),
    hit: &Hit,
    heading: Heading,
    active: bool,
    palette: AppPalette,
) -> egui::Response {
    let id = ui.make_persistent_id(("content-result", key));
    let row = ui.interact(rect, id, egui::Sense::click());
    let location = format!("{}:{}", hit.line, hit.column);
    let title = &hit.source.title;
    let folder = &hit.source.folder;
    let mut label = format!("{title} · 第 {} 行，第 {} 列", hit.line, hit.column);
    if hit.source.dirty {
        label.push_str(" · 未保存");
    }
    if !folder.is_empty() {
        label.push_str(" · ");
        label.push_str(folder);
    }
    let excerpt = format!("{}{}{}", hit.before, hit.matched, hit.after);
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_label(&*label);
        node.set_description(&*excerpt);
    });
    let painter = ui.painter_at(rect);
    if active || row.hovered() {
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
    if row.has_focus() {
        painter.rect_stroke(
            rect,
            5.,
            egui::Stroke::new(1.5, palette.accent),
            egui::StrokeKind::Inside,
        );
    }
    let x = rect.left() + 10.;
    let loc = if hit.source.dirty {
        format!("未保存   {location}")
    } else {
        location
    };
    let pos = painter.text(
        egui::pos2(rect.right() - 10., rect.top() + 15.),
        egui::Align2::RIGHT_CENTER,
        loc,
        egui::FontId::proportional(12.),
        if hit.source.dirty {
            palette.accent
        } else {
            palette.secondary
        },
    );
    let area = egui::Rect::from_min_max(
        egui::pos2(x, rect.top()),
        egui::pos2(pos.left() - 8., rect.top() + 30.),
    );
    heading.paint(ui, area, hit, active, palette);

    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = (rect.width() - 20.).max(1.);
    job.wrap.max_rows = 1;
    let plain = egui::TextFormat::simple(egui::FontId::proportional(13.), palette.text);
    let mut before = hit.before.as_str();
    if rect.width() < 360.
        && before.graphemes(true).count() > 5
        && let Some((at, _)) = before.grapheme_indices(true).rev().nth(3)
    {
        job.append("…", 0., plain.clone());
        before = &before[at..];
    }
    job.append(before, 0., plain.clone());
    let mut highlight = plain.clone();
    highlight.color = palette.surface;
    highlight.background = palette.accent;
    job.append(&hit.matched, 0., highlight);
    job.append(&hit.after, 0., plain);
    let text = ui.fonts_mut(|fonts| fonts.layout_job(job));
    painter.galley(
        egui::pos2(x, rect.top() + 37. - text.size().y * 0.5),
        text,
        palette.text,
    );
    path_tooltip(&row, || format!("{label}\n{excerpt}"));
    row
}
