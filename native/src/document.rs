use std::{
    borrow::Cow,
    collections::hash_map::DefaultHasher,
    fs::{self, File, OpenOptions},
    hash::{Hash, Hasher},
    io::{Read, Write},
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use encoding_rs::{Encoding, GB18030, GBK};
use sha2::{Digest as _, Sha256};
use tempfile::NamedTempFile;

use crate::{
    markdown::{BlockIndex, MarkdownAnalysis, MarkdownBlock, TextCounts},
    merge,
};

pub(crate) mod codec;
pub(crate) mod loader;
mod marks;
mod recovering;
pub(crate) use recovering::ConflictHandling;
#[cfg(test)]
mod recovery_tests;
pub(crate) mod review;
pub(crate) mod saving;
pub(crate) use marks::TextMark;
pub(crate) mod watch;

const MAX_HISTORY_ENTRIES: usize = 256;
const MAX_HISTORY_BYTES: usize = 64 * 1024 * 1024;
const TYPING_COALESCE_WINDOW: Duration = Duration::from_millis(900);
pub(crate) const MAX_DOCUMENT_BYTES: u64 = 64 * 1024 * 1024;
static NEXT_DOCUMENT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Typing,
    Format,
    Replace,
    TaskList,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryOutcome {
    pub selection: Option<Range<usize>>,
}

/// Source operations use sorted character ranges, but Shift+Arrow also needs
/// to know which end was moving. Keep that detail out of the public range API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EditSelection {
    pub range: Option<Range<usize>>,
    pub reversed: bool,
}

impl From<Option<Range<usize>>> for EditSelection {
    fn from(range: Option<Range<usize>>) -> Self {
        Self::new(range, false)
    }
}

impl From<Range<usize>> for EditSelection {
    fn from(range: Range<usize>) -> Self {
        Self::new(Some(range), false)
    }
}

impl EditSelection {
    pub(crate) fn new(range: Option<Range<usize>>, reversed: bool) -> Self {
        Self {
            reversed: reversed && range.as_ref().is_some_and(|r| !r.is_empty()),
            range,
        }
    }

    fn extends_caret(&self, original: &Self) -> bool {
        let (Some(range), Some(caret)) = (&self.range, &original.range) else {
            return false;
        };
        let anchor = if self.reversed {
            range.end
        } else {
            range.start
        };
        !range.is_empty() && caret.is_empty() && anchor == caret.start
    }

    fn outcome(self) -> HistoryOutcome {
        HistoryOutcome {
            selection: self.range,
        }
    }
}

/// An opaque version of one document's content and path context.
///
/// Equal text after an undo or reload does not make an older token current again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SnapshotToken {
    document_id: u64,
    revision: u64,
}

impl SnapshotToken {
    pub fn document_id(self) -> u64 {
        self.document_id
    }
}

/// Owned inputs for delayed work. Accessors cannot change the captured version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentSnapshot {
    token: SnapshotToken,
    text: String,
    path: Option<PathBuf>,
}

impl DocumentSnapshot {
    pub fn token(&self) -> SnapshotToken {
        self.token
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaleSnapshot;

impl std::fmt::Display for StaleSnapshot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("document changed after the snapshot was captured")
    }
}

impl std::error::Error for StaleSnapshot {}

#[derive(Debug)]
pub struct RecoveryOutcome {
    pub document: Document,
    pub conflicts: usize,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextEncoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Utf16LeNoBom,
    Utf16BeNoBom,
    Legacy(&'static Encoding),
}

impl TextEncoding {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
            Self::Utf16LeNoBom => "UTF-16 LE (无 BOM)",
            Self::Utf16BeNoBom => "UTF-16 BE (无 BOM)",
            Self::Legacy(encoding) => encoding.name(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineEnding {
    #[default]
    Lf,
    CrLf,
    Cr,
}

impl LineEnding {
    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::CrLf => "CRLF",
            Self::Cr => "CR",
        }
    }

    fn apply(self, text: &str) -> Cow<'_, str> {
        match self {
            Self::Lf => Cow::Borrowed(text),
            Self::CrLf => Cow::Owned(text.replace('\n', "\r\n")),
            Self::Cr => Cow::Owned(text.replace('\n', "\r")),
        }
    }
}

/// Borrows current rendering inputs together so block ranges always refer to
/// this source version. The borrow ends before the caller can edit the document.
pub(crate) struct DocumentRenderView<'a> {
    pub source: &'a str,
    pub blocks: &'a [MarkdownBlock],
    pub references: std::sync::Arc<crate::markdown::ReferenceDefinitions>,
}

pub(crate) struct HeadingLocation {
    pub at: usize,
    pub title: String,
}

#[derive(Debug)]
pub struct Document {
    id: u64,
    revision: u64,
    pub path: Option<PathBuf>,
    pub content: String,
    pub encoding: TextEncoding,
    // Keep a manual decoder on this tab for disk checks and merges.
    manual_encoding: bool,
    pub line_ending: LineEnding,
    pub dirty: bool,
    /// Last computed statistics; refresh after idle or explicitly when current
    /// statistics are required. Rendering reads do not force this computation.
    pub analysis: MarkdownAnalysis,
    untitled_id: usize,
    // File checks hold weak references to this immutable baseline. A queued
    // scan cannot retain the text of a closed tab or copy it on each poll.
    saved_content: Arc<String>,
    // Only present until a recovered conflict has been reviewed or saved.
    // Dirty state still compares against the file actually read from disk.
    recovery_ancestor: Option<String>,
    // A fresh allocation identifies each saved baseline even if a filesystem
    // with coarse timestamps reports identical metadata and content.
    file_fingerprint: Option<Arc<FileFingerprint>>,
    undo_history: Vec<EditTransaction>,
    redo_history: Vec<EditTransaction>,
    typing_group_open: bool,
    marks: marks::Marks,
    block_index: BlockIndex,
    analysis_stale: bool,
    // Key by the same post-edit text hash as undo, so a legacy direct edit
    // cannot silently carry older counts across a mismatched snapshot.
    live_counts: Option<(u64, TextCounts)>,
    block_index_stale: bool,
    last_content_edit: Option<Instant>,
    lock: Option<DocumentLock>,
}

// Defer indexing until recovery has chosen the editable text. The fingerprint,
// encoding and baseline always describe the bytes read under this lock.
struct OpenedFile {
    path: PathBuf,
    lock: Option<DocumentLock>,
    manual_encoding: bool,
    text: FileText,
}

impl OpenedFile {
    fn read(
        path: &Path,
        lock: Option<DocumentLock>,
        choice: Option<&TextEncoding>,
    ) -> Result<Self, String> {
        let mut limit = MAX_DOCUMENT_BYTES;
        Ok(Self {
            path: path.to_path_buf(),
            lock,
            manual_encoding: choice.is_some(),
            text: read_text_as(path, &mut limit, choice)?,
        })
    }

    fn into_document(self, draft: Option<String>) -> Document {
        let FileText {
            content: saved_content,
            line_ending,
            encoding,
            fingerprint: file_fingerprint,
        } = self.text;
        let dirty = draft.as_ref().is_some_and(|text| text != &saved_content);
        let content = draft.unwrap_or_else(|| saved_content.clone());
        let (block_index, analysis) = BlockIndex::for_document(&content);
        Document {
            id: next_document_id(),
            revision: 0,
            path: Some(self.path),
            analysis,
            saved_content: Arc::new(saved_content),
            recovery_ancestor: None,
            content,
            encoding,
            manual_encoding: self.manual_encoding,
            line_ending,
            dirty,
            untitled_id: 0,
            file_fingerprint: Some(Arc::new(file_fingerprint)),
            undo_history: Vec::new(),
            redo_history: Vec::new(),
            typing_group_open: false,
            marks: marks::Marks::default(),
            block_index,
            analysis_stale: false,
            live_counts: None,
            block_index_stale: false,
            last_content_edit: None,
            lock: self.lock,
        }
    }
}

impl Document {
    pub fn untitled(id: usize) -> Self {
        let content = String::new();
        let (block_index, analysis) = BlockIndex::for_document(&content);
        Self {
            id: next_document_id(),
            revision: 0,
            path: None,
            analysis,
            content,
            encoding: TextEncoding::Utf8,
            manual_encoding: false,
            line_ending: LineEnding::default(),
            dirty: false,
            untitled_id: id,
            saved_content: Arc::default(),
            recovery_ancestor: None,
            file_fingerprint: None,
            undo_history: Vec::new(),
            redo_history: Vec::new(),
            typing_group_open: false,
            marks: marks::Marks::default(),
            block_index,
            analysis_stale: false,
            live_counts: None,
            block_index_stale: false,
            last_content_edit: None,
            lock: None,
        }
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        Self::open_canonical(&canonical_document_path(path.as_ref())?)
    }

    fn open_canonical(path: &Path) -> Result<Self, String> {
        let lock = DocumentLock::acquire(path)?;
        Self::open_with_lock(path, Some(lock), None)
    }

    fn open_unlocked(&self, path: impl AsRef<Path>) -> Result<Self, String> {
        let path = canonical_document_path(path.as_ref())?;
        Self::open_with_lock(&path, None, self.encoding_override())
    }

    fn open_with_lock(
        path: &Path,
        lock: Option<DocumentLock>,
        choice: Option<&TextEncoding>,
    ) -> Result<Self, String> {
        Ok(OpenedFile::read(path, lock, choice)?.into_document(None))
    }

