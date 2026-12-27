//! Load checkpoints and prepare restored documents before binding an editor.
//! The application keeps the old checkpoint intact until delivery of the
//! complete session, including on an early window close.
use super::*;
use crate::document::ConflictHandling;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
};

#[derive(Default)]
struct Progress {
    total: AtomicUsize,
    done: AtomicUsize,
}

pub(super) struct RecoveredCopy {
    name: String,
    reason: String,
}

struct Recovered {
    session: DocumentSession,
    copies: HashMap<u64, RecoveredCopy>,
    reopen: Vec<PathBuf>,
    warnings: usize,
    conflicts: usize,
}

impl Recovered {
    fn load(
        store: &RecoveryStore,
        progress: &Progress,
        candidates: &[PathBuf],
    ) -> Result<Self, String> {
        let mut session = DocumentSession::default();
        let mut copies = HashMap::new();
        let mut warnings = 0;
        let mut conflicts = 0;
        store.restore_entries(|entry, total| {
            progress.total.store(total, Ordering::Relaxed);
            let name = entry
                .path
                .as_deref()
                .and_then(Path::file_name)
                .map(|name| name.to_string_lossy().into_owned());
            let mut outcome = Document::recover_with(
                entry.path,
                entry.content,
                entry.base_content,
                entry.encoding.as_deref(),
                entry.line_ending.as_deref(),
                session.next_untitled_number(),
                ConflictHandling::Review,
            );
            conflicts += outcome.conflicts;
            if let Some(message) = outcome.warning {
                warnings += 1;
                if outcome.document.path.is_none() {
                    // A recovered deletion is still a draft, not the empty
                    // initial placeholder that opening a file can remove.
                    outcome.document.dirty = true;
                    copies.insert(
                        outcome.document.id(),
                        RecoveredCopy {
                            name: name.unwrap_or_else(|| "原文件".into()),
                            reason: message,
                        },
                    );
                }
            }
            let id = session.insert(outcome.document);
            progress.done.fetch_add(1, Ordering::Relaxed);
            id
        })?;
        if let Some(first) = session.documents().first() {
            session.activate(first.id());
        }
        #[cfg(not(test))]
        if warnings > 0 {
            diagnostics::append_event(
                "WARN",
                &format!("Draft recovery produced {warnings} warning(s)"),
            )
            .ok();
        }
        Ok(Self {
            // Resolve aliases and check for moved files before handing the session to the UI.
            reopen: opening::remaining_session_paths(&session, candidates),
            session,
            copies,
            warnings,
            conflicts,
        })
    }
}

pub(super) struct Startup {
    files: Vec<PathBuf>,
    worker: JoinHandle<(RecoveryStore, Result<Recovered, String>)>,
    progress: Arc<Progress>,
}

impl Startup {
    pub(super) fn show(&self, ui: &mut Ui, palette: AppPalette) {
        use egui::accesskit::{Live, Role};
        let count = self.progress.total.load(Ordering::Relaxed);
        let completed = self.progress.done.load(Ordering::Relaxed).min(count);
        let activity = if count == 0 {
            "正在读取本地草稿…".to_owned()
        } else {
            format!("正在恢复草稿  {completed} / {count}")
        };
        CentralPanel::default()
            .frame(egui::Frame::new().fill(palette.canvas))
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.5 - 88.).max(18.));
                    let (icon, _) = ui.allocate_exact_size(Vec2::splat(48.), egui::Sense::hover());
                    paint_app_icon(
                        ui.painter(),
                        icon.shrink(3.),
                        AppIcon::Brand,
                        palette.accent,
                    );
                    ui.add_space(7.);
                    let label = ui.label(
                        RichText::new(&activity)
                            .strong()
                            .size(19.)
                            .color(palette.text),
                    );
                    ui.ctx().accesskit_node_builder(label.id, |node| {
                        node.set_role(Role::Status);
                        node.set_label(activity);
                        node.set_live(Live::Polite);
                    });
                    ui.add_space(10.);
                    if count > 0 {
                        ui.add(
                            egui::ProgressBar::new(completed as f32 / count as f32)
                                .desired_width(256.)
                                .desired_height(6.)
                                .fill(palette.accent),
                        );
                    } else {
                        ui.add(egui::Spinner::new().size(18.).color(palette.accent));
                    }
                    ui.add_space(12.);
                    ui.label(
                        RichText::new("原有备份已保留。现在关闭窗口，下次启动会重新恢复。")
                            .size(13.)
                            .color(palette.secondary),
                    );
                });
            });
    }
}

