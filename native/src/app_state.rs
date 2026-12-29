use std::{collections::HashMap, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::editing::MarkdownCommand;
pub(crate) use crate::editor::ViewMode;

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PersistedState {
    pub(crate) dark: bool,
    pub(crate) show_sidebar: bool,
    pub(crate) show_outline: bool,
    pub(crate) view_mode: ViewMode,
    pub(crate) recent_files: Vec<PathBuf>,
    pub(crate) session_files: Vec<PathBuf>,
    pub(crate) active_session_file: Option<PathBuf>,
    pub(crate) workspace_root: Option<PathBuf>,
    pub(crate) cursor_positions: HashMap<PathBuf, usize>,
    pub(crate) scroll_positions: HashMap<PathBuf, f32>,
    pub(crate) reading_positions: HashMap<PathBuf, crate::rendering::ReadingBookmark>,
    pub(crate) key_bindings: KeyBindings,
}

impl Default for PersistedState {
    fn default() -> Self {
        Self {
            dark: false,
            show_sidebar: true,
            show_outline: false,
            view_mode: ViewMode::Hybrid,
            recent_files: Vec::new(),
            session_files: Vec::new(),
            active_session_file: None,
            workspace_root: None,
            cursor_positions: HashMap::new(),
            scroll_positions: HashMap::new(),
            reading_positions: HashMap::new(),
            key_bindings: KeyBindings::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct KeyBindings {
    pub(crate) new_document: String,
    pub(crate) close_document: String,
    pub(crate) next_document: String,
    pub(crate) previous_document: String,
    pub(crate) open_file: String,
    pub(crate) open_folder: String,
    pub(crate) quick_open: String,
    pub(crate) workspace_search: String,
    pub(crate) go_to_line: String,
    pub(crate) navigate_back: String,
    pub(crate) navigate_forward: String,
    pub(crate) save: String,
    pub(crate) save_as: String,
    pub(crate) undo: String,
    pub(crate) redo: String,
    pub(crate) find: String,
    pub(crate) replace: String,
    pub(crate) command_palette: String,
    pub(crate) bold: String,
    pub(crate) italic: String,
    pub(crate) link: String,
    pub(crate) edit_link: String,
}

impl Default for KeyBindings {
    fn default() -> Self {
        Self {
            new_document: "Ctrl+N".to_owned(),
            close_document: "Ctrl+W".to_owned(),
            next_document: "Ctrl+Tab".to_owned(),
            previous_document: "Ctrl+Shift+Tab".to_owned(),
            open_file: "Ctrl+O".to_owned(),
            open_folder: "Ctrl+Shift+O".to_owned(),
            quick_open: "Ctrl+P".to_owned(),
            workspace_search: "Ctrl+Shift+F".to_owned(),
            go_to_line: "Ctrl+G".to_owned(),
            navigate_back: if cfg!(target_os = "macos") {
                "Ctrl+["
            } else {
                "Alt+Left"
            }
            .into(),
            navigate_forward: if cfg!(target_os = "macos") {
                "Ctrl+]"
            } else {
                "Alt+Right"
            }
            .into(),
            save: "Ctrl+S".to_owned(),
            save_as: "Ctrl+Shift+S".to_owned(),
            undo: "Ctrl+Z".to_owned(),
            redo: "Ctrl+Shift+Z".to_owned(),
            find: "Ctrl+F".to_owned(),
            replace: "Ctrl+H".to_owned(),
            command_palette: "Ctrl+Shift+P".to_owned(),
            bold: "Ctrl+B".to_owned(),
            italic: "Ctrl+I".to_owned(),
            link: "Ctrl+K".to_owned(),
            edit_link: "Ctrl+Shift+K".to_owned(),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ReleasePage {
    All,
    Update,
}

impl ReleasePage {
    pub(crate) fn url(self, available: Option<&crate::updater::UpdateInfo>) -> &str {
        match (self, available) {
            (Self::Update, Some(info)) => &info.page_url,
            _ => crate::updater::RELEASES_URL,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum AppCommand {
    New,
    CloseDocument,
    NextDocument,
    PreviousDocument,
    Open,
    OpenFolder,
    QuickOpen,
    WorkspaceSearch,
    GoToLine,
    NavigateBack,
    NavigateForward,
    Find,
    Replace,
    Palette,
    ShortcutSettings,
    Save,
    SaveAll,
    SaveAs,
    SaveAsUtf8,
    ReopenEncoding,
    Undo,
    Redo,
    ExportHtml,
    ExportPdf,
    Print,
    EditTable,
    EditLink,
    InsertToc,
    InsertFootnote,
    PasteImage,
    CheckUpdates,
    OpenDiagnostics,
    OpenExtensionConfig,
    ReloadExtensions,
    RunExtension(usize),
    OpenReleasePage(ReleasePage),
    About,
    Format(MarkdownCommand),
    SetView(ViewMode),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persisted_key_bindings_gain_navigation_defaults_without_losing_customizations() {
        let bindings: KeyBindings =
            serde_json::from_str(r#"{"save":"F8","find":"Ctrl+L"}"#).unwrap();
        assert_eq!(bindings.save, "F8");
        assert_eq!(bindings.go_to_line, "Ctrl+G");
        assert_eq!(bindings.edit_link, "Ctrl+Shift+K");
        assert_eq!(bindings.workspace_search, "Ctrl+Shift+F");
        assert_eq!(bindings.find, "Ctrl+L");
        assert_eq!(bindings.close_document, "Ctrl+W");
        assert_eq!(bindings.next_document, "Ctrl+Tab");
        assert_eq!(bindings.previous_document, "Ctrl+Shift+Tab");
    }

    #[test]
    fn defaults_to_the_single_canvas_wysiwyg_editor() {
        let state = PersistedState::default();
        assert_eq!(state.view_mode, ViewMode::Hybrid);
        assert!(state.show_sidebar);
        assert!(!state.show_outline);
    }
}