    pub fn title(&self) -> String {
        self.path
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| {
                if self.untitled_id <= 1 {
                    "未命名.md".to_owned()
                } else {
                    format!("未命名-{}.md", self.untitled_id)
                }
            })
    }

    /// Stable across tab moves, reloads and Save As; revisions identify changes within it.
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn snapshot_token(&self) -> SnapshotToken {
        SnapshotToken {
            document_id: self.id,
            revision: self.revision,
        }
    }

    fn has_baseline(&self, previous: &Option<Arc<FileFingerprint>>) -> bool {
        match (previous, &self.file_fingerprint) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }

    pub(crate) fn matches_file(&self, fingerprint: &FileFingerprint) -> bool {
        !self.dirty && self.file_fingerprint.as_deref() == Some(fingerprint)
    }

    pub fn snapshot(&self) -> DocumentSnapshot {
        DocumentSnapshot {
            token: self.snapshot_token(),
            text: self.content.clone(),
            path: self.path.clone(),
        }
    }

    /// Applies an action as one document edit, capturing its actual pre-edit text.
    ///
    /// The closure receives a working copy. If it panics, the panic propagates and
    /// the document's text, history, dirty state, and version remain unchanged.
    /// If its final text equals the original, no transaction is committed and
    /// redo history is preserved. Typing edits retain the existing coalescing rules.
    /// Selection ranges use Unicode character indices, as in `record_edit`.
    pub fn edit(
        &mut self,
        kind: EditKind,
        selection_before: Option<Range<usize>>,
        action: impl FnOnce(&mut String) -> Option<Range<usize>>,
    ) -> bool {
        self.edit_with_selection(kind, selection_before.into(), action)
    }

    /// Commands that leave text selected keep the original moving end.
    pub(crate) fn edit_with_selection(
        &mut self,
        kind: EditKind,
        selection_before: EditSelection,
        action: impl FnOnce(&mut String) -> Option<Range<usize>>,
    ) -> bool {
        let mut working = self.content.clone();
        let selection_after = action(&mut working);
        self.commit_edit(kind, selection_before, selection_after, working)
    }

    /// Commit a prepared result without cloning the source as a working copy.
    pub(crate) fn commit_edit(
        &mut self,
        kind: EditKind,
        selection_before: impl Into<EditSelection>,
        selection_after: Option<Range<usize>>,
        working: String,
    ) -> bool {
        if working == self.content {
            return false;
        }
        let before = std::mem::replace(&mut self.content, working);
        let selection_before = selection_before.into();
        let after = EditSelection::new(selection_after, selection_before.reversed);
        self.record_with_selection(before, selection_before, after, kind)
    }

    /// Validates delayed work before running its closure, then commits through `edit`.
    pub fn edit_if_current(
        &mut self,
        token: SnapshotToken,
        kind: EditKind,
        selection_before: Option<Range<usize>>,
        action: impl FnOnce(&mut String) -> Option<Range<usize>>,
    ) -> Result<bool, StaleSnapshot> {
        self.edit_current_with_selection(token, kind, selection_before.into(), action)
    }

    pub(crate) fn edit_current_with_selection(
        &mut self,
        token: SnapshotToken,
        kind: EditKind,
        selection_before: EditSelection,
        action: impl FnOnce(&mut String) -> Option<Range<usize>>,
    ) -> Result<bool, StaleSnapshot> {
        if token != self.snapshot_token() {
            return Err(StaleSnapshot);
        }
        Ok(self.edit_with_selection(kind, selection_before, action))
    }

    fn advance_revision(&mut self) {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("document revision exhausted");
    }

    /// Publishes a legacy direct content edit and refreshes derived state.
    ///
    /// This explicit notification conservatively advances the version. Callers
    /// using the public content field must call this or `record_edit`; prefer
    /// `edit` for actions so a missing notification cannot lose an edit.
    pub fn update_after_edit(&mut self) {
        self.marks = marks::Marks::default();
        self.mark_after_edit(Instant::now(), None);
        self.refresh_derived_state();
    }

    /// The footer can follow a typing burst while the public analysis stays
    /// at the last complete Markdown revision. None means a recount is due.
    pub(crate) fn display_counts(&self) -> Option<TextCounts> {
        if self.analysis_stale {
            self.live_counts.map(|(_, counts)| counts)
        } else {
            Some(TextCounts::from(&self.analysis))
        }
    }

    fn counts_before(&self, before: &str, hash: u64) -> Option<TextCounts> {
        // Reuse the last transaction even after an idle refresh. Only an
        // initial load or a full recount lacks a known text hash.
        if let Some((expected, counts)) = self.live_counts {
            return (expected == hash).then_some(counts);
        }
        (!self.analysis_stale && self.block_index.matches_source(before))
            .then(|| TextCounts::from(&self.analysis))
    }

    fn mark_after_edit(&mut self, edited_at: Instant, counts: Option<(u64, TextCounts)>) {
        self.live_counts = counts;
        self.advance_revision();
        self.dirty = self.needs_recreation() || self.content != *self.saved_content;
        self.analysis_stale = true;
        self.block_index_stale = true;
        self.last_content_edit = Some(edited_at);
    }

    /// Whether structure or statistics still need refreshing. Reading current
    /// blocks alone may leave statistics stale until the typing burst ends.
    pub fn derived_state_is_stale(&self) -> bool {
        self.analysis_stale || self.block_index_stale
    }

    /// Refreshes both document statistics and the structure used by rendering.
    pub fn refresh_derived_state(&mut self) -> bool {
        if !self.derived_state_is_stale() {
            return false;
        }
        self.refresh_block_index();
        if self.analysis_stale {
            let counts = self.live_counts.map(|(_, counts)| counts);
            self.block_index
                .refresh_analysis(&mut self.analysis, counts);
            self.analysis_stale = false;
        }
        self.last_content_edit = None;
        true
    }

    pub fn refresh_derived_state_if_idle(&mut self, delay: Duration) -> bool {
        if !self.derived_state_is_stale()
            || self
                .last_content_edit
                .is_some_and(|edited_at| edited_at.elapsed() < delay)
        {
            return false;
        }
        self.refresh_derived_state()
    }

    fn refresh_block_index(&mut self) {
        if self.block_index_stale {
            self.block_index.update(&self.content);
            self.block_index_stale = false;
        }
    }

    /// Source highlighting may use the last parsed reference definitions
    /// until the idle refresh. It must never force a parse on each keystroke.
    pub(crate) fn cached_references(
        &self,
    ) -> std::sync::Arc<crate::markdown::ReferenceDefinitions> {
        self.block_index.references()
    }

    /// Returns current blocks without interrupting the idle delay for statistics.
    pub fn blocks(&mut self) -> &[MarkdownBlock] {
        self.refresh_block_index();
        self.block_index.blocks()
    }

    pub(crate) fn heading_anchors(&mut self) -> Vec<crate::markdown::HeadingAnchor> {
        self.refresh_block_index();
        self.block_index.anchors(&self.analysis)
    }

    pub(crate) fn resolve_anchor(&mut self, id: &str) -> Option<HeadingLocation> {
        let heading = self
            .heading_anchors()
            .into_iter()
            .find(|a| a.id == id)?
            .heading;
        Some(HeadingLocation {
            at: crate::editing::char_index_for_line(&self.content, heading.line),
            title: heading.text,
        })
    }

    /// Refreshes structure, then borrows one consistent set of rendering inputs.
    pub(crate) fn render_view(&mut self) -> DocumentRenderView<'_> {
        self.refresh_block_index();
        DocumentRenderView {
            source: &self.content,
            blocks: self.block_index.blocks(),
            references: self.block_index.references(),
        }
    }

    pub fn record_edit(
        &mut self,
        before: String,
        selection_before: Option<Range<usize>>,
        selection_after: Option<Range<usize>>,
        kind: EditKind,
    ) -> bool {
        self.record_with_selection(
            before,
            selection_before.into(),
            selection_after.into(),
            kind,
        )
    }

    pub(crate) fn record_with_selection(
        &mut self,
        mut before: String,
        selection_before: EditSelection,
        selection_after: EditSelection,
        kind: EditKind,
    ) -> bool {
        if before == self.content {
            return false;
        }

        let now = Instant::now();
        let before_hash = text_hash(&before);
        let after_hash = text_hash(&self.content);
        let mut counts = self.counts_before(&before, before_hash);
        // Reverse the previous change in the already owned buffer. A
        // failed reversal leaves it intact for the separate undo step.
        if self.typing_group_open
            && kind == EditKind::Typing
            && let Some(previous) = self.undo_history.last_mut()
            && previous.kind == EditKind::Typing
            && previous.after_hash == before_hash
            // Even callers without native key events must not turn an edit
            // followed by its inverse into an empty undo transaction.
            && previous.before_hash != after_hash
            && previous.selection_after == selection_before
            && now.duration_since(previous.created_at) <= TYPING_COALESCE_WINDOW
            && previous.patch.apply_reverse(&mut before)
        {
            // The combined patch starts at the beginning of the group.
            // Remove the previous contribution before applying its replacement.
            counts = counts.and_then(|c| previous.patch.reverse_counts(&before, c));
            previous.patch = TextPatch::between(&before, &self.content);
            self.marks.forward(&previous.patch, true);
            previous.selection_after = selection_after;
            previous.created_at = now;
            previous.after_hash = after_hash;
        } else {
            let patch = TextPatch::between(&before, &self.content);
            self.marks.forward(&patch, false);
            self.undo_history.push(EditTransaction {
                patch,
                before_hash,
                after_hash,
                selection_before,
                selection_after,
                kind,
                created_at: now,
            });
        }
        self.redo_history.clear();
        self.typing_group_open = kind == EditKind::Typing;
        let counts = counts.and_then(|c| {
            self.undo_history
                .last()?
                .patch
                .forward_counts(&self.content, c)
        });
        trim_history(&mut self.undo_history);
        self.mark_after_edit(now, counts.map(|c| (after_hash, c)));
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_history.is_empty()
    }

    /// A later visit to this document starts a separate undo step, even
    /// when both bursts fall within the typing coalescing window.
    pub(crate) fn finish_typing_group(&mut self) {
        self.typing_group_open = false;
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_history.is_empty()
    }

    pub fn undo(&mut self) -> Option<HistoryOutcome> {
        self.undo_selection().map(EditSelection::outcome)
    }

    pub(crate) fn undo_selection(&mut self) -> Option<EditSelection> {
        self.undo_with_selection(None)
    }

    pub(crate) fn undo_with_selection(
        &mut self,
        extended: Option<EditSelection>,
    ) -> Option<EditSelection> {
        let mut transaction = self.undo_history.pop()?;
        let counts = self.counts_before(&self.content, transaction.after_hash);
        if text_hash(&self.content) != transaction.after_hash
            || !transaction.patch.apply_reverse(&mut self.content)
        {
            self.undo_history.push(transaction);
            return None;
        }
        let outcome = transaction.selection_before.clone();
        self.marks.reverse(&transaction.patch);
        let counts = counts
            .and_then(|c| transaction.patch.reverse_counts(&self.content, c))
            .map(|c| (transaction.before_hash, c));
        // Shift+Arrow can extend the just-typed caret in its own input pass.
        // Replaying the edit should also restore that directed selection.
        if self.typing_group_open
            && let Some(extended) = extended
            && extended.extends_caret(&transaction.selection_after)
        {
            transaction.selection_after = extended;
        }
        self.redo_history.push(transaction);
        self.typing_group_open = false;
        trim_history(&mut self.redo_history);
        self.mark_after_edit(Instant::now(), counts);
        Some(outcome)
    }

    pub fn redo(&mut self) -> Option<HistoryOutcome> {
        self.redo_selection().map(EditSelection::outcome)
    }

    pub(crate) fn redo_selection(&mut self) -> Option<EditSelection> {
        let transaction = self.redo_history.pop()?;
        let counts = self.counts_before(&self.content, transaction.before_hash);
        if text_hash(&self.content) != transaction.before_hash
            || !transaction.patch.apply_forward(&mut self.content)
        {
            self.redo_history.push(transaction);
            return None;
        }
        let outcome = transaction.selection_after.clone();
        self.marks.forward(&transaction.patch, false);
        let counts = counts
            .and_then(|c| transaction.patch.forward_counts(&self.content, c))
            .map(|c| (transaction.after_hash, c));
        self.undo_history.push(transaction);
        self.typing_group_open = false;
        trim_history(&mut self.undo_history);
        self.mark_after_edit(Instant::now(), counts);
        Some(outcome)
    }

    pub fn has_external_changes(&self) -> Result<bool, String> {
        let Some(path) = self.path.as_deref() else {
            return Ok(false);
        };
        let Some(expected) = self.file_fingerprint.as_deref() else {
            return Ok(self.awaiting_review() || path.exists());
        };
        let current = fingerprint(path)?;
        Ok(self.awaiting_review() || current.as_ref() != Some(expected))
    }

    pub fn external_change_hint(&self) -> Result<bool, String> {
        self.path.as_deref().map_or(Ok(false), |path| {
            watch::change_hint(
                path,
                self.file_fingerprint.as_deref(),
                self.awaiting_review(),
            )
            .map(|change| change.is_some())
        })
    }

    pub fn external_diff(&self) -> Result<String, String> {
        let path = self
            .path
            .as_ref()
            .ok_or_else(|| "未命名文档没有外部版本".to_owned())?;
        let external = self.open_unlocked(path)?;
        Ok(diffy::create_patch(&self.content, &external.content).to_string())
    }

    pub fn merge_external(&mut self) -> Result<usize, String> {
        let path = self
            .path
            .clone()
            .ok_or_else(|| "未命名文档没有外部版本".to_owned())?;
        let external = self.open_unlocked(path)?;
        Ok(self.merge_external_document(external))
    }

    pub fn relink_external(&mut self, path: PathBuf) -> Result<usize, String> {
        let path = canonical_document_path(&path)?;
        let new_lock = DocumentLock::acquire(&path)?;
        let external = self.open_unlocked(&path)?;
        self.path = Some(path);
        self.lock = Some(new_lock);
        Ok(self.merge_external_document(external))
    }

    fn merge_external_document(&mut self, external: Self) -> usize {
        let before = self.content.clone();
        let merged = merge::three_way_merge(
            self.recovery_base_content(),
            &self.content,
            &external.content,
        );
        self.content = merged.content;
        self.recovery_ancestor = None;
        self.saved_content = Arc::new(external.content);
        self.file_fingerprint = external.file_fingerprint;
        self.encoding = external.encoding;
        self.line_ending = external.line_ending;
        if !self.record_edit(before, None, None, EditKind::Other) {
            self.update_after_edit();
        }
        merged.conflicts
    }

    pub fn save(&mut self, overwrite_external: bool) -> Result<(), String> {
        self.save_with_encoding(overwrite_external, self.encoding.clone())
    }

    fn save_with_encoding(
        &mut self,
        overwrite_external: bool,
        encoding: TextEncoding,
    ) -> Result<(), String> {
        self.save_with_conflict_check(encoding, |path, _| {
            if overwrite_external {
                Ok(true)
            } else {
                Err(format!(
                    "文件已被其他程序修改：{}。保存会覆盖外部修改。",
                    path.display()
                ))
            }
        })
        .map(|_| ())
    }

    /// The callback approves only the disk version observed before prompting.
    /// Returning false cancels the save without changing the document.
    pub(crate) fn save_with_conflict_check(
        &mut self,
        encoding: TextEncoding,
        confirm: impl FnOnce(&Path, bool) -> Result<bool, String>,
    ) -> Result<bool, String> {
        let path = self
            .path
            .as_ref()
            .ok_or_else(|| "文档尚未选择保存路径".to_owned())?;
        let target_fingerprint = fingerprint(path)?;
        if (self.awaiting_review()
            || target_fingerprint.as_ref() != self.file_fingerprint.as_deref())
            && !confirm(path, target_fingerprint.is_some())?
        {
            return Ok(false);
        }
        self.file_fingerprint = Some(
            saving::save_text(
                path,
                &self.content,
                self.line_ending,
                &encoding,
                target_fingerprint.as_ref(),
            )
            .map_err(|error| error.describe(path))?,
        );
        self.recovery_ancestor = None;
        Arc::make_mut(&mut self.saved_content).clone_from(&self.content);
        self.dirty = false;
        self.typing_group_open = false;
        if self.encoding != encoding {
            self.manual_encoding = false;
            self.encoding = encoding;
            self.advance_revision();
        }
        Ok(true)
    }

    pub fn save_as(&mut self, path: PathBuf, overwrite_existing: bool) -> Result<(), String> {
        self.save_as_with_encoding(path, overwrite_existing, self.encoding.clone())
    }

    /// Save using an explicitly selected encoding. The document adopts the
    /// target path and encoding only after the atomic write succeeds.
    pub fn save_as_with_encoding(
        &mut self,
        path: PathBuf,
        overwrite_existing: bool,
        encoding: TextEncoding,
    ) -> Result<(), String> {
        if path.exists() && !overwrite_existing {
            return Err(format!("目标文件已存在：{}", path.display()));
        }
        let path = canonical_save_target(&path)?;
        if self
            .path
            .as_deref()
            .is_some_and(|current| absolute_path_identity(current) == absolute_path_identity(&path))
        {
            // Choosing the original missing path explicitly permits creation
            // there, but must never authorize overwriting a concurrent creator.
            if self.needs_recreation() && !overwrite_existing {
                return self
                    .save_with_conflict_check(encoding, |path, exists| {
                        if exists {
                            Err(format!("目标文件已存在：{}", path.display()))
                        } else {
                            Ok(true)
                        }
                    })
                    .map(|_| ());
            }
            return self.save_with_encoding(overwrite_existing, encoding);
        }

        let new_lock = DocumentLock::acquire(&path)?;
        let target_fingerprint = fingerprint(&path)?;
        if target_fingerprint.is_some() && !overwrite_existing {
            return Err(format!("目标文件已存在：{}", path.display()));
        }
        let written = saving::save_text(
            &path,
            &self.content,
            self.line_ending,
            &encoding,
            target_fingerprint.as_ref(),
        )
        .map_err(|error| error.describe(&path))?;

        self.path = Some(path);
        self.lock = Some(new_lock);
        self.manual_encoding &= self.encoding == encoding;
        self.encoding = encoding;
        self.file_fingerprint = Some(written);
        self.recovery_ancestor = None;
        Arc::make_mut(&mut self.saved_content).clone_from(&self.content);
        self.dirty = false;
        self.typing_group_open = false;
        self.advance_revision();
        Ok(())
    }

    pub fn reload(&mut self) -> Result<(), String> {
        let path = self
            .path
            .clone()
            .ok_or_else(|| "未命名文档无法从磁盘重新加载".to_owned())?;
        let reloaded = Self::read_replacement(&path, self.encoding_override())?;
        self.install_reload(reloaded);
        Ok(())
    }

    fn read_replacement(path: &Path, choice: Option<&TextEncoding>) -> Result<Self, String> {
        check_document_path(path)?;
        Self::open_with_lock(path, None, choice)
    }

    pub(crate) fn install_reload(&mut self, mut reloaded: Self) {
        // A reload preserves the tab identity and advances its revision.
        reloaded.id = self.id;
        reloaded.revision = self.revision;
        reloaded.advance_revision();
        reloaded.lock = self.lock.take();
        *self = reloaded;
    }

    pub(crate) fn recovery_base_content(&self) -> &str {
        self.recovery_ancestor
            .as_deref()
            .unwrap_or(&self.saved_content)
    }

    pub(crate) fn needs_recreation(&self) -> bool {
        self.awaiting_review() && self.file_fingerprint.is_none()
    }

    pub(crate) fn awaiting_review(&self) -> bool {
        self.recovery_ancestor.is_some()
    }
}

