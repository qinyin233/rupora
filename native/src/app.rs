use crate::background::{BackgroundEvent, BackgroundTasks, ExtensionJobResult};
#[cfg(test)]
use crate::wysiwyg::*;
use crate::{
    app_state::{AppCommand, KeyBindings, PersistedState, ShortcutAction, ViewMode},
    diagnostics,
    document::{Document, DocumentSnapshot, EditKind, TextEncoding},
    editing::{self, MarkdownCommand, char_to_byte},
    editor::{
        EditorBookmark, EditorCommand, EditorOptions, EditorSurface, cursor_range_to_char_range,
    },
    export,
    extensions::ExtensionRegistry,
    external_changes::{ExternalChanges, ExternalEvent, ExternalResolution},
    instance::InstanceCoordinator,
    markdown,
    native_preview::decode_local_resource_path,
    presentation::*,
    recovery::{RecoveryEntry, RecoveryStore},
    session::{DocumentSession, SnapshotApplyError},
    table::{self, MarkdownTable},
    updater::{self, UpdateStatus},
    workspace::{Workspace, WorkspaceEntry},
};
#[cfg(test)]
use eframe::egui::{FontDefinitions, FontFamily};
use eframe::{
    CreationContext, Frame, Storage,
    egui::{
        self, Align, Button, CentralPanel, Context, Key, Layout, Margin, Panel, RichText,
        ScrollArea, TextEdit, Ui, Vec2, ViewportCommand,
        text::{CCursor, CCursorRange},
    },
};
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
#[cfg(test)]
use std::sync::Arc;
use std::{
    collections::{HashSet, VecDeque},
    fs,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

mod shell;

const APP_STATE_KEY: &str = "rupora-native-state";
const UI_EXPERIENCE_KEY: &str = "rupora-native-ui-experience";
const CURRENT_UI_EXPERIENCE: u32 = 3;

fn restore_persisted_state(storage: Option<&dyn Storage>) -> PersistedState {
    let mut state: PersistedState = storage
        .and_then(|storage| eframe::get_value(storage, APP_STATE_KEY))
        .unwrap_or_default();
    let ui_experience = storage
        .and_then(|storage| eframe::get_value::<u32>(storage, UI_EXPERIENCE_KEY))
        .unwrap_or_default();
    if ui_experience < CURRENT_UI_EXPERIENCE {
        state.view_mode = ViewMode::Hybrid;
        state.show_outline = false;
    }
    state
}

struct TableEditorState {
    snapshot: DocumentSnapshot,
    table: MarkdownTable,
}

// TextEdit owns keyboard/IME semantics. Each stage lets it consume a prefix,
// then applies one app command. A stage is acknowledged only after rendering
// the editor, since eframe also calls logic while a window is hidden.
const MAX_ORDERED_INPUT_PASSES: usize = 8;

enum InputShortcut {
    App(ShortcutAction),
    Escape,
    FindNext(bool),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FindField {
    Query,
    Replacement,
}

impl FindField {
    fn id(self) -> egui::Id {
        egui::Id::new(match self {
            Self::Query => "find-query",
            Self::Replacement => "replace-query",
        })
    }
}

struct OrderedInputStage {
    events: Vec<egui::Event>,
    command: Option<InputShortcut>,
}

struct OrderedInputPass {
    document_id: u64,
    remaining: VecDeque<egui::Event>,
    stage: Option<OrderedInputStage>,
    last_pass: Option<(u64, usize)>,
    cursor: Option<CCursorRange>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputGroup {
    Keyboard,
    Pointer,
    Standalone,
}

fn is_editor_event(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Key { .. }
            | egui::Event::PointerMoved(_)
            | egui::Event::Text(_)
            | egui::Event::Paste(_)
            | egui::Event::Copy
            | egui::Event::Cut
            | egui::Event::Ime(_)
    )
}

fn has_pointer_gesture(raw: &egui::RawInput) -> bool {
    raw.events.iter().any(|event| {
        matches!(
            event,
            egui::Event::PointerButton { .. } | egui::Event::Touch { .. }
        )
    })
}

// egui hit-tests the last pointer position in a frame, and a press and release
// in the same frame cannot start a drag. Keep ordinary clicks together.
fn has_batched_drag(ctx: &Context, events: &[egui::Event]) -> bool {
    use egui::{Event, PointerButton::Primary};

    if events.len() < 2
        || !events.iter().any(|event| {
            matches!(
                event,
                Event::PointerButton {
                    button: Primary,
                    ..
                }
            )
        })
    {
        return false;
    }
    let mut origin = ctx.input(|input| {
        let pointer = &input.pointer;
        pointer
            .press_origin()
            .filter(|_| pointer.primary_down() && !pointer.is_decidedly_dragging())
    });
    let threshold = ctx.options(|options| options.input_options.max_click_dist);
    for event in events {
        match event {
            Event::PointerButton {
                button: Primary,
                pos,
                pressed,
                ..
            } => {
                origin = pressed.then_some(*pos);
            }
            Event::PointerMoved(pos)
                if origin.is_some_and(|start| start.distance(*pos) > threshold) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn defer_close(ctx: &Context) {
    // eframe reads the close flag before calling raw_input_hook.
    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(ViewportCommand::Focus);
}

/// Keep clicks intact, but never let a later click change the owner
/// of earlier typing. egui derives pointer and focus state before running UI.
fn split_native_input(
    raw: &mut egui::RawInput,
    previous_focused: bool,
    classify: impl Fn(&egui::Event, bool) -> InputGroup,
) -> VecDeque<egui::RawInput> {
    let explicit_focus = raw
        .events
        .iter()
        .any(|event| matches!(event, egui::Event::WindowFocused(_)));
    let mut focused = if explicit_focus {
        previous_focused
    } else {
        raw.focused
    };
    let mut remaining: VecDeque<_> = std::mem::take(&mut raw.events).into();
    let mut groups: Vec<(Vec<egui::Event>, bool)> = Vec::new();
    let mut previous = InputGroup::Standalone;
    while let Some(event) = remaining.pop_front() {
        // Subsequent keyboard runs will be classified again on delivery,
        // once the preceding gesture has established their actual focus.
        let group = classify(
            &event,
            groups.is_empty() || (groups.len() == 1 && previous == InputGroup::Keyboard),
        );
        if group != InputGroup::Standalone && group == previous {
            let (events, _) = groups.last_mut().expect("previous input group");
            events.push(event);
            continue;
        }
        previous = group;
        if let egui::Event::WindowFocused(next) = &event {
            focused = *next;
        }
        let clear_before_commit = matches!(&event,
            egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }
                | egui::ImeEvent::Commit(text)) if text.is_empty())
            && matches!(remaining.front(),
                Some(egui::Event::Ime(egui::ImeEvent::Commit(text))) if !text.is_empty());
        let mut events = vec![event];
        if clear_before_commit {
            events.push(remaining.pop_front().expect("candidate after clear"));
        }
        groups.push((events, focused));
    }

    // Aggregate native effects have no position within the event list. Apply
    // them once, after all preceding text has reached the editor UI.
    let needs_terminal = !raw.dropped_files.is_empty()
        || !raw.hovered_files.is_empty()
        || raw
            .viewports
            .values()
            .any(|viewport| !viewport.events.is_empty())
        || focused != raw.focused;
    let terminal = needs_terminal.then(|| {
        let terminal = raw.take();
        raw.hovered_files.clear();
        raw.screen_rect = terminal.screen_rect;
        raw.safe_area_insets = terminal.safe_area_insets;
        raw.max_texture_side = terminal.max_texture_side;
        terminal
    });
    let mut packets = VecDeque::new();
    for (events, focused) in groups {
        let mut packet = raw.clone();
        packet.events = events;
        packet.focused = focused;
        if let Some(viewport) = packet.viewports.get_mut(&packet.viewport_id)
            && viewport.focused.is_some()
        {
            viewport.focused = Some(focused);
        }
        packets.push_back(packet);
    }
    if let Some(terminal) = terminal {
        packets.push_back(terminal);
    }
    packets
}

pub struct RuporaApp {
    editor_surface: EditorSurface,
    session: DocumentSession,
    state: PersistedState,
    status: String,
    allow_close: bool,
    discard_recovery_on_exit: bool,
    recovery_store: RecoveryStore,
    last_recovery_write: Instant,
    recovery_error_reported: bool,
    find_open: bool,
    find_query: String,
    replace_query: String,
    find_match_case: bool,
    find_focus_requested: Option<FindField>,
    workspace: Option<Workspace>,
    external_changes: ExternalChanges,
    command_palette_open: bool,
    command_query: String,
    command_focus_requested: bool,
    shortcut_settings_open: bool,
    external_diff_view: Option<String>,
    table_editor: Option<TableEditorState>,
    instance_coordinator: Option<InstanceCoordinator>,
    background: BackgroundTasks,
    about_open: bool,
    ordered_input_pass: Option<OrderedInputPass>,
    ordered_input_budget: Option<NonZeroUsize>,
    ordered_raw_input: VecDeque<egui::RawInput>,
    ordered_shell_pending: bool,
    resume_focus: Option<egui::Id>,
    replaying_input: bool,
    ordered_pointer_barrier: bool,
    replayed_close: bool,
}

impl RuporaApp {
    pub fn new(creation_context: &CreationContext<'_>) -> Self {
        let startup_files = std::env::args_os()
            .skip(1)
            .map(PathBuf::from)
            .filter(|path| path.is_file())
            .collect();
        Self::build(creation_context, startup_files, None)
    }

    pub fn new_with_instance(
        creation_context: &CreationContext<'_>,
        startup_files: Vec<PathBuf>,
        instance_coordinator: InstanceCoordinator,
    ) -> Self {
        Self::build(creation_context, startup_files, Some(instance_coordinator))
    }

    fn build(
        creation_context: &CreationContext<'_>,
        startup_files: Vec<PathBuf>,
        instance_coordinator: Option<InstanceCoordinator>,
    ) -> Self {
        install_fonts(&creation_context.egui_ctx);
        egui_extras::install_image_loaders(&creation_context.egui_ctx);
        let state = restore_persisted_state(creation_context.storage);
        apply_theme(&creation_context.egui_ctx, state.dark);
        let recovery_store = RecoveryStore::for_app("RUPORA");
        let recovered_entries = recovery_store.load();
        let workspace = state
            .workspace_root
            .as_ref()
            .and_then(|root| Workspace::open(root.clone()).ok());
        let extension_path = eframe::storage_dir("RUPORA")
            .unwrap_or_else(std::env::temp_dir)
            .join("extensions.json");
        let (extension_registry, extension_error) =
            match ExtensionRegistry::load(extension_path.clone()) {
                Ok(registry) => (registry, None),
                Err(error) => (ExtensionRegistry::disabled(extension_path), Some(error)),
            };

        let mut app = Self::from_state(
            state,
            recovery_store,
            workspace,
            extension_registry,
            instance_coordinator,
        );
        if let Some(error) = extension_error {
            app.status = error;
        }

        let mut recovered_count = 0usize;
        match recovered_entries {
            Ok(entries) if !entries.is_empty() => {
                recovered_count = entries.len();
                let mut warning_count = 0usize;
                let mut conflict_count = 0usize;
                for entry in entries {
                    let RecoveryEntry {
                        path,
                        content,
                        base_content,
                        encoding,
                        line_ending,
                        ..
                    } = entry;
                    let outcome = Document::recover(
                        path,
                        content,
                        base_content,
                        encoding.as_deref(),
                        line_ending.as_deref(),
                        app.session.next_untitled_number(),
                    );
                    conflict_count += outcome.conflicts;
                    if let Some(warning) = outcome.warning {
                        warning_count += 1;
                        diagnostics::append_event("WARN", &warning).ok();
                    }
                    app.session.insert(outcome.document);
                }
                app.session.activate(app.session[0].id());
                app.status = format!(
                    "已恢复 {recovered_count} 个未保存文档；{warning_count} 项需要注意；{conflict_count} 处合并冲突"
                );
            }
            Ok(_) => {}
            Err(error) => {
                app.status = error;
                app.recovery_error_reported = true;
            }
        }

        if !startup_files.is_empty() {
            app.open_paths(startup_files);
        } else {
            let recovered_active = app.session.active_id();
            let session_files = app
                .session
                .restorable_files(app.state.session_files.iter().cloned());
            if !session_files.is_empty() {
                let documents_before = app.session.documents().len();
                app.open_paths(session_files);
                if let Some(active_path) = app.state.active_session_file.as_ref()
                    && let Some(index) = app
                        .session
                        .documents()
                        .iter()
                        .position(|document| document.path.as_ref() == Some(active_path))
                {
                    app.activate_document(index);
                } else if let Some(recovered_active) = recovered_active
                    && let Some(index) = app.session.index_of(recovered_active)
                {
                    app.activate_document(index);
                }
                let reopened = app
                    .session
                    .documents()
                    .len()
                    .saturating_sub(documents_before);
                app.status = if recovered_count > 0 {
                    format!(
                        "已恢复 {recovered_count} 个未保存文档，并重新打开 {reopened} 个会话文档"
                    )
                } else {
                    format!("已恢复上次会话（{reopened} 个文档）")
                };
            }
        }
        if app.session.documents().is_empty() {
            app.new_document();
        }
        app.restore_active_view_state();
        app
    }

    fn from_state(
        state: PersistedState,
        recovery_store: RecoveryStore,
        workspace: Option<Workspace>,
        extension_registry: ExtensionRegistry,
        instance_coordinator: Option<InstanceCoordinator>,
    ) -> Self {
        Self {
            editor_surface: EditorSurface::default(),
            session: DocumentSession::default(),
            state,
            status: String::new(),
            allow_close: false,
            discard_recovery_on_exit: false,
            recovery_store,
            last_recovery_write: Instant::now(),
            recovery_error_reported: false,
            find_open: false,
            find_query: String::new(),
            replace_query: String::new(),
            find_match_case: false,
            find_focus_requested: None,
            workspace,
            external_changes: ExternalChanges::new(Instant::now()),
            command_palette_open: false,
            command_query: String::new(),
            command_focus_requested: false,
            shortcut_settings_open: false,
            external_diff_view: None,
            table_editor: None,
            instance_coordinator,
            background: BackgroundTasks::new(extension_registry),
            about_open: false,
            ordered_input_pass: None,
            ordered_input_budget: None,
            ordered_raw_input: VecDeque::new(),
            ordered_shell_pending: false,
            resume_focus: None,
            replaying_input: false,
            ordered_pointer_barrier: false,
            replayed_close: false,
        }
    }

    fn store_active_view_state(&mut self) {
        let Some(document) = self.session.active() else {
            return;
        };
        self.editor_surface.remember(document.id());
        let view = self.editor_surface.bookmark();
        if let Some(path) = document.path.as_ref() {
            if let Some(cursor) = view.cursor {
                self.state
                    .cursor_positions
                    .insert(path.clone(), cursor.primary.index.0);
            }
            self.state
                .scroll_positions
                .insert(path.clone(), view.scroll_ratio);
        }
    }

    fn restore_active_view_state(&mut self) {
        let document = self.session.active();
        let path = document.and_then(|document| document.path.as_ref());
        let fallback = EditorBookmark {
            cursor: path
                .and_then(|path| self.state.cursor_positions.get(path))
                .map(|at| CCursorRange::one(CCursor::new(*at))),
            scroll_ratio: path
                .and_then(|path| self.state.scroll_positions.get(path))
                .copied()
                .unwrap_or(0.0),
        };
        self.editor_surface.bind_document(document, fallback);
    }

    fn activate_document(&mut self, index: usize) {
        let Some(document) = self.session.documents().get(index) else {
            return;
        };
        let id = document.id();
        if self.session.active_id() == Some(id) {
            return;
        }
        self.store_active_view_state();
        self.session.activate(id);
        self.restore_active_view_state();
    }

    fn new_document(&mut self) {
        self.store_active_view_state();
        self.session.new_document();
        self.restore_active_view_state();
        self.status = "已新建文档".to_owned();
    }

    fn open_dialog(&mut self) {
        let paths = FileDialog::new()
            .add_filter("Markdown", &["md", "markdown", "mdown", "mkd"])
            .add_filter("Text", &["txt"])
            .pick_files();
        if let Some(paths) = paths {
            self.open_paths(paths);
        }
    }

    fn open_folder_dialog(&mut self) {
        if let Some(path) = FileDialog::new().pick_folder() {
            self.open_workspace(path);
        }
    }

    fn open_workspace(&mut self, path: PathBuf) {
        match Workspace::open(path.clone()) {
            Ok(workspace) => {
                let mut notices = Vec::new();
                if workspace.truncated {
                    notices.push("文件过多，列表已截断".to_owned());
                }
                if workspace.skipped_directories > 0 {
                    notices.push(format!(
                        "已跳过 {} 个不可读目录",
                        workspace.skipped_directories
                    ));
                }
                let suffix = (!notices.is_empty()).then(|| format!("（{}）", notices.join("；")));
                self.workspace = Some(workspace);
                self.state.workspace_root = Some(path.clone());
                self.state.show_sidebar = true;
                self.status = format!(
                    "已打开工作区：{}{}",
                    path.display(),
                    suffix.as_deref().unwrap_or_default()
                );
            }
            Err(error) => self.show_error("打开工作区失败", &error),
        }
    }

    fn open_paths(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        for path in paths {
            if !is_markdown_path(&path) {
                self.status = format!("已忽略非 Markdown 文件：{}", path.display());
                continue;
            }

            if let Some(id) = self.session.document_id_for_path(&path) {
                self.activate_document(self.session.index_of(id).expect("session document exists"));
                continue;
            }

            match Document::open(&path) {
                Ok(document) => {
                    self.status =
                        format!("已打开：{} · {}", path.display(), document.encoding.label());
                    // Match the path stored in the session, including relative opens.
                    let recent = document.path.clone().unwrap_or(path);
                    self.remove_initial_placeholder();
                    self.store_active_view_state();
                    self.session.insert(document);
                    self.restore_active_view_state();
                    self.remember_recent(recent);
                }
                Err(error) => self.show_error("打开失败", &error),
            }
        }
    }

    fn remove_initial_placeholder(&mut self) {
        if self.ordered_input_pass.is_some() {
            return;
        }
        if self.session.documents().len() == 1 {
            let document = &self.session[0];
            if document.path.is_none() && !document.dirty && document.content.is_empty() {
                self.editor_surface.forget(self.session[0].id());
                self.session.remove(self.session[0].id());
            }
        }
    }

    fn remember_recent(&mut self, path: PathBuf) {
        self.state.recent_files.retain(|existing| existing != &path);
        self.state.recent_files.insert(0, path);
        self.state.recent_files.truncate(12);
    }

    fn save_active(&mut self, force_dialog: bool) {
        self.save_active_with_encoding(force_dialog, None);
    }

    fn save_active_with_encoding(&mut self, force_dialog: bool, encoding: Option<TextEncoding>) {
        let Some(index) = self.session.active_index() else {
            return;
        };

        let needs_path = self.session[index].path.is_none() || force_dialog || encoding.is_some();
        let selected_path = needs_path
            .then(|| {
                let title = self.session[index].title();
                FileDialog::new()
                    .set_title(if encoding.is_some() {
                        "另存为 UTF-8"
                    } else {
                        "另存为"
                    })
                    .add_filter("Markdown", &["md", "markdown"])
                    .set_file_name(title)
                    .save_file()
            })
            .flatten();

        if needs_path && selected_path.is_none() {
            return;
        }

        let overwrite_external = if !needs_path {
            match self.session[index].has_external_changes() {
                Ok(true) => {
                    self.external_changes
                        .mark_conflict(self.session[index].id());
                    let path = self.session[index]
                        .path
                        .as_deref()
                        .map(Path::display)
                        .map(|display| display.to_string())
                        .unwrap_or_default();
                    let confirmed = MessageDialog::new()
                        .set_level(MessageLevel::Warning)
                        .set_title("检测到外部修改")
                        .set_description(format!(
                            "{path}\n\n文件已被其他程序修改。确定用 RUPORA 中的内容覆盖吗？"
                        ))
                        .set_buttons(MessageButtons::YesNo)
                        .show()
                        == MessageDialogResult::Yes;
                    if !confirmed {
                        return;
                    }
                    true
                }
                Ok(false) => false,
                Err(error) => {
                    self.show_error("保存前检查失败", &error);
                    return;
                }
            }
        } else {
            true
        };

        let result = if let Some(path) = selected_path {
            self.save_to_selected_path(index, path, encoding)
        } else {
            self.session[index].save(overwrite_external)
        };

        match result {
            Ok(()) => {
                let document = &self.session[index];
                self.status = format!(
                    "已保存：{} · {} · {}",
                    document
                        .path
                        .as_deref()
                        .map(Path::display)
                        .map(|display| display.to_string())
                        .unwrap_or_else(|| document.title()),
                    document.encoding.label(),
                    document.line_ending.label()
                );
                if let Some(path) = document.path.clone() {
                    self.remember_recent(path);
                }
                self.external_changes.forget(self.session[index].id());
                // A crash before the next timer must not restore the pre-save draft.
                self.save_recovery_snapshot();
            }
            Err(error) => self.show_error("保存失败", &error),
        }
    }

    fn save_to_selected_path(
        &mut self,
        index: usize,
        path: PathBuf,
        encoding: Option<TextEncoding>,
    ) -> Result<(), String> {
        // The native save dialog confirms replacement of an existing file.
        // An absent target must still reject a creator racing the actual write.
        let overwrite_existing = path
            .try_exists()
            .map_err(|error| format!("无法检查保存目标 {}：{error}", path.display()))?;
        if let Some(encoding) = encoding {
            self.session[index].save_as_with_encoding(path, overwrite_existing, encoding)
        } else {
            self.session[index].save_as(path, overwrite_existing)
        }
    }

    fn export_html(&mut self) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        let document = &self.session[index];
        let default_name = document
            .title()
            .trim_end_matches(".markdown")
            .trim_end_matches(".md")
            .to_owned()
            + ".html";
        let Some(path) = FileDialog::new()
            .add_filter("HTML", &["html", "htm"])
            .set_file_name(default_name)
            .save_file()
        else {
            return;
        };

        let output =
            markdown::render_html_document(&document.content, &document.title(), self.state.dark);
        let resource_base = self.preview_base_path(index);
        let images = match export::load_local_images(&document.content, Some(&resource_base)) {
            Ok(images) => images,
            Err(error) => {
                self.show_error("导出失败", &error);
                return;
            }
        };
        let output = match export::embed_local_images(&output, &images) {
            Ok(output) => output,
            Err(error) => {
                self.show_error("导出失败", &error);
                return;
            }
        };
        match export::write_html(&path, &output) {
            Ok(()) => self.status = format!("已导出 HTML：{}", path.display()),
            Err(error) => self.show_error("导出失败", &error),
        }
    }

    fn export_pdf(&mut self) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        let document = &self.session[index];
        let default_name = document
            .title()
            .trim_end_matches(".markdown")
            .trim_end_matches(".md")
            .to_owned()
            + ".pdf";
        let Some(path) = FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_file_name(default_name)
            .save_file()
        else {
            return;
        };
        let html =
            markdown::render_html_document(&document.content, &document.title(), self.state.dark);
        let resource_base = self.preview_base_path(index);
        let images = match export::load_local_images(&document.content, Some(&resource_base)) {
            Ok(images) => images,
            Err(error) => {
                self.show_error("PDF 导出失败", &error);
                return;
            }
        };
        match export::write_pdf(&path, &html, &images) {
            Ok(()) => self.status = format!("已导出 PDF：{}", path.display()),
            Err(error) => self.show_error("PDF 导出失败", &error),
        }
    }

    fn print_active(&mut self) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        let document = &self.session[index];
        let html =
            markdown::render_html_document(&document.content, &document.title(), self.state.dark);
        let resource_base = self.preview_base_path(index);
        let images = match export::load_local_images(&document.content, Some(&resource_base)) {
            Ok(images) => images,
            Err(error) => {
                self.show_error("打印失败", &error);
                return;
            }
        };
        match export::print_html(&html, &images) {
            Ok(path) => self.status = format!("已提交系统打印任务：{}", path.display()),
            Err(error) => self.show_error("打印失败", &error),
        }
    }

    fn insert_text(&mut self, text: &str, kind: EditKind) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        let selection = self.active_selection(index);
        let cursor = selection.start + text.chars().count();
        self.session[index].edit(kind, Some(selection.clone()), |content| {
            let start = char_to_byte(content, selection.start);
            let end = char_to_byte(content, selection.end);
            content.replace_range(start..end, text);
            Some(cursor..cursor)
        });
        self.finish_document_edit(self.session[index].id(), Some(cursor..cursor));
        if self.state.view_mode == ViewMode::Preview {
            self.state.view_mode = ViewMode::Edit;
        }
    }

    fn insert_footnote(&mut self) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        let number = next_footnote_number(&self.session[index].content);
        let selection = self.active_selection(index);
        let reference = format!("[^{number}]");
        let cursor = selection.start + reference.chars().count();
        self.session[index].edit(EditKind::Format, Some(selection.clone()), |content| {
            let start = char_to_byte(content, selection.start);
            let end = char_to_byte(content, selection.end);
            content.replace_range(start..end, &reference);
            if !content.ends_with('\n') {
                content.push('\n');
            }
            content.push_str(&format!("\n[^{number}]: 脚注内容\n"));
            Some(cursor..cursor)
        });
        self.finish_document_edit(self.session[index].id(), Some(cursor..cursor));
        if self.state.view_mode == ViewMode::Preview {
            self.state.view_mode = ViewMode::Edit;
        }
        self.status = format!("已插入脚注 {number}");
    }

    fn insert_cross_reference(&mut self, label: &str, id: &str) {
        self.insert_text(&format!("[{label}](#{id})"), EditKind::Format);
        self.status = format!("已插入对“{label}”的交叉引用");
    }

    fn open_table_editor(&mut self) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        let cursor = self.active_selection(index).start;
        let cursor_byte = char_to_byte(&self.session[index].content, cursor);
        let table = table::find_table(&self.session[index].content, cursor_byte)
            .unwrap_or_else(|| table::new_table(cursor_byte));
        self.table_editor = Some(TableEditorState {
            snapshot: self.session[index].snapshot(),
            table,
        });
    }

    fn close_document(&mut self, index: usize) {
        if index >= self.session.documents().len() {
            return;
        }
        if self
            .ordered_input_pass
            .as_ref()
            .is_some_and(|pending| pending.document_id == self.session[index].id())
        {
            return;
        }
        if self.session[index].dirty {
            let document = &self.session[index];
            let name = document
                .path
                .as_deref()
                .map_or_else(|| document.title(), |path| path.display().to_string());
            match prompt_to_save(&name) {
                MessageDialogResult::Yes => {
                    self.activate_document(index);
                    self.save_active(false);
                    if self.session[index].dirty {
                        return;
                    }
                }
                MessageDialogResult::No => {}
                _ => return,
            }
        }

        let id = self.session[index].id();
        self.external_changes.forget(id);
        let was_active = self.session.active_index() == Some(index);
        self.store_active_view_state();
        self.editor_surface.forget(id);
        self.session.remove(id);
        if self.session.documents().is_empty() {
            self.new_document();
        } else if was_active {
            self.restore_active_view_state();
        }
        self.save_recovery_snapshot();
    }

    fn show_error(&mut self, title: &str, message: &str) {
        self.status = message.to_owned();
        diagnostics::append_event("ERROR", &format!("{title}: {message}")).ok();
        MessageDialog::new()
            .set_level(MessageLevel::Error)
            .set_title(title)
            .set_description(message)
            .set_buttons(MessageButtons::Ok)
            .show();
    }

    fn handle_shortcuts(&mut self, ctx: &Context) {
        if self.resume_ordered_input(ctx) {
            return;
        }
        let document_editing = ctx.memory(|memory| memory.focused()).is_none_or(|focused| {
            Some(focused) == self.editor_surface.widget_id()
                || TextEdit::load_state(ctx, focused).is_none()
        });
        if document_editing && self.can_defer_format_input(ctx) {
            // On its first focused pass egui cannot install TextEdit's focus
            // lock yet. Arrow keys still belong to this editor, not spatial
            // navigation to the adjacent preview or sidebar.
            ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
            if ctx.input(|input| {
                // Even a plain text prefix must be acknowledged by the editor
                // before a queued click or close can run in a hidden window.
                ((!self.ordered_raw_input.is_empty() || input.viewport().visible() == Some(false))
                    && !input.events.is_empty())
                    || input.events.iter().any(|event| {
                        self.input_shortcut_action(event, true).is_some()
                            || matches!(event, egui::Event::Ime(_))
                    })
            }) {
                let events = ctx.input_mut(|input| std::mem::take(&mut input.events));
                self.ordered_input_pass = Some(OrderedInputPass {
                    document_id: self.session.active_id().expect("focused document exists"),
                    remaining: events.into(),
                    stage: None,
                    last_pass: None,
                    cursor: self.editor_surface.bookmark().cursor,
                });
                self.resume_ordered_input(ctx);
                return;
            }
        }
        // A pointer/focus transition keeps the native route. Still remove and
        // execute individual app shortcuts in order: leaving Ctrl+K for
        // TextEdit invokes its unrelated delete-to-end-of-paragraph command.
        let actions = ctx.input_mut(|input| {
            let mut actions = Vec::new();
            input.events.retain(|event| {
                if let Some(action) = self.input_shortcut_action(event, document_editing) {
                    // Closing find returns focus to the active editor. A second
                    // Escape there would immediately deactivate its block.
                    let keep_native_escape =
                        matches!(action, InputShortcut::Escape) && !self.find_open;
                    actions.push(action);
                    keep_native_escape
                } else {
                    true
                }
            });
            actions
        });
        for action in actions {
            self.execute_shortcut_action(action);
        }
    }

    fn editor_owns_keyboard(&self, ctx: &Context) -> bool {
        self.ordered_input_pass.is_none()
            && self.session.active_id().is_some()
            && self.state.view_mode != ViewMode::Preview
            && self
                .editor_surface
                .widget_id()
                .is_some_and(|id| ctx.memory(|memory| memory.focused()) == Some(id))
            && self.find_focus_requested.is_none()
            && !self.command_palette_open
            && !self.shortcut_settings_open
            && self.external_diff_view.is_none()
            && self.table_editor.is_none()
            && !self.about_open
            && !egui::Popup::is_any_open(ctx)
            && ctx.input(|input| !input.pointer.any_down() && !input.any_touches())
    }

    fn can_defer_format_input(&self, ctx: &Context) -> bool {
        self.editor_owns_keyboard(ctx)
            && ctx.input(|input| {
                input.focused
                    && !input.viewport().close_requested()
                    && input.raw.dropped_files.is_empty()
                    && input.raw.hovered_files.is_empty()
                    && input.events.iter().all(is_editor_event)
            })
    }

    fn editor_input_command(&self, event: &egui::Event) -> Option<AppCommand> {
        let bindings = &self.state.key_bindings;
        [
            (bindings.redo.as_str(), AppCommand::Redo),
            ("Ctrl+Y", AppCommand::Redo),
            (bindings.undo.as_str(), AppCommand::Undo),
            (
                bindings.bold.as_str(),
                AppCommand::Format(MarkdownCommand::Bold),
            ),
            (
                bindings.italic.as_str(),
                AppCommand::Format(MarkdownCommand::Italic),
            ),
            (
                bindings.link.as_str(),
                AppCommand::Format(MarkdownCommand::Link),
            ),
        ]
        .into_iter()
        .find_map(|(binding, command)| event_matches_shortcut(event, binding).then_some(command))
    }

    fn input_shortcut_action(
        &self,
        event: &egui::Event,
        document_editing: bool,
    ) -> Option<InputShortcut> {
        if document_editing && let Some(command) = self.editor_input_command(event) {
            return Some(InputShortcut::App(ShortcutAction::Command(command)));
        }
        let bindings = &self.state.key_bindings;
        [
            (
                &bindings.save_as,
                ShortcutAction::Command(AppCommand::SaveAs),
            ),
            (&bindings.save, ShortcutAction::Command(AppCommand::Save)),
            (
                &bindings.open_folder,
                ShortcutAction::Command(AppCommand::OpenFolder),
            ),
            (
                &bindings.open_file,
                ShortcutAction::Command(AppCommand::Open),
            ),
            (
                &bindings.new_document,
                ShortcutAction::Command(AppCommand::New),
            ),
            (&bindings.command_palette, ShortcutAction::Palette),
            (&bindings.replace, ShortcutAction::Replace),
            (&bindings.find, ShortcutAction::Find),
        ]
        .into_iter()
        .find_map(|(binding, action)| {
            event_matches_shortcut(event, binding).then_some(InputShortcut::App(action))
        })
        .or({
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                match key {
                    Key::Escape => Some(InputShortcut::Escape),
                    Key::F3 => Some(InputShortcut::FindNext(!modifiers.shift)),
                    _ => None,
                }
            } else {
                None
            }
        })
    }

    fn execute_shortcut_action(&mut self, action: InputShortcut) {
        let action = match action {
            InputShortcut::Escape => {
                if self.command_palette_open {
                    self.command_palette_open = false;
                } else if self.find_open {
                    self.close_find();
                }
                return;
            }
            InputShortcut::FindNext(forward) => {
                self.find_match(forward);
                return;
            }
            InputShortcut::App(action) => action,
        };
        match action {
            ShortcutAction::Command(command) => self.execute(command),
            ShortcutAction::Find => self.open_find(FindField::Query),
            ShortcutAction::Replace => self.open_find(FindField::Replacement),
            ShortcutAction::Palette => {
                self.command_palette_open = true;
                self.command_focus_requested = true;
            }
        }
    }

    fn restore_ordered_input_budget(&mut self, ctx: &Context) {
        if let Some(budget) = self.ordered_input_budget.take() {
            ctx.options_mut(|options| options.max_passes = budget);
        }
    }

    fn enqueue_ordered_raw_input(&mut self, ctx: &Context, raw: egui::RawInput) {
        self.ordered_pointer_barrier |= has_pointer_gesture(&raw);
        let only_hover = |input: &egui::RawInput| {
            input
                .events
                .iter()
                .all(|event| matches!(event, egui::Event::PointerMoved(_)))
                && input.dropped_files.is_empty()
                && !input.viewport().close_requested()
        };
        if let Some(last) = self.ordered_raw_input.back_mut()
            && !self.ordered_pointer_barrier
            && ctx.input(|input| !input.pointer.any_down() && !input.any_touches())
            && last.focused == raw.focused
            && only_hover(last)
            && only_hover(&raw)
        {
            // Motion without buttons cannot edit or change keyboard ownership.
            // Retain its latest native state instead of one packet per repaint.
            *last = raw;
        } else {
            self.ordered_raw_input.push_back(raw);
        }
    }

    fn resume_ordered_input(&mut self, ctx: &Context) -> bool {
        let Some(pending) = self.ordered_input_pass.as_ref() else {
            return false;
        };
        let pass = (ctx.cumulative_frame_nr(), ctx.current_pass_index());
        if pending.last_pass == Some(pass) {
            return true;
        }
        let Some(index) = self.session.index_of(pending.document_id) else {
            self.status = "输入目标暂不可用，待处理文字已保留".to_owned();
            ctx.input_mut(|input| input.events.clear());
            return true;
        };
        let cursor = pending.cursor;
        if self.session.active_index() != Some(index) {
            self.activate_document(index);
            if let Some(cursor) = cursor {
                self.editor_surface.select_cursor(cursor);
            }
        }
        // Hidden passes do not register the widget with egui's focus system.
        // This prefix was received while the editor owned input, so restore its
        // focus before replaying it rather than acknowledging ignored text.
        if let Some(id) = self.editor_surface.widget_id() {
            ctx.memory_mut(|memory| {
                if !memory.has_focus(id) {
                    memory.request_focus(id);
                }
            });
        }
        let mut pending = self
            .ordered_input_pass
            .take()
            .expect("pending editor input");
        if pending.stage.is_none() {
            let mut events = Vec::new();
            let mut command = None;
            while let Some(event) = pending.remaining.pop_front() {
                // Capture the composition baseline only after TextEdit has
                // applied earlier ordinary input. Finish a candidate before
                // starting another composition, even in the same native batch.
                if matches!(event, egui::Event::Ime(_)) {
                    if !events.is_empty() {
                        pending.remaining.push_front(event);
                        break;
                    }
                    let clear_before_commit = matches!(&event,
                        egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }
                            | egui::ImeEvent::Commit(text)) if text.is_empty())
                        && matches!(pending.remaining.front(),
                            Some(egui::Event::Ime(egui::ImeEvent::Commit(text))) if !text.is_empty());
                    events.push(event);
                    if clear_before_commit {
                        events.push(
                            pending
                                .remaining
                                .pop_front()
                                .expect("candidate after clear"),
                        );
                    }
                    break;
                }
                if let Some(next) = self.input_shortcut_action(&event, true) {
                    // Escape must still reach TextEdit to cancel IME/focus.
                    if matches!(next, InputShortcut::Escape) {
                        events.push(event);
                    }
                    command = Some(next);
                    break;
                }
                events.push(event);
            }
            pending.stage = Some(OrderedInputStage { events, command });
        }
        let stage = pending.stage.as_ref().expect("stage prepared");
        ctx.input_mut(|input| input.events.clone_from(&stage.events));
        match stage.command.as_ref() {
            Some(InputShortcut::App(ShortcutAction::Command(AppCommand::Undo))) => {
                self.editor_surface.defer_history(false)
            }
            Some(InputShortcut::App(ShortcutAction::Command(AppCommand::Redo))) => {
                self.editor_surface.defer_history(true)
            }
            Some(InputShortcut::App(ShortcutAction::Command(AppCommand::Format(command)))) => {
                self.editor_surface.defer_format(*command)
            }
            _ => {} // Shell commands execute after the editor acknowledges the prefix.
        }
        pending.last_pass = Some(pass);
        self.ordered_input_pass = Some(pending);
        true
    }

    fn finish_ordered_input_stage(&mut self, ctx: &Context, document_id: u64) {
        let Some(pending) = &mut self.ordered_input_pass else {
            return;
        };
        if pending.document_id != document_id
            || pending.last_pass != Some((ctx.cumulative_frame_nr(), ctx.current_pass_index()))
        {
            return;
        }
        let Some(stage) = pending.stage.take() else {
            return;
        };
        pending.cursor = self.editor_surface.bookmark().cursor;
        if let Some(action) = stage.command.as_ref()
            && !matches!(
                action,
                InputShortcut::App(ShortcutAction::Command(
                    AppCommand::Undo | AppCommand::Redo | AppCommand::Format(_)
                ))
            )
        {
            let pending = self
                .ordered_input_pass
                .take()
                .expect("acknowledged shell barrier");
            if !pending.remaining.is_empty() {
                let mut suffix = ctx.input(|input| input.raw.clone());
                suffix.events = pending.remaining.into();
                self.ordered_raw_input.push_front(suffix);
            }
            self.execute_shortcut_action(stage.command.expect("shell command"));
            if self.session.active_id() != Some(document_id) {
                let cursor = self
                    .editor_surface
                    .bookmark()
                    .cursor
                    .unwrap_or_else(|| CCursorRange::one(CCursor::new(0)));
                self.editor_surface.select_cursor(cursor);
            }
            // Paint the new document/dialog once before returning its suffix
            // to native input routing. Its widget/focus may not exist yet.
            self.ordered_shell_pending = true;
            ctx.request_discard("establish focus after an input shell command");
            ctx.request_repaint();
            return;
        }
        if stage.command.is_none() && pending.remaining.is_empty() {
            self.ordered_input_pass = None;
            self.restore_ordered_input_budget(ctx);
            if !self.ordered_raw_input.is_empty() {
                ctx.request_repaint();
            }
        } else {
            ctx.request_discard("continue editor input in event order");
            // The per-frame pass cap is deliberate. The remaining stages stay
            // owned by this document and resume before any new native input.
            ctx.request_repaint();
        }
    }

    fn execute(&mut self, command: AppCommand) {
        match command {
            AppCommand::New => self.new_document(),
            AppCommand::Open => self.open_dialog(),
            AppCommand::OpenFolder => self.open_folder_dialog(),
            AppCommand::ShortcutSettings => self.shortcut_settings_open = true,
            AppCommand::Save => self.save_active(false),
            AppCommand::SaveAs => self.save_active(true),
            AppCommand::SaveAsUtf8 => {
                self.save_active_with_encoding(true, Some(TextEncoding::Utf8))
            }
            AppCommand::Undo => self.undo_active(),
            AppCommand::Redo => self.redo_active(),
            AppCommand::ExportHtml => self.export_html(),
            AppCommand::ExportPdf => self.export_pdf(),
            AppCommand::Print => self.print_active(),
            AppCommand::EditTable => self.open_table_editor(),
            AppCommand::InsertToc => self.insert_text("[TOC]\n", EditKind::Format),
            AppCommand::InsertFootnote => self.insert_footnote(),
            AppCommand::PasteImage => self.paste_clipboard_image(),
            AppCommand::CheckUpdates => self.start_update_check(),
            AppCommand::OpenDiagnostics => self.open_diagnostics(),
            AppCommand::OpenExtensionConfig => self.open_extension_config(),
            AppCommand::ReloadExtensions => self.reload_extensions(),
            AppCommand::RunExtension(index) => self.start_extension(index),
            AppCommand::OpenReleasePage => self.open_release_page(),
            AppCommand::About => self.about_open = true,
            AppCommand::Format(command) => self.apply_format(command),
            AppCommand::SetView(mode) => {
                if self.state.view_mode != mode {
                    self.editor_surface.change_mode(mode);
                }
                self.state.view_mode = mode;
            }
        }
    }

    fn start_update_check(&mut self) {
        self.status = match self.background.start_update_check() {
            Ok(()) => "正在后台检查更新…".to_owned(),
            Err(error) => error,
        };
    }

    fn poll_background(&mut self) {
        for event in self.background.poll() {
            match event {
                BackgroundEvent::UpdateChecked(result) => self.apply_update_result(result),
                BackgroundEvent::ExtensionFinished(result) => self.apply_extension_result(result),
            }
        }
    }

    fn apply_update_result(&mut self, result: Result<UpdateStatus, String>) {
        match result {
            Ok(UpdateStatus::Current { latest }) => {
                self.status = format!("当前已是最新版本（{latest}）");
            }
            Ok(UpdateStatus::Available(info)) => {
                self.status = format!("发现新版本 {}，可从“帮助”菜单打开发布页", info.version);
            }
            Err(error) => {
                diagnostics::append_event("WARN", &format!("update check failed: {error}")).ok();
                self.status = format!("检查更新失败：{error}");
            }
        }
    }

    fn open_release_page(&mut self) {
        let url = self
            .background
            .available_update()
            .map(|update| update.page_url.as_str())
            .unwrap_or(updater::RELEASES_URL);
        if let Err(error) = open::that(url) {
            self.show_error("无法打开发布页", &error.to_string());
        }
    }

    fn open_diagnostics(&mut self) {
        let Some(directory) = diagnostics::log_directory() else {
            self.status = "当前平台没有可用的诊断目录".to_owned();
            return;
        };
        if let Err(error) = fs::create_dir_all(&directory)
            .and_then(|()| open::that(&directory).map_err(std::io::Error::other))
        {
            self.show_error("无法打开诊断目录", &error.to_string());
        } else {
            self.status = format!("已打开诊断目录：{}", directory.display());
        }
    }

    fn open_extension_config(&mut self) {
        if let Err(error) = self.background.extensions().ensure_template() {
            self.show_error("无法创建扩展配置", &error);
            return;
        }
        if let Err(error) = open::that(self.background.extensions().config_path()) {
            self.show_error("无法打开扩展配置", &error.to_string());
        }
    }

    fn reload_extensions(&mut self) {
        match self.background.reload_extensions() {
            Ok(()) => {
                self.status = if self.background.extensions().is_enabled() {
                    format!(
                        "已加载 {} 个扩展服务",
                        self.background.extensions().services().len()
                    )
                } else {
                    "扩展服务保持关闭".to_owned()
                };
            }
            Err(error) => self.show_error("无法加载扩展配置", &error),
        }
    }

    fn start_extension(&mut self, service_index: usize) {
        if self.background.extension_running() {
            self.status = "已有扩展服务正在运行".to_owned();
            return;
        }
        let Some(document) = self.session.active() else {
            self.status = "没有可交给扩展的活动文档".to_owned();
            return;
        };
        let request = document.snapshot();
        self.status = match self.background.start_extension(service_index, request) {
            Ok(name) => format!("正在运行扩展“{name}”…"),
            Err(error) => error,
        };
    }

    fn apply_extension_result(&mut self, result: Result<ExtensionJobResult, String>) {
        let job = match result {
            Err(error) => {
                diagnostics::append_event("WARN", &format!("extension failed: {error}")).ok();
                self.status = format!("扩展失败：{error}");
                return;
            }
            Ok(job) => job,
        };
        let id = job.token.document_id();
        let outcome = self
            .session
            .edit_if_current(job.token, EditKind::Other, None, |text| {
                if let Some(replacement) = job.invocation.replacement {
                    *text = replacement;
                }
                None
            });
        match outcome {
            Err(SnapshotApplyError::Closed) => {
                self.status = "扩展运行期间目标文档已关闭，已丢弃过期结果".to_owned();
            }
            Err(SnapshotApplyError::Changed) => {
                self.status = "扩展运行期间目标文档或路径已变化，已丢弃过期结果".to_owned();
            }
            Ok(changed) => {
                if changed {
                    self.finish_document_edit(id, None);
                }
                self.status = job.invocation.message.unwrap_or_else(|| {
                    if changed {
                        "扩展已更新活动文档"
                    } else {
                        "扩展已完成，没有文档修改"
                    }
                    .to_owned()
                });
            }
        }
    }

    fn finish_document_edit(&mut self, id: u64, selection: Option<std::ops::Range<usize>>) {
        let Some(index) = self.session.index_of(id) else {
            return;
        };
        self.activate_document(index);
        self.editor_surface
            .document_edited(&self.session[index], selection);
    }

    fn poll_instance_requests(&mut self, ctx: &Context) {
        let result = self
            .instance_coordinator
            .as_mut()
            .map(InstanceCoordinator::poll);
        match result {
            Some(Ok(Some(request))) => {
                if !request.paths.is_empty() {
                    self.open_paths(request.paths);
                }
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            Some(Err(error)) => {
                diagnostics::append_event("WARN", &format!("instance inbox failed: {error}")).ok();
                self.status = format!("读取第二实例请求失败：{error}");
            }
            Some(Ok(None)) | None => {}
        }
    }

    fn apply_format(&mut self, command: MarkdownCommand) {
        let Some(document) = self.session.active_mut() else {
            return;
        };
        let before = document.snapshot_token();
        self.status = self
            .editor_surface
            .apply_format(document, command)
            .to_owned();
        if self.state.view_mode == ViewMode::Preview && document.snapshot_token() != before {
            self.state.view_mode = ViewMode::Edit;
        }
    }

    fn undo_active(&mut self) {
        if let Some(document) = self.session.active_mut() {
            self.status = self
                .editor_surface
                .apply_history(document, false)
                .to_owned();
        }
    }

    fn redo_active(&mut self) {
        if let Some(document) = self.session.active_mut() {
            self.status = self.editor_surface.apply_history(document, true).to_owned();
        }
    }

    fn active_selection(&self, index: usize) -> std::ops::Range<usize> {
        self.editor_surface.selection(&self.session[index])
    }

    fn queue_editor_selection(&mut self, range: std::ops::Range<usize>) {
        self.editor_surface.queue_editor_selection(range);
    }

    fn jump_to_line(&mut self, one_based_line: usize) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        let char_index = editing::char_index_for_line(&self.session[index].content, one_based_line);
        self.queue_editor_selection(char_index..char_index);
        if self.state.view_mode == ViewMode::Preview {
            self.state.view_mode = ViewMode::Edit;
        }
        self.status = format!("已跳转到第 {one_based_line} 行");
    }

    fn open_find(&mut self, field: FindField) {
        self.find_open = true;
        self.find_focus_requested = Some(if self.find_query.is_empty() {
            FindField::Query
        } else {
            field
        });
    }

    fn close_find(&mut self) {
        self.find_open = false;
        self.find_focus_requested = None;
        if self.state.view_mode != ViewMode::Preview && self.session.active_id().is_some() {
            let cursor = self
                .editor_surface
                .cursor()
                .unwrap_or_else(|| CCursorRange::one(CCursor::new(0)));
            self.editor_surface.select_cursor(cursor);
        }
    }

    fn find_match(&mut self, forward: bool) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        if self.find_query.is_empty() {
            self.status = "请输入查找内容".to_owned();
            return;
        }
        let selection = self.active_selection(index);
        let found = if forward {
            editing::find_next(
                &self.session[index].content,
                &self.find_query,
                selection.end,
                self.find_match_case,
            )
        } else {
            editing::find_previous(
                &self.session[index].content,
                &self.find_query,
                selection.start,
                self.find_match_case,
            )
        };

        if let Some(range) = found {
            self.queue_editor_selection(range);
            if self.state.view_mode == ViewMode::Preview {
                self.state.view_mode = ViewMode::Edit;
            }
            self.status = "已找到匹配项".to_owned();
        } else {
            self.status = format!("未找到“{}”", self.find_query);
        }
    }

    fn replace_current(&mut self) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        let selection = self.active_selection(index);
        if !editing::selection_matches(
            &self.session[index].content,
            selection.clone(),
            &self.find_query,
            self.find_match_case,
        ) {
            self.find_match(true);
            return;
        }
        let mut cursor = selection.clone();
        let changed =
            self.session[index].edit(EditKind::Replace, Some(selection.clone()), |content| {
                cursor = editing::replace_range(content, selection, &self.replace_query);
                Some(cursor.clone())
            });
        self.finish_document_edit(self.session[index].id(), Some(cursor));
        self.find_match(true);
        self.status = if changed {
            "已替换 1 处".to_owned()
        } else {
            "替换内容相同，文稿未变化".to_owned()
        };
    }

    fn replace_all_matches(&mut self) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        if self.find_query.is_empty() {
            self.status = "请输入查找内容".to_owned();
            return;
        }
        let source = &self.session[index].content;
        // Decoded text can already be larger than its encoded file. Allow
        // shrinking it, but never amplify a replacement beyond the budget.
        let limit = source
            .len()
            .max(crate::document::MAX_DOCUMENT_BYTES as usize);
        let (output, count) = match editing::prepare_replace_all(
            source,
            &self.find_query,
            &self.replace_query,
            self.find_match_case,
            limit,
        ) {
            Ok(Some(result)) => result,
            Ok(None) => {
                self.status = "未找到匹配项".to_owned();
                return;
            }
            Err(error) => {
                self.status = error;
                return;
            }
        };
        let selection_before = self.editor_surface.cursor().map(cursor_range_to_char_range);
        if self.session[index].commit_edit(EditKind::Replace, selection_before, None, output) {
            self.editor_surface.invalidate_content();
            self.editor_surface.clear_selection();
            self.status = format!("已替换 {count} 处");
        } else {
            self.status = "替换内容相同，文稿未变化".to_owned();
        }
    }

    fn handle_dropped_files(&mut self, ctx: &Context) {
        let paths = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .filter_map(|file| file.path.clone())
                .collect::<Vec<_>>()
        });
        if !paths.is_empty() {
            let mut documents = Vec::new();
            let mut resources = Vec::new();
            for path in paths {
                if path.is_dir() {
                    self.open_workspace(path);
                } else if is_markdown_path(&path) {
                    documents.push(path);
                } else {
                    resources.push(path);
                }
            }
            self.open_paths(documents);
            for path in resources {
                self.insert_resource(path);
            }
        }
    }

    fn insert_resource(&mut self, path: PathBuf) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        if !path.is_file() {
            self.status = format!("资源不存在：{}", path.display());
            return;
        }

        let base = self.session[index]
            .path
            .as_deref()
            .and_then(Path::parent)
            .or_else(|| {
                self.workspace
                    .as_ref()
                    .map(|workspace| workspace.root.as_path())
            })
            .unwrap_or_else(|| Path::new("."));
        let destination = markdown_resource_destination(&path, base);
        let label = path
            .file_stem()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "resource".to_owned());
        let image = is_image_path(&path);
        let selection = self.active_selection(index);
        let mut next = selection.clone();
        self.session[index].edit(EditKind::Other, Some(selection.clone()), |content| {
            next = editing::insert_resource_link(content, selection, &label, &destination, image);
            Some(next.clone())
        });
        self.finish_document_edit(self.session[index].id(), Some(next));
        self.status = if image {
            format!("已插入图片：{}", path.display())
        } else {
            format!("已插入附件链接：{}", path.display())
        };
    }

    fn paste_clipboard_image(&mut self) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        let image = match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get_image())
        {
            Ok(image) => image,
            Err(error) => {
                self.status = format!("剪贴板中没有可用图片：{error}");
                return;
            }
        };

        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let file_name = format!("image-{timestamp}.png");
        let path = if let Some(base) = self.session[index]
            .path
            .as_deref()
            .and_then(Path::parent)
            .or_else(|| {
                self.workspace
                    .as_ref()
                    .map(|workspace| workspace.root.as_path())
            }) {
            let assets = base.join("assets");
            if let Err(error) = fs::create_dir_all(&assets) {
                self.show_error(
                    "创建资源目录失败",
                    &format!("无法创建 {}：{error}", assets.display()),
                );
                return;
            }
            assets.join(file_name)
        } else {
            let Some(path) = FileDialog::new()
                .add_filter("PNG", &["png"])
                .set_file_name(file_name)
                .save_file()
            else {
                return;
            };
            path
        };

        let result = image::save_buffer_with_format(
            &path,
            image.bytes.as_ref(),
            image.width as u32,
            image.height as u32,
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        );
        match result {
            Ok(()) => self.insert_resource(path),
            Err(error) => self.show_error(
                "粘贴图片失败",
                &format!("无法写入 {}：{error}", path.display()),
            ),
        }
    }

    fn save_recovery_snapshot_if_due(&mut self) {
        if self.last_recovery_write.elapsed() < Duration::from_secs(5) {
            return;
        }
        self.save_recovery_snapshot();
    }

    fn save_recovery_snapshot(&mut self) {
        self.last_recovery_write = Instant::now();
        match self.recovery_store.save(self.session.documents()) {
            Ok(()) => self.recovery_error_reported = false,
            Err(error) if !self.recovery_error_reported => {
                self.status = error;
                self.recovery_error_reported = true;
            }
            Err(_) => {}
        }
    }

    fn check_external_changes_if_due(&mut self) {
        let events = self
            .external_changes
            .scan(&mut self.session, Instant::now());
        self.apply_external_events(events);
    }

    fn apply_external_events(&mut self, events: Vec<ExternalEvent>) {
        let mut errors = Vec::new();
        let mut last_reloaded = None;
        for event in events {
            match event {
                ExternalEvent::Reloaded { document_id, path } => {
                    self.reconcile_reloaded_document(document_id);
                    last_reloaded = Some(path);
                }
                ExternalEvent::Error { error, .. } => errors.push(error),
                ExternalEvent::Conflict { .. } => {}
            }
        }
        if !errors.is_empty() {
            self.status = errors.join("；");
        } else if let Some(path) = last_reloaded {
            self.status = format!("已自动重新加载外部修改：{}", path.display());
        }
    }

    fn reconcile_reloaded_document(&mut self, id: u64) {
        self.editor_surface.forget(id);
        if self.session.active_id() == Some(id) {
            self.editor_surface
                .bind_document(self.session.active(), EditorBookmark::default());
        }
    }

    fn external_change_bar(&mut self, root: &mut Ui) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        let Some(path) = self.session[index].path.clone() else {
            return;
        };
        if !self.external_changes.has_conflict(self.session[index].id()) {
            return;
        }

        let document_id = self.session[index].id();
        let mut reload = false;
        let mut save_as = false;
        let mut compare = false;
        let mut merge = false;
        let mut relink = false;
        let missing = !path.exists();
        let palette = app_palette(self.state.dark);
        Panel::top(egui::Id::new(("external-change", document_id)))
            .frame(
                egui::Frame::new()
                    .fill(palette.accent_soft)
                    .inner_margin(Margin::symmetric(16, 8)),
            )
            .show(root, |ui| {
                ui.colored_label(
                    palette.accent,
                    if missing {
                        "磁盘文件已被移动或删除。"
                    } else {
                        "磁盘文件已发生变化，当前编辑内容尚未覆盖。"
                    },
                );
                ui.horizontal_wrapped(|ui| {
                    if missing && ui.button("重新定位…").command_clicked() {
                        relink = true;
                    }
                    if ui.button("从磁盘重新加载").command_clicked() {
                        reload = true;
                    }
                    if ui.button("比较").command_clicked() {
                        compare = true;
                    }
                    if ui.button("三方合并").command_clicked() {
                        merge = true;
                    }
                    if ui.button("另存为…").command_clicked() {
                        save_as = true;
                    }
                });
            });

        if relink {
            if let Some(new_path) = FileDialog::new()
                .add_filter("Markdown", &["md", "markdown", "mdown", "mkd", "txt"])
                .pick_file()
            {
                match self.external_changes.resolve(
                    &mut self.session,
                    document_id,
                    ExternalResolution::Relink(new_path),
                ) {
                    Ok(result) => {
                        let conflicts = result.conflicts;
                        self.remember_recent(result.path);
                        self.reconcile_reloaded_document(document_id);
                        self.status = if conflicts == 0 {
                            "已重新关联移动后的文件".to_owned()
                        } else {
                            format!("已重新关联，但存在 {conflicts} 处合并冲突")
                        };
                    }
                    Err(error) => self.show_error("重新关联失败", &error),
                }
            }
        } else if compare {
            match self.session[index].external_diff() {
                Ok(diff) => self.external_diff_view = Some(diff),
                Err(error) => self.show_error("比较失败", &error),
            }
        } else if merge {
            match self.external_changes.resolve(
                &mut self.session,
                document_id,
                ExternalResolution::Merge,
            ) {
                Ok(result) => {
                    let conflicts = result.conflicts;
                    self.reconcile_reloaded_document(document_id);
                    self.status = if conflicts == 0 {
                        "已自动合并外部修改".to_owned()
                    } else {
                        format!("合并完成，存在 {conflicts} 处冲突；请搜索 <<<<<<< 并人工处理")
                    };
                }
                Err(error) => self.show_error("合并失败", &error),
            }
        } else if reload {
            let confirmed = !self.session[index].dirty
                || MessageDialog::new()
                    .set_level(MessageLevel::Warning)
                    .set_title("重新加载外部版本")
                    .set_description("这会丢弃 RUPORA 中尚未保存的修改。确定继续吗？")
                    .set_buttons(MessageButtons::YesNo)
                    .show()
                    == MessageDialogResult::Yes;
            if confirmed {
                match self.external_changes.resolve(
                    &mut self.session,
                    document_id,
                    ExternalResolution::Reload,
                ) {
                    Ok(_) => {
                        self.reconcile_reloaded_document(document_id);
                        self.status = format!("已从磁盘重新加载：{}", path.display());
                    }
                    Err(error) => self.show_error("重新加载失败", &error),
                }
            }
        } else if save_as {
            self.save_active(true);
        }
    }

    fn external_diff_window(&mut self, root: &mut Ui) {
        let Some(diff) = self.external_diff_view.as_mut() else {
            return;
        };
        let mut open = true;
        egui::Window::new("当前编辑版本 ↔ 磁盘版本")
            .id(egui::Id::new("external-diff"))
            .default_size([760.0, 560.0])
            .open(&mut open)
            .show(root.ctx(), |ui| {
                ui.label("“-”表示当前编辑器内容，“+”表示磁盘内容。");
                ui.add(
                    TextEdit::multiline(diff)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .desired_rows(28)
                        .interactive(false),
                );
            });
        if !open {
            self.external_diff_view = None;
        }
    }

    fn table_editor_window(&mut self, root: &mut Ui) {
        let Some(state) = self.table_editor.as_mut() else {
            return;
        };
        let token = state.snapshot.token();
        let stale = self
            .session
            .get(token.document_id())
            .is_none_or(|document| document.snapshot_token() != token);
        let mut open = true;
        let mut apply = false;
        let mut cancel = false;
        egui::Window::new("可视化表格编辑器")
            .id(egui::Id::new("table-editor"))
            .default_size([760.0, 420.0])
            .open(&mut open)
            .show(root.ctx(), |ui| {
                if stale {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        "目标文档已变化。表格草稿已保留，可复制后重新打开编辑器。",
                    );
                }
                ui.horizontal(|ui| {
                    if ui.button("增加列").command_clicked() {
                        state.table.add_column();
                    }
                    if ui
                        .add_enabled(state.table.headers.len() > 1, Button::new("删除末列"))
                        .command_clicked()
                    {
                        state.table.remove_column();
                    }
                    if ui.button("增加行").command_clicked() {
                        state.table.add_row();
                    }
                    if ui
                        .add_enabled(!state.table.rows.is_empty(), Button::new("删除末行"))
                        .command_clicked()
                    {
                        state.table.remove_row();
                    }
                    ui.separator();
                    ui.label(format!(
                        "{} 列 × {} 行",
                        state.table.headers.len(),
                        state.table.rows.len()
                    ));
                });
                ui.separator();
                ScrollArea::both().show(ui, |ui| {
                    egui::Grid::new("table-editor-grid")
                        .striped(true)
                        .spacing([8.0, 7.0])
                        .show(ui, |ui| {
                            for column in 0..state.table.headers.len() {
                                ui.vertical(|ui| {
                                    ui.add_sized(
                                        [150.0, 24.0],
                                        TextEdit::singleline(&mut state.table.headers[column]),
                                    );
                                    egui::ComboBox::from_id_salt(("table-alignment", column))
                                        .selected_text(match state.table.alignments[column] {
                                            table::Alignment::None => "默认对齐",
                                            table::Alignment::Left => "左对齐",
                                            table::Alignment::Center => "居中",
                                            table::Alignment::Right => "右对齐",
                                        })
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut state.table.alignments[column],
                                                table::Alignment::None,
                                                "默认对齐",
                                            );
                                            ui.selectable_value(
                                                &mut state.table.alignments[column],
                                                table::Alignment::Left,
                                                "左对齐",
                                            );
                                            ui.selectable_value(
                                                &mut state.table.alignments[column],
                                                table::Alignment::Center,
                                                "居中",
                                            );
                                            ui.selectable_value(
                                                &mut state.table.alignments[column],
                                                table::Alignment::Right,
                                                "右对齐",
                                            );
                                        });
                                });
                            }
                            ui.end_row();
                            for row in &mut state.table.rows {
                                for cell in row {
                                    ui.add_sized([150.0, 24.0], TextEdit::singleline(cell));
                                }
                                ui.end_row();
                            }
                        });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("应用到 Markdown").command_clicked() {
                        apply = true;
                    }
                    if ui.button("取消").command_clicked() {
                        cancel = true;
                    }
                    if ui.button("复制表格 Markdown").command_clicked() {
                        ui.ctx().copy_text(state.table.to_markdown());
                    }
                });
            });

        if apply {
            self.apply_table_editor();
        } else if !open || cancel {
            self.table_editor = None;
        }
    }

    fn apply_table_editor(&mut self) {
        let Some(state) = self.table_editor.take() else {
            return;
        };
        let before = state.snapshot.text();
        let range = state.table.range.clone();
        if range.start > range.end
            || range.end > before.len()
            || !before.is_char_boundary(range.start)
            || !before.is_char_boundary(range.end)
        {
            self.status = "表格范围已失效，请重新打开表格编辑器。".to_owned();
            self.table_editor = Some(state);
            return;
        }
        let mut replacement = state.table.to_markdown();
        if range.is_empty() {
            if range.start > 0 && !before[..range.start].ends_with('\n') {
                replacement.insert_str(0, "\n\n");
            }
            if range.start < before.len() && !before[range.start..].starts_with('\n') {
                replacement.push_str("\n\n");
            }
        }
        let cursor = before[..range.start].chars().count() + replacement.chars().count();
        let token = state.snapshot.token();
        match self
            .session
            .edit_if_current(token, EditKind::Format, None, |text| {
                text.replace_range(range, &replacement);
                Some(cursor..cursor)
            }) {
            Ok(_) => {
                self.finish_document_edit(token.document_id(), Some(cursor..cursor));
                self.status = "已应用可视化表格修改".to_owned();
            }
            Err(SnapshotApplyError::Closed) => {
                self.status = "目标文档已关闭，请重新打开表格编辑器。".to_owned();
                self.table_editor = Some(state);
            }
            Err(SnapshotApplyError::Changed) => {
                self.status = "文档或路径已发生变化，请重新打开表格编辑器。".to_owned();
                self.table_editor = Some(state);
            }
        }
    }

    fn about_window(&mut self, root: &mut Ui) {
        if !self.about_open {
            return;
        }
        let mut open = self.about_open;
        let available_update = self.background.available_update().cloned();
        egui::Window::new("关于 RUPORA")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(root.ctx(), |ui| {
                ui.heading("RUPORA");
                ui.label(format!("版本 {}", env!("CARGO_PKG_VERSION")));
                ui.add_space(6.0);
                ui.label("使用 Rust 与 egui 实现的原生 Markdown 编辑器。");
                ui.label("编辑、解析、数学公式、Mermaid 与 PDF 导出均不依赖浏览器内核。");
                ui.add_space(8.0);
                if let Some(update) = available_update.as_ref() {
                    ui.label(
                        RichText::new(format!("可用更新：{}", update.version))
                            .color(ui.visuals().hyperlink_color),
                    );
                    if !update.notes.trim().is_empty() {
                        ui.label(update.notes.lines().next().unwrap_or_default());
                    }
                    ui.label(format!(
                        "已验证 {} 的 {} 个发布产物",
                        update.target,
                        update.artifacts.len()
                    ));
                }
                ui.label(format!(
                    "平台：{} / {}",
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ));
            });
        self.about_open = open;
    }

    fn command_palette(&mut self, root: &mut Ui) {
        if !self.command_palette_open {
            return;
        }

        let commands = [
            ("新建文档", AppCommand::New),
            ("打开文件", AppCommand::Open),
            ("打开工作区", AppCommand::OpenFolder),
            ("保存", AppCommand::Save),
            ("另存为", AppCommand::SaveAs),
            ("另存为 UTF-8…", AppCommand::SaveAsUtf8),
            ("撤销", AppCommand::Undo),
            ("重做", AppCommand::Redo),
            ("导出 HTML", AppCommand::ExportHtml),
            ("导出 PDF", AppCommand::ExportPdf),
            ("打印", AppCommand::Print),
            ("编辑表格", AppCommand::EditTable),
            ("插入目录", AppCommand::InsertToc),
            ("插入脚注", AppCommand::InsertFootnote),
            ("粘贴剪贴板图片", AppCommand::PasteImage),
            ("快捷键设置", AppCommand::ShortcutSettings),
            ("检查更新", AppCommand::CheckUpdates),
            ("打开诊断日志目录", AppCommand::OpenDiagnostics),
            ("关于 RUPORA", AppCommand::About),
            ("切换到源码模式", AppCommand::SetView(ViewMode::Edit)),
            (
                "切换到所见即所得模式",
                AppCommand::SetView(ViewMode::Hybrid),
            ),
            ("格式：粗体", AppCommand::Format(MarkdownCommand::Bold)),
            ("格式：斜体", AppCommand::Format(MarkdownCommand::Italic)),
            ("格式：链接", AppCommand::Format(MarkdownCommand::Link)),
            (
                "格式：代码块",
                AppCommand::Format(MarkdownCommand::CodeBlock),
            ),
        ];

        let mut open = self.command_palette_open;
        let mut selected = None;
        egui::Window::new("命令面板")
            .id(egui::Id::new("command-palette"))
            .anchor(egui::Align2::CENTER_TOP, [0.0, 80.0])
            .default_width(460.0)
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(root.ctx(), |ui| {
                let response = ui.add_sized(
                    [ui.available_width(), 28.0],
                    TextEdit::singleline(&mut self.command_query)
                        .hint_text("输入命令，例如：保存、所见即所得、粗体"),
                );
                if self.command_focus_requested {
                    self.editor_surface.cancel_focus_request();
                    response.request_focus();
                    self.command_focus_requested = false;
                }
                ui.separator();

                let query = self.command_query.trim().to_lowercase();
                let filtered = commands
                    .iter()
                    .filter(|(label, _)| query.is_empty() || label.to_lowercase().contains(&query))
                    .collect::<Vec<_>>();
                if filtered.is_empty() {
                    ui.label(RichText::new("没有匹配命令").weak());
                    return;
                }
                if (response.has_focus() || response.lost_focus())
                    && ui.input_mut(|input| input.consume_key(input.modifiers, Key::Enter))
                {
                    selected = Some(filtered[0].1);
                }
                for (label, command) in filtered.into_iter().take(12) {
                    if ui.selectable_label(false, *label).command_clicked() {
                        selected = Some(*command);
                    }
                }
            });
        self.command_palette_open = open;

        if let Some(command) = selected {
            self.command_palette_open = false;
            self.command_query.clear();
            self.execute(command);
        }
    }

    fn shortcut_settings(&mut self, root: &mut Ui) {
        if !self.shortcut_settings_open {
            return;
        }
        let mut open = self.shortcut_settings_open;
        egui::Window::new("快捷键设置")
            .id(egui::Id::new("shortcut-settings"))
            .default_width(420.0)
            .collapsible(false)
            .open(&mut open)
            .show(root.ctx(), |ui| {
                ui.label("使用 Ctrl、Shift、Alt 与字母组合；Ctrl 在 macOS 上对应 Command。");
                ui.add_space(6.0);
                egui::Grid::new("shortcut-grid")
                    .num_columns(2)
                    .spacing([16.0, 6.0])
                    .show(ui, |ui| {
                        shortcut_row(ui, "新建", &mut self.state.key_bindings.new_document);
                        shortcut_row(ui, "打开", &mut self.state.key_bindings.open_file);
                        shortcut_row(ui, "打开工作区", &mut self.state.key_bindings.open_folder);
                        shortcut_row(ui, "保存", &mut self.state.key_bindings.save);
                        shortcut_row(ui, "另存为", &mut self.state.key_bindings.save_as);
                        shortcut_row(ui, "撤销", &mut self.state.key_bindings.undo);
                        shortcut_row(ui, "重做", &mut self.state.key_bindings.redo);
                        shortcut_row(ui, "查找", &mut self.state.key_bindings.find);
                        shortcut_row(ui, "替换", &mut self.state.key_bindings.replace);
                        shortcut_row(ui, "命令面板", &mut self.state.key_bindings.command_palette);
                        shortcut_row(ui, "粗体", &mut self.state.key_bindings.bold);
                        shortcut_row(ui, "斜体", &mut self.state.key_bindings.italic);
                        shortcut_row(ui, "链接", &mut self.state.key_bindings.link);
                    });
                ui.separator();
                if duplicate_shortcuts(&self.state.key_bindings) {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        "存在重复快捷键，前面的命令会优先。",
                    );
                }
                if ui.button("恢复默认").command_clicked() {
                    self.state.key_bindings = KeyBindings::default();
                }
            });
        self.shortcut_settings_open = open;
    }

    fn editor(&mut self, root: &mut Ui) {
        let palette = app_palette(self.state.dark);
        // Keep editor scroll areas out of the adjacent panels' resize handles.
        let grab = root.style().interaction.resize_grab_radius_side.ceil() as i8;
        let edges = Margin {
            left: if self.state.show_sidebar { grab } else { 0 },
            right: if self.state.show_outline { grab } else { 0 },
            ..Default::default()
        };
        CentralPanel::default()
            .frame(egui::Frame::new().fill(palette.surface).inner_margin(edges))
            .show(root, |ui| {
                let Some(index) = self.session.active_index() else {
                    ui.add_space((ui.available_height() * 0.2).min(120.0));
                    ui.vertical_centered(|ui| {
                        if app_action_button(ui, AppIcon::New, "新建文稿", true, palette, 160.0)
                            .on_hover_text(&self.state.key_bindings.new_document)
                            .command_clicked()
                        {
                            self.execute(AppCommand::New);
                        }
                        if app_action_button(ui, AppIcon::Folder, "打开文件", false, palette, 160.0)
                            .on_hover_text(&self.state.key_bindings.open_file)
                            .command_clicked()
                        {
                            self.execute(AppCommand::Open);
                        }
                    });
                    return;
                };
                self.show_editor_pane(ui, index, self.state.view_mode);
            });
    }

    fn show_editor_pane(&mut self, ui: &mut Ui, index: usize, mode: ViewMode) {
        let base_path = self.preview_base_path(index);
        let output = self.editor_surface.show(
            ui,
            &mut self.session[index],
            EditorOptions {
                mode,
                dark: self.state.dark,
                base_path: &base_path,
                keep_selection_visible: self.find_open
                    && ui.memory(|memory| {
                        memory.has_focus(FindField::Query.id())
                            || memory.has_focus(FindField::Replacement.id())
                    }),
            },
        );
        let document_id = self.session[index].id();
        if !output.notice.is_empty() {
            self.status = output.notice;
        }
        if let Some(destination) = output.destination {
            self.open_preview_destination(index, &destination);
        }
        for command in output.commands {
            self.execute(match command {
                EditorCommand::PasteImage => AppCommand::PasteImage,
                EditorCommand::EditTable => AppCommand::EditTable,
            });
        }
        self.finish_ordered_input_stage(ui.ctx(), document_id);
    }

    #[cfg(test)]
    fn hybrid_pane(&mut self, ui: &mut Ui, index: usize) {
        self.show_editor_pane(ui, index, ViewMode::Hybrid);
    }
    #[cfg(test)]
    fn edit_pane(&mut self, ui: &mut Ui, index: usize, _offset: Option<f32>) {
        self.show_editor_pane(ui, index, ViewMode::Edit);
    }
    #[cfg(test)]
    fn preview_pane(&mut self, ui: &mut Ui, index: usize, _offset: Option<f32>) {
        self.show_editor_pane(ui, index, ViewMode::Preview);
    }

    fn preview_base_path(&self, index: usize) -> PathBuf {
        self.session[index]
            .path
            .as_deref()
            .and_then(Path::parent)
            .or_else(|| {
                self.workspace
                    .as_ref()
                    .map(|workspace| workspace.root.as_path())
            })
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn open_preview_destination(&mut self, index: usize, destination: &str) {
        if destination.starts_with('#') {
            let anchor = decode_uri_fragment(destination.trim_start_matches('#'))
                .unwrap_or_else(|| destination.trim_start_matches('#').to_owned());
            self.jump_to_anchor(index, &anchor);
            return;
        }
        let path_part = destination.split(['#', '?']).next().unwrap_or(destination);
        if markdown::is_local_link_destination(destination) || Path::new(path_part).is_absolute() {
            self.open_local_preview_link(index, destination);
        } else if let Err(error) = open::that(destination) {
            self.status = format!("无法打开链接 {destination}：{error}");
        }
    }

    fn open_local_preview_link(&mut self, index: usize, destination: &str) {
        let fragment = destination
            .split_once('#')
            .and_then(|(_, fragment)| decode_uri_fragment(fragment));
        let Some(path_part) = decode_local_resource_path(destination) else {
            self.status = format!("本地链接路径编码无效：{destination}");
            return;
        };
        let link_path = PathBuf::from(path_part);
        let base = self.session[index]
            .path
            .as_deref()
            .and_then(Path::parent)
            .or_else(|| {
                self.workspace
                    .as_ref()
                    .map(|workspace| workspace.root.as_path())
            })
            .unwrap_or_else(|| Path::new("."));
        let resolved = if link_path.is_absolute() {
            link_path
        } else {
            base.join(link_path)
        };
        let allowed_root = self
            .workspace
            .as_ref()
            .map(|workspace| workspace.root.as_path())
            .unwrap_or(base);

        if !resolved.exists() {
            self.status = format!("链接目标不存在：{}", resolved.display());
        } else if !path_is_within(&resolved, allowed_root) {
            self.status = format!("已阻止打开工作区之外的本地路径：{}", resolved.display());
        } else if is_markdown_path(&resolved) {
            let canonical = resolved.canonicalize().unwrap_or_else(|_| resolved.clone());
            self.open_paths([resolved]);
            if let Some(fragment) = fragment
                && let Some(target_index) = self.session.documents().iter().position(|document| {
                    document.path.as_ref().is_some_and(|path| {
                        path.canonicalize().unwrap_or_else(|_| path.clone()) == canonical
                    })
                })
            {
                self.jump_to_anchor(target_index, &fragment);
            }
        } else if let Err(error) = open::that(&resolved) {
            self.status = format!("无法打开 {}：{error}", resolved.display());
        }
    }

    fn jump_to_anchor(&mut self, index: usize, anchor: &str) {
        let target = markdown::heading_anchors(&self.session[index].content)
            .into_iter()
            .find(|heading| heading.id == anchor);
        if let Some(target) = target {
            self.activate_document(index);
            let source = &self.session[index].content;
            let byte = line_start_byte(source, target.heading.line);
            let cursor = source[..byte].chars().count();
            self.queue_editor_selection(cursor..cursor);
            self.status = format!("已定位到：{}", target.heading.text);
        } else {
            self.status = format!("找不到文档内锚点：#{anchor}");
        }
    }

    /// Returns whether this call already sent an explicit Close command.
    fn confirm_application_close(&mut self, ctx: &Context) -> bool {
        if self.allow_close || !ctx.input(|input| input.viewport().close_requested()) {
            return false;
        }
        if !self
            .session
            .documents()
            .iter()
            .any(|document| document.dirty)
        {
            self.allow_close = true;
            return false;
        }

        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        let result = MessageDialog::new()
            .set_level(MessageLevel::Warning)
            .set_title("退出 RUPORA")
            .set_description("仍有未保存的文档。确定放弃修改并退出吗？")
            .set_buttons(MessageButtons::YesNo)
            .show();
        if result == MessageDialogResult::Yes {
            self.allow_close = true;
            self.discard_recovery_on_exit = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return true;
        }
        false
    }
}

