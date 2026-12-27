use crate::background::{BackgroundEvent, BackgroundTasks, ExtensionJobResult};
#[cfg(test)]
use crate::wysiwyg::*;
use crate::{
    app_state::{AppCommand, KeyBindings, PersistedState, ViewMode},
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
    presentation::*,
    recovery::{RecoveryEntry, RecoveryStore},
    resource_path::{decode_uri_component as decode_uri_fragment, local_path},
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

mod codecs;
mod exporting;
mod find;
mod library;
mod links;
mod location;
mod opening;
mod outline;
mod palette;
mod quick_open;
mod save_queue;
mod saving;
mod search;
mod shell;
mod shortcuts;
mod tables;
mod trail;
use shortcuts::event_matches_shortcut;
#[cfg(test)]
use shortcuts::parse_shortcut;
use tables::TableEditorState;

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
    shortcuts::preserve_existing_bindings(&mut state.key_bindings);
    state
}

// TextEdit owns keyboard/IME semantics. Each stage lets it consume a prefix,
// then applies one app command. A stage is acknowledged only after rendering
// the editor, since eframe also calls logic while a window is hidden.
const MAX_ORDERED_INPUT_PASSES: usize = 8;

enum InputShortcut {
    App(AppCommand),
    Escape,
    FindNext {
        forward: bool,
        document_editing: bool,
    },
    Consumed,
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
    // Drop the writer before the session releases its file locks.
    saves: save_queue::SaveQueue,
    session: DocumentSession,
    state: PersistedState,
    status: String,
    allow_close: bool,
    waiting_to_exit: bool,
    discard_recovery_on_exit: bool,
    recovery_store: RecoveryStore,
    last_recovery_write: Instant,
    recovery_error: Option<String>,
    find_open: bool,
    find_query: String,
    find_index: find::FindIndex,
    pending_find: Option<find::PendingFind>,
    replace_query: String,
    find_match_case: bool,
    find_focus_requested: Option<FindField>,
    workspace: Option<Workspace>,
    library: library::Library,
    opening: opening::Opening,
    trail: trail::Trail,
    exporting: exporting::Exports,
    outline_state: outline::OutlineState,
    external_changes: ExternalChanges,
    command_palette_open: bool,
    quick_open: Option<quick_open::QuickOpen>,
    line_jump: Option<location::LineJump>,
    workspace_search: search::WorkspaceSearch,
    command_query: String,
    command_selected: Option<usize>,
    command_focus_requested: bool,
    shortcut_draft: Option<KeyBindings>,
    codecs: codecs::Codecs,
    link_editor: Option<links::LinkEditor>,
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
            None,
            extension_registry,
            instance_coordinator,
        );
        if let Some(root) = app.state.workspace_root.clone() {
            app.library.loader.request(root);
            app.poll_workspace();
        }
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
                app.status.clone_from(&error);
                app.recovery_error = Some(error);
            }
        }

        if !startup_files.is_empty() {
            app.open_paths(startup_files);
        } else {
            app.restore_session(recovered_count);
        }
        if app.session.documents().is_empty() {
            app.new_document();
        }
        app.restore_active_view_state();
        if app
            .session
            .active()
            .is_some_and(|document| document.path.is_none() && document.content.is_empty())
        {
            app.refocus_editor();
        }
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
            saves: save_queue::SaveQueue::default(),
            session: DocumentSession::default(),
            state,
            status: String::new(),
            allow_close: false,
            waiting_to_exit: false,
            discard_recovery_on_exit: false,
            recovery_store,
            last_recovery_write: Instant::now(),
            recovery_error: None,
            find_open: false,
            find_query: String::new(),
            find_index: find::FindIndex::default(),
            pending_find: None,
            replace_query: String::new(),
            find_match_case: false,
            find_focus_requested: None,
            workspace,
            library: library::Library::default(),
            opening: opening::Opening::default(),
            trail: trail::Trail::default(),
            exporting: exporting::Exports::default(),
            outline_state: outline::OutlineState::default(),
            external_changes: ExternalChanges::new(Instant::now()),
            command_palette_open: false,
            quick_open: None,
            line_jump: None,
            workspace_search: Default::default(),
            command_query: String::new(),
            command_selected: None,
            command_focus_requested: false,
            shortcut_draft: None,
            codecs: codecs::Codecs::default(),
            link_editor: None,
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

    fn cycle_document(&mut self, forward: bool) {
        let Some(current) = self.session.active_index() else {
            return;
        };
        let count = self.session.documents().len();
        if count < 2 {
            return;
        }
        let offset = if forward { 1 } else { count - 1 };
        self.visit_document((current + offset) % count);
    }

    // A user-initiated switch should leave the editor ready for typing,
    // including when this document has never had a selection.
    fn select_document(&mut self, index: usize) {
        self.activate_document(index);
        let Some(document) = self.session.documents().get(index) else {
            return;
        };
        self.status = format!(
            "{} / {} · {}",
            index + 1,
            self.session.documents().len(),
            document.title()
        );
        if !self.dialog_open() {
            self.refocus_editor();
        }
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

    fn initial_placeholder(&self) -> bool {
        self.session.documents().len() == 1
            && self.session[0].path.is_none()
            && !self.session[0].dirty
            && self.session[0].content.is_empty()
    }

    fn remove_initial_placeholder(&mut self) {
        if self.ordered_input_pass.is_none() && self.initial_placeholder() {
            self.trail.forget(self.session[0].id());
            self.editor_surface.forget(self.session[0].id());
            self.session.remove(self.session[0].id());
        }
    }

    fn remember_recent(&mut self, path: PathBuf) {
        self.state.recent_files.retain(|existing| existing != &path);
        self.state.recent_files.insert(0, path);
        self.state.recent_files.truncate(12);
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
        self.finish_saves();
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
        self.trail.forget(id);
        self.saves.forget(id);
        self.external_changes.forget(id);
        let was_active = self.session.active_index() == Some(index);
        self.store_active_view_state();
        self.editor_surface.forget(id);
        self.session.remove(id);
        if self.session.documents().is_empty() {
            self.new_document();
            self.refocus_editor();
        } else if was_active {
            self.restore_active_view_state();
            self.select_document(self.session.active_index().expect("active successor"));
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
                    let keep_native_escape = matches!(action, InputShortcut::Escape)
                        && !self.find_open
                        && !self.command_palette_open
                        && (!self.opening.busy() || self.dialog_open());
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

    fn dialog_open(&self) -> bool {
        self.command_palette_open
            || self.shortcut_draft.is_some()
            || self.external_diff_view.is_some()
            || self.link_editor.is_some()
            || self.codecs.active()
            || self.table_editor.is_some()
            || self.about_open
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
            && !self.dialog_open()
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
        // Modal keyboard input must not target the underlying tab.
        if self.link_editor.is_some() || self.codecs.active() {
            return None;
        }
        if let egui::Event::PointerButton {
            button: button @ (egui::PointerButton::Extra1 | egui::PointerButton::Extra2),
            pressed: true,
            ..
        } = event
            && !self.dialog_open()
            && !self.editor_surface.composing()
        {
            return Some(InputShortcut::App(
                if *button == egui::PointerButton::Extra1 {
                    AppCommand::NavigateBack
                } else {
                    AppCommand::NavigateForward
                },
            ));
        }
        if document_editing
            && self.shortcut_draft.is_none()
            && let Some(command) = self.editor_input_command(event)
        {
            return Some(InputShortcut::App(command));
        }
        let bindings = &self.state.key_bindings;
        [
            (&bindings.save_as, AppCommand::SaveAs),
            (&bindings.save, AppCommand::Save),
            (&bindings.open_folder, AppCommand::OpenFolder),
            (&bindings.open_file, AppCommand::Open),
            (&bindings.new_document, AppCommand::New),
            (&bindings.command_palette, AppCommand::Palette),
            (&bindings.replace, AppCommand::Replace),
            (&bindings.workspace_search, AppCommand::WorkspaceSearch),
            (&bindings.find, AppCommand::Find),
            (&bindings.close_document, AppCommand::CloseDocument),
            (&bindings.previous_document, AppCommand::PreviousDocument),
            (&bindings.next_document, AppCommand::NextDocument),
            (&bindings.quick_open, AppCommand::QuickOpen),
            (&bindings.go_to_line, AppCommand::GoToLine),
            (&bindings.edit_link, AppCommand::EditLink),
            (&bindings.navigate_back, AppCommand::NavigateBack),
            (&bindings.navigate_forward, AppCommand::NavigateForward),
        ]
        .into_iter()
        .find_map(|(binding, action)| {
            if !event_matches_shortcut(event, binding) {
                return None;
            }
            if self.shortcut_draft.is_some() {
                return Some(InputShortcut::Consumed);
            }
            if matches!(
                action,
                AppCommand::NavigateBack | AppCommand::NavigateForward
            ) && (self.dialog_open()
                || self.editor_surface.composing()
                || matches!(event, egui::Event::Key { repeat: true, .. }))
            {
                return Some(InputShortcut::Consumed);
            }
            if let command @ (AppCommand::CloseDocument
            | AppCommand::PreviousDocument
            | AppCommand::NextDocument) = &action
                && (self.dialog_open()
                    || matches!(command, AppCommand::CloseDocument)
                        && matches!(event, egui::Event::Key { repeat: true, .. }))
            {
                return Some(InputShortcut::Consumed);
            }
            Some(InputShortcut::App(action))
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
                    Key::Escape if self.shortcut_draft.is_some() => None,
                    Key::F3 if self.dialog_open() => Some(InputShortcut::Consumed),
                    Key::Escape => Some(InputShortcut::Escape),
                    Key::F3 => Some(InputShortcut::FindNext {
                        forward: !modifiers.shift,
                        document_editing,
                    }),
                    _ => None,
                }
            } else {
                None
            }
        })
    }

    fn execute_shortcut_action(&mut self, action: InputShortcut) {
        match action {
            InputShortcut::Consumed => {}
            InputShortcut::Escape => {
                if self.command_palette_open {
                    self.close_command_palette();
                } else if self.find_open {
                    self.close_find();
                } else if self.opening.busy() && !self.dialog_open() {
                    self.cancel_open();
                }
            }
            InputShortcut::FindNext {
                forward,
                document_editing,
            } => {
                self.seek_match(forward, self.find_open && !document_editing);
            }
            InputShortcut::App(command) => self.execute(command),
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
            Some(InputShortcut::App(AppCommand::Undo)) => self.editor_surface.defer_history(false),
            Some(InputShortcut::App(AppCommand::Redo)) => self.editor_surface.defer_history(true),
            Some(InputShortcut::App(AppCommand::Format(command))) => {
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
                InputShortcut::App(AppCommand::Undo | AppCommand::Redo | AppCommand::Format(_))
            )
        {
            let pending = self
                .ordered_input_pass
                .take()
                .expect("acknowledged shell barrier");
            if !pending.remaining.is_empty() {
                let mut suffix = ctx.input_mut(|input| {
                    // begin_pass has already accounted for every key in the
                    // original packet. Restore the prefix's held keys before
                    // replay, or a first Enter after a shortcut becomes a repeat.
                    for event in pending.remaining.iter().rev() {
                        if let egui::Event::Key {
                            key,
                            pressed,
                            repeat,
                            ..
                        } = event
                        {
                            if *pressed && !repeat {
                                input.keys_down.remove(key);
                            } else {
                                input.keys_down.insert(*key);
                            }
                        }
                    }
                    input.raw.clone()
                });
                suffix.events = pending.remaining.into();
                self.ordered_raw_input.push_front(suffix);
            }
            self.execute_shortcut_action(stage.command.expect("shell command"));
            if self.session.active_id() != Some(document_id)
                && self.state.view_mode != ViewMode::Preview
            {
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
            AppCommand::New => {
                self.navigate(Self::new_document);
                if !self.dialog_open() {
                    self.refocus_editor();
                }
            }
            AppCommand::CloseDocument => {
                if let Some(index) = self.session.active_index() {
                    self.close_document(index);
                }
            }
            AppCommand::NextDocument => self.cycle_document(true),
            AppCommand::PreviousDocument => self.cycle_document(false),
            AppCommand::NavigateBack => self.follow_history(false),
            AppCommand::NavigateForward => self.follow_history(true),
            AppCommand::Open => self.open_dialog(),
            AppCommand::OpenFolder => self.open_folder_dialog(),
            AppCommand::Find => self.open_find(FindField::Query),
            AppCommand::Replace => self.open_find(FindField::Replacement),
            AppCommand::Palette => self.open_command_palette(),
            AppCommand::QuickOpen => self.open_quick_open(),
            AppCommand::WorkspaceSearch => self.open_workspace_search(),
            AppCommand::GoToLine => self.open_line_jump(),
            AppCommand::ShortcutSettings => {
                self.editor_surface.cancel_focus_request();
                self.shortcut_draft = Some(self.state.key_bindings.clone());
            }
            AppCommand::Save => self.request_save(),
            AppCommand::SaveAll => {
                self.save_all();
            }
            AppCommand::SaveAs => self.save_active(true),
            AppCommand::ReopenEncoding => self.reopen_encoding(),
            AppCommand::SaveAsUtf8 => {
                self.save_active_with_encoding(true, Some(TextEncoding::Utf8))
            }
            AppCommand::Undo => self.undo_active(),
            AppCommand::Redo => self.redo_active(),
            AppCommand::ExportHtml | AppCommand::ExportPdf | AppCommand::Print => {
                self.request_export(command)
            }
            AppCommand::EditTable => self.open_table_editor(),
            AppCommand::EditLink => self.open_link_editor(),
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
        self.poll_workspace();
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
        self.navigate(|app| app.queue_editor_selection(char_index..char_index));
        self.status = format!("已跳转到第 {one_based_line} 行");
    }

    fn refocus_editor(&mut self) {
        if self.state.view_mode != ViewMode::Preview && self.session.active_id().is_some() {
            let cursor = self
                .editor_surface
                .cursor()
                .unwrap_or_else(|| CCursorRange::one(CCursor::new(0)));
            self.editor_surface.select_cursor(cursor);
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
            let mut dropped_root = None;
            for path in paths {
                if path.is_dir() {
                    dropped_root = Some(path);
                } else if is_markdown_path(&path) {
                    documents.push(path);
                } else {
                    resources.push(path);
                }
            }
            if let Some(root) = &dropped_root {
                self.open_workspace(root.clone());
            }
            if resources.is_empty() {
                self.open_paths(documents);
            } else if !documents.is_empty() && !self.open_paths_now(documents) {
                return;
            }
            for path in resources {
                self.insert_resource(path, dropped_root.as_deref());
            }
        }
    }

    fn insert_resource(&mut self, path: PathBuf, dropped_root: Option<&Path>) {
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
            .or(dropped_root)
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
            Ok(()) => self.insert_resource(path, None),
            Err(error) => self.show_error(
                "粘贴图片失败",
                &format!("无法写入 {}：{error}", path.display()),
            ),
        }
    }

    fn save_recovery_snapshot_if_due(&mut self) {
        if let Some(result) = self.recovery_store.poll_write() {
            self.note_recovery_result(result);
        }
        if self.last_recovery_write.elapsed() >= Duration::from_secs(5) {
            self.schedule_recovery_snapshot();
        }
    }

    fn schedule_recovery_snapshot(&mut self) {
        if self.saves.busy() || self.recovery_store.writing() {
            return;
        }
        self.last_recovery_write = Instant::now();
        if let Some(result) = self.recovery_store.schedule(self.session.documents()) {
            self.note_recovery_result(result);
        }
    }

    fn save_recovery_snapshot(&mut self) {
        self.last_recovery_write = Instant::now();
        let result = self
            .recovery_store
            .save_if_changed(self.session.documents());
        self.note_recovery_result(result);
    }

    fn finish_recovery_on_exit(&self) -> Result<(), String> {
        if self.discard_recovery_on_exit
            || self
                .session
                .documents()
                .iter()
                .all(|document| !document.dirty)
        {
            self.recovery_store.clear()
        } else {
            self.recovery_store.save(self.session.documents())
        }
    }

    fn note_recovery_result(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => {
                if self.recovery_error.take().as_ref() == Some(&self.status) {
                    self.status = "草稿恢复记录已更新".to_owned();
                }
            }
            Err(error) => {
                if self.recovery_error.as_ref() != Some(&error) {
                    self.status.clone_from(&error);
                    self.recovery_error = Some(error);
                }
            }
        }
    }

    fn interacting(ctx: &Context) -> bool {
        ctx.input(|input| {
            input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key { pressed: true, .. }
                        | egui::Event::Text(_)
                        | egui::Event::Cut
                        | egui::Event::Paste(_)
                        | egui::Event::Ime(
                            egui::ImeEvent::Preedit { .. } | egui::ImeEvent::Commit(_)
                        )
                        | egui::Event::PointerButton { pressed: true, .. }
                        | egui::Event::MouseWheel { .. }
                        | egui::Event::AccessKitActionRequest(_)
                )
            })
        })
    }

    fn poll_external_changes(&mut self, ctx: &Context) {
        // The editor consumes text and IME events later in this same frame.
        // Do not rebind it underneath a pending edit or composition. Table
        // and link dialogs also have drafts outside the document buffer.
        if self.table_editor.is_some()
            || self.link_editor.is_some()
            || self.editor_surface.composing()
            || self.codecs.active()
            || Self::interacting(ctx)
        {
            return;
        }
        let repaint = ctx.clone();
        let events = self.external_changes.poll_excluding_saves(
            &mut self.session,
            Instant::now(),
            |id| self.saves.pending(id),
            move || repaint.request_repaint(),
        );
        self.apply_external_events(events);
        if self.external_changes.pending() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    #[cfg(test)]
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
                ExternalEvent::Error { error, .. } | ExternalEvent::Unavailable(error) => {
                    errors.push(error)
                }
                ExternalEvent::Conflict { .. } => {}
            }
        }
        if !errors.is_empty() {
            self.status = errors.join("；");
        } else if let Some(path) = last_reloaded {
            // A narrow status bar truncates the right edge. Lead with the
            // filename and keep its directory available in the full tooltip.
            self.status = match (path.file_name(), path.parent()) {
                (Some(name), Some(parent)) => {
                    format!("已重载 {} · {}", name.to_string_lossy(), parent.display())
                }
                _ => format!("已重载 {}", path.display()),
            };
        }
    }

    fn reconcile_reloaded_document(&mut self, id: u64) {
        self.saves.forget(id);
        self.trail.forget(id);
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
        if self.saves.pending(self.session[index].id())
            || !self.external_changes.has_conflict(self.session[index].id())
        {
            return;
        }

        let document_id = self.session[index].id();
        let mut reload = false;
        let mut save_as = false;
        let mut compare = false;
        let mut merge = false;
        let mut relink = false;
        let missing = self.external_changes.missing(document_id);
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
                        "磁盘文件已移动或删除。可重新定位，或将当前内容另存为新文件。"
                    } else {
                        "磁盘文件已发生变化，当前编辑内容尚未覆盖。"
                    },
                );
                ui.horizontal_wrapped(|ui| {
                    if missing && ui.button("重新定位…").command_clicked() {
                        relink = true;
                    }
                    if ui
                        .add_enabled(!missing, Button::new("从磁盘重新加载"))
                        .command_clicked()
                    {
                        reload = true;
                    }
                    if ui
                        .add_enabled(!missing, Button::new("比较"))
                        .command_clicked()
                    {
                        compare = true;
                    }
                    if ui
                        .add_enabled(!missing, Button::new("三方合并"))
                        .command_clicked()
                    {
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
        let previous = self.editor_surface.outline_position(mode);
        let find = (self.find_open
            && self.find_index.valid_for(
                &self.session[index],
                &self.find_query,
                self.find_match_case,
            ))
        .then_some(&self.find_index);
        let output = self.editor_surface.show(
            ui,
            &mut self.session[index],
            EditorOptions {
                find,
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
        // The outline panel is painted before the central editor.
        if self.state.show_outline && self.editor_surface.outline_position(mode) != previous {
            ui.ctx().request_repaint();
        }
        let document_id = self.session[index].id();
        if !output.notice.is_empty() {
            self.status = output.notice;
        }
        if let Some(destination) = output.destination {
            self.open_preview_destination(index, &destination);
        }
        for command in output.commands {
            let command = match command {
                EditorCommand::PasteImage => AppCommand::PasteImage,
                EditorCommand::EditTable => AppCommand::EditTable,
                EditorCommand::RevealMatch => {
                    self.status = "已在源码中定位隐藏内容".to_owned();
                    ui.ctx().request_repaint();
                    AppCommand::SetView(ViewMode::Edit)
                }
            };
            self.execute(command);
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
        use editing::link::Destination;
        // Previously saved absolute paths are still subject to the same
        // workspace checks. The editor itself only creates relative paths.
        let path_part = destination.split(['#', '?']).next().unwrap_or_default();
        if Path::new(path_part).is_absolute() {
            self.open_local_preview_link(index, destination);
            return;
        }
        match editing::link::destination(destination) {
            Ok(Destination::Heading(raw)) => {
                let anchor = decode_uri_fragment(raw).unwrap_or_else(|| raw.to_owned());
                self.navigate(|app| app.jump_to_anchor(index, &anchor));
            }
            Ok(Destination::Relative(url)) => self.open_local_preview_link(index, url),
            Ok(Destination::External(url)) => {
                if let Err(error) = open::that(url.as_str()) {
                    self.status = format!("无法打开链接：{error}");
                }
            }
            Err(reason) => self.status = format!("未打开链接。{reason}"),
        }
    }

    fn open_local_preview_link(&mut self, index: usize, destination: &str) {
        let fragment = destination
            .split_once('#')
            .and_then(|(_, fragment)| decode_uri_fragment(fragment));
        let link_path = match local_path(destination) {
            Ok(path) => path,
            Err(reason) => {
                self.status = format!("未打开链接。{reason}");
                return;
            }
        };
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

        let Ok(target) = crate::document::canonical_document_path(&resolved) else {
            self.status = format!("链接目标不存在或不可访问：{}", resolved.display());
            return;
        };
        if !path_is_within(&target, allowed_root) {
            self.status = format!("已阻止打开工作区之外的本地路径：{}", resolved.display());
        } else if is_markdown_path(&resolved) || is_markdown_path(&target) {
            self.open_linked_document(target, fragment);
        } else if let Err(reason) = check_attachment(&target, allowed_root, confirm_attachment) {
            self.status = reason.into();
        } else if let Err(error) = open::that(&target) {
            self.status = format!("无法打开 {}：{error}", resolved.display());
        }
    }

    fn jump_to_anchor(&mut self, index: usize, anchor: &str) {
        let target = self.session[index].resolve_anchor(anchor);
        if target.is_some() {
            self.activate_document(index);
        }
        self.reveal_anchor(anchor, target);
    }

    fn reveal_anchor(&mut self, anchor: &str, target: Option<crate::document::HeadingLocation>) {
        if let Some(target) = target {
            self.queue_editor_selection(target.at..target.at);
            self.status = format!("已定位到：{}", target.title);
        } else {
            self.status = format!("找不到文档内锚点：#{anchor}");
        }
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
        let cancel_open = self.opening.take_cancel(raw);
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
            if cancel_open {
                self.cancel_open();
            }
            if self.ordered_input_pass.is_some()
                || self.ordered_shell_pending
                || self.opening.waiting_for_editor
            {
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
        // Some IMEs deliver both a candidate and the key used to accept it.
        // Once split into separate passes that Enter looks like a command.
        // Suppress the paired key in command fields, table cells and the encoding picker.
        let focused = ctx.memory(|memory| memory.focused());
        let inline_cell = focused.is_some_and(|id| self.editor_surface.editing_table_cell(id));
        if inline_cell
            || self.codecs.active()
            || self
                .link_editor
                .as_ref()
                .is_some_and(|editor| focused.is_some_and(|id| editor.editing_field(id)))
            || (self.command_palette_open || self.find_open || self.table_editor.is_some())
                && focused.is_some_and(|id| {
                    id == palette::query_id()
                        || id == quick_open::query_id()
                        || id == search::query_id()
                        || id == location::query_id()
                        || id == FindField::Query.id()
                        || id == FindField::Replacement.id()
                        || self
                            .table_editor
                            .as_ref()
                            .is_some_and(|draft| draft.editing_cell(id))
                })
        {
            let mut candidate = false;
            raw.events.retain(|event| {
                match event {
                    egui::Event::Ime(
                        egui::ImeEvent::Commit(_) | egui::ImeEvent::Preedit { .. },
                    ) => candidate = true,
                    egui::Event::Ime(_) | egui::Event::Key { pressed: false, .. } => {}
                    egui::Event::Key {
                        key: Key::Enter,
                        pressed: true,
                        ..
                    } if candidate => {
                        candidate = false;
                        return false;
                    }
                    _ => candidate = false,
                }
                true
            });
        }
        // A keyboard-only editor packet can use the ordered pass scheduler.
        // Mixed packets need real native boundaries, including for a button
        // activated by Enter immediately before a save shortcut.
        let editor_focused = self.editor_owns_keyboard(ctx) && raw.focused;
        // Without a focused widget, an immediate format command places the
        // caret inside its new delimiters and delivers text to that editor.
        let no_widget_focused = ctx.memory(|memory| memory.focused().is_none());
        // These keys switch the focused cell. Preserve the text on either
        // side in separate passes, including an IME commit followed by Tab.
        let moves_cell = |event: &egui::Event| {
            inline_cell
                && matches!(event,egui::Event::Key{
            key:Key::Tab|Key::Enter|Key::ArrowLeft|Key::ArrowRight|Key::ArrowUp|Key::ArrowDown|Key::Delete|Key::Backspace,
            modifiers, pressed:true,..} if !modifiers.command&&!modifiers.alt&&!modifiers.ctrl&&!modifiers.mac_cmd)
        };
        let can_stage = editor_focused
            && !raw.events.iter().any(moves_cell)
            && raw.dropped_files.is_empty()
            && raw.hovered_files.is_empty()
            && raw
                .viewports
                .values()
                .all(|viewport| viewport.events.is_empty())
            && raw.events.iter().all(is_editor_event);
        let batched_drag = has_batched_drag(ctx, &raw.events);
        let classify = |event: &egui::Event, first: bool| match event {
            _ if moves_cell(event) => InputGroup::Standalone,
            egui::Event::PointerButton {
                button: egui::PointerButton::Primary,
                ..
            } if batched_drag => InputGroup::Standalone,
            egui::Event::Key {
                key, pressed: true, ..
            } if first
                && !editor_focused
                && (matches!(key, Key::Enter | Key::Tab | Key::Escape)
                    || match self.input_shortcut_action(event, true) {
                        Some(InputShortcut::App(AppCommand::Format(_))) => !no_widget_focused,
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
        if visible && !self.ordered_raw_input.is_empty() && !self.opening.waiting_for_editor {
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
        self.codecs.reap_cancelled();
        self.poll_saves(ctx);
        self.poll_export(ctx);
        self.poll_open(ctx);
        // A later open request must not change which document receives a
        // queued edit or save, even on the last packet of the batch.
        if !self.replaying_input && self.ordered_raw_input.is_empty() {
            self.poll_instance_requests(ctx);
            self.poll_background();
            if self.library.loader.target().is_some() {
                ctx.request_repaint_after(Duration::from_millis(40));
            }
        }
        self.handle_shortcuts(ctx);
        if self.ordered_input_pass.is_some() {
            return;
        }
        self.restore_ordered_input_budget(ctx);
        self.handle_dropped_files(ctx);
        self.save_recovery_snapshot_if_due();
        if !self.replaying_input && self.ordered_raw_input.is_empty() {
            self.poll_external_changes(ctx);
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
        let settings_open = self.shortcut_draft.is_some();
        self.shortcut_settings(ui);
        let link_open = self.link_editor.is_some();
        self.link_window(ui);
        self.external_diff_window(ui);
        self.table_editor_window(ui);
        self.external_change_bar(ui);
        self.status_bar(ui);
        let codec_open = self.codecs.active();
        self.codec_window(ui);
        self.outline(ui);
        self.editor(ui);
        self.launch_open(ui.ctx());
        if completing_shell_barrier {
            self.ordered_shell_pending = false;
            self.restore_ordered_input_budget(ui.ctx());
            ui.ctx().request_repaint();
        }
        // A closing egui modal still blocks its underlying widgets for a
        // pass. Queue the cursor after drawing the disabled editor, and
        // hold subsequent keyboard input until it can accept focus again.
        if self.shortcut_draft.is_none()
            && self.link_editor.is_none()
            && !self.codecs.active()
            && (codec_open
                || settings_open
                || link_open
                || ui.memory(|m| {
                    m.top_modal_layer().is_some_and(|layer| {
                        layer == shortcuts::settings_layer()
                            || layer == links::modal_layer()
                            || layer == codecs::modal_layer()
                    })
                }))
        {
            self.refocus_editor();
            self.ordered_shell_pending = true;
            ui.ctx()
                .request_discard("restore editor after closing a modal");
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
        self.opening.preserve_pending_session(&mut self.state);
        eframe::set_value(storage, APP_STATE_KEY, &self.state);
        eframe::set_value(storage, UI_EXPERIENCE_KEY, &CURRENT_UI_EXPERIENCE);
        // eframe also saves settings periodically on the UI thread. Share the
        // ordinary checkpoint timer here. on_exit handles the final barrier.
        if !self.discard_recovery_on_exit {
            self.save_recovery_snapshot_if_due();
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.finish_saves();
        if self.finish_recovery_on_exit().is_err() {
            diagnostics::append_event("WARN", "Could not finalize draft recovery on exit").ok();
        }
        // Window managers can bypass the ordinary close event.
        self.finish_export();
        diagnostics::append_event("INFO", "RUPORA exited normally").ok();
    }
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
    let absolute_path =
        crate::document::canonical_document_path(path).unwrap_or_else(|_| path.to_path_buf());
    let absolute_base =
        crate::document::canonical_document_path(base).unwrap_or_else(|_| base.to_path_buf());
    let destination = pathdiff::diff_paths(&absolute_path, &absolute_base)
        .filter(|relative| !relative.as_os_str().is_empty())
        .unwrap_or(absolute_path);
    resource_url(&destination)
}

fn resource_url(destination: &Path) -> String {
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

fn check_attachment(
    path: &Path,
    allowed_root: &Path,
    confirm: impl FnOnce(&Path) -> bool,
) -> Result<(), &'static str> {
    if !path.is_file() && !path.is_dir() {
        return Err("链接目标不是普通文件或目录");
    }
    let familiar = path.is_file()
        && (is_image_path(path)
            || path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")));
    if !familiar && !confirm(path) {
        return Err("已取消打开附件");
    }
    // A system dialog may be open for an arbitrary time. Re-check the
    // actual target instead of launching a replacement alias.
    if !crate::document::canonical_document_path(path).is_ok_and(|actual| actual == path)
        || !path_is_within(path, allowed_root)
    {
        return Err("附件位置已更改，请重新选择");
    }
    Ok(())
}

fn confirm_attachment(path: &Path) -> bool {
    MessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title("用系统应用打开附件？")
        .set_description(format!(
            "此链接会在 Rupora 之外打开目标。某些文件能运行程序，请确认来源可信后再继续。\n\n{}",
            path.display()
        ))
        .set_buttons(MessageButtons::YesNo)
        .show()
        == MessageDialogResult::Yes
}

fn path_is_within(path: &Path, allowed_root: &Path) -> bool {
    let (Ok(path), Ok(root)) = (
        crate::document::canonical_document_path(path),
        crate::document::canonical_document_path(allowed_root),
    ) else {
        return false;
    };
    path.starts_with(root)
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