#[derive(Debug)]
pub(crate) struct DocumentLock {
    file: File,
}

impl DocumentLock {
    pub(crate) fn acquire(path: &Path) -> Result<Self, String> {
        let lock_directory = eframe::storage_dir("RUPORA")
            .map(|directory| directory.join("document-locks"))
            .unwrap_or_else(|| std::env::temp_dir().join("rupora-document-locks"));
        #[cfg(test)]
        let lock_directory =
            crate::interrupted_save_tests::lock_directory().unwrap_or(lock_directory);
        fs::create_dir_all(&lock_directory)
            .map_err(|error| format!("无法创建文档锁目录 {}：{error}", lock_directory.display()))?;
        let lock_path = document_lock_path(&lock_directory, path);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|error| format!("无法创建文档锁 {}：{error}", lock_path.display()))?;
        loop {
            match fs2::FileExt::try_lock_exclusive(&file) {
                Ok(()) => break,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error)
                    if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
                {
                    return Err(format!(
                        "文档已由另一个 RUPORA 实例编辑：{}",
                        path.display()
                    ));
                }
                Err(error) => {
                    return Err(format!("无法锁定文档 {}：{error}", path.display()));
                }
            }
        }
        Ok(Self { file })
    }
}

impl Drop for DocumentLock {
    fn drop(&mut self) {
        // A concurrently spawned Unix child can retain this file description
        // until exec, even with CLOEXEC set. Closing only our descriptor would
        // leave its flock alive and make an immediate reopen/recovery fail.
        while let Err(error) = fs2::FileExt::unlock(&self.file) {
            if error.kind() != std::io::ErrorKind::Interrupted {
                break;
            }
        }
    }
}

fn next_document_id() -> u64 {
    NEXT_DOCUMENT_ID.fetch_add(1, Ordering::Relaxed)
}

fn check_document_path(path: &Path) -> Result<(), String> {
    let canonical = canonical_document_path(path)?;
    // The existing lock belongs to this path. If a directory or leaf
    // was redirected, it does not authorize editing the new target.
    if canonical != path {
        return Err(format!(
            "文档路径已指向其他文件，请重新关联：{}",
            path.display()
        ));
    }
    Ok(())
}

pub(crate) fn canonical_document_path(path: &Path) -> Result<PathBuf, String> {
    let canonical = path
        .canonicalize()
        .map_err(|error| format!("无法解析文档路径 {}：{error}", path.display()))?;
    Ok(normalize_windows_verbatim_path(canonical))
}

pub(crate) fn canonical_save_target(path: &Path) -> Result<PathBuf, String> {
    #[cfg(windows)]
    let absolute = std::path::absolute(path)
        .map_err(|error| format!("无法解析文档路径 {}：{error}", path.display()))?;
    // Apply Win32 normalization to ordinary input before adding the canonical
    // parent's verbatim prefix. Explicit verbatim input retains its spelling.
    #[cfg(windows)]
    let path = absolute.as_path();
    if path.exists() {
        return canonical_document_path(path);
    }
    let file_name = path
        .file_name()
        .ok_or_else(|| format!("保存路径缺少文件名：{}", path.display()))?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let canonical_parent = parent
        .canonicalize()
        .map_err(|error| format!("无法解析文档路径 {}：{error}", parent.display()))?;
    // Decide whether the verbatim prefix is needed after adding the new name.
    // A normal parent can still contain a target such as `file.md.`.
    Ok(normalize_windows_verbatim_path(
        canonical_parent.join(file_name),
    ))
}

#[cfg(windows)]
fn normalize_windows_verbatim_path(path: PathBuf) -> PathBuf {
    use std::{
        ffi::OsString,
        path::{Component, Prefix},
    };

    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return path;
    };
    // Removing the prefix would make Win32 reinterpret these components. Keep
    // their native spelling for both file access and the document lock key.
    if components.clone().any(|component| {
        matches!(component, Component::Normal(name) if windows_component_requires_verbatim(name))
    }) {
        return path;
    }
    let mut normalized = match prefix.kind() {
        Prefix::VerbatimDisk(drive) => PathBuf::from(format!("{}:", char::from(drive))),
        Prefix::VerbatimUNC(server, share) => {
            if windows_component_requires_verbatim(server)
                || windows_component_requires_verbatim(share)
            {
                return path;
            }
            let mut prefix = OsString::from(r"\\");
            prefix.push(server);
            prefix.push(r"\");
            prefix.push(share);
            PathBuf::from(prefix)
        }
        _ => return path,
    };
    normalized.push(components.as_path());
    normalized
}

#[cfg(windows)]
fn windows_component_requires_verbatim(name: &std::ffi::OsStr) -> bool {
    use std::os::windows::ffi::OsStrExt as _;

    if matches!(name.encode_wide().last(), Some(0x20 | 0x2e)) {
        return true;
    }

    // DOS device names are reserved even with an extension. Compare native
    // units without lossy Unicode conversion or expanding case mappings.
    let mut stem = name
        .encode_wide()
        .take_while(|unit| *unit != u16::from(b'.'))
        .map(|unit| match unit {
            0x61..=0x7a => unit - 0x20,
            _ => unit,
        })
        .collect::<Vec<_>>();
    while stem.last() == Some(&u16::from(b' ')) {
        stem.pop();
    }
    ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "CLOCK$"]
        .iter()
        .any(|reserved| stem.iter().copied().eq(reserved.encode_utf16()))
        || (stem.len() == 4
            && (stem[..3] == [0x43, 0x4f, 0x4d] || stem[..3] == [0x4c, 0x50, 0x54])
            && matches!(stem[3], 0x31..=0x39 | 0xb9 | 0xb2 | 0xb3))
}

#[cfg(not(windows))]
fn normalize_windows_verbatim_path(path: PathBuf) -> PathBuf {
    path
}

fn document_lock_path(lock_directory: &Path, path: &Path) -> PathBuf {
    let identity = absolute_path_identity(path);
    let digest = Sha256::digest(path_identity_bytes(&identity));
    lock_directory.join(format!("{digest:x}.lock"))
}

#[cfg(windows)]
fn path_identity_bytes(path: &Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt as _;
    path.as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[cfg(unix)]
fn path_identity_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt as _;
    path.as_os_str().as_bytes().to_vec()
}

#[cfg(not(any(unix, windows)))]
fn path_identity_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().into_owned().into_bytes()
}

pub(crate) fn absolute_path_identity(path: &Path) -> PathBuf {
    // Resolve existing parent aliases even before the file exists so creating
    // the document cannot change its lock identity.
    let absolute = canonical_save_target(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(path)
        }
    });
    let absolute = normalize_windows_verbatim_path(absolute);
    #[cfg(windows)]
    {
        use std::{
            ffi::OsString,
            os::windows::ffi::{OsStrExt as _, OsStringExt as _},
        };

        #[link(name = "ntdll")]
        unsafe extern "system" {
            fn RtlUpcaseUnicodeChar(source_character: u16) -> u16;
        }

        // Windows compares filenames using a single-unit uppercase table.
        // Unicode string casing would collapse distinct names such as İ and i̇.
        // Preserve native surrogate units, including non-BMP characters.
        let folded = absolute
            .as_os_str()
            .encode_wide()
            .map(|unit| {
                if (0xd800..=0xdfff).contains(&unit) {
                    unit
                } else {
                    // SAFETY: this ntdll export is available since Windows 2000;
                    // it takes and returns one WCHAR by value, with no pointers.
                    unsafe { RtlUpcaseUnicodeChar(unit) }
                }
            })
            .collect::<Vec<_>>();
        PathBuf::from(OsString::from_wide(&folded))
    }
    #[cfg(not(windows))]
    {
        absolute
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileFingerprint {
    modified: Option<SystemTime>,
    length: u64,
    blocks: Box<[u64]>,
}

#[derive(Clone, Debug)]
struct EditTransaction {
    patch: TextPatch,
    before_hash: u64,
    after_hash: u64,
    selection_before: EditSelection,
    selection_after: EditSelection,
    kind: EditKind,
    created_at: Instant,
}

#[derive(Clone, Debug)]
struct TextPatch {
    start: usize,
    removed: String,
    inserted: String,
}

struct DecodedText {
    text: String,
    encoding: TextEncoding,
}

fn decode_bytes(bytes: Vec<u8>) -> Result<DecodedText, String> {
    if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        let mut text =
            String::from_utf8(bytes).map_err(|_| "UTF-8 BOM 文件包含无效 UTF-8 字节".to_owned())?;
        text.drain(..3);
        return Ok(DecodedText {
            text,
            encoding: TextEncoding::Utf8Bom,
        });
    }

    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return Ok(DecodedText {
            text: decode_utf16(rest, true)?,
            encoding: TextEncoding::Utf16Le,
        });
    }

    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        return Ok(DecodedText {
            text: decode_utf16(rest, false)?,
            encoding: TextEncoding::Utf16Be,
        });
    }

    let invalid = match String::from_utf8(bytes) {
        Ok(text) => {
            return Ok(DecodedText {
                text,
                encoding: TextEncoding::Utf8,
            });
        }
        Err(error) => error,
    };
    let bytes = invalid.as_bytes();

    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(bytes, true);
    let detected = detector.guess(None, true);
    // chardetng deliberately reports the GBK superset label for most Chinese
    // text. If the byte stream actually needs GB18030's four-byte sequences,
    // retain GB18030 so saving cannot replace those characters.
    let encoding = if detected == GBK && contains_gb18030_four_byte_sequence(bytes) {
        GB18030
    } else {
        detected
    };
    let (text, _, had_errors) = encoding.decode(bytes);
    if had_errors {
        drop(text);
        if let Some(decoded) = retry_chinese_prefix(bytes, encoding) {
            return Ok(decoded);
        }
        return Err(format!(
            "检测为 {}，但输入包含无法无损解码的字节",
            encoding.name()
        ));
    }
    Ok(DecodedText {
        text: text.into_owned(),
        encoding: TextEncoding::Legacy(encoding),
    })
}

/// A long repetitive tail can dominate the charset detector's guess.
/// Only reconsider a failed decoding, require independent evidence for
/// Chinese text and verify a byte-for-byte round trip of the entire file.
fn retry_chinese_prefix(bytes: &[u8], failed: &'static Encoding) -> Option<DecodedText> {
    const PREFIX: usize = 8 * 1024;
    if bytes.len() <= PREFIX || failed == GBK || failed == GB18030 {
        return None;
    }
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(&bytes[..PREFIX], false);
    if detector.guess(None, true) != GBK {
        return None;
    }
    let encoding = if contains_gb18030_four_byte_sequence(bytes) {
        GB18030
    } else {
        GBK
    };
    let text = encoding.decode_without_bom_handling_and_without_replacement(bytes)?;
    let (encoded, _, errors) = encoding.encode(&text);
    if errors || encoded.as_ref() != bytes {
        return None;
    }
    Some(DecodedText {
        text: text.into_owned(),
        encoding: TextEncoding::Legacy(encoding),
    })
}

