//! Route slow opens through one worker. The document visible while loading
//! remains editable. A later result never takes focus back from that work.
use super::*;
use crate::document::{
    SnapshotToken,
    loader::{DocumentLoader, OpenResult, Origin},
};
use crate::workspace::content::{Hit, Target};

#[derive(Default)]
pub(super) struct Opening {
    loader: DocumentLoader,
    follow: bool,
    pub(super) waiting_for_editor: bool,
    cancel_target: Option<(egui::Id, egui::Rect)>,
    origin: Option<SnapshotToken>,
    failures: VecDeque<(PathBuf, String)>,
    restore: Option<Restore>,
    search_hit: Option<Hit>,
}

struct Restore {
    remaining: usize,
    wanted: Option<PathBuf>,
    recovered_active: Option<u64>,
    recovered_count: usize,
    select: bool,
}

impl Opening {
    /// While an immediate typing packet is held for its new editor, the
    /// cancel button must still work. Do not replay its click over the tab
    /// or status control that will replace it once the file is open.
    pub(super) fn take_cancel(&self, raw: &mut egui::RawInput) -> bool {
        if !self.waiting_for_editor {
            return false;
        }
        let mut cancel = raw.viewport().close_requested();
        raw.events.retain(|event| {
            let hit = match event {
                egui::Event::Key {
                    key: Key::Escape,
                    pressed: true,
                    ..
                } => true,
                egui::Event::AccessKitActionRequest(req)
                    if req.action == egui::accesskit::Action::Click =>
                {
                    self.cancel_target
                        .is_some_and(|(id, _)| id.accesskit_id() == req.target_node)
                }
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } => self
                    .cancel_target
                    .is_some_and(|(_, rect)| rect.contains(*pos)),
                _ => false,
            };
            cancel |= hit;
            !hit
        });
        cancel
    }

    pub(super) fn keep_current_tab(&mut self) {
        self.follow = false;
        if let Some(plan) = &mut self.restore {
            plan.select = false;
        }
    }

    /// eframe may persist the session before the worker has reopened all
    /// the tabs. Preserve only the unprocessed portion, never closed tabs.
    pub(super) fn preserve_pending_session(&self, state: &mut PersistedState) {
        let Some(plan) = &self.restore else { return };
        state
            .session_files
            .extend(self.loader.remaining_paths().take(plan.remaining).cloned());
        if self.follow
            && plan.select
            && let Some(wanted) = &plan.wanted
            && state.session_files.contains(wanted)
        {
            state.active_session_file = Some(wanted.clone());
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.loader.progress().is_some()
    }
}

fn should_queue(paths: &[PathBuf]) -> bool {
    // A single small local note should be available in the triggering frame.
    // Bound both synchronous metadata lookups and the sum of file sizes.
    let mut bytes = 0_u64;
    paths.len() > 4
        || paths.iter().any(|path| {
            let Ok(info) = path.metadata() else {
                return true;
            };
            bytes = bytes.saturating_add(info.len());
            bytes >= 256 * 1024
        })
}

pub(super) fn remaining_session_paths(
    session: &DocumentSession,
    candidates: &[PathBuf],
) -> Vec<PathBuf> {
    if candidates.is_empty() {
        return Vec::new();
    }
    session.restorable_files(
        candidates
            .iter()
            .filter(|path| is_markdown_path(path))
            .cloned(),
    )
}

impl RuporaApp {
    /// Restoring a large session should not delay the first paint. Keep
    /// recovered drafts available and restore the saved selection once.
    pub(super) fn restore_session(&mut self, recovered_count: usize) {
        let paths = remaining_session_paths(&self.session, &self.state.session_files);
        self.restore_session_paths(recovered_count, paths);
    }

    pub(super) fn restore_session_paths(&mut self, recovered_count: usize, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let plan = Restore {
            remaining: paths.len(),
            recovered_count,
            recovered_active: self.session.active_id(),
            wanted: self.state.active_session_file.clone(),
            select: true,
        };
        if should_queue(&paths) {
            self.start_open(paths);
            self.opening.restore = Some(plan);
        } else {
            self.open_paths_now(paths);
            self.finish_restore(plan);
        }
    }

