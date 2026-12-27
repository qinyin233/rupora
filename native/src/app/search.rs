//! Workspace content search. Retain the last query only in this window's
//! lifetime. Search text and excerpts never enter persisted app state.
use super::*;
use crate::{
    document::SnapshotToken,
    workspace::{
        FileIndex,
        content::{Hit, LIMIT, MAX_QUERY, Progress, Request, Target, Worker},
    },
};
use std::sync::Arc;

const DEBOUNCE: Duration = Duration::from_millis(160);
const HEIGHT: f32 = 54.;

pub(super) fn query_id() -> egui::Id {
    egui::Id::new("workspace-content-query")
}

#[derive(Default)]
pub(super) struct WorkspaceSearch {
    pub(super) open: bool,
    query: String,
    match_case: bool,
    index: Option<Arc<FileIndex>>,
    tabs: Vec<(SnapshotToken, bool)>,
    active: Option<u64>,
    worker: Worker,
    start: Option<Instant>,
    pub(super) hits: Vec<Hit>,
    pub(super) progress: Progress,
    error: Option<String>,
    offset: f32,
    generation: u64,
}

impl WorkspaceSearch {
    pub(super) fn close(&mut self) {
        self.open = false;
        self.worker.cancel();
        self.hits.clear();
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
        let reset = changed || refresh || self.stale(app);
        if reset {
            self.worker.cancel();
            self.query.clone_from(&app.command_query);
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
            self.offset = 0.;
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
        let incoming = empty && !self.hits.is_empty();
        if incoming {
            app.command_selected = Some(0);
        }
        if let Some(start) = self.start {
            let now = Instant::now();
            if now < start {
                ctx.request_repaint_after(start - now);
            } else if !self.worker.running() {
                self.start = None;
                let request = Request::capture(
                    &self.query,
                    self.match_case,
                    &app.library.files,
                    app.session.documents(),
                    self.active,
                );
                let wake = ctx.clone();
                self.error = self
                    .worker
                    .start(request, move || wake.request_repaint())
                    .err();
            }
        }
        if self.worker.running() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        reset || incoming
    }

    fn summary(&self, app: &RuporaApp) -> String {
        let workspace = app.workspace.as_ref();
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
        if app.library.loader.target().is_some() {
            label.push_str("  ·  工作区读取中");
        } else if workspace.is_some_and(|ws| ws.truncated || ws.skipped_directories > 0) {
            label.push_str("  ·  目录未完整读取");
        }
        label
    }

    fn controls(&mut self, app: &mut RuporaApp, ui: &mut Ui, palette: AppPalette) -> (bool, bool) {
        let id = query_id();
        let opening = std::mem::take(&mut app.command_focus_requested);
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
                    .add_sized([34., 30.], Button::new("Aa").selected(self.match_case))
                    .on_hover_text("区分英文字母大小写");
                ui.ctx().accesskit_node_builder(case.id, |node| {
                    node.set_label("区分英文字母大小写");
                    node.set_selected(self.match_case);
                });
                let changed = case.command_clicked();
                if changed {
                    self.match_case = !self.match_case;
                    field.request_focus();
                }
                let refresh = ui
                    .add(AppIconButton {
                        icon: AppIcon::Refresh,
                        selected: false,
                        palette,
                        size: 30.,
                    })
                    .on_hover_text("重新搜索已列出的文件");
                ui.ctx()
                    .accesskit_node_builder(refresh.id, |node| node.set_label("重新搜索"));
                let retry = refresh.command_clicked();
                if retry {
                    field.request_focus();
                }
                (field, changed, retry)
            })
            .inner;
        (changed || response.changed(), refresh)
    }

    fn status(&self, app: &RuporaApp, ui: &mut Ui, palette: AppPalette) {
        ui.add_space(4.);
        let summary = self.summary(app);
        let warning = self.error.is_some() || self.progress.limited || self.progress.skipped > 0;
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
        &mut self,
        ui: &mut Ui,
        palette: AppPalette,
        selected: Option<usize>,
        reveal: bool,
    ) -> Option<usize> {
        let mut choose = None;
        let gap = ui.spacing().item_spacing.y;
        let available =
            (ui.ctx().content_rect().bottom() - ui.cursor().top() - 62.).clamp(HEIGHT, 426.);
        let height = ((available + gap) / (HEIGHT + gap)).floor() * (HEIGHT + gap) - gap;
        let count = self.hits.len();
        let mut scroll = dialog_scroll(ui, height)
            .id_salt("content-results")
            .animated(false)
            .auto_shrink([false, true]);
        if reveal && let Some(i) = selected {
            let top = i as f32 * (HEIGHT + ui.spacing().item_spacing.y);
            self.offset = self.offset.clamp((top + HEIGHT - height).max(0.), top);
            scroll = scroll.vertical_scroll_offset(self.offset);
        }
        let shown = scroll.show_rows(ui, HEIGHT, count, |ui, visible| {
            ui.ctx().accesskit_node_builder(ui.id(), |node| {
                node.set_role(egui::accesskit::Role::ListBox);
                node.set_label("正文搜索结果");
            });
            for i in visible {
                let active = Some(i) == selected;
                let Some(row) =
                    result_row(ui, (self.generation, i), &self.hits[i], active, palette)
                else {
                    continue;
                };
                let row = row.reveal_on_focus();
                if active {
                    ui.ctx().accesskit_node_builder(query_id(), |node| {
                        node.set_active_descendant(row.id.accesskit_id())
                    });
                }
                if row.command_clicked() {
                    choose = Some(i);
                }
            }
        });
        self.offset = shown.state.offset.y;

        choose
    }

    fn tip(&self, workspace: bool) -> &'static str {
        if !self.hits.is_empty() {
            "↑ ↓ 选择    Enter 定位    Esc 关闭"
        } else if self.error.is_some() {
            "更改关键词后重试，或按 Esc 关闭"
        } else if !workspace {
            "打开文件夹后可搜索整个工作区"
        } else if self.query.is_empty() {
            "输入文字查找，支持中文和符号"
        } else if self.progress.done && self.match_case {
            "试试更短的关键词，或关闭大小写匹配"
        } else if self.progress.done {
            "试试更短的关键词，或刷新工作区"
        } else {
            "Esc 取消搜索"
        }
    }
}