impl RuporaApp {
    pub(super) fn recovery_copy_bar(&mut self, root: &mut Ui) {
        let Some(id) = self.session.active_id() else {
            return;
        };
        let Some(copy) = self.recovered_copies.get(&id) else {
            return;
        };
        let palette = app_palette(self.state.dark);
        let mut save = false;
        let mut dismiss = false;
        Panel::top(egui::Id::new(("recovered-copy", id)))
            .frame(
                egui::Frame::new()
                    .fill(palette.accent_soft)
                    .inner_margin(Margin::symmetric(16, 8)),
            )
            .show(root, |ui| {
                let title = format!("已恢复为未命名副本，无法关联「{}」。", copy.name);
                let label = ui
                    .add(egui::Label::new(RichText::new(&title).color(palette.accent)).truncate())
                    .on_hover_text(&copy.reason);
                ui.ctx().accesskit_node_builder(label.id, |node| {
                    node.set_label(title);
                    node.set_description(copy.reason.as_str());
                    node.set_live(egui::accesskit::Live::Polite);
                });
                ui.horizontal_wrapped(|ui| {
                    save = ui.button("另存为…").command_clicked();
                    dismiss = ui.button("知道了").command_clicked();
                });
            });
        if save {
            self.save_active(true);
        } else if dismiss {
            self.recovered_copies.remove(&id);
            self.refocus_editor();
        }
    }

    pub(super) fn start_recovery(&mut self, files: Vec<PathBuf>) {
        let Some(store) = self.recovery_store.startup_reader() else {
            self.finish_startup(files, Ok(None));
            return;
        };
        let progress = Arc::new(Progress::default());
        let candidates = if files.is_empty() {
            self.state.session_files.as_slice()
        } else {
            &[]
        };
        let paths = candidates.to_vec();
        let worker_progress = progress.clone();
        let worker = thread::Builder::new()
            .name("restore-drafts".into())
            .spawn(move || {
                let result = Recovered::load(&store, &worker_progress, &paths);
                (store, result)
            });
        match worker {
            Ok(worker) => {
                self.startup = Some(Startup {
                    files,
                    worker,
                    progress,
                })
            }
            Err(_) => {
                // The store is still available if the OS cannot spawn a thread.
                let result = Recovered::load(&self.recovery_store, &progress, candidates);
                self.finish_startup(files, result.map(Some));
            }
        }
    }

    // There are no document widgets under the loading screen. Pointer and
    // accessibility actions on it cannot be replayed over the eventual file.
    pub(super) fn hold_startup_input(&mut self, ctx: &Context, raw: &mut egui::RawInput) {
        raw.events.retain(|event| {
            matches!(
                event,
                egui::Event::Key { .. }
                    | egui::Event::Text(_)
                    | egui::Event::Ime(_)
                    | egui::Event::Cut
                    | egui::Event::Paste(_)
                    | egui::Event::Copy
                    | egui::Event::WindowFocused(_)
            )
        });
        let close = raw.viewport().close_requested();
        let input = !raw.dropped_files.is_empty()
            || raw
                .events
                .iter()
                .any(|e| !matches!(e, egui::Event::WindowFocused(_)));
        if input || (!self.ordered_raw_input.is_empty() && (!raw.events.is_empty() || close)) {
            self.enqueue_ordered_raw_input(ctx, raw.take());
            if close {
                defer_close(ctx);
                raw.viewports
                    .get_mut(&raw.viewport_id)
                    .unwrap()
                    .events
                    .clear();
            }
        }
    }

    pub(super) fn poll_recovery(&mut self, ctx: &Context) {
        if ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        if !self
            .startup
            .as_ref()
            .is_some_and(|s| s.worker.is_finished())
        {
            ctx.request_repaint_after(Duration::from_millis(25));
            return;
        }
        let job = self.startup.take().unwrap();
        let result = match job.worker.join() {
            Ok((store, result)) => {
                self.recovery_store = store;
                result.map(Some)
            }
            Err(_) => Err("恢复草稿时发生错误，原有备份已保留。请重新启动。".to_owned()),
        };
        self.finish_startup(job.files, result);
        self.ordered_shell_pending = !self.ordered_raw_input.is_empty();
        ctx.request_repaint();
    }