    fn finish_restore(&mut self, plan: Restore) {
        let docs = self.session.documents();
        let reopened = docs.len().saturating_sub(plan.recovered_count);
        let reopened = if docs.len() == 1 && docs[0].path.is_none() {
            0
        } else {
            reopened
        };
        let target = plan
            .wanted
            .as_ref()
            .and_then(|path| docs.iter().position(|doc| doc.path.as_ref() == Some(path)))
            .or_else(|| {
                plan.recovered_active
                    .and_then(|id| self.session.index_of(id))
            })
            .or_else(|| docs.iter().rposition(|doc| doc.path.is_some()));
        if let Some(index) = target {
            self.activate_document(index);
        }
        self.status = if plan.recovered_count > 0 {
            format!(
                "已恢复 {} 个未保存文档，并重新打开 {} 个会话文档",
                plan.recovered_count, reopened
            )
        } else {
            format!("已恢复上次会话（{reopened} 个文档）")
        };
    }

    pub(super) fn open_paths(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        let paths: Vec<_> = paths
            .into_iter()
            .filter(|path| {
                if is_markdown_path(path) {
                    true
                } else {
                    self.status = format!("已忽略非 Markdown 文件：{}", path.display());
                    false
                }
            })
            .collect();
        if paths.is_empty() {
            return;
        }
        // Text after a quick-open confirmation in the same event batch must
        // see the new editor before its packet replays.
        let immediate_input = self.has_immediate_input();
        if !self.opening.loader.pending() && !should_queue(&paths) {
            if !self.navigate(|app| app.open_paths_now(paths)) && immediate_input {
                self.preserve_open_input();
            }
        } else {
            self.start_open(paths);
            self.opening.waiting_for_editor = immediate_input;
        }
    }

    pub(super) fn start_open(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.prepare_open();
        self.opening.loader.enqueue(paths);
    }

    /// A result might point to a slow volume or a changed file. Open it on
    /// the usual worker even if the last observed file size was small.
    pub(super) fn open_search_hit(&mut self, hit: Hit) {
        let Target::File(path, _) = &hit.source.target else {
            return;
        };
        self.prepare_open();
        self.opening
            .loader
            .enqueue_target(path.clone(), Origin::Search);
        self.opening.search_hit = Some(hit);
        self.opening.waiting_for_editor = self.has_immediate_input();
    }

    /// Resolve links in an already open tab against unsaved text. Otherwise
    /// use the same size threshold, queue and input ownership as quick open.
    pub(super) fn open_linked_document(&mut self, path: PathBuf, fragment: Option<String>) {
        let origin = Origin::Link(fragment);
        let immediate = self.has_immediate_input();
        if !self.opening.loader.pending() {
            if let Some(index) = self
                .session
                .documents()
                .iter()
                .position(|d| d.path.as_ref() == Some(&path))
            {
                self.navigate(|app| {
                    app.select_document(index);
                    if let Origin::Link(Some(id)) = origin {
                        app.jump_to_anchor(index, &id);
                    }
                });
                return;
            }
            if !should_queue(std::slice::from_ref(&path)) {
                let opened = OpenResult::read_from(path, origin);
                if !self.navigate(|app| app.install_open(opened, true)) && immediate {
                    self.preserve_open_input();
                }
                return;
            }
        }
        self.prepare_open();
        self.opening.loader.enqueue_target(path, origin);
        self.opening.waiting_for_editor = immediate;
    }

