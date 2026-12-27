pub mod app;
mod app_state;
mod code_highlight;
pub mod diagnostics;
pub mod document;
pub mod editing;
pub mod editor_buffer;
pub mod export;
pub mod extensions;
mod inline_format;
pub mod instance;
pub mod markdown;
pub mod merge;
mod native_preview;
pub mod recovery;
pub mod table;
pub mod updater;
pub mod workspace;
pub mod wysiwyg;

pub use app::RuporaApp;

mod background;
mod clipboard_image;
mod editor;
mod external_changes;
mod presentation;
mod rendering;
mod resource_path;
mod session;
mod svg_fonts;
mod typography;

#[cfg(test)]
mod interrupted_save_tests;