impl eframe::App for RuporaApp {
    fn raw_input_hook(&mut self, ctx: &Context, raw: &mut egui::RawInput) {
        // Child viewports do not run the root editor, and must not drain its
        // queue or change the pass budget of a root run still in progress.
        if raw.viewport_id != egui::ViewportId::ROOT {
            return;
        }
        self.restore_ordered_input_budget(ctx);
        self.replayed_close = false;
        self.replaying_input = false;
        // eframe skips App::ui while minimized or occluded. A hidden pass
        // also drops egui's widget hit-test map. Paint once on return before
        // dispatching a queued click, or Enter on a previously focused row.
        let visible = raw.viewport().visible().unwrap_or(true);
        if !visible
            && self.ordered_input_pass.is_none()
            && !self.ordered_shell_pending
            && (!self.ordered_raw_input.is_empty()
                || (!raw.events.is_empty()
                    && (!self.editor_owns_keyboard(ctx)
                        || !raw.focused
                        || raw.events.iter().any(|event| !is_editor_event(event)))))
        {
            self.resume_focus = ctx.memory(|memory| memory.focused());
            self.ordered_shell_pending = true;
        }
        if self.ordered_input_pass.is_some()
            || self.ordered_shell_pending
            || !self.ordered_raw_input.is_empty()
        {
            // Keep whole native packets: pointer/focus state is computed by
            // begin_pass and cannot be faithfully replayed through events alone.
            let close_requested = raw.viewport().close_requested();
            if !raw.events.is_empty()
                || !raw.dropped_files.is_empty()
                || !raw.hovered_files.is_empty()
                || raw.viewport().close_requested()
                || raw.focused
                    != self
                        .ordered_raw_input
                        .back()
                        .map_or_else(|| ctx.input(|input| input.focused), |queued| queued.focused)
            {
                self.enqueue_ordered_raw_input(ctx, raw.take());
            }
            if close_requested {
                defer_close(ctx);
            }
            if self.ordered_input_pass.is_some() || self.ordered_shell_pending {
                raw.events.clear();
                raw.dropped_files.clear();
                raw.hovered_files.clear();
                if self.ordered_input_pass.is_some() {
                    raw.focused = true;
                }
                raw.viewports
                    .get_mut(&raw.viewport_id)
                    .unwrap()
                    .events
                    .clear();
            } else if let Some(mut queued) = self.ordered_raw_input.pop_front() {
                // Keep the current native clock and visibility on replay.
                queued.time = raw.time;
                if let Some(viewport) = queued.viewports.get_mut(&queued.viewport_id) {
                    viewport.minimized = raw.viewport().minimized;
                    viewport.occluded = raw.viewport().occluded;
                }
                self.replaying_input = true;
                self.replayed_close = queued.viewport().close_requested();
                *raw = queued;
                if self.ordered_raw_input.is_empty() {
                    self.ordered_pointer_barrier = false;
                }
            }
        }
        // A keyboard-only editor packet can use the ordered pass scheduler.
        // Mixed packets need real native boundaries, including for a button
        // activated by Enter immediately before a save shortcut.
        let editor_focused = self.editor_owns_keyboard(ctx) && raw.focused;
        // Without a focused widget, an immediate format command places the
        // caret inside its new delimiters and delivers text to that editor.
        let no_widget_focused = ctx.memory(|memory| memory.focused().is_none());
        let can_stage = editor_focused
            && raw.dropped_files.is_empty()
            && raw.hovered_files.is_empty()
            && raw
                .viewports
                .values()
                .all(|viewport| viewport.events.is_empty())
            && raw.events.iter().all(is_editor_event);
        let batched_drag = has_batched_drag(ctx, &raw.events);
        let classify = |event: &egui::Event, first: bool| match event {
            egui::Event::PointerButton {
                button: egui::PointerButton::Primary,
                ..
            } if batched_drag => InputGroup::Standalone,
            egui::Event::Key {
                key, pressed: true, ..
            } if first
                && !editor_focused
                && (matches!(key, Key::Enter | Key::Tab)
                    || match self.input_shortcut_action(event, true) {
                        Some(InputShortcut::App(ShortcutAction::Command(AppCommand::Format(
                            _,
                        )))) => !no_widget_focused,
                        action => action.is_some(),
                    }) =>
            {
                InputGroup::Standalone
            }
            egui::Event::Key { .. }
            | egui::Event::Text(_)
            | egui::Event::Paste(_)
            | egui::Event::Copy
            | egui::Event::Cut => InputGroup::Keyboard,
            egui::Event::Ime(_)
            | egui::Event::AccessKitActionRequest(_)
            | egui::Event::WindowFocused(_) => InputGroup::Standalone,
            _ => InputGroup::Pointer,
        };
        let split_keyboard = !can_stage
            && raw.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key { pressed: true, .. }
                        | egui::Event::Text(_)
                        | egui::Event::Paste(_)
                        | egui::Event::Copy
                        | egui::Event::Cut
                        | egui::Event::Ime(_)
                        | egui::Event::AccessKitActionRequest(_)
                )
            });
        if batched_drag || split_keyboard {
            let close_requested = raw.viewport().close_requested();
            let mut packets = split_native_input(raw, ctx.input(|input| input.focused), classify);
            *raw = packets.pop_front().expect("nonempty native input");
            for packet in packets.into_iter().rev() {
                self.ordered_pointer_barrier |= has_pointer_gesture(&packet);
                self.ordered_raw_input.push_front(packet);
            }
            self.replayed_close = raw.viewport().close_requested();
            if close_requested && !self.replayed_close {
                defer_close(ctx);
            }
        }
        if visible && !self.ordered_raw_input.is_empty() {
            ctx.request_repaint();
        }
        let command_count = if self.ordered_input_pass.is_some()
            || self.ordered_shell_pending
            || raw
                .events
                .iter()
                .any(|event| matches!(event, egui::Event::Ime(_)))
        {
            MAX_ORDERED_INPUT_PASSES
        } else {
            raw.events
                .iter()
                .filter(|event| self.input_shortcut_action(event, true).is_some())
                .count()
                .saturating_add(1)
        };
        if command_count > 1 {
            let budget = ctx.options(|options| options.max_passes);
            let reserved = command_count.clamp(2, MAX_ORDERED_INPUT_PASSES);
            self.ordered_input_budget = Some(budget);
            ctx.options_mut(|options| options.max_passes = NonZeroUsize::new(reserved).unwrap());
        }
    }

    fn logic(&mut self, ctx: &Context, _frame: &mut Frame) {
        if self.ordered_shell_pending {
            return;
        }
        if self.resume_ordered_input(ctx) {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        for document in self.session.documents_mut() {
            document.refresh_derived_state_if_idle(Duration::from_millis(120));
            if document.derived_state_is_stale() {
                ctx.request_repaint_after(Duration::from_millis(40));
            }
        }
        // A later open request must not change which document receives a
        // queued edit or save, even on the last packet of the batch.
        if !self.replaying_input && self.ordered_raw_input.is_empty() {
            self.poll_instance_requests(ctx);
            self.poll_background();
        }
        self.handle_shortcuts(ctx);
        if self.ordered_input_pass.is_some() {
            return;
        }
        self.restore_ordered_input_budget(ctx);
        self.handle_dropped_files(ctx);
        self.save_recovery_snapshot_if_due();
        if !self.replaying_input && self.ordered_raw_input.is_empty() {
            self.check_external_changes_if_due();
        }
        let close_sent = self.confirm_application_close(ctx);
        // One native close request may span several egui passes, but should
        // prompt (or issue the replayed Close command) only once.
        ctx.input_mut(|input| {
            input
                .raw
                .viewports
                .get_mut(&input.raw.viewport_id)
                .unwrap()
                .events
                .retain(|event| !matches!(event, egui::ViewportEvent::Close));
        });
        if std::mem::take(&mut self.replayed_close) && self.allow_close && !close_sent {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut Frame) {
        let completing_shell_barrier = self.ordered_shell_pending;
        if let Some(id) = self.resume_focus.take() {
            ui.ctx().memory_mut(|memory| memory.request_focus(id));
        }
        self.sidebar(ui);
        self.top_bar(ui);
        self.find_bar(ui);
        self.command_palette(ui);
        self.about_window(ui);
        self.shortcut_settings(ui);
        self.external_diff_window(ui);
        self.table_editor_window(ui);
        self.external_change_bar(ui);
        self.status_bar(ui);
        self.outline(ui);
        self.editor(ui);
        if completing_shell_barrier {
            self.ordered_shell_pending = false;
            self.restore_ordered_input_budget(ui.ctx());
            ui.ctx().request_repaint();
        }
    }

    fn save(&mut self, storage: &mut dyn Storage) {
        self.store_active_view_state();
        self.state.session_files = self
            .session
            .documents()
            .iter()
            .filter_map(|document| document.path.clone())
            .collect();
        self.state.active_session_file = self
            .session
            .active()
            .and_then(|document| document.path.clone());
        eframe::set_value(storage, APP_STATE_KEY, &self.state);
        eframe::set_value(storage, UI_EXPERIENCE_KEY, &CURRENT_UI_EXPERIENCE);
        let _ = self.recovery_store.save(self.session.documents());
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.discard_recovery_on_exit
            || self
                .session
                .documents()
                .iter()
                .all(|document| !document.dirty)
        {
            let _ = self.recovery_store.clear();
        } else {
            let _ = self.recovery_store.save(self.session.documents());
        }
        diagnostics::append_event("INFO", "RUPORA exited normally").ok();
    }
}

fn event_matches_shortcut(event: &egui::Event, binding: &str) -> bool {
    if let egui::Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = event
    {
        parse_shortcut(binding).is_some_and(|shortcut| {
            *key == shortcut.logical_key && modifiers.matches_logically(shortcut.modifiers)
        })
    } else {
        false
    }
}

fn parse_shortcut(specification: &str) -> Option<egui::KeyboardShortcut> {
    let mut modifiers = egui::Modifiers::default();
    let mut key = None;
    for part in specification
        .split('+')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        match part.to_ascii_uppercase().as_str() {
            "CTRL" | "CMD" | "COMMAND" => modifiers.command = true,
            "SHIFT" => modifiers.shift = true,
            "ALT" | "OPTION" => modifiers.alt = true,
            token => {
                key = Some(match token {
                    "A" => Key::A,
                    "B" => Key::B,
                    "C" => Key::C,
                    "D" => Key::D,
                    "E" => Key::E,
                    "F" => Key::F,
                    "G" => Key::G,
                    "H" => Key::H,
                    "I" => Key::I,
                    "J" => Key::J,
                    "K" => Key::K,
                    "L" => Key::L,
                    "M" => Key::M,
                    "N" => Key::N,
                    "O" => Key::O,
                    "P" => Key::P,
                    "Q" => Key::Q,
                    "R" => Key::R,
                    "S" => Key::S,
                    "T" => Key::T,
                    "U" => Key::U,
                    "V" => Key::V,
                    "W" => Key::W,
                    "X" => Key::X,
                    "Y" => Key::Y,
                    "Z" => Key::Z,
                    "F1" => Key::F1,
                    "F2" => Key::F2,
                    "F3" => Key::F3,
                    "F4" => Key::F4,
                    "F5" => Key::F5,
                    "F6" => Key::F6,
                    "F7" => Key::F7,
                    "F8" => Key::F8,
                    "F9" => Key::F9,
                    "F10" => Key::F10,
                    "F11" => Key::F11,
                    "F12" => Key::F12,
                    _ => return None,
                });
            }
        }
    }
    Some(egui::KeyboardShortcut {
        modifiers,
        logical_key: key?,
    })
}