fn contains_gb18030_four_byte_sequence(bytes: &[u8]) -> bool {
    bytes.windows(4).any(|sequence| {
        matches!(sequence[0], 0x81..=0xfe)
            && sequence[1].is_ascii_digit()
            && matches!(sequence[2], 0x81..=0xfe)
            && sequence[3].is_ascii_digit()
    })
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> Result<String, String> {
    if !bytes.len().is_multiple_of(2) {
        return Err("UTF-16 文件末尾包含不完整的代码单元".to_owned());
    }
    let units = bytes
        .chunks_exact(2)
        .map(|pair| {
            if little_endian {
                u16::from_le_bytes([pair[0], pair[1]])
            } else {
                u16::from_be_bytes([pair[0], pair[1]])
            }
        })
        .collect::<Vec<_>>();
    String::from_utf16(&units).map_err(|_| "UTF-16 文件包含未配对的代理项".to_owned())
}

fn ensure_document_size(bytes: usize) -> Result<(), String> {
    if bytes as u64 > MAX_DOCUMENT_BYTES {
        Err(format!(
            "保存内容超过 {} MiB 安全上限",
            MAX_DOCUMENT_BYTES / 1024 / 1024
        ))
    } else {
        Ok(())
    }
}

fn recovered_copy(
    content: String,
    encoding: Option<&str>,
    line_ending: Option<&str>,
    untitled_id: usize,
) -> Document {
    let mut document = Document::untitled(untitled_id);
    document.encoding = recovery_encoding(encoding).unwrap_or(TextEncoding::Utf8);
    document.manual_encoding = encoding.is_some_and(|label| label.starts_with(codec::MANUAL));
    document.line_ending = match line_ending {
        Some("CRLF") => LineEnding::CrLf,
        Some("CR") => LineEnding::Cr,
        _ => LineEnding::Lf,
    };
    document.content = content;
    document.update_after_edit();
    document
}

fn recovery_encoding(label: Option<&str>) -> Option<TextEncoding> {
    let label = label?;
    match label.strip_prefix(codec::MANUAL).unwrap_or(label) {
        "UTF-8" => Some(TextEncoding::Utf8),
        "UTF-8 BOM" => Some(TextEncoding::Utf8Bom),
        "UTF-16 LE" => Some(TextEncoding::Utf16Le),
        "UTF-16 BE" => Some(TextEncoding::Utf16Be),
        "UTF-16 LE (无 BOM)" => Some(TextEncoding::Utf16LeNoBom),
        "UTF-16 BE (无 BOM)" => Some(TextEncoding::Utf16BeNoBom),
        label => Encoding::for_label(label.as_bytes()).map(TextEncoding::Legacy),
    }
}

fn encode_text(text: &str, encoding: &TextEncoding) -> Result<Vec<u8>, String> {
    match encoding {
        TextEncoding::Utf8 => Ok(text.as_bytes().to_vec()),
        TextEncoding::Utf8Bom => {
            let mut bytes = Vec::with_capacity(text.len() + 3);
            bytes.extend_from_slice(&[0xef, 0xbb, 0xbf]);
            bytes.extend_from_slice(text.as_bytes());
            Ok(bytes)
        }
        TextEncoding::Utf16Le
        | TextEncoding::Utf16LeNoBom
        | TextEncoding::Utf16Be
        | TextEncoding::Utf16BeNoBom => {
            use TextEncoding::*;
            let le = matches!(encoding, Utf16Le | Utf16LeNoBom);
            let mut bytes = Vec::with_capacity(text.len() * 2 + 2);
            if matches!(encoding, Utf16Le | Utf16Be) {
                bytes.extend_from_slice(if le { &[0xff, 0xfe] } else { &[0xfe, 0xff] });
            }
            for unit in text.encode_utf16() {
                let pair = if le {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                };
                bytes.extend_from_slice(&pair);
            }
            Ok(bytes)
        }
        TextEncoding::Legacy(encoding) => {
            let (bytes, _, had_errors) = encoding.encode(text);
            if had_errors || !codec::legacy_round_trips(encoding, &bytes, text) {
                Err(format!(
                    "文稿包含 {} 无法无损保存的字符。选择“另存为 UTF-8…”可保留这些内容。",
                    encoding.name()
                ))
            } else {
                Ok(bytes.into_owned())
            }
        }
    }
}

/// Reuse LF input, including the file's original UTF-8 allocation. If CR
/// occurs, count bare CRs and pairs while emitting normalized line endings.
fn normalize_document(text: Cow<'_, str>) -> (String, LineEnding) {
    if !text.contains('\r') {
        return (text.into_owned(), LineEnding::Lf);
    }
    let mut normalized = String::with_capacity(text.len());
    let mut previous = 0;
    let (mut crlf, mut cr) = (0, 0);
    for (at, _) in text.match_indices('\r') {
        normalized.push_str(&text[previous..at]);
        normalized.push('\n');
        previous = at + 1;
        if text.as_bytes().get(previous) == Some(&b'\n') {
            crlf += 1;
            previous += 1;
        } else {
            cr += 1;
        }
    }
    normalized.push_str(&text[previous..]);
    let lf = text.bytes().filter(|&b| b == b'\n').count() - crlf;
    // Keep the existing tie order CRLF, LF, CR, including mixed documents.
    let ending = if crlf >= cr && crlf >= lf {
        LineEnding::CrLf
    } else if cr > lf {
        LineEnding::Cr
    } else {
        LineEnding::Lf
    };
    (normalized, ending)
}

pub(crate) fn normalize_line_endings(text: &str) -> String {
    normalize_document(Cow::Borrowed(text)).0
}

struct BoundedFile {
    bytes: Vec<u8>,
    metadata: fs::Metadata,
}

pub(crate) struct FileText {
    pub content: String,
    pub fingerprint: FileFingerprint,
    encoding: TextEncoding,
    line_ending: LineEnding,
}

/// Share the on-disk decoding, size limit and version check with read-only
/// searches. A failed decode still counts against the worker's I/O budget.
pub(crate) fn read_text(path: &Path, remaining: &mut u64) -> Result<FileText, String> {
    read_text_as(path, remaining, None)
}

fn read_text_as(
    path: &Path,
    remaining: &mut u64,
    choice: Option<&TextEncoding>,
) -> Result<FileText, String> {
    let bounded = read_regular_file_bounded(path, MAX_DOCUMENT_BYTES.min(*remaining))?
        .ok_or_else(|| format!("文档不存在：{}", path.display()))?;
    *remaining -= bounded.bytes.len() as u64;
    let fingerprint = fingerprint_from_metadata(&bounded.metadata, &bounded.bytes);
    let decoded = codec::decode_as(bounded.bytes, choice)
        .map_err(|error| format!("{}{error}", codec::decode_prefix(path)))?;
    let (content, line_ending) = normalize_document(Cow::Owned(decoded.text));
    Ok(FileText {
        content,
        fingerprint,
        encoding: decoded.encoding,
        line_ending,
    })
}

fn read_regular_file_bounded(path: &Path, limit: u64) -> Result<Option<BoundedFile>, String> {
    let mut file = match open_readonly_bounded(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("无法打开 {}：{error}", path.display())),
    };
    let metadata = file
        .metadata()
        .map_err(|error| format!("无法检查 {}：{error}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("文档不是普通文件：{}", path.display()));
    }
    if metadata.len() > limit {
        return Err(format!(
            "文档超过 {} MiB 安全上限：{}",
            limit / 1024 / 1024,
            path.display()
        ));
    }

    let capacity = usize::try_from(metadata.len().min(limit)).unwrap_or(usize::MAX);
    let mut bytes = Vec::with_capacity(capacity);
    Read::by_ref(&mut file)
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| format!("无法读取 {}：{error}", path.display()))?;
    if bytes.len() as u64 > limit {
        return Err(format!(
            "文档读取期间增长并超过 {} MiB 安全上限：{}",
            limit / 1024 / 1024,
            path.display()
        ));
    }
    let metadata = file
        .metadata()
        .map_err(|error| format!("无法复核 {}：{error}", path.display()))?;
    Ok(Some(BoundedFile { bytes, metadata }))
}

#[cfg(unix)]
pub(crate) fn open_readonly_bounded(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt as _;

    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
}

#[cfg(not(unix))]
pub(crate) fn open_readonly_bounded(path: &Path) -> std::io::Result<File> {
    File::open(path)
}

fn fingerprint(path: &Path) -> Result<Option<FileFingerprint>, String> {
    let Some(bounded) = read_regular_file_bounded(path, MAX_DOCUMENT_BYTES)? else {
        return Ok(None);
    };
    Ok(Some(fingerprint_from_metadata(
        &bounded.metadata,
        &bounded.bytes,
    )))
}

impl FileFingerprint {
    // Keep one hash per block so the background reader can compare a bounded
    // range. Explicit saves still compare the complete on-disk fingerprint.
    fn new(modified: Option<SystemTime>, bytes: &[u8]) -> Self {
        Self {
            modified,
            length: bytes.len() as u64,
            blocks: bytes.chunks(watch::BLOCK_BYTES).map(block_hash).collect(),
        }
    }
}

fn block_hash(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

fn fingerprint_from_bytes(path: &Path, bytes: &[u8]) -> FileFingerprint {
    FileFingerprint::new(fs::metadata(path).and_then(|m| m.modified()).ok(), bytes)
}

fn fingerprint_from_metadata(metadata: &fs::Metadata, bytes: &[u8]) -> FileFingerprint {
    FileFingerprint::new(metadata.modified().ok(), bytes)
}

fn text_hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Write and sync before checking that the original target is still current.
/// A missing destination must stay missing all the way through the rename.
pub(crate) fn write_verified<E: From<String>>(
    path: &Path,
    bytes: &[u8],
    overwrite: bool,
    verify: impl FnOnce() -> Result<(), E>,
) -> Result<(), E> {
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = NamedTempFile::new_in(parent)
        .map_err(|error| format!("无法在 {} 创建临时文件：{error}", parent.display()))?;

    if let Ok(metadata) = fs::metadata(path) {
        temporary
            .as_file()
            .set_permissions(metadata.permissions())
            .map_err(|error| format!("无法继承 {} 的文件权限：{error}", path.display()))?;
    }

    #[cfg(test)]
    crate::interrupted_save_tests::checkpoint("document", "temporary-created");
    temporary
        .write_all(bytes)
        .map_err(|error| format!("无法写入 {}：{error}", path.display()))?;
    #[cfg(test)]
    crate::interrupted_save_tests::checkpoint("document", "temporary-written");
    temporary
        .as_file_mut()
        .sync_all()
        .map_err(|error| format!("无法写入 {}：{error}", path.display()))?;
    #[cfg(test)]
    crate::interrupted_save_tests::checkpoint("document", "file-synced");
    #[cfg(test)]
    if FAIL_BEFORE_ATOMIC_PERSIST.with(|failure| failure.replace(false)) {
        return Err("测试注入：临时文件同步后、原子替换前失败".to_owned().into());
    }
    #[cfg(test)]
    if CREATE_TARGET_BEFORE_ATOMIC_PERSIST.with(|create| create.replace(false)) {
        fs::write(path, b"concurrent creator")
            .map_err(|error| format!("测试无法创建并发目标 {}：{error}", path.display()))?;
    }
    // Encoding and syncing the temporary file can take long enough for another
    // writer to change the target. Recheck the version observed before preparing
    // this write.
    // This is not a filesystem compare-and-swap: an existing target can still
    // change between this check and rename. New targets use an atomic no-clobber.
    verify()?;
    if overwrite {
        temporary
            .persist(path)
            .map_err(|error| format!("无法替换 {}：{}", path.display(), error.error))?;
    } else {
        temporary.persist_noclobber(path).map_err(|error| {
            format!(
                "目标文件已存在或无法创建 {}：{}",
                path.display(),
                error.error
            )
        })?;
    }
    #[cfg(test)]
    crate::interrupted_save_tests::checkpoint("document", "committed");
    sync_parent_directory(parent)?;
    #[cfg(test)]
    crate::interrupted_save_tests::checkpoint("document", "directory-synced");
    Ok(())
}

#[cfg(unix)]
pub(crate) fn sync_parent_directory(parent: &Path) -> Result<(), String> {
    fs::File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| format!("无法同步目录 {}：{error}", parent.display()))
}