impl RuporaApp {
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
                choose = palette::Navigation::take(ui, query_id()).choose(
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
    key: (u64, usize),
    hit: &Hit,
    active: bool,
    palette: AppPalette,
) -> Option<egui::Response> {
    let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), HEIGHT));
    // show_rows requests overscan around the viewport. Hidden options
    // must not receive focus or overlap the dialog footer in AccessKit.
    if !ui.is_rect_visible(rect) {
        return None;
    }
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
        node.set_role(egui::accesskit::Role::ListBoxOption);
        node.set_label(&*label);
        node.set_description(&*excerpt);
        node.set_selected(active);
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
    let draw = |parts: &[(&str, f32, egui::Color32, bool)], width: f32, y: f32| {
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = width.max(1.);
        job.wrap.max_rows = 1;
        for &(part, size, color, highlight) in parts {
            let mut format = egui::TextFormat::simple(egui::FontId::proportional(size), color);
            if highlight {
                format.background = palette.accent;
            }
            job.append(part, 0., format);
        }
        let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
        painter.galley(
            egui::pos2(x, rect.top() + y - galley.size().y * 0.5),
            galley,
            palette.text,
        );
    };
    draw(
        &[
            (
                title,
                14.,
                if active { palette.accent } else { palette.text },
                false,
            ),
            ("    ", 12., palette.secondary, false),
            (folder, 12., palette.secondary, false),
        ],
        pos.left() - x - 8.,
        15.,
    );
    let before = if rect.width() < 360. && hit.before.chars().count() > 5 {
        let from = hit.before.char_indices().rev().nth(3).map_or(0, |(i, _)| i);
        format!("…{}", &hit.before[from..])
    } else {
        hit.before.clone()
    };
    draw(
        &[
            (&before, 13., palette.text, false),
            (&hit.matched, 13., palette.surface, true),
            (&hit.after, 13., palette.text, false),
        ],
        rect.width() - 20.,
        37.,
    );
    Some(row.on_hover_text(format!("{label}\n{excerpt}")))
}