fn shortcut_row(ui: &mut Ui, label: &str, shortcut: &mut String) {
    ui.label(label);
    let response = ui.add_sized([170.0, 22.0], TextEdit::singleline(shortcut));
    if parse_shortcut(shortcut).is_none() {
        response.on_hover_text("快捷键格式无效，例如 Ctrl+Shift+P");
        ui.colored_label(ui.visuals().error_fg_color, "格式无效");
    }
    ui.end_row();
}

fn duplicate_shortcuts(bindings: &KeyBindings) -> bool {
    let shortcuts = [
        &bindings.new_document,
        &bindings.open_file,
        &bindings.open_folder,
        &bindings.save,
        &bindings.save_as,
        &bindings.undo,
        &bindings.redo,
        &bindings.find,
        &bindings.replace,
        &bindings.command_palette,
        &bindings.bold,
        &bindings.italic,
        &bindings.link,
    ];
    let mut unique = HashSet::new();
    shortcuts
        .into_iter()
        .map(|shortcut| shortcut.trim().to_ascii_uppercase())
        .any(|shortcut| !shortcut.is_empty() && !unique.insert(shortcut))
}

fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "md" | "markdown" | "mdown" | "mkd" | "txt"
            )
        })
        .unwrap_or(false)
}

fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico"
            )
        })
}