    fn has_immediate_input(&self) -> bool {
        self.ordered_raw_input
            .iter()
            .take_while(|raw| !has_pointer_gesture(raw))
            .any(|raw| {
                raw.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Text(_)
                            | egui::Event::Paste(_)
                            | egui::Event::Cut
                            | egui::Event::Copy
                            | egui::Event::Ime(_)
                            | egui::Event::Key { pressed: true, .. }
                    )
                })
            })
    }

    fn prepare_open(&mut self) {
        self.opening.search_hit = None;
        if self.session.active_id().is_none() {
            self.new_document();
        }
        self.opening.origin = self.session.active().map(Document::snapshot_token);
        self.opening.follow = true;
        if let Some(plan) = &mut self.opening.restore {
            plan.select = false;
        }
    }

    /// Returns whether the requested final target is active. A mixed drop
    /// must never attach its resources to the previous tab on failure.
    pub(super) fn open_paths_now(&mut self, paths: impl IntoIterator<Item = PathBuf>) -> bool {
        let mut selected = false;
        for path in paths {
            selected = self.install_open(OpenResult::read(path), true);
        }
        selected
    }

    pub(super) fn install_open(&mut self, opened: OpenResult, foreground: bool) -> bool {
        let OpenResult {
            path,
            alias,
            origin,
            heading,
            document,
        } = opened;
        self.opening
            .failures
            .retain(|(failed, _)| failed != &path && Some(failed) != alias.as_ref());
        // Re-check after I/O. An alias may be the document already holding
        // the lock, or Save As may have claimed it while we were waiting.
        if let Some(index) = self
            .session
            .documents()
            .iter()
            .position(|d| d.path.as_ref() == Some(&path))
        {
            if foreground {
                self.select_document(index);
                if let Origin::Link(Some(id)) = origin {
                    self.jump_to_anchor(index, &id);
                }
            }
            return foreground;
        }
        let document = match document {
            Ok(document) => document,
            Err(error) => {
                // Retrying a pinned target as a plain file would discard
                // its path check and destination.
                if matches!(origin, Origin::File) {
                    self.opening.failures.push_back((path, error));
                } else {
                    self.status = format!("无法打开 {}：{error}", path.display());
                }
                return false;
            }
        };
        if foreground {
            self.status = format!("已打开：{} · {}", path.display(), document.encoding.label());
            self.file_notice = Some(shell::FileNotice::new(&document, "已打开", &self.status));
            self.remove_initial_placeholder();
            self.store_active_view_state();
            self.session.insert(document);
            self.restore_active_view_state();
            if let Origin::Link(Some(id)) = origin {
                self.reveal_anchor(&id, heading);
            }
        } else {
            self.status = format!("已在后台打开：{}", document.title());
            self.session.insert_background(document);
        }
        self.remember_recent(path);
        foreground
    }

    pub(super) fn cancel_open(&mut self) {
        self.opening.restore = None;
        self.opening.search_hit = None;
        self.opening.loader.cancel();
        self.status = "已取消打开".into();
        self.resume_open_input(false);
        if !self.dialog_open() && !self.find_open {
            self.refocus_editor();
        }
    }

    fn resume_open_input(&mut self, selected: bool) {
        if !std::mem::take(&mut self.opening.waiting_for_editor) {
            return;
        }
        // Paint the target once with its own focus before replaying native
        // packets. On failure, commands cannot safely act on another tab.
        self.ordered_shell_pending = true;
        if !selected {
            self.preserve_open_input();
        }
    }

    fn preserve_open_input(&mut self) {
        let mut input = String::new();
        for packet in &mut self.ordered_raw_input {
            if has_pointer_gesture(packet) {
                break;
            }
            packet.events.retain(|event| match event {
                egui::Event::Text(text)
                | egui::Event::Paste(text)
                | egui::Event::Ime(egui::ImeEvent::Commit(text)) => {
                    input.push_str(text);
                    false
                }
                egui::Event::Key { .. }
                | egui::Event::Cut
                | egui::Event::Copy
                | egui::Event::Ime(_) => false,
                _ => true,
            });
        }
        if !input.is_empty() {
            self.new_document();
            self.insert_text(
                &crate::document::normalize_line_endings(&input),
                EditKind::Other,
            );
            self.status = "文件未打开，输入内容已保留在新草稿中".into();
        }
    }

    pub(super) fn launch_open(&mut self, ctx: &Context) {
        if self.opening.busy() {
            let wake = ctx.clone();
            if let Some(error) = self
                .opening
                .loader
                .start_next(move || wake.request_repaint())
            {
                self.finish_open(error);
                ctx.request_repaint();
            }
        }
    }

    pub(super) fn poll_open(&mut self, ctx: &Context) {
        if !self.opening.loader.pending() {
            return;
        }
        let interacting = Self::interacting(ctx);
        if self.dialog_open()
            || self.editor_surface.composing()
            || interacting
            || self.session.active().map(Document::snapshot_token) != self.opening.origin
        {
            self.opening.follow = false;
        }
        if !self.replaying_input
            && (self.ordered_raw_input.is_empty() || self.opening.waiting_for_editor)
            && !interacting
            && let Some(opened) = self.opening.loader.poll()
        {
            self.finish_open(opened);
            ctx.request_repaint();
        }
        if self.opening.loader.pending() {
            // A disconnected worker cannot send its completion notification.
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn finish_open(&mut self, opened: OpenResult) {
        // Avoid laying out every restored tab. The first result can replace
        // a startup placeholder, then the chosen tab is shown once at the end.
        let foreground = self.session.active_id().is_none()
            || (self.opening.follow
                && (self.initial_placeholder()
                    || (self.opening.restore.is_none() && !self.opening.busy())));
        let origin = if foreground && self.opening.restore.is_none() {
            self.navigation_position()
        } else {
            None
        };
        let hit = if self.opening.busy() {
            None
        } else {
            self.opening.search_hit.take()
        };
        // A different tab may have acquired the path between the search
        // and the read. Validate the exact version that would be selected.
        let selected = if let Some(hit) = hit.as_ref()
            && self
                .session
                .documents()
                .iter()
                .find(|doc| doc.path.as_ref() == Some(&opened.path))
                .or_else(|| opened.document.as_ref().ok())
                .is_none_or(|doc| !hit.source.matches(doc))
        {
            // A retry from the normal file error list would lose the path
            // and version checks. Offer a new search instead.
            self.status = match &opened.document {
                Err(error) => format!("无法定位搜索结果，请重新搜索。{error}"),
                Ok(_) => "搜索结果已过期，文件内容发生变化，请重新搜索".into(),
            };
            false
        } else {
            self.install_open(opened, foreground)
        };
        if selected {
            if let Some(hit) = hit {
                self.reveal_search_hit(&hit);
            } else {
                self.refocus_editor();
            }
            self.record_jump(origin);
        }
        if let Some(plan) = &mut self.opening.restore {
            plan.remaining -= 1;
            if plan.remaining == 0
                && let Some(plan) = self.opening.restore.take()
                && plan.select
                && self.opening.follow
            {
                self.finish_restore(plan);
                self.refocus_editor();
            }
        }
        self.opening.origin = self.session.active().map(Document::snapshot_token);
        if !self.opening.busy() {
            self.resume_open_input(selected);
        }
    }

    /// Occupy the existing status area without moving the writing surface.
    pub(super) fn opening_status(&mut self, ui: &mut Ui, palette: AppPalette) -> bool {
        let control = |ui: &mut Ui, icon, label: &str, tip: &str| {
            let response = app_icon_button(ui, icon, false, tip, palette);
            ui.ctx()
                .accesskit_node_builder(response.id, |node| node.set_label(label));
            response
        };
        let title = |path: &Path| {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned()
        };
        if let Some((path, n, total)) = self.opening.loader.progress() {
            let label = if total > 1 {
                format!("正在打开 {n}/{total} · {}", title(path))
            } else {
                format!("正在打开 {}", title(path))
            };
            let hint = if self.opening.waiting_for_editor {
                "输入将在打开后写入文稿。按 Esc 取消并保留已输入的文字。"
            } else {
                "继续编辑时，文稿将在后台打开。按 Esc 取消。"
            };
            let detail = format!("{}\n{hint}", path.display());
            let cancel = control(ui, AppIcon::Close, "取消打开文稿", "取消打开文稿  Esc");
            self.opening.cancel_target = Some((cancel.id, cancel.interact_rect));
            ui.add(egui::Spinner::new().size(15.).color(palette.accent));
            let compact = if total > 1 {
                format!("{n}/{total}")
            } else {
                "打开中".to_owned()
            };
            progress_label(ui, &label, &compact, &detail, palette.secondary);
            if cancel.command_clicked() {
                self.cancel_open();
            }
            return true;
        }
        self.opening.cancel_target = None;
        let Some((path, error)) = self.opening.failures.front() else {
            return false;
        };
        let count = self.opening.failures.len();
        let label = if count == 1 {
            format!("打开失败 · {}", title(path))
        } else {
            format!("{count} 项打开失败 · {}", title(path))
        };
        let detail = format!("{}\n{error}", path.display());
        let dismiss = control(ui, AppIcon::Close, "忽略打开错误", "忽略本条错误").command_clicked();
        let retry = control(ui, AppIcon::Refresh, "重试打开文稿", "重试打开文稿").command_clicked();
        if crate::document::codec::decode_issue(path, error).is_some()
            && ui
                .button("指定编码…")
                .on_hover_text("选择编码并预览文稿")
                .command_clicked()
        {
            self.pick_encoding(path.clone(), None, 0);
        }
        progress_label(ui, &label, "失败", &detail, palette.accent);
        if (retry || dismiss)
            && let Some((path, _)) = self.opening.failures.pop_front()
            && retry
        {
            self.start_open([path]);
        }
        true
    }
}

fn progress_label(ui: &mut Ui, label: &str, compact: &str, detail: &str, color: egui::Color32) {
    let shown = if ui.available_width() < 122. {
        compact
    } else {
        label
    };
    let status = ui.add(egui::Label::new(RichText::new(shown).size(13.).color(color)).truncate());
    ui.ctx().accesskit_node_builder(status.id, |node| {
        node.set_role(egui::accesskit::Role::Status);
        node.set_live(egui::accesskit::Live::Polite);
        node.set_label(label);
        node.set_description(detail);
    });
    status.on_hover_text(detail);
}
