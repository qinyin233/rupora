use crate::background::{BackgroundEvent, BackgroundTasks, ExtensionJobResult};
#[cfg(test)]
use crate::wysiwyg::*;
use crate::{
    app_state::{AppCommand, KeyBindings, PersistedState, ReleasePage, ViewMode},
    diagnostics,
    document::{Document, DocumentSnapshot, EditKind, TextEncoding, watch::ReloadEdit},
    editing::{self, MarkdownCommand, char_to_byte},
    editor::{
        EditIntent, EditorBookmark, EditorCommand, EditorOptions, EditorSurface,
        cursor_range_to_char_range,
    },
    export,
    extensions::ExtensionRegistry,
    external_changes::{ExternalChanges, ExternalEvent},
    instance::InstanceCoordinator,
    markdown,
    presentation::*,
    recovery::RecoveryStore,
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
    collections::{HashMap, HashSet, VecDeque},
    fs,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

mod codecs;
mod exporting;
mod fields;
mod find;
mod library;
mod links;
mod location;
mod opening;
mod outline;
mod palette;
mod pasting;
mod quick_open;
mod review;
mod save_queue;
mod saving;
mod search;
mod shell;
mod shortcuts;
mod startup;
mod tables;
mod trail;
#[cfg(any(windows, test))]
mod window;
use shortcuts::event_matches_shortcut;
#[cfg(test)]
use shortcuts::parse_shortcut;
use tables::TableEditorState;

const APP_STATE_KEY: &str = "rupora-native-state";
const UI_EXPERIENCE_KEY: &str = "rupora-native-ui-experience";
const CURRENT_UI_EXPERIENCE: u32 = 3;
const RECOVERY_INTERVAL: Duration = Duration::from_secs(5);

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum FindFocus {
    SelectAll(FindField),
    Restore(FindField),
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

// Use the same boundaries before the first widget has focus, when a
// pointer or focus transition forces native replay, and in editor passes.
fn starts_new_step(previous: &mut Option<EditIntent>, event: &egui::Event) -> bool {
    let Some(next) = EditIntent::of(event) else {
        return false;
    };
    previous
        .replace(next)
        .is_some_and(|last| !next.continues(last))
}

fn mixed_edits(events: &[egui::Event]) -> bool {
    let mut intent = None;
    events
        .iter()
        .any(|event| starts_new_step(&mut intent, event))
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
    restore_window(ctx);
}

fn restore_window(ctx: &Context) {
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
    let mut intent = None;
    while let Some(event) = remaining.pop_front() {
        // Subsequent keyboard runs will be classified again on delivery,
        // once the preceding gesture has established their actual focus.
        let group = classify(
            &event,
            groups.is_empty() || (groups.len() == 1 && previous == InputGroup::Keyboard),
        );
        if group != previous {
            intent = None;
        }
        let new_step = group == InputGroup::Keyboard && starts_new_step(&mut intent, &event);
        if group != InputGroup::Standalone && group == previous && !new_step {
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
    #[cfg(any(windows, test))]
    placement: window::Placement,
    // Drop the writer before the session releases its file locks.
    saves: save_queue::SaveQueue,
    session: DocumentSession,
    state: PersistedState,
    status: String,
    file_notice: Option<shell::FileNotice>,
    update_notice: Option<String>,
    allow_close: bool,
    waiting_to_exit: bool,
    discard_recovery_on_exit: bool,
    recovery_store: RecoveryStore,
    startup: Option<startup::Startup>,
    recovered_copies: HashMap<u64, startup::RecoveredCopy>,
    next_recovery_write: Instant,
    recovery_error: Option<String>,
    find_open: bool,
    replace_expanded: bool,
    find_query: String,
    find_index: find::FindIndex,
    pending_find: Option<find::PendingFind>,
    replace_query: String,
    find_match_case: bool,
    find_focus_requested: Option<FindFocus>,
    find_bar_field: FindField,
    prior_find_field: Option<FindField>,
    compact_navigation: bool,
    menu_keys: shell::MenuKeys,
    workspace: Option<Workspace>,
    library: library::Library,
    opening: opening::Opening,
    trail: trail::Trail,
    exporting: exporting::Exports,
    paste: pasting::Paste,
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
    reviews: review::Reviews,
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
    pub const DEFAULT_WINDOW_SIZE: [f32; 2] = [1320.0, 860.0];
    /// Preferred minimum client size in logical points.
    pub const MIN_WINDOW_SIZE: [f32; 2] = [820.0, 560.0];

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
        #[cfg(any(windows, test))]
        {
            app.placement = window::Placement::load(creation_context.storage);
        }
        if let Some(root) = app.state.workspace_root.clone() {
            app.library.loader.request(root);
            app.poll_workspace();
        }
        if let Some(error) = extension_error {
            app.status = error;
        }

        app.start_recovery(startup_files);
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
            #[cfg(any(windows, test))]
            placement: window::Placement::default(),
            saves: save_queue::SaveQueue::default(),
            session: DocumentSession::default(),
            state,
            status: String::new(),
            file_notice: None,
            update_notice: None,
            allow_close: false,
            waiting_to_exit: false,
            discard_recovery_on_exit: false,
            recovery_store,
            startup: None,
            recovered_copies: HashMap::new(),
            next_recovery_write: Instant::now() + RECOVERY_INTERVAL,
            recovery_error: None,
            find_open: false,
            replace_expanded: false,
            find_query: String::new(),
            find_index: find::FindIndex::default(),
            pending_find: None,
            replace_query: String::new(),
            find_match_case: false,
            find_focus_requested: None,
            find_bar_field: FindField::Query,
            prior_find_field: None,
            compact_navigation: false,
            menu_keys: shell::MenuKeys::default(),
            workspace,
            library: library::Library::default(),
            opening: opening::Opening::default(),
            trail: trail::Trail::default(),
            exporting: exporting::Exports::default(),
            paste: pasting::Paste::default(),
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
            reviews: review::Reviews::default(),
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
        let view = self
            .editor_surface
            .remember(document.id(), self.state.view_mode);
        if let Some(path) = document.path.as_ref() {
            if let Some(cursor) = view.cursor {
                self.state
                    .cursor_positions
                    .insert(path.clone(), cursor.primary.index.0);
            }
            self.state
                .scroll_positions
                .insert(path.clone(), view.scroll_ratio);
            if self.state.view_mode == ViewMode::Preview
                && let Some(at) = self
                    .editor_surface
                    .reading_position(document.snapshot_token())
                && let Some(mark) = at.bookmark(&document.content)
            {
                self.state.reading_positions.insert(path.clone(), mark);
            } else {
                self.state.reading_positions.remove(path);
            }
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
            ..Default::default()
        };
        if let Some(mode) = self.editor_surface.bind_document(document, fallback) {
            self.state.view_mode = mode;
        }
        if self.state.view_mode == ViewMode::Preview
            && let Some(document) = self.session.active_mut()
        {
            let mark = document
                .path
                .as_ref()
                .and_then(|p| self.state.reading_positions.get(p));
            self.editor_surface.restore_reading(document, mark);
        }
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

    // Only a real draft should leave reading mode. Empty placeholders
    // used during background opening must preserve it for the target.
    fn new_draft(&mut self) {
        self.new_document();
        if self.state.view_mode == ViewMode::Preview {
            self.execute(AppCommand::SetView(ViewMode::Hybrid));
        }
        if !self.dialog_open() {
            self.refocus_editor();
        }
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

    fn document_number(&self, index: usize) -> String {
        format!("{} / {}", index + 1, self.session.documents().len())
    }

    fn document_position(&self, index: usize) -> String {
        let doc = &self.session[index];
        let number = self.document_number(index);
        match &doc.path {
            Some(path) => format!("{number} · {}", path.display()),
            None => format!("{number} · {}", doc.title()),
        }
    }

    fn show_document_position(&mut self, index: usize) {
        self.status = self.document_position(index);
        self.file_notice = Some(shell::FileNotice::new(
            &self.session[index],
            self.document_number(index),
            &self.status,
        ));
    }

    // A user-initiated switch should leave the editor ready for typing,
    // including when this document has never had a selection.
    fn select_document(&mut self, index: usize) {
        self.activate_document(index);
        if self.session.active_index() != Some(index) {
            return;
        }
        self.show_document_position(index);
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
        let [doc] = self.session.documents() else {
            return false;
        };
        // Undoing the first edit or deleting the final character can return
        // an untitled note to its clean state while its history is still useful.
        doc.path.is_none()
            && !doc.dirty
            && doc.content.is_empty()
            && !doc.can_undo()
            && !doc.can_redo()
            && !self.paste.targets(doc.id())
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
        let before = self.editor_surface.history_selection(selection.clone());
        self.session[index].edit_with_selection(kind, before, |content| {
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
        let before = self.editor_surface.history_selection(selection.clone());
        self.session[index].edit_with_selection(EditKind::Format, before, |content| {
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
        if self.paste.targets(self.session[index].id()) {
            self.status = "请先插入或取消待处理的图片，再关闭文稿".into();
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
        self.recovered_copies.remove(&id);
        let active = self.session.active_index();
        let showing_position = active.is_some_and(|i| self.status == self.document_position(i));
        self.store_active_view_state();
        self.editor_surface.forget(id);
        self.session.remove(id);
        if let Some(next) = self.session.active_index() {
            if active == Some(index) {
                self.restore_active_view_state();
                self.select_document(next);
            } else if showing_position {
                self.show_document_position(next);
            }
        } else {
            self.new_draft();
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
        if self.reviews.active() || self.codecs.active() || self.about_open {
            // Holding a button's activation key must not also click the next
            // action that appears in the same place on a new page.
            ctx.input_mut(|input| {
                input.events.retain(|event| {
                    !matches!(
                        event,
                        egui::Event::Key {
                            key: Key::Space | Key::Enter,
                            pressed: true,
                            repeat: true,
                            ..
                        }
                    )
                })
            });
            return;
        }
        self.handle_popup_keys(ctx);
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
                    || mixed_edits(&input.events)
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
            || self.reviews.active()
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
        if self.link_editor.is_some()
            || self.codecs.active()
            || self.reviews.active()
            || self.about_open
        {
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
            let mut intent = None;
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
                if starts_new_step(&mut intent, &event) {
                    pending.remaining.push_front(event);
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
        let Some(mut stage) = pending.stage.take() else {
            return;
        };
        // A quick link usually leaves the caret in the document. On an
        // existing link the editor already opened the address sheet. Treat
        // only that case as a focus change before dispatching the suffix.
        if self.link_editor.is_some()
            && matches!(
                stage.command,
                Some(InputShortcut::App(AppCommand::Format(
                    MarkdownCommand::Link
                )))
            )
        {
            stage.command = Some(InputShortcut::Consumed);
        }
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
            AppCommand::New => self.navigate(Self::new_draft),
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
            AppCommand::OpenReleasePage(page) => self.open_release_page(page),
            AppCommand::About => {
                self.editor_surface.cancel_focus_request();
                self.about_open = true;
            }
            AppCommand::Format(MarkdownCommand::Link) => self.start_link(true),
            AppCommand::Format(command) => self.apply_format(command),
            AppCommand::SetView(mode) => {
                if self.state.view_mode != mode {
                    self.editor_surface.change_mode(mode);
                }
                self.state.view_mode = mode;
            }
        }
    }

    fn update_retry_label(&self, ctx: &Context) -> Option<String> {
        let wait = self.background.update_retry_after()?;
        let minutes = updater::retry_minutes(wait);
        // Only repaint at the next label change while this command is visible.
        ctx.request_repaint_after(wait.saturating_sub(Duration::from_secs((minutes - 1) * 60)));
        Some(format!("检查更新 · 约 {minutes} 分钟后重试"))
    }

    fn start_update_check(&mut self) {
        let message = match self.background.start_update_check() {
            Ok(()) => "正在后台检查更新…".to_owned(),
            Err(error) => error,
        };
        self.show_update_message(message);
    }

    fn show_update_message(&mut self, message: String) {
        // Only refresh this particular message. A later save or edit owns
        // the status bar even if the update deadline has not passed yet.
        self.update_notice = self
            .background
            .update_retry_after()
            .map(|_| message.clone());
        self.status = message;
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
            Ok(UpdateStatus::Current { .. }) => {
                self.status = format!("当前已是最新版本（{}）", env!("CARGO_PKG_VERSION"));
            }
            Ok(UpdateStatus::Available(info)) => {
                self.status = format!("发现新版本 {}，可从“帮助”菜单打开发布页", info.version);
            }
            Err(error) => {
                diagnostics::append_event("WARN", &format!("update check failed: {error}")).ok();
                self.show_update_message(format!("检查更新失败：{error}"));
            }
        }
    }

    fn open_release_page(&mut self, page: ReleasePage) {
        let url = page.url(self.background.available_update());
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

    fn poll_instance_requests(&mut self, ctx: &Context, visible: bool) {
        let Some(coordinator) = &mut self.instance_coordinator else {
            return;
        };
        let result = if visible {
            coordinator.poll()
        } else {
            coordinator.peek()
        };
        match result {
            Ok(Some(_)) if !visible => restore_window(ctx),
            Ok(Some(request)) => {
                if !request.paths.is_empty() {
                    self.open_paths(request.paths);
                }
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            Err(error) => {
                diagnostics::append_event("WARN", &format!("instance inbox failed: {error}")).ok();
                self.status = format!("读取第二实例请求失败：{error}");
            }
            Ok(None) => {}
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
        let char_index = self
            .editor_surface
            .source_line_start(&self.session[index], one_based_line);
        self.navigate(|app| app.queue_editor_selection(char_index..char_index));
        self.status = format!("已跳转到第 {one_based_line} 行");
    }

    fn refocus_editor(&mut self) {
        if self.state.view_mode != ViewMode::Preview && self.session.active_id().is_some() {
            self.editor_surface.refocus();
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
                if let Err(error) = self.insert_resource(&path, dropped_root.as_deref()) {
                    self.status = error;
                }
            }
        }
    }

    fn insert_resource(&mut self, path: &Path, dropped_root: Option<&Path>) -> Result<(), String> {
        let index = self.session.active_index().ok_or("没有可插入资源的文稿")?;
        if !path.is_file() {
            return Err(format!("资源不存在：{}", path.display()));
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
            });
        // A process working directory is not a valid anchor for a new draft.
        let destination = match base {
            Some(base) => markdown_resource_destination(path, base),
            None => resource_url(&crate::document::canonical_document_path(path)?),
        };
        local_path(&destination).map_err(|e| format!("无法插入资源：{e}"))?;
        let label = path
            .file_stem()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "resource".to_owned());
        let image = is_image_path(path);
        let selection = self.active_selection(index);
        let mut next = selection.clone();
        let before = self.editor_surface.history_selection(selection.clone());
        self.session[index].edit_with_selection(EditKind::Other, before, |content| {
            next = editing::insert_resource_link(content, selection, &label, &destination, image);
            Some(next.clone())
        });
        self.finish_document_edit(self.session[index].id(), Some(next));
        self.status = if image {
            format!("已插入图片：{}", path.display())
        } else {
            format!("已插入附件链接：{}", path.display())
        };
        Ok(())
    }

    fn save_recovery_snapshot_if_due(&mut self) {
        if self.discard_recovery_on_exit || self.recovery_store.protected() {
            return;
        }
        if let Some(result) = self.recovery_store.poll_write() {
            self.note_recovery_result(result);
        }
        if Instant::now() >= self.next_recovery_write {
            self.schedule_recovery_snapshot();
        }
    }

    fn schedule_recovery_snapshot(&mut self) {
        if self.recovery_store.protected() {
            return;
        }
        if self.saves.busy() || self.recovery_store.writing() {
            // A review may have changed the disk baseline while the old
            // checkpoint was in flight. Retry on the first idle pass.
            self.next_recovery_write = Instant::now();
            return;
        }
        self.next_recovery_write = Instant::now() + RECOVERY_INTERVAL;
        if let Some(result) = self.recovery_store.schedule(self.session.documents()) {
            self.note_recovery_result(result);
        }
    }

    fn save_recovery_snapshot(&mut self) {
        if self.recovery_store.protected() {
            return;
        }
        self.next_recovery_write = Instant::now() + RECOVERY_INTERVAL;
        let result = self
            .recovery_store
            .save_if_changed(self.session.documents());
        self.note_recovery_result(result);
    }

    fn finish_recovery_on_exit(&self) -> Result<(), String> {
        if self.startup.is_some() {
            return Ok(());
        }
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

    // A worker can finish between two passes of a single native packet.
    // Keep the modal in front of its remaining IME, Escape and click events.
    fn modal_input_pending(&self, ctx: &Context) -> bool {
        !self.ordered_raw_input.is_empty()
            || ctx.input(|input| input.pointer.any_down())
            || Self::interacting(ctx)
    }

    fn document_input_pending(&self, ctx: &Context) -> bool {
        // The editor consumes text and IME events later in this same frame.
        // Do not rebind it underneath a pending edit or composition. Table
        // and link dialogs also have drafts outside the document buffer.
        self.table_editor.is_some()
            || self.link_editor.is_some()
            || self.editor_surface.composing()
            || self.codecs.active()
            || self.reviews.active()
            || self.about_open
            || self.shortcut_draft.is_some()
            || fields::busy(ctx)
            || egui::Popup::is_any_open(ctx)
            // A drag spans multiple passes without any new button presses.
            || ctx.input(|i| i.pointer.any_down() || i.pointer.any_released() || i.any_touches())
            || Self::interacting(ctx)
    }

    fn poll_external_changes(&mut self, ctx: &Context) {
        if self.document_input_pending(ctx) {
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
                ExternalEvent::Reloaded {
                    document_id,
                    path,
                    edit,
                } => {
                    // Inactive tabs can be restored on the next launch
                    // without another activation in this session.
                    if let Some(edit) = edit {
                        if let Some(at) = self.state.cursor_positions.get_mut(&path) {
                            *at = edit.relocate(*at, *at).0;
                        }
                    } else {
                        self.state.cursor_positions.remove(&path);
                        self.state.scroll_positions.remove(&path);
                    }
                    if let Some(mut mark) = self.state.reading_positions.remove(&path)
                        && let Some(byte) = edit.and_then(|edit| edit.block_start(mark.source_byte))
                    {
                        mark.source_byte = byte;
                        self.state.reading_positions.insert(path.clone(), mark);
                    }
                    self.reconcile_reloaded_document(document_id, edit);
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

    fn reconcile_reloaded_document(&mut self, id: u64, edit: Option<ReloadEdit>) {
        self.saves.forget(id);
        self.trail.forget(id);
        let active = self.session.active_mut().filter(|doc| doc.id() == id);
        if let Some(edit) = edit {
            self.editor_surface
                .relocate_view(id, edit, active, self.state.view_mode);
        } else {
            // Full rewrites lack anchors. Explicit review and decoding also
            // apply their own selection policies.
            self.editor_surface.forget(id);
            if let Some(document) = active {
                self.editor_surface
                    .bind_document(Some(document), EditorBookmark::default());
            }
        }
    }

    fn external_change_bar(&mut self, root: &mut Ui) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        if self.session[index].path.is_none()
            || self.saves.pending(self.session[index].id())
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
                    if missing && self.session[index].needs_recreation() {
                        "草稿已恢复。原文件已移动或删除，保存前将确认是否重新创建。"
                    } else if missing {
                        "磁盘文件已移动或删除。可重新定位，或将当前内容另存为新文件。"
                    } else if self.session[index].awaiting_review() {
                        "已恢复上次的草稿。磁盘版本也有修改，请核对后再保存。"
                    } else if !self.session[index].dirty && self.session[index].can_redo() {
                        "磁盘文件已修改。仍可重做刚才撤销的编辑，或先比较两个版本。"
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
                self.review_move(new_path);
            }
        } else if compare || merge {
            self.open_review(if merge {
                review::Page::Merge
            } else {
                review::Page::Compare
            });
        } else if reload {
            self.review_reload();
        } else if save_as {
            self.save_active(true);
        }
    }

    fn update_details(ui: &mut Ui, update: &updater::UpdateInfo) -> bool {
        ui.label(
            RichText::new(format!("可用更新：{}", update.version))
                .color(ui.visuals().hyperlink_color),
        );
        if let Some(line) = update.notes.trim().lines().next() {
            ui.add(egui::Label::new(line.trim_start_matches('#').trim_start()).truncate());
        }
        ui.label(format!(
            "已验证更新清单签名 · {} 个安装包",
            update.artifacts.len()
        ));
        ui.weak(format!("{} · 下载后请核对 SHA-256", update.target));
        ui.button("打开新版本发布页").command_clicked()
    }

    fn about_layer() -> egui::LayerId {
        egui::LayerId::new(egui::Order::Foreground, egui::Id::new("about-rupora"))
    }

    fn about_window(&mut self, root: &mut Ui) {
        if !self.about_open {
            return;
        }
        let layer = Self::about_layer();
        let opening = root.memory(|m| m.top_modal_layer() != Some(layer));
        let modal = egui::Modal::new(layer.id)
            .frame(egui::Frame::window(root.style()))
            .show(root.ctx(), |ui| {
                ui.set_width(392.0);
                ui.heading("关于 RUPORA");
                ui.label(format!(
                    "版本 {} · {} / {}",
                    env!("CARGO_PKG_VERSION"),
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ));
                ui.separator();
                ui.label("使用 Rust 与 egui 实现的原生 Markdown 编辑器。");
                ui.label("编辑、解析、数学公式、Mermaid 与 PDF 导出均不依赖浏览器内核。");
                if let Some(update) = self.background.available_update() {
                    ui.add_space(8.0);
                    if Self::update_details(ui, update) {
                        self.open_release_page(ReleasePage::Update);
                    }
                }
                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let close = ui.button("关闭");
                    if opening {
                        close.request_focus();
                    }
                    if close.command_clicked() {
                        ui.close();
                    }
                    ui.weak("Esc");
                });
            });
        if modal.should_close() {
            self.about_open = false;
        }
    }

    fn editor(&mut self, root: &mut Ui) {
        let palette = app_palette(self.state.dark);
        // Keep editor scroll areas out of the adjacent panels' resize handles.
        let grab = if self.compact_navigation {
            0
        } else {
            root.style().interaction.resize_grab_radius_side.ceil() as i8
        };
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
        let before = self.session[index].snapshot_token();
        let output = self.editor_surface.show(
            ui,
            &mut self.session[index],
            EditorOptions {
                find,
                mode,
                dark: self.state.dark,
                base_path: &base_path,
                // Reloading a selection must not direct the next keystroke
                // away from an open command, navigation or search field.
                keep_selection_visible: self.command_palette_open
                    || self.find_open
                        && ui.memory(|memory| {
                            memory.has_focus(FindField::Query.id())
                                || memory.has_focus(FindField::Replacement.id())
                        }),
            },
        );
        // The footer and outline are painted before the central editor.
        if self.session[index].snapshot_token() != before
            || (self.state.show_outline && self.editor_surface.outline_position(mode) != previous)
        {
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
                EditorCommand::QuickLink => AppCommand::Format(MarkdownCommand::Link),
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
        // Absolute paths (including resources attached before the first save)
        // are subject to the same workspace checks.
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
        #[cfg(any(windows, test))]
        self.placement.observe(raw.viewport(), ctx);
        self.restore_ordered_input_budget(ctx);
        self.replayed_close = false;
        self.replaying_input = false;
        if self.startup.is_some() {
            self.hold_startup_input(ctx, raw);
            return;
        }
        let cancel_open = self.opening.take_cancel(raw);
        // eframe skips App::ui while minimized or occluded. A hidden pass
        // also drops egui's widget hit-test map. Paint once on return before
        // dispatching a queued click, or Enter on a previously focused row.
        let visible = raw.viewport().visible().unwrap_or(true);
        if !visible && ctx.input(|input| input.viewport().visible() != Some(false)) {
            // Checkpoint the committed document once on hide, even if the
            // next periodic backup is several seconds away.
            self.next_recovery_write = Instant::now();
        }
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
        // Suppress the paired key in command fields, table cells and file dialogs.
        let focused = ctx.memory(|memory| memory.focused());
        let inline_cell = focused.is_some_and(|id| self.editor_surface.editing_table_cell(id));
        if inline_cell
            || self.codecs.active()
            || self.reviews.active()
            || self
                .link_editor
                .as_ref()
                .is_some_and(|editor| focused.is_some_and(|id| editor.editing_field(id)))
            || (self.command_palette_open || self.find_open || self.table_editor.is_some())
                && focused.is_some_and(|id| {
                    id == palette::query_id()
                        || id == quick_open::query_id()
                        || id == search::query_id()
                        || id == search::filter_id()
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
            || mixed_edits(&raw.events)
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
        #[cfg(windows)]
        if ctx.cumulative_pass_nr() == 0 {
            window::place(ctx, _frame);
        }
        if self.startup.is_some() {
            self.poll_recovery(ctx);
            return;
        }
        // A visible supplemental pass must finish the original gesture first.
        // When hidden there is no UI pass to drain the queue. Keep accepted
        // writes moving without dispatching any of the queued input.
        let waiting_for_ui = self.ordered_shell_pending || self.resume_ordered_input(ctx);
        let (visible, focused) = ctx.input(|i| (i.viewport().visible().unwrap_or(true), i.focused));
        if !visible || !focused {
            self.dismiss_inactive_menu(ctx);
        }
        if waiting_for_ui && visible {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        self.poll_saves(ctx);
        if !visible {
            self.save_recovery_snapshot_if_due();
            self.poll_instance_requests(ctx, false);
            if waiting_for_ui {
                return;
            }
        }
        for document in self.session.documents_mut() {
            document.refresh_derived_state_if_idle(Duration::from_millis(120));
            if document.derived_state_is_stale() {
                ctx.request_repaint_after(Duration::from_millis(40));
            }
        }
        self.codecs.reap_cancelled();
        self.reviews.reap_cancelled();
        self.poll_export(ctx);
        self.poll_image(ctx);
        self.poll_open(ctx);
        // A later open request must not change which document receives a
        // queued edit or save, even on the last packet of the batch.
        if !self.replaying_input && self.ordered_raw_input.is_empty() {
            if visible && self.instance_coordinator.is_some() && !self.document_input_pending(ctx) {
                self.poll_instance_requests(ctx, true);
            }
            self.poll_background();
            if self.library.loader.target().is_some() {
                ctx.request_repaint_after(Duration::from_millis(40));
            }
        }
        fields::begin_pass(ctx);
        self.handle_shortcuts(ctx);
        if self.ordered_input_pass.is_some() {
            return;
        }
        self.restore_ordered_input_budget(ctx);
        self.handle_dropped_files(ctx);
        if visible {
            self.save_recovery_snapshot_if_due();
        }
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
        if let Some(startup) = &self.startup {
            startup.show(ui, app_palette(self.state.dark));
            return;
        }
        let completing_shell_barrier = self.ordered_shell_pending;
        if let Some(id) = self.resume_focus.take() {
            ui.ctx().memory_mut(|memory| memory.request_focus(id));
        }
        self.navigation_and_toolbar(ui);
        self.find_bar(ui);
        self.command_palette(ui);
        let about_open = self.about_open;
        self.about_window(ui);
        let settings_open = self.shortcut_draft.is_some();
        self.shortcut_settings(ui);
        let link_open = self.link_editor.is_some();
        self.link_window(ui);
        self.table_editor_window(ui);
        self.recovery_copy_bar(ui);
        self.external_change_bar(ui);
        self.status_bar(ui);
        self.image_bar(ui);
        let review_open = self.reviews.active();
        self.review_window(ui);
        let codec_open = self.codecs.active();
        self.codec_window(ui);
        if !self.compact_navigation {
            self.outline(ui);
        }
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
        let modal = ui.memory(|m| m.top_modal_layer());
        let closing_about = about_open || modal == Some(Self::about_layer());
        if self.shortcut_draft.is_none()
            && !self.about_open
            && self.link_editor.is_none()
            && !self.codecs.active()
            && !self.reviews.active()
            && (closing_about
                || review_open
                || codec_open
                || settings_open
                || link_open
                || modal.is_some_and(|layer| {
                    layer == shortcuts::settings_layer()
                        || layer == links::modal_layer()
                        || layer == codecs::modal_layer()
                        || layer == review::modal_layer()
                }))
        {
            if closing_about {
                // Keep the find caret until the last pass with a disabled bar.
                if !about_open {
                    self.restore_text_focus();
                }
            } else {
                self.refocus_editor();
            }
            self.ordered_shell_pending = true;
            ui.ctx()
                .request_discard("restore editor after closing a modal");
            ui.ctx().request_repaint();
        }
    }

    fn save(&mut self, storage: &mut dyn Storage) {
        #[cfg(any(windows, test))]
        self.placement.preserve(storage);
        if self.startup.is_some() {
            return;
        }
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
        if !self.state.reading_positions.is_empty() {
            let saved: HashSet<_> = self
                .state
                .session_files
                .iter()
                .chain(&self.state.recent_files)
                .collect();
            self.state
                .reading_positions
                .retain(|path, _| saved.contains(path));
        }
        eframe::set_value(storage, APP_STATE_KEY, &self.state);
        eframe::set_value(storage, UI_EXPERIENCE_KEY, &CURRENT_UI_EXPERIENCE);
        // eframe also saves settings periodically on the UI thread. Share the
        // ordinary checkpoint timer here. on_exit handles the final barrier.
        self.save_recovery_snapshot_if_due();
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.finish_saves();
        if self.finish_recovery_on_exit().is_err() {
            diagnostics::append_event("WARN", "Could not finalize draft recovery on exit").ok();
        }
        // Window managers can bypass the ordinary close event.
        self.finish_export();
        self.paste.finish();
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