    fn finish_startup(
        &mut self,
        files: Vec<PathBuf>,
        recovered: Result<Option<Recovered>, String>,
    ) {
        let mut count = 0;
        let mut reopen = None;
        match recovered {
            Ok(Some(batch)) => {
                self.session = batch.session;
                self.recovered_copies = batch.copies;
                reopen = Some(batch.reopen);
                // A session made entirely of recovered tabs has no later
                // open result that could restore the last selected file.
                if files.is_empty()
                    && let Some(wanted) = &self.state.active_session_file
                    && let Some(doc) = self
                        .session
                        .documents()
                        .iter()
                        .find(|d| d.path.as_ref() == Some(wanted))
                {
                    self.session.activate(doc.id());
                }
                count = self.session.documents().len();
                for doc in self.session.documents() {
                    if doc.awaiting_review() {
                        self.external_changes
                            .mark_save_conflict(doc.id(), !doc.needs_recreation());
                    }
                }
                if count > 0 {
                    self.status = format!("已恢复 {count} 篇草稿");
                    if batch.warnings > 0 {
                        self.status
                            .push_str(&format!(" · {} 条提醒", batch.warnings));
                    }
                    if batch.conflicts > 0 {
                        self.status
                            .push_str(&format!(" · {} 处冲突", batch.conflicts));
                    }
                }
            }
            Err(error) => {
                self.status.clone_from(&error);
                self.recovery_error = Some(error);
            }
            Ok(None) => {}
        }
        // The user typed over a loading panel, before seeing the restored
        // selection or any files requested at launch. Keep their packets
        // separate from the input normally routed into a just-opened file.
        let early_typing = self.ordered_raw_input.iter().any(|raw| {
            raw.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Text(_)
                        | egui::Event::Paste(_)
                        | egui::Event::Ime(
                            egui::ImeEvent::Commit(_) | egui::ImeEvent::Preedit { .. }
                        )
                )
            })
        });
        let pending = early_typing.then(|| std::mem::take(&mut self.ordered_raw_input));
        if !files.is_empty() {
            self.open_paths(files);
        } else if let Some(paths) = reopen {
            self.restore_session_paths(count, paths);
        } else {
            self.restore_session(count);
        }
        if let Some(pending) = pending {
            self.ordered_raw_input = pending;
            self.opening.keep_current_tab();
            if self.state.view_mode == ViewMode::Preview {
                self.state.view_mode = ViewMode::Hybrid;
            }
            if !self.initial_placeholder() {
                self.new_document();
            }
            self.status = "恢复期间输入的文字已保留在新草稿中".into();
        } else if self.session.documents().is_empty() {
            self.new_document();
        }
        self.restore_active_view_state();
        if self
            .session
            .active()
            .is_some_and(|doc| doc.path.is_none() && doc.content.is_empty())
        {
            self.refocus_editor();
        }
        self.next_recovery_write = Instant::now() + RECOVERY_INTERVAL;
    }
}

#[cfg(test)]
#[test]
fn losing_the_recovery_worker_does_not_authorize_checkpoint_deletion() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("recovery.json");
    let original = "untouched";
    std::fs::write(&path, original).unwrap();
    let mut app = RuporaApp::from_state(
        PersistedState::default(),
        RecoveryStore::at(path.clone()),
        None,
        ExtensionRegistry::disabled(root.path().join("extensions.json")),
        None,
    );
    let reader = app.recovery_store.startup_reader().unwrap();
    app.startup = Some(Startup {
        files: vec![],
        worker: thread::spawn(move || {
            drop(reader);
            panic!("simulated recovery failure")
        }),
        progress: Arc::default(),
    });
    let ctx = Context::default();
    let timeout = Instant::now() + Duration::from_secs(5);
    while app.startup.is_some() {
        app.poll_recovery(&ctx);
        assert!(Instant::now() < timeout);
        thread::yield_now();
    }
    assert!(app.initial_placeholder());
    assert!(app.recovery_error.unwrap().contains("已保留"));
    assert!(app.recovery_store.clear().is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), original);
}