fn markdown_resource_destination(path: &Path, base: &Path) -> String {
    let absolute_path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let absolute_base = base.canonicalize().unwrap_or_else(|_| base.to_path_buf());
    let destination = pathdiff::diff_paths(&absolute_path, &absolute_base)
        .filter(|relative| !relative.as_os_str().is_empty())
        .unwrap_or(absolute_path);
    destination
        .to_string_lossy()
        .replace('\\', "/")
        .replace('%', "%25")
        .replace(' ', "%20")
        .replace('#', "%23")
        .replace('?', "%3F")
        .replace('(', "%28")
        .replace(')', "%29")
}

fn decode_uri_fragment(fragment: &str) -> Option<String> {
    let bytes = fragment.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = uri_hex_value(*bytes.get(index + 1)?)?;
            let low = uri_hex_value(*bytes.get(index + 2)?)?;
            decoded.push((high << 4) | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

const fn uri_hex_value(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

fn path_is_within(path: &Path, allowed_root: &Path) -> bool {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let allowed_root = allowed_root
        .canonicalize()
        .unwrap_or_else(|_| allowed_root.to_path_buf());
    path.starts_with(allowed_root)
}

fn prompt_to_save(title: &str) -> MessageDialogResult {
    MessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title("关闭文档")
        .set_description(format!(
            "“{title}”尚未保存。\n\n是：保存后关闭\n否：放弃修改\n取消：继续编辑"
        ))
        .set_buttons(MessageButtons::YesNoCancel)
        .show()
}

fn line_start_byte(text: &str, one_based_line: usize) -> usize {
    if one_based_line <= 1 {
        return 0;
    }
    let mut line = 1usize;
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            line += 1;
            if line == one_based_line {
                return index + 1;
            }
        }
    }
    text.len()
}

fn next_footnote_number(source: &str) -> usize {
    let mut used = HashSet::new();
    let bytes = source.as_bytes();
    for (index, _) in source.match_indices("[^") {
        let digits_start = index + 2;
        let mut end = digits_start;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end > digits_start
            && bytes.get(end) == Some(&b']')
            && let Ok(number) = source[digits_start..end].parse::<usize>()
        {
            used.insert(number);
        }
    }
    (1..).find(|number| !used.contains(number)).unwrap_or(1)
}

#[cfg(test)]
#[path = "product_input_tests.rs"]
mod product_input_tests;

#[cfg(test)]
#[path = "product_document_tests.rs"]
mod product_document_tests;

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