#[cfg(not(unix))]
pub(crate) fn sync_parent_directory(_parent: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
thread_local! {
    static FAIL_BEFORE_ATOMIC_PERSIST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static CREATE_TARGET_BEFORE_ATOMIC_PERSIST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn trim_history(history: &mut Vec<EditTransaction>) {
    trim_history_to_budget(history, MAX_HISTORY_ENTRIES, MAX_HISTORY_BYTES);
}

fn trim_history_to_budget(
    history: &mut Vec<EditTransaction>,
    max_entries: usize,
    max_bytes: usize,
) {
    while history.len() > max_entries
        || history
            .iter()
            .map(EditTransaction::memory_cost)
            .fold(0usize, usize::saturating_add)
            > max_bytes
    {
        history.remove(0);
    }
}

impl EditTransaction {
    fn memory_cost(&self) -> usize {
        self.patch.removed.len() + self.patch.inserted.len()
    }
}

impl TextPatch {
    fn between(before: &str, after: &str) -> Self {
        let prefix = crate::editing::shared_prefix_bytes(before, after);
        let suffix = crate::editing::shared_suffix_bytes(&before[prefix..], &after[prefix..]);
        Self {
            start: prefix,
            removed: before[prefix..before.len() - suffix].to_owned(),
            inserted: after[prefix..after.len() - suffix].to_owned(),
        }
    }

    fn forward_counts(&self, text: &str, counts: TextCounts) -> Option<TextCounts> {
        counts.replaced(text, self.start, &self.removed, &self.inserted)
    }

    fn reverse_counts(&self, text: &str, counts: TextCounts) -> Option<TextCounts> {
        counts.replaced(text, self.start, &self.inserted, &self.removed)
    }

    fn apply_forward(&self, text: &mut String) -> bool {
        let range = self.start..self.start + self.removed.len();
        if text.get(range.clone()) != Some(self.removed.as_str()) {
            return false;
        }
        text.replace_range(range, &self.inserted);
        true
    }

    fn apply_reverse(&self, text: &mut String) -> bool {
        let range = self.start..self.start + self.inserted.len();
        if text.get(range.clone()) != Some(self.inserted.as_str()) {
            return false;
        }
        text.replace_range(range, &self.removed);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn closing_document_releases_lock_while_a_duplicate_handle_survives() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("note.md");
        fs::write(&path, "saved").unwrap();
        let document = Document::open(&path).unwrap();
        // dup and fork share the open file description. Retain that reference
        // deterministically instead of racing another test's fork/exec window.
        let inherited = document.lock.as_ref().unwrap().file.try_clone().unwrap();
        assert!(Document::open(&path).is_err());
        drop(document);

        let recovered = Document::recover(
            Some(path.clone()),
            "draft".into(),
            Some("saved".into()),
            None,
            None,
            1,
        );
        assert_eq!(recovered.warning, None);
        assert_eq!(recovered.document.path, Some(path.canonicalize().unwrap()));
        assert_eq!(recovered.document.content, "draft");
        assert!(recovered.document.dirty);
        drop(inherited);
        assert!(
            Document::open(&path).is_err(),
            "the new owner keeps its lock"
        );
        drop(recovered);
        assert_eq!(Document::open(&path).unwrap().content, "saved");
    }

    #[test]
    fn document_locks_resolve_parent_aliases_before_file_creation() {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir(directory.path().join("nested")).unwrap();
        let original = directory.path().join("nested").join("..").join("note.md");
        let alias = directory.path().join("note.md");
        let original_lock = DocumentLock::acquire(&original).unwrap();
        assert!(DocumentLock::acquire(&alias).is_err());
        fs::write(&alias, "saved").unwrap();
        assert!(DocumentLock::acquire(&original).is_err());
        assert!(DocumentLock::acquire(&alias).is_err());
        drop(original_lock);
        assert_eq!(Document::open(&alias).unwrap().content, "saved");
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_file_names_keep_their_contents_and_save_target() {
        for suffix in [".", " "] {
            let directory = tempfile::tempdir().unwrap();
            let ordinary = directory.path().join("note.md");
            let native = PathBuf::from(format!(r"\\?\{}{suffix}", ordinary.display()));
            fs::write(&ordinary, "ordinary file").unwrap();
            fs::write(&native, "native file").unwrap();
            assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);

            let mut document = Document::open(&native).unwrap();
            assert_eq!(document.content, "native file");
            assert!(Document::open(&native).is_err());
            assert!(Document::open(&ordinary).is_ok());
            document.edit(EditKind::Typing, None, |text| {
                *text = "updated native file".to_owned();
                None
            });
            document.save(false).unwrap();
            assert_eq!(fs::read_to_string(&native).unwrap(), "updated native file");
            assert_eq!(fs::read_to_string(&ordinary).unwrap(), "ordinary file");
        }
    }

    #[cfg(windows)]
    #[test]
    fn save_as_keeps_verbatim_new_names_and_parent_components() {
        for (name, parent_name) in [
            ("new.md.", "folder"),
            ("new.md ", "folder"),
            ("new.md", "folder."),
            ("new.md", "folder "),
            ("NUL.md", "folder"),
            ("CON", "folder"),
            ("COM1.md", "folder"),
            ("COM¹.md", "folder"),
            ("new.md", "NUL"),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let parent =
                PathBuf::from(format!(r"\\?\{}\{parent_name}", directory.path().display()));
            fs::create_dir(&parent).unwrap();
            let target = parent.join(name);
            let mut document = Document::untitled(1);
            document.edit(EditKind::Typing, None, |text| {
                *text = "native draft".to_owned();
                None
            });

            document.save_as(target.clone(), false).unwrap();

            assert_eq!(fs::read_to_string(&target).unwrap(), "native draft");
            assert!(Document::open(&target).is_err());
            drop(document);
            assert_eq!(Document::open(&target).unwrap().content, "native draft");
        }
    }

    #[cfg(windows)]
    #[test]
    fn save_as_keeps_win32_normalization_for_non_verbatim_new_names() {
        for suffix in [".", " "] {
            let directory = tempfile::tempdir().unwrap();
            let ordinary = directory.path().join("new.md");
            let target = directory.path().join(format!("new.md{suffix}"));
            let native = PathBuf::from(format!(r"\\?\{}", target.display()));
            let mut document = Document::untitled(1);
            document.edit(EditKind::Typing, None, |text| {
                *text = "normal draft".to_owned();
                None
            });

            document.save_as(target.clone(), false).unwrap();

            assert_eq!(fs::read_to_string(&ordinary).unwrap(), "normal draft");
            assert!(!native.exists());
            assert!(Document::open(&ordinary).is_err());
            assert!(Document::open(&target).is_err());
        }
    }

    #[cfg(windows)]
    #[test]
    fn normalizes_only_verbatim_disk_and_unc_prefixes() {
        for (source, expected) in [
            (r"\\?\C:\notes\中文.md", r"C:\notes\中文.md"),
            (
                r"\\?\UNC\server\share\notes\中文.md",
                r"\\server\share\notes\中文.md",
            ),
            (r"C:\notes\中文.md", r"C:\notes\中文.md"),
            (
                r"\\?\Volume{1234}\notes\中文.md",
                r"\\?\Volume{1234}\notes\中文.md",
            ),
        ] {
            assert_eq!(
                normalize_windows_verbatim_path(PathBuf::from(source)),
                PathBuf::from(expected),
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn preserves_verbatim_components_with_native_path_semantics() {
        for path in [
            r"\\?\C:\notes\file.md.",
            r"\\?\C:\notes\file.md ",
            r"\\?\C:\notes.\file.md",
            r"\\?\C:\notes \file.md",
            r"\\?\C:\notes\NUL.md",
            r"\\?\C:\notes\con",
            r"\\?\C:\notes\COM1.md",
            r"\\?\C:\notes\LPT³.md",
            r"\\?\C:\NUL\file.md",
            r"\\?\UNC\server\share.\file.md",
            r"\\?\UNC\server\share\notes.\file.md",
        ] {
            assert_eq!(
                normalize_windows_verbatim_path(PathBuf::from(path)),
                PathBuf::from(path),
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn saving_a_new_file_keeps_its_document_lock_after_creation() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("new.md");
        let mut document = Document::untitled(1);
        document.content = "draft".to_owned();
        document.update_after_edit();
        document.save_as(path.clone(), false).unwrap();

        assert!(Document::open(&path).unwrap_err().contains("另一个 RUPORA"));
        drop(document);
        assert_eq!(Document::open(&path).unwrap().content, "draft");
    }

    #[cfg(windows)]
    #[test]
    fn document_locks_share_ascii_case_aliases_before_and_after_creation() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("note.md");
        let alias = directory.path().join("NOTE.MD");
        let original_lock = DocumentLock::acquire(&original).unwrap();
        assert!(DocumentLock::acquire(&alias).is_err());
        fs::write(&original, "saved").unwrap();
        assert!(DocumentLock::acquire(&alias).is_err());
        drop(original_lock);
        let _alias_document = Document::open(&alias).unwrap();
        assert!(Document::open(&original).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn path_identity_preserves_native_surrogates_and_non_expanding_case() {
        use std::{
            ffi::OsString,
            os::windows::ffi::{OsStrExt as _, OsStringExt as _},
        };

        let directory = tempfile::tempdir().unwrap();
        let source = [b'a' as u16, 0xd800, 0xd801, 0xdc28, 0x00df, 0x0130];
        let path = directory.path().join(OsString::from_wide(&source));
        let identity = absolute_path_identity(&path);
        assert_eq!(
            identity
                .file_name()
                .unwrap()
                .encode_wide()
                .collect::<Vec<_>>(),
            [b'A' as u16, 0xd800, 0xd801, 0xdc28, 0x00df, 0x0130]
        );
    }

    #[cfg(windows)]
    #[test]
    fn save_as_distinguishes_unicode_case_expansions() {
        for target_exists in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let original = directory.path().join("İ.md");
            let target = directory.path().join("i\u{307}.md");
            fs::write(&original, "original file").unwrap();
            if target_exists {
                fs::write(&target, "target before save").unwrap();
            }
            let mut document = Document::open(&original).unwrap();
            document.content = "saved to target".to_owned();
            document.update_after_edit();

            document.save_as(target.clone(), target_exists).unwrap();

            assert_eq!(fs::read_to_string(&original).unwrap(), "original file");
            assert_eq!(fs::read_to_string(&target).unwrap(), "saved to target");
            assert_eq!(
                document.path,
                Some(canonical_document_path(&target).unwrap())
            );
            assert!(Document::open(&target).is_err());
            assert!(Document::open(&original).is_ok());
        }
    }

    #[cfg(windows)]
    #[test]
    fn document_locks_distinguish_unicode_case_expansions() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("İ.md");
        let target = directory.path().join("i\u{307}.md");
        fs::write(&original, "original file").unwrap();
        fs::write(&target, "separate file").unwrap();
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);

        let _original_document = Document::open(&original).unwrap();
        let target_document = Document::open(&target).unwrap();
        assert_eq!(target_document.content, "separate file");
        assert!(Document::open(&original).is_err());
        assert!(Document::open(&target).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn save_as_distinguishes_unpaired_utf16_file_names() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt as _};

        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join(OsString::from_wide(&[
            b'x' as u16,
            0xd800,
            b'.' as u16,
            b'm' as u16,
            b'd' as u16,
        ]));
        let target = directory.path().join(OsString::from_wide(&[
            b'x' as u16,
            0xd801,
            b'.' as u16,
            b'm' as u16,
            b'd' as u16,
        ]));
        fs::write(&original, "original file").unwrap();
        fs::write(&target, "target before save").unwrap();
        let mut document = Document::open(&original).unwrap();
        document.content = "saved to target".to_owned();
        document.update_after_edit();

        document.save_as(target.clone(), true).unwrap();

        assert_eq!(fs::read_to_string(&original).unwrap(), "original file");
        assert_eq!(fs::read_to_string(&target).unwrap(), "saved to target");
        assert_eq!(
            document.path,
            Some(canonical_document_path(&target).unwrap())
        );
        assert!(Document::open(&target).is_err());
        assert!(Document::open(&original).is_ok());
    }

    #[test]
    fn snapshot_rejects_path_changes_even_when_document_text_is_unchanged() {
        let directory = tempfile::tempdir().unwrap();
        let original_directory = directory.path().join("original");
        let moved_directory = directory.path().join("moved");
        fs::create_dir(&original_directory).unwrap();
        fs::create_dir(&moved_directory).unwrap();
        let original_path = original_directory.join("document.md");
        let moved_path = moved_directory.join("document.md");
        fs::write(&original_path, "相同正文🙂").unwrap();
        let mut document = Document::open(&original_path).unwrap();
        let snapshot = document.snapshot();

        assert_eq!(snapshot.token().document_id(), document.id());
        assert_eq!(snapshot.text(), "相同正文🙂");
        assert_eq!(
            snapshot.path(),
            Some(canonical_document_path(&original_path).unwrap().as_path())
        );
        document.save(false).unwrap();
        document.save_as(original_path, true).unwrap();
        assert_eq!(document.snapshot_token(), snapshot.token());

        document.save_as(moved_path.clone(), false).unwrap();
        assert_ne!(document.snapshot_token(), snapshot.token());
        assert_eq!(document.content, snapshot.text());
        assert_eq!(fs::read_to_string(&moved_path).unwrap(), snapshot.text());
        assert_ne!(document.path.as_deref(), snapshot.path());
        let mut invoked = false;
        let result = document.edit_if_current(snapshot.token(), EditKind::Other, None, |text| {
            invoked = true;
            text.push_str("old-directory-result");
            None
        });
        assert_eq!(result, Err(StaleSnapshot));
        assert!(!invoked);
        assert_eq!(document.content, snapshot.text());
        assert!(!document.dirty);
    }

    #[test]
    fn atomic_edit_updates_dirty_and_derived_state_as_one_undo_step() {
        let mut document = Document::untitled(1);
        let original = document.snapshot();
        assert!(document.edit(EditKind::Format, Some(0..0), |text| {
            text.push_str("# 标题🙂\n\n正文");
            let cursor = text.chars().count();
            Some(cursor..cursor)
        }));
        let after = document.snapshot_token();
        assert_ne!(after, original.token());
        assert_eq!(original.text(), "");
        assert!(document.dirty);
        assert!(document.derived_state_is_stale());
        assert_eq!(document.blocks().len(), 2);
        assert!(document.refresh_derived_state());
        assert_eq!(document.analysis.headings[0].text, "标题🙂");
        assert!(!document.derived_state_is_stale());
        assert_eq!(document.snapshot_token(), after);

        assert_eq!(document.undo().unwrap().selection, Some(0..0));
        assert_eq!(document.content, "");
        assert!(!document.dirty);
        assert!(!document.can_undo());
        let after_undo = document.snapshot_token();
        assert_ne!(after_undo, after);
        assert_ne!(after_undo, original.token());
        let end = "# 标题🙂\n\n正文".chars().count();
        assert_eq!(document.redo().unwrap().selection, Some(end..end));
        assert_eq!(document.content, "# 标题🙂\n\n正文");
        assert_ne!(document.snapshot_token(), after_undo);
    }

    #[test]
    fn conditional_edits_reject_foreign_tokens_and_text_undo_aba_before_the_closure() {
        let mut document = Document::untitled(1);
        let foreign = Document::untitled(2).snapshot_token();
        let original = document.snapshot();
        let mut invoked = false;
        assert_eq!(
            document.edit_if_current(foreign, EditKind::Other, None, |_| {
                invoked = true;
                None
            }),
            Err(StaleSnapshot)
        );
        assert!(!invoked);
        assert_eq!(document.snapshot_token(), original.token());

        document.edit(EditKind::Other, None, |text| {
            text.push_str("temporary change");
            None
        });
        document.undo().unwrap();
        assert_eq!(document.content, original.text());
        assert_eq!(
            document.edit_if_current(original.token(), EditKind::Other, None, |_| {
                invoked = true;
                None
            }),
            Err(StaleSnapshot)
        );
        assert!(!invoked);

        let current = document.snapshot_token();
        assert_eq!(
            document.edit_if_current(current, EditKind::Replace, Some(0..0), |text| {
                text.push_str("fresh result");
                Some(12..12)
            }),
            Ok(true)
        );
        assert_eq!(document.content, "fresh result");
        assert!(!document.can_redo());
    }

    #[test]
    fn no_change_edits_and_unavailable_history_leave_the_token_and_redo_intact() {
        let mut document = Document::untitled(1);
        let initial = document.snapshot_token();
        assert!(document.undo().is_none());
        assert!(document.redo().is_none());
        assert_eq!(document.snapshot_token(), initial);
        document.edit(EditKind::Other, None, |text| {
            text.push('x');
            None
        });
        document.undo().unwrap();
        let current = document.snapshot_token();
        assert!(!document.edit(EditKind::Replace, None, |text| {
            text.push_str("transient");
            text.clear();
            Some(0..0)
        }));
        assert_eq!(
            document.edit_if_current(current, EditKind::Other, None, |_| None),
            Ok(false)
        );
        assert_eq!(document.snapshot_token(), current);
        assert_eq!(document.content, "");
        assert!(document.can_redo());
        assert!(!document.can_undo());
        document.redo().unwrap();
        assert_eq!(document.content, "x");
    }

    #[test]
    fn panicking_edit_closures_leave_content_version_and_history_unchanged() {
        let mut document = Document::untitled(1);
        document.edit(EditKind::Other, None, |text| {
            text.push_str("原文🙂");
            None
        });
        document.refresh_derived_state();
        let before = document.snapshot();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            document.edit(EditKind::Replace, None, |text| {
                text.clear();
                text.push_str("partial replacement");
                panic!("abort this action");
            })
        }));
        assert!(result.is_err());
        assert_eq!(document.snapshot(), before);
        assert!(document.dirty);
        assert!(!document.derived_state_is_stale());
        document.undo().unwrap();
        assert_eq!(document.content, "");
        assert!(!document.can_undo());
    }

    #[test]
    fn reload_preserves_identity_and_never_reuses_an_earlier_snapshot_version() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("reload-version.md");
        fs::write(&path, "saved").unwrap();
        let mut document = Document::open(&path).unwrap();
        let saved = document.snapshot();
        document.edit(EditKind::Other, None, |text| {
            text.push_str(" temporary");
            None
        });
        let edited = document.snapshot_token();
        document.reload().unwrap();
        assert_eq!(document.id(), saved.token().document_id());
        assert_eq!(document.content, saved.text());
        assert_ne!(document.snapshot_token(), saved.token());
        assert_ne!(document.snapshot_token(), edited);
        assert!(!document.dirty);
        assert!(!document.can_undo());
        let first_reload = document.snapshot_token();
        document.reload().unwrap();
        assert_ne!(document.snapshot_token(), first_reload);
    }

    #[test]
    fn failed_file_operations_do_not_advance_the_snapshot_version() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("original.md");
        let occupied = directory.path().join("occupied.md");
        fs::write(&path, "original").unwrap();
        fs::write(&occupied, "other document").unwrap();
        let mut document = Document::open(&path).unwrap();
        let before = document.snapshot();
        assert!(document.save_as(occupied, false).is_err());
        assert_eq!(document.snapshot(), before);
        assert!(
            document
                .relink_external(directory.path().join("missing.md"))
                .is_err()
        );
        assert_eq!(document.snapshot(), before);
        fs::remove_file(path).unwrap();
        assert!(document.reload().is_err());
        assert!(document.merge_external().is_err());
        assert_eq!(document.snapshot(), before);
    }

    #[test]
    fn successful_merge_and_relink_invalidate_snapshots_even_with_unchanged_text() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("original.md");
        let relinked = directory.path().join("relinked.md");
        fs::write(&original, "same").unwrap();
        fs::write(&relinked, "same").unwrap();
        let mut document = Document::open(&original).unwrap();
        let before_merge = document.snapshot_token();
        assert_eq!(document.merge_external().unwrap(), 0);
        assert_ne!(document.snapshot_token(), before_merge);
        let before_relink = document.snapshot_token();
        assert_eq!(document.relink_external(relinked.clone()).unwrap(), 0);
        assert_ne!(document.snapshot_token(), before_relink);
        assert_eq!(document.content, "same");
        assert_eq!(
            document.path,
            Some(canonical_document_path(&relinked).unwrap())
        );
        assert!(!document.can_undo());
    }

    #[test]
    fn legacy_edit_notifications_also_invalidate_snapshot_tokens() {
        let mut document = Document::untitled(1);
        let original = document.snapshot_token();
        document.content.push('x');
        assert!(document.record_edit(String::new(), None, None, EditKind::Other));
        assert_ne!(document.snapshot_token(), original);
        let recorded = document.snapshot_token();
        assert!(!document.record_edit("x".to_owned(), None, None, EditKind::Other));
        assert_eq!(document.snapshot_token(), recorded);
        document.content.push('y');
        document.update_after_edit();
        assert_ne!(document.snapshot_token(), recorded);
        assert_eq!(document.blocks()[0].range, 0..2);
    }

    #[test]
    fn mixed_line_endings_keep_content_and_the_original_majority_rules() {
        let pieces = ["\r", "\n", "\r\n", "好🙂", "\t"];
        for mut pattern in 0..5usize.pow(6) {
            let mut original = String::new();
            for _ in 0..6 {
                original.push_str(pieces[pattern % 5]);
                pattern /= 5;
            }
            let pairs = original.matches("\r\n").count();
            let cr = original.matches('\r').count() - pairs;
            let lf = original.matches('\n').count() - pairs;
            let expected = if pairs > 0 && pairs >= cr && pairs >= lf {
                LineEnding::CrLf
            } else if cr > lf {
                LineEnding::Cr
            } else {
                LineEnding::Lf
            };
            let (text, ending) = normalize_document(Cow::Owned(original.clone()));
            assert_eq!(ending, expected, "{original:?}");
            assert_eq!(text, original.replace("\r\n", "\n").replace('\r', "\n"));
            assert_eq!(text, normalize_line_endings(&original));
        }
    }

    #[test]
    fn utf8_input_reuses_its_storage_and_strips_only_the_leading_bom() {
        for (source, encoding) in [
            ("甲\n乙🙂\n", TextEncoding::Utf8),
            ("\u{feff}\u{feff}字\n", TextEncoding::Utf8Bom),
        ] {
            let bytes = source.as_bytes().to_vec();
            let buffer = bytes.as_ptr();
            let decoded = decode_bytes(bytes).unwrap();
            assert_eq!(decoded.encoding, encoding);
            let (text, ending) = normalize_document(Cow::Owned(decoded.text));
            assert_eq!(text.as_ptr(), buffer);
            assert_eq!(text, source.strip_prefix('\u{feff}').unwrap_or(source));
            assert_eq!(ending, LineEnding::Lf);
            assert_eq!(encode_text(&text, &encoding).unwrap(), source.as_bytes());
        }
        assert!(decode_bytes(vec![0xef, 0xbb, 0xbf, 0xfe]).is_err());
    }

    #[test]
    fn detects_and_normalizes_crlf() {
        let text = "one\r\ntwo\r\n";
        assert_eq!(normalize_document(Cow::Borrowed(text)).1, LineEnding::CrLf);
        assert_eq!(normalize_line_endings(text), "one\ntwo\n");
    }

    #[test]
    fn utf16_round_trip_preserves_bom() {
        let original = "你好, RUPORA\n";
        for encoding in [TextEncoding::Utf16Le, TextEncoding::Utf16Be] {
            let bytes = encode_text(original, &encoding).unwrap();
            let decoded = decode_bytes(bytes).unwrap();
            assert_eq!(decoded.text, original);
            assert_eq!(decoded.encoding, encoding);
        }
    }

    #[test]
    fn gb18030_round_trip() {
        let original = "中文 Markdown";
        let encoding = TextEncoding::Legacy(GB18030);
        let bytes = encode_text(original, &encoding).unwrap();
        let (decoded, _, had_errors) = GB18030.decode(&bytes);
        assert!(!had_errors);
        assert_eq!(decoded, original);
    }

    #[test]
    fn detects_common_gb18030_markdown() {
        let original = "# 中文标题\n\n这是一段用于编码检测的中文内容。";
        let (bytes, _, had_errors) = GB18030.encode(original);
        assert!(!had_errors);

        let decoded = decode_bytes(bytes.into_owned()).unwrap();
        assert_eq!(decoded.text, original);
        assert_eq!(decoded.encoding, TextEncoding::Legacy(GBK));
    }

    #[test]
    fn invalid_whole_file_guess_can_recover_an_exact_gbk_round_trip() {
        let original = format!(
            "# 初冬的水鸟\n\n雾散后最先看到的是白鹭。详细记录见[巡护手记](巡护记录.md)。\n\n{}",
            "观察记录。".repeat(3_000)
        );
        let mut raw = GBK.encode(&original).0.into_owned();
        let decoded = decode_bytes(raw.clone()).unwrap();
        assert_eq!(decoded.encoding, TextEncoding::Legacy(GBK));
        assert_eq!(decoded.text, original);
        assert_eq!(encode_text(&decoded.text, &decoded.encoding).unwrap(), raw);
        raw.push(0x81);
        assert!(retry_chinese_prefix(&raw, encoding_rs::EUC_JP).is_none());
        assert!(retry_chinese_prefix(&raw[..128], encoding_rs::EUC_JP).is_none());
    }

    #[test]
    fn distinguishes_four_byte_gb18030_from_gbk() {
        let original = "# 扩展汉字\n\n𠀀";
        let (bytes, _, had_errors) = GB18030.encode(original);
        assert!(!had_errors);

        let decoded = decode_bytes(bytes.into_owned()).unwrap();
        assert_eq!(decoded.text, original);
        assert_eq!(decoded.encoding, TextEncoding::Legacy(GB18030));
    }

    #[test]
    fn document_save_preserves_encoding_and_line_endings() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("preserve.md");
        let original = "# 标题\r\n\r\n正文\r\n";
        fs::write(
            &path,
            encode_text(original, &TextEncoding::Utf16Le).unwrap(),
        )
        .unwrap();

        let mut document = Document::open(&path).unwrap();
        assert_eq!(document.encoding, TextEncoding::Utf16Le);
        assert_eq!(document.line_ending, LineEnding::CrLf);
        document.content.push_str("结尾\n");
        document.update_after_edit();
        document.save(false).unwrap();

        let bytes = fs::read(path).unwrap();
        assert!(bytes.starts_with(&[0xff, 0xfe]));
        let decoded = decode_bytes(bytes).unwrap();
        assert!(decoded.text.contains("正文\r\n结尾\r\n"));
    }

    #[test]
    fn save_as_utf8_recovers_unrepresentable_legacy_edits() {
        for newline in ["\n", "\r\n", "\r"] {
            for same_path in [false, true] {
                let directory = tempfile::tempdir().unwrap();
                let original_path = directory.path().join("legacy.md");
                let original = format!("中文测试{newline}");
                let original_bytes = encode_text(&original, &TextEncoding::Legacy(GBK)).unwrap();
                fs::write(&original_path, &original_bytes).unwrap();
                let mut document = Document::open(&original_path).unwrap();
                assert_eq!(document.encoding, TextEncoding::Legacy(GBK));
                document.edit(EditKind::Other, None, |text| {
                    text.push_str("🙂\n");
                    None
                });
                let before = document.snapshot();
                let target = if same_path {
                    original_path.clone()
                } else {
                    directory.path().join("utf8.md")
                };
                assert!(document.save(false).unwrap_err().contains("另存为 UTF-8"));
                assert!(document.save_as(target.clone(), same_path).is_err());
                assert_eq!(document.snapshot(), before);
                assert!(document.dirty);
                assert_eq!(fs::read(&original_path).unwrap(), original_bytes);
                if !same_path {
                    assert!(!target.exists());
                }

                document
                    .save_as_with_encoding(target.clone(), same_path, TextEncoding::Utf8)
                    .unwrap();
                let expected = format!("中文测试{newline}🙂{newline}");
                assert_eq!(fs::read(&target).unwrap(), expected.as_bytes());
                assert_eq!(document.encoding, TextEncoding::Utf8);
                assert_eq!(document.line_ending.apply(&document.content), expected);
                assert_eq!(
                    document.path,
                    Some(canonical_document_path(&target).unwrap())
                );
                assert_ne!(document.snapshot_token(), before.token());
                assert!(!document.dirty);
                assert!(!document.has_external_changes().unwrap());
                if !same_path {
                    assert_eq!(fs::read(&original_path).unwrap(), original_bytes);
                }

                // Subsequent ordinary saves use UTF-8, and conversion retains history.
                document.edit(EditKind::Other, None, |text| {
                    text.push_str("追加😀");
                    None
                });
                document.save(false).unwrap();
                assert_eq!(
                    fs::read_to_string(&target).unwrap(),
                    format!("{expected}追加😀")
                );
                document.undo().unwrap();
                assert_eq!(document.content, "中文测试\n🙂\n");
                document.undo().unwrap();
                assert_eq!(document.content, "中文测试\n");
                assert!(document.dirty);
            }
        }
    }

    #[test]
    fn ordinary_save_as_keeps_legacy_encoding() {
        let directory = tempfile::tempdir().unwrap();
        let original_path = directory.path().join("legacy.md");
        let encoding = TextEncoding::Legacy(GBK);
        fs::write(
            &original_path,
            encode_text("中文测试\r\n", &encoding).unwrap(),
        )
        .unwrap();
        let mut document = Document::open(&original_path).unwrap();
        document.edit(EditKind::Other, None, |text| {
            text.push_str("追加\n");
            None
        });
        let target = directory.path().join("copy.md");
        document.save_as(target.clone(), false).unwrap();
        assert_eq!(document.encoding, encoding);
        assert_eq!(
            fs::read(target).unwrap(),
            encode_text("中文测试\r\n追加\r\n", &encoding).unwrap()
        );
    }

    #[test]
    fn failed_save_as_utf8_keeps_file_encoding_path_and_history() {
        for same_path in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let original_path = directory.path().join("legacy.md");
            let encoding = TextEncoding::Legacy(GBK);
            let original_bytes = encode_text("中文测试\r\n", &encoding).unwrap();
            fs::write(&original_path, &original_bytes).unwrap();
            let mut document = Document::open(&original_path).unwrap();
            document.edit(EditKind::Other, None, |text| {
                text.push('🙂');
                None
            });
            let target = if same_path {
                original_path.clone()
            } else {
                let target = directory.path().join("existing.md");
                fs::write(&target, "existing target").unwrap();
                target
            };
            let target_before = fs::read(&target).unwrap();
            let snapshot = document.snapshot();
            let saved_content = document.saved_content.clone();
            let fingerprint = document.file_fingerprint.clone();
            assert!(
                document
                    .save_as_with_encoding(target.clone(), false, TextEncoding::Utf8)
                    .is_err()
            );
            FAIL_BEFORE_ATOMIC_PERSIST.with(|failure| failure.set(true));
            assert!(
                document
                    .save_as_with_encoding(target.clone(), true, TextEncoding::Utf8)
                    .unwrap_err()
                    .contains("测试注入")
            );
            assert_eq!(document.snapshot(), snapshot);
            assert_eq!(document.encoding, encoding);
            assert_eq!(document.line_ending, LineEnding::CrLf);
            assert_eq!(document.saved_content, saved_content);
            assert_eq!(document.file_fingerprint, fingerprint);
            assert!(document.dirty);
            assert_eq!(fs::read(&target).unwrap(), target_before);
            assert_eq!(fs::read(&original_path).unwrap(), original_bytes);
            assert!(
                Document::open(&original_path).is_err(),
                "original file stays locked"
            );
            if !same_path {
                assert!(
                    Document::open(&target).is_ok(),
                    "failed target lock is released"
                );
            }
            document.undo().unwrap();
            assert_eq!(document.content, "中文测试\n");
            assert!(!document.dirty);
        }
    }

    #[test]
    fn save_as_utf8_does_not_overwrite_a_concurrent_creator() {
        let directory = tempfile::tempdir().unwrap();
        let original_path = directory.path().join("legacy.md");
        fs::write(
            &original_path,
            encode_text("中文测试", &TextEncoding::Legacy(GBK)).unwrap(),
        )
        .unwrap();
        let mut document = Document::open(&original_path).unwrap();
        document.edit(EditKind::Other, None, |text| {
            text.push('🙂');
            None
        });
        let snapshot = document.snapshot();
        let target = directory.path().join("concurrent.md");
        CREATE_TARGET_BEFORE_ATOMIC_PERSIST.with(|create| create.set(true));
        assert!(
            document
                .save_as_with_encoding(target.clone(), false, TextEncoding::Utf8)
                .is_err()
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "concurrent creator");
        assert_eq!(document.snapshot(), snapshot);
        assert_eq!(document.encoding, TextEncoding::Legacy(GBK));
        assert!(document.dirty);
    }

    #[test]
    fn dirty_state_clears_when_content_returns_to_saved_text() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("dirty.md");
        fs::write(&path, "original").unwrap();
        let mut document = Document::open(path).unwrap();

        document.content.push_str(" changed");
        document.update_after_edit();
        assert!(document.dirty);

        document.content = "original".to_owned();
        document.update_after_edit();
        assert!(!document.dirty);
    }

    #[test]
    fn refuses_to_overwrite_an_external_change_without_confirmation() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("conflict.md");
        fs::write(&path, "disk version").unwrap();
        let mut document = Document::open(&path).unwrap();
        document.content = "editor version".to_owned();
        document.update_after_edit();
        fs::write(&path, "external version").unwrap();

        assert!(document.has_external_changes().unwrap());
        assert!(document.save(false).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "external version");

        document.save(true).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), "editor version");
    }

    #[test]
    fn failed_save_as_restores_the_original_path() {
        let directory = tempfile::tempdir().unwrap();
        let original_path = directory.path().join("original.md");
        fs::write(&original_path, "content").unwrap();
        let mut document = Document::open(&original_path).unwrap();
        let opened_path = document.path.clone();

        let invalid_target = directory.path().join("target-directory");
        fs::create_dir(&invalid_target).unwrap();
        assert!(document.save_as(invalid_target, true).is_err());
        assert_eq!(document.path, opened_path);
    }

    #[test]
    fn save_as_without_overwrite_does_not_clobber_a_concurrent_creator() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("created-concurrently.md");
        let mut document = Document::untitled(1);
        document.content = "editor content".to_owned();
        document.update_after_edit();

        CREATE_TARGET_BEFORE_ATOMIC_PERSIST.with(|create| create.set(true));
        assert!(document.save_as(target.clone(), false).is_err());
        assert_eq!(fs::read_to_string(target).unwrap(), "concurrent creator");
        assert!(document.path.is_none());
        assert!(document.dirty);
    }

    #[test]
    fn save_rechecks_external_content_before_atomic_commit() {
        for overwrite_external in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("atomic-race.md");
            fs::write(&path, "original disk content").unwrap();
            let mut document = Document::open(&path).unwrap();
            document.edit(EditKind::Typing, None, |text| {
                *text = "local edit".to_owned();
                None
            });
            let snapshot = document.snapshot();
            CREATE_TARGET_BEFORE_ATOMIC_PERSIST.with(|create| create.set(true));

            let result = document.save(overwrite_external);

            assert_eq!(fs::read_to_string(&path).unwrap(), "concurrent creator");
            assert!(result.is_err());
            assert_eq!(document.snapshot(), snapshot);
            assert!(document.dirty);
            assert!(document.can_undo());
        }
    }

    #[test]
    fn save_as_rechecks_confirmed_target_before_atomic_commit() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("original.md");
        let target = directory.path().join("existing-target.md");
        fs::write(&original, "original content").unwrap();
        fs::write(&target, "confirmed target content").unwrap();
        let mut document = Document::open(&original).unwrap();
        document.edit(EditKind::Typing, None, |text| {
            *text = "local edit".to_owned();
            None
        });
        let snapshot = document.snapshot();
        CREATE_TARGET_BEFORE_ATOMIC_PERSIST.with(|create| create.set(true));

        let result = document.save_as(target.clone(), true);

        assert_eq!(fs::read_to_string(&target).unwrap(), "concurrent creator");
        assert_eq!(fs::read_to_string(&original).unwrap(), "original content");
        assert!(result.is_err());
        assert_eq!(document.snapshot(), snapshot);
        assert!(document.dirty);
        assert!(Document::open(&original).is_err());
        assert!(Document::open(&target).is_ok());
    }

    #[test]
    fn injected_atomic_commit_failure_preserves_the_original_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("atomic.md");
        fs::write(&path, "durable original").unwrap();
        let mut document = Document::open(&path).unwrap();
        document.content = "new editor content".to_owned();
        document.update_after_edit();

        FAIL_BEFORE_ATOMIC_PERSIST.with(|failure| failure.set(true));
        assert!(document.save(true).unwrap_err().contains("测试注入"));
        assert_eq!(fs::read_to_string(path).unwrap(), "durable original");
        assert!(document.dirty);
    }

    #[test]
    fn external_change_hint_detects_modified_and_deleted_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("watched.md");
        fs::write(&path, "original").unwrap();
        let document = Document::open(&path).unwrap();
        assert!(!document.external_change_hint().unwrap());

        fs::write(&path, "changed with another length").unwrap();
        assert!(document.external_change_hint().unwrap());

        fs::remove_file(&path).unwrap();
        assert!(document.external_change_hint().unwrap());
    }

    #[test]
    fn inverse_typing_never_leaves_an_empty_undo_transaction() {
        let mut doc = Document::untitled(1);
        doc.edit(EditKind::Typing, Some(0..0), |text| {
            text.push('新');
            Some(1..1)
        });
        doc.edit(EditKind::Typing, Some(1..1), |text| {
            text.clear();
            Some(0..0)
        });
        assert!(!doc.dirty);
        assert_eq!(doc.undo().unwrap().selection, Some(1..1));
        assert_eq!(doc.content, "新");
        assert!(doc.dirty);
        doc.undo().unwrap();
        assert!(doc.content.is_empty() && !doc.dirty);
        doc.redo().unwrap();
        assert_eq!(doc.content, "新");
        doc.redo().unwrap();
        assert!(doc.content.is_empty() && !doc.dirty);
    }

    #[test]
    fn coalesces_adjacent_typing_into_one_undo_step() {
        let mut document = Document::untitled(1);
        let before = document.content.clone();
        document.content.push('你');
        document.record_edit(before, Some(0..0), Some(1..1), EditKind::Typing);

        let before = document.content.clone();
        document.content.push('好');
        document.record_edit(before, Some(1..1), Some(2..2), EditKind::Typing);

        assert_eq!(document.content, "你好");
        assert_eq!(document.undo().unwrap().selection, Some(0..0));
        assert_eq!(document.content, "");
        assert!(!document.can_undo());
        assert!(document.can_redo());

        assert_eq!(document.redo().unwrap().selection, Some(2..2));
        assert_eq!(document.content, "你好");
    }

    #[test]
    fn coalesced_typing_keeps_the_original_reverse_selection_and_the_final_caret() {
        let mut doc = Document::untitled(1);
        doc.content = "a🙂b".to_owned();
        let original = EditSelection::new(Some(1..2), true);
        doc.edit_with_selection(EditKind::Typing, original.clone(), |s| {
            *s = "a新b".into();
            Some(2..2)
        });
        doc.edit(EditKind::Typing, Some(2..2), |s| {
            *s = "a新年b".into();
            Some(3..3)
        });
        assert_eq!(doc.undo_selection(), Some(original));
        assert_eq!(doc.content, "a🙂b");
        assert!(!doc.can_undo());
        assert_eq!(doc.redo_selection(), Some((3..3).into()));
        assert_eq!(doc.content, "a新年b");
    }

    #[test]
    fn falls_back_to_a_new_transaction_when_coalescing_state_is_inconsistent() {
        let mut document = Document::untitled(1);
        document.content = "a".to_owned();
        document.record_edit(String::new(), None, None, EditKind::Typing);
        document.undo_history.last_mut().unwrap().patch.inserted = "wrong".to_owned();

        document.content = "ab".to_owned();
        document.record_edit("a".to_owned(), None, None, EditKind::Typing);

        assert_eq!(document.undo_history.len(), 2);
        assert!(document.undo().is_some());
        assert_eq!(document.content, "a");
    }

    #[test]
    fn drops_even_a_single_history_entry_when_it_exceeds_the_budget() {
        let mut document = Document::untitled(1);
        document.content = "long edit".to_owned();
        document.record_edit(String::new(), None, None, EditKind::Other);
        assert_eq!(document.undo_history.len(), 1);

        trim_history_to_budget(&mut document.undo_history, 10, 1);
        assert!(document.undo_history.is_empty());
    }

    #[test]
    fn indexed_anchors_preserve_explicit_ids_during_deferred_edits_and_undo() {
        let mut d = Document::untitled(1);
        for (edits, source) in [
            "---\ntitle: test\n---\n# 鸟\n\n## 鸟\n\n> ### 另一个 {#鸟-1}\n\n早晨",
            "---\ntitle: test\n---\n# 鸟\n\n## 鸟\n\n> ### 另一个 {#鸟-1}\n\n早晨有雾",
            "# [鸟][id] {#custom}\n\n鸟\n===\n\n# 鸟\n\n[id]: doc.md",
            "没有标题",
        ]
        .into_iter()
        .enumerate()
        {
            d.edit(EditKind::Typing, None, |s| {
                *s = source.to_owned();
                None
            });
            let expected = crate::markdown::heading_anchors(source);
            assert_eq!(d.heading_anchors(), expected);
            assert!(d.derived_state_is_stale());
            if edits % 2 == 1 {
                d.refresh_derived_state();
                assert_eq!(d.heading_anchors(), expected);
            }
        }
        while d.undo().is_some() {
            let expected = crate::markdown::heading_anchors(&d.content);
            assert_eq!(d.heading_anchors(), expected);
        }
    }

    #[test]
    fn heading_updates_survive_intervening_paragraph_edits_and_return_to_no_headings() {
        let mut doc = Document::untitled(1);
        for heading in [
            "# 旧标题\n\n",
            "## [**新** `标题`][x]\n\n",
            "",
            "名字 · 🌅\n===\n\n",
            "> # 嵌套\n\n",
            "",
        ] {
            let previous = doc.analysis.clone();
            doc.edit(EditKind::Replace, None, |text| {
                *text = format!(
                    "---\ntitle: # 隐藏\n---\n\n{heading}正文\n\n[x]: https://example.com\n"
                );
                None
            });
            doc.render_view();
            for ch in ['一', '二', '\u{2003}', '三'] {
                doc.edit(EditKind::Typing, None, |text| {
                    let end = text.find("正文").unwrap() + "正文".len();
                    text.insert(end, ch);
                    None
                });
                doc.render_view();
                assert_eq!(doc.analysis, previous);
            }
            assert!(doc.refresh_derived_state());
            assert_eq!(doc.analysis, crate::markdown::analyze(&doc.content));
            doc.edit(EditKind::Typing, None, |text| {
                let at = text.find("正文").unwrap();
                text.insert(at, '新');
                None
            });
            doc.refresh_derived_state();
            assert_eq!(doc.analysis, crate::markdown::analyze(&doc.content));
        }
    }

    #[test]
    fn live_counts_follow_typing_groups_undo_redo_and_idle_heading_updates() {
        fn check(doc: &Document) {
            let parsed = crate::markdown::analyze(&doc.content);
            assert_eq!(
                doc.display_counts(),
                Some(TextCounts::from(&parsed)),
                "{:?}",
                doc.content
            );
        }
        let mut doc = Document::untitled(1);
        for (i, text) in ["# 一", "二", " \n", "\nA", " B", "\u{3000}三", "🙂", "\n"]
            .iter()
            .enumerate()
        {
            doc.edit(EditKind::Typing, None, |s| {
                s.push_str(text);
                None
            });
            check(&doc);
            doc.render_view();
            check(&doc);
            assert!(doc.derived_state_is_stale());
            if i == 3 {
                doc.refresh_derived_state();
                check(&doc);
            }
        }
        doc.edit(EditKind::Replace, None, |s| {
            *s = s.replace("A B", "AB");
            None
        });
        check(&doc);
        let final_text = doc.content.clone();
        while doc.undo().is_some() {
            check(&doc);
        }
        assert!(doc.content.is_empty());
        while doc.redo().is_some() {
            check(&doc);
        }
        assert_eq!(doc.content, final_text);
        doc.refresh_derived_state();
        assert_eq!(doc.analysis, crate::markdown::analyze(&final_text));
    }

    #[test]
    fn large_edits_and_inconsistent_snapshots_wait_for_a_full_recount() {
        let mut doc = Document::untitled(1);
        doc.edit(EditKind::Replace, None, |s| {
            s.push_str(&"秋月\n".repeat(12_000));
            None
        });
        assert_eq!(doc.display_counts(), None);
        doc.refresh_derived_state();
        assert_eq!(doc.display_counts().unwrap().lines, 12_001);
        doc.edit(EditKind::Typing, None, |s| {
            s.push('字');
            None
        });
        assert_eq!(doc.display_counts().unwrap().characters, 24_001);
        doc.undo().unwrap();
        assert_eq!(doc.display_counts().unwrap().characters, 24_000);
        doc.undo().unwrap();
        assert_eq!(doc.display_counts(), None);
        doc.content = "又一篇\n".to_owned();
        doc.update_after_edit();
        assert_eq!(doc.display_counts().unwrap().characters, 3);
        doc.content = "新草稿".to_owned();
        doc.record_edit("旧".to_owned(), None, None, EditKind::Other);
        assert_eq!(doc.display_counts(), None);
        doc.refresh_derived_state();
        assert_eq!(doc.analysis, crate::markdown::analyze(&doc.content));
    }

    #[test]
    fn document_counts_follow_unicode_whitespace_and_source_line_endings() {
        for source in [
            "",
            " \t\r\n",
            "\n\n",
            "one\ntwo\u{a0}三\u{2003}🦀",
            "段落\r\n\t字\u{301}\u{200B}词\n",
            "a\u{2028}b\u{3000}c\n尾",
        ] {
            let mut document = Document::untitled(1);
            document.content = source.to_owned();
            document.update_after_edit();
            let a = &document.analysis;
            assert_eq!(
                a.characters,
                source.chars().filter(|ch| !ch.is_whitespace()).count()
            );
            assert_eq!(a.words, source.split_whitespace().count());
            assert_eq!(a.lines, source.split('\n').count());
        }
    }

    #[test]
    fn defers_full_markdown_analysis_during_a_typing_burst() {
        let mut document = Document::untitled(1);
        let before = document.content.clone();
        document.content = "# 标题\n\n正文".to_owned();
        document.record_edit(before, None, None, EditKind::Typing);

        assert!(document.derived_state_is_stale());
        assert!(document.analysis.headings.is_empty());
        assert!(!document.refresh_derived_state_if_idle(Duration::from_secs(60)));

        assert!(document.refresh_derived_state_if_idle(Duration::ZERO));
        assert!(!document.derived_state_is_stale());
        assert_eq!(document.analysis.headings[0].text, "标题");
    }

    #[test]
    fn requesting_blocks_keeps_analysis_deferred_during_typing() {
        let mut document = Document::untitled(1);
        document.edit(EditKind::Typing, None, |text| {
            text.push_str("# 标题🙂\n\n正文");
            None
        });

        assert!(document.derived_state_is_stale());
        assert_eq!(document.blocks().len(), 2);
        assert!(document.analysis.headings.is_empty());
        assert!(document.derived_state_is_stale());
        assert!(!document.refresh_derived_state_if_idle(Duration::from_secs(60)));
        assert!(document.refresh_derived_state_if_idle(Duration::ZERO));
        assert_eq!(document.analysis.headings[0].text, "标题🙂");
        assert!(!document.derived_state_is_stale());
    }

    #[test]
    fn render_view_tracks_text_blocks_and_references_across_history() {
        let original = "# Old\n\n[go][target]\n\n[target]: old.md";
        let updated = "# Fresh\n\n[go][target]\n\n[target]: new.md";
        let mut document = Document::untitled(1);
        document.content = original.to_owned();
        document.update_after_edit();
        document.edit(EditKind::Replace, None, |text| {
            *text = updated.to_owned();
            None
        });

        for (step, source, heading, destination) in [
            (0, updated, "# Fresh", "new.md"),
            (1, original, "# Old", "old.md"),
            (2, updated, "# Fresh", "new.md"),
        ] {
            match step {
                1 => {
                    document.undo().unwrap();
                }
                2 => {
                    document.redo().unwrap();
                }
                _ => {}
            }
            let view = document.render_view();
            assert_eq!(view.source, source);
            assert_eq!(&view.source[view.blocks[0].range.clone()], heading);
            assert_eq!(
                crate::markdown::link_destination_with_references(
                    "[go][target]",
                    1,
                    &view.references,
                )
                .as_deref(),
                Some(destination),
            );
            assert_eq!(document.analysis.headings[0].text, "Old");
            assert!(document.derived_state_is_stale());
        }
        assert!(document.refresh_derived_state_if_idle(Duration::ZERO));
        assert_eq!(document.analysis.headings[0].text, "Fresh");
    }

    #[test]
    fn full_refresh_paths_replace_partially_refreshed_rendering_state() {
        let refreshed = "# Fresh\n\n[go][target]\n\n[target]: fresh.md";
        for reload in [true, false] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("partial-state.md");
            fs::write(&path, "# Old").unwrap();
            let mut document = Document::open(&path).unwrap();
            document.edit(EditKind::Typing, None, |text| {
                *text = "# Pending\n\n[go][target]\n\n[target]: pending.md".to_owned();
                None
            });
            let view = document.render_view();
            assert_eq!(&view.source[view.blocks[0].range.clone()], "# Pending");
            assert_eq!(document.analysis.headings[0].text, "Old");
            assert!(document.derived_state_is_stale());

            if reload {
                fs::write(&path, refreshed).unwrap();
                document.reload().unwrap();
            } else {
                document.content = refreshed.to_owned();
                document.update_after_edit();
            }
            assert!(!document.derived_state_is_stale());
            assert_eq!(document.analysis.headings[0].text, "Fresh");
            let view = document.render_view();
            assert_eq!(view.source, refreshed);
            assert_eq!(&view.source[view.blocks[0].range.clone()], "# Fresh");
            assert_eq!(
                crate::markdown::link_destination_with_references(
                    "[go][target]",
                    1,
                    &view.references,
                )
                .as_deref(),
                Some("fresh.md"),
            );
            assert!(!document.refresh_derived_state_if_idle(Duration::ZERO));
        }
    }

    #[test]
    fn keeps_formatting_and_replacement_as_separate_transactions() {
        let mut document = Document::untitled(1);
        let before = document.content.clone();
        document.content.push_str("text");
        document.record_edit(before, Some(0..0), Some(4..4), EditKind::Typing);

        let before = document.content.clone();
        document.content = "**text**".to_owned();
        document.record_edit(before, Some(0..4), Some(2..6), EditKind::Format);

        let before = document.content.clone();
        document.content = "**word**".to_owned();
        document.record_edit(before, Some(2..6), Some(6..6), EditKind::Replace);

        document.undo();
        assert_eq!(document.content, "**text**");
        document.undo();
        assert_eq!(document.content, "text");
        document.undo();
        assert_eq!(document.content, "");
    }

    #[test]
    fn new_edit_after_undo_discards_redo_history() {
        let mut document = Document::untitled(1);
        let before = document.content.clone();
        document.content = "first".to_owned();
        document.record_edit(before, None, None, EditKind::Other);
        document.undo();
        assert!(document.can_redo());

        let before = document.content.clone();
        document.content = "different".to_owned();
        document.record_edit(before, None, None, EditKind::Other);
        assert!(!document.can_redo());
    }

    #[test]
    fn undoing_to_saved_content_clears_dirty_state() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("undo-save.md");
        fs::write(&path, "saved").unwrap();
        let mut document = Document::open(path).unwrap();

        let before = document.content.clone();
        document.content.push('!');
        document.record_edit(before, Some(5..5), Some(6..6), EditKind::Typing);
        assert!(document.dirty);

        document.undo();
        assert!(!document.dirty);
        document.redo();
        assert!(document.dirty);
    }

    #[test]
    fn text_patch_round_trips_unicode_insert_delete_and_replace() {
        for (before, after) in [
            ("你好 world", "你好 brave world"),
            ("emoji 😀 test", "emoji test"),
            ("alpha 中文 omega", "alpha 汉字 omega"),
            ("same suffix suffix", "different suffix"),
        ] {
            let patch = TextPatch::between(before, after);
            let mut text = before.to_owned();
            assert!(patch.apply_forward(&mut text));
            assert_eq!(text, after);
            assert!(patch.apply_reverse(&mut text));
            assert_eq!(text, before);
        }
    }

    #[test]
    fn patch_boundaries_match_whole_scalars_across_shared_byte_runs() {
        for padding in 0..=67 {
            let prefix = format!("开{}", "a".repeat(padding));
            let suffix = format!("{}尾", "b".repeat(67 - padding));
            for (removed, inserted) in [
                ("🙂", "🙃"), // Three matching leading bytes.
                ("中", "乍"),
                ("é", "Ω"), // Same final UTF-8 byte.
                ("\u{800}", "\u{10000}"),
                ("", "🦀"),
                ("汉", ""),
                ("京\u{301}", "🙂\u{341}"),
            ] {
                let before = format!("{prefix}{removed}{suffix}");
                let after = format!("{prefix}{inserted}{suffix}");
                let patch = TextPatch::between(&before, &after);
                assert_eq!(patch.start, prefix.len());
                assert_eq!(patch.removed, removed);
                assert_eq!(patch.inserted, inserted);
                let mut text = before.clone();
                assert!(patch.apply_forward(&mut text));
                assert_eq!(text, after);
                assert!(patch.apply_reverse(&mut text));
                assert_eq!(text, before);
            }
        }
    }

    #[test]
    fn history_stores_only_the_changed_slice() {
        let before = format!("{}old{}", "a".repeat(100_000), "z".repeat(100_000));
        let after = format!("{}new{}", "a".repeat(100_000), "z".repeat(100_000));
        let patch = TextPatch::between(&before, &after);

        assert_eq!(patch.removed, "old");
        assert_eq!(patch.inserted, "new");
        assert_eq!(patch.removed.len() + patch.inserted.len(), 6);
    }

    #[test]
    fn merges_independent_external_edits_and_refreshes_fingerprint() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("merge.md");
        fs::write(&path, "one\nmiddle\ntwo\n").unwrap();
        let mut document = Document::open(&path).unwrap();
        let before = document.content.clone();
        document.content = "ONE\nmiddle\ntwo\n".to_owned();
        document.record_edit(before, None, None, EditKind::Other);
        fs::write(&path, "one\nmiddle\nTWO\n").unwrap();

        assert_eq!(document.merge_external().unwrap(), 0);
        assert_eq!(document.content, "ONE\nmiddle\nTWO\n");
        assert!(!document.has_external_changes().unwrap());
        assert!(document.dirty);
    }

    #[test]
    fn keeps_both_sides_when_external_merge_conflicts() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("conflict-merge.md");
        fs::write(&path, "base\n").unwrap();
        let mut document = Document::open(&path).unwrap();
        let before = document.content.clone();
        document.content = "local\n".to_owned();
        document.record_edit(before, None, None, EditKind::Other);
        fs::write(&path, "external\n").unwrap();

        assert_eq!(document.merge_external().unwrap(), 1);
        assert!(document.content.contains("<<<<<<<"));
        assert!(document.content.contains("local"));
        assert!(document.content.contains("external"));
    }

    #[test]
    fn relinks_a_moved_document_without_losing_local_edits() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("original.md");
        let moved = directory.path().join("moved.md");
        fs::write(&original, "local target\nmiddle\nexternal target\n").unwrap();
        let mut document = Document::open(&original).unwrap();
        document.content = "local edit\nmiddle\nexternal target\n".to_owned();
        document.update_after_edit();

        fs::rename(&original, &moved).unwrap();
        fs::write(&moved, "local target\nmiddle\nexternal edit\n").unwrap();
        let canonical_moved = canonical_document_path(&moved).unwrap();
        let conflicts = document.relink_external(moved.clone()).unwrap();

        assert_eq!(conflicts, 0);
        assert_eq!(document.path.as_deref(), Some(canonical_moved.as_path()));
        assert_eq!(document.content, "local edit\nmiddle\nexternal edit\n");
        assert!(document.dirty);
        assert!(!document.has_external_changes().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn relinking_through_a_symlink_locks_and_saves_the_real_target() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("original.md");
        let target = directory.path().join("target.md");
        let link = directory.path().join("target-link.md");
        fs::write(&original, "base").unwrap();
        fs::write(&target, "base").unwrap();
        symlink(&target, &link).unwrap();
        let mut document = Document::open(&original).unwrap();

        document.relink_external(link.clone()).unwrap();
        let canonical_target = canonical_document_path(&target).unwrap();
        assert_eq!(document.path.as_deref(), Some(canonical_target.as_path()));
        assert!(
            Document::open(&target)
                .unwrap_err()
                .contains("另一个 RUPORA")
        );

        document.content = "updated".to_owned();
        document.update_after_edit();
        document.save(true).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "updated");
        assert!(fs::symlink_metadata(link).unwrap().file_type().is_symlink());
    }

    #[test]
    fn rejects_documents_above_the_resource_limit_before_reading() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("too-large.md");
        let file = fs::File::create(&path).unwrap();
        file.set_len(MAX_DOCUMENT_BYTES + 1).unwrap();
        assert!(Document::open(path).unwrap_err().contains("安全上限"));
    }

    #[test]
    fn rejects_non_regular_documents_and_external_replacements() {
        let directory = tempfile::tempdir().unwrap();
        assert!(Document::open(directory.path()).is_err());

        let path = directory.path().join("replaced.md");
        fs::write(&path, "content").unwrap();
        let document = Document::open(&path).unwrap();
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(document.has_external_changes().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_character_devices_without_reading_them() {
        assert!(
            Document::open("/dev/null")
                .unwrap_err()
                .contains("普通文件")
        );
    }

    #[test]
    fn prevents_two_editor_instances_from_locking_the_same_document() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("locked.md");
        fs::write(&path, "content").unwrap();
        let first = Document::open(&path).unwrap();
        assert!(Document::open(&path).unwrap_err().contains("另一个 RUPORA"));
        drop(first);
        assert!(Document::open(path).is_ok());
    }
}
