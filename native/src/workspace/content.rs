//! Literal text search over versioned tabs and the last successful workspace
//! scan. The worker never creates a document lock, parser, or on-disk index.
use super::{FileIndex, FileQuery};

#[cfg(test)]
#[path = "content_tests.rs"]
mod tests;
use crate::{
    document::{self, Document, DocumentSnapshot, FileFingerprint, SnapshotToken},
    editing,
};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};
use unicode_segmentation::UnicodeSegmentation as _;

pub(crate) const LIMIT: usize = 500;
pub(crate) const MAX_QUERY: usize = 256;
const OPEN_BYTES: usize = 64 * 1024 * 1024;
const DISK_BYTES: u64 = 256 * 1024 * 1024;
const STEP: usize = 256 * 1024;

#[derive(Debug)]
pub(crate) enum Target {
    Tab(SnapshotToken),
    File(PathBuf, FileFingerprint),
}

#[derive(Debug)]
pub(crate) struct Source {
    pub target: Target,
    pub title: String,
    pub folder: String,
    pub dirty: bool,
}

impl Source {
    pub fn matches(&self, doc: &Document) -> bool {
        match &self.target {
            Target::Tab(token) => *token == doc.snapshot_token(),
            Target::File(path, fingerprint) => {
                doc.path.as_ref() == Some(path) && doc.matches_file(fingerprint)
            }
        }
    }
}

#[derive(Debug)]
pub(crate) struct Hit {
    pub source: Arc<Source>,
    pub selection: Range<usize>,
    pub line: usize,
    pub column: usize,
    pub before: String,
    pub matched: String,
    pub after: String,
}

#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Progress {
    pub scanned: usize,
    pub skipped: usize,
    pub matched_files: usize,
    pub limited: bool,
    pub done: bool,
}

#[derive(Default)]
pub(crate) struct Batch {
    pub hits: Vec<Hit>,
    pub progress: Progress,
}

#[derive(Default)]
pub(crate) struct SearchOptions {
    pub match_case: bool,
    pub open_only: bool,
    pub file_filter: String,
}

pub(crate) struct Request {
    query: String,
    match_case: bool,
    open_only: bool,
    filter: Option<FileQuery>,
    files: Arc<FileIndex>,
    tabs: Vec<(Arc<DocumentSnapshot>, String, bool)>,
    known: HashSet<PathBuf>,
    skipped: usize,
}

/// Reuse unchanged open documents only while the search window is open.
/// Disk results always come from a fresh read.
#[derive(Default)]
pub(crate) struct TabSnapshots {
    entries: HashMap<SnapshotToken, Arc<DocumentSnapshot>>,
}

impl TabSnapshots {
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Reserve space for the active tab first. A tab too large for this
    /// snapshot must still mask its older saved version in the directory.
    pub fn capture(
        &mut self,
        query: &str,
        options: &SearchOptions,
        files: &Arc<FileIndex>,
        documents: &[Document],
        active: Option<u64>,
    ) -> Result<Request, String> {
        let mut previous = std::mem::take(&mut self.entries);
        // Validate before copying potentially large open documents.
        let invalid = |s: &str| s.chars().count() > MAX_QUERY || s.contains(['\r', '\n']);
        if query.is_empty() || invalid(query) {
            return Err(format!("请输入不超过 {MAX_QUERY} 个字符的单行内容"));
        }
        if invalid(&options.file_filter) {
            return Err(format!("文件筛选请使用不超过 {MAX_QUERY} 个字符的单行文字"));
        }
        let mut request = Request {
            query: query.to_owned(),
            match_case: options.match_case,
            open_only: options.open_only,
            filter: (!options.file_filter.trim().is_empty())
                .then(|| FileQuery::new(&options.file_filter)),
            files: files.clone(),
            tabs: Vec::new(),
            known: HashSet::new(),
            skipped: 0,
        };
        let mut selected = Vec::new();
        let mut budget = OPEN_BYTES;
        let current = |doc: &&Document| Some(doc.id()) == active;
        for doc in documents
            .iter()
            .filter(current)
            .chain(documents.iter().filter(|d| !current(d)))
        {
            let title = doc.title();
            if let Some(path) = doc.path.as_deref() {
                let path = files.workspace_path(path);
                if request
                    .filter
                    .as_ref()
                    .is_some_and(|q| !files.matches_path(&path, q))
                {
                    continue;
                }
                request.known.insert(path.into_owned());
            } else if request
                .filter
                .as_ref()
                .is_some_and(|q| q.rank(&title).is_none())
            {
                continue;
            }
            if let Some(remaining) = budget.checked_sub(doc.content.len()) {
                selected.push((doc, title, previous.remove(&doc.snapshot_token())));
                budget = remaining;
            } else {
                request.skipped += 1;
            }
        }
        // Release excluded, stale and over-budget snapshots before copying
        // new ones. The reader and this window share the same text allocation.
        drop(previous);
        for (doc, title, retained) in selected {
            let snapshot = retained.unwrap_or_else(|| Arc::new(doc.snapshot()));
            self.entries.insert(snapshot.token(), snapshot.clone());
            request.tabs.push((snapshot, title, doc.dirty));
        }
        Ok(request)
    }
}

impl Request {
    fn run(self, cancel: &AtomicBool, send: impl Fn(Batch) -> bool) {
        let mut scan = Scan {
            query: &self.query,
            match_case: self.match_case,
            cancel,
            send,
            last_update: Instant::now(),
            batch: Batch::default(),
            total: 0,
        };
        scan.batch.progress.skipped = self.skipped;
        for (tab, title, dirty) in self.tabs {
            if scan.stopped() {
                break;
            }
            let folder = tab
                .path()
                .map(|path| self.files.folder(&self.files.workspace_path(path)))
                .unwrap_or_default();
            scan.search(
                tab.text(),
                Source {
                    target: Target::Tab(tab.token()),
                    title,
                    folder,
                    dirty,
                },
            );
        }
        let mut remaining = DISK_BYTES;
        for path in self.files.paths() {
            if self.open_only || scan.stopped() {
                break;
            }
            // Excluded files consume neither I/O budget nor a skipped-file warning.
            if self.known.contains(path)
                || self
                    .filter
                    .as_ref()
                    .is_some_and(|q| !self.files.matches_path(path, q))
            {
                continue;
            }
            let Some(real) = self.files.resolve(path) else {
                scan.skip();
                continue;
            };
            let Ok(file) = document::read_text(&real, &mut remaining) else {
                scan.skip();
                continue;
            };
            if scan.stopped() {
                break;
            }
            if self.files.resolve(path).as_ref() != Some(&real) {
                scan.skip();
                continue;
            }
            scan.search(
                &file.content,
                Source {
                    target: Target::File(real, file.fingerprint),
                    title: path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    folder: self.files.folder(path),
                    dirty: false,
                },
            );
        }
        if !cancel.load(Ordering::Relaxed) {
            scan.batch.progress.done = true;
            (scan.send)(scan.batch);
        }
    }
}

struct Scan<'a, F> {
    query: &'a str,
    match_case: bool,
    cancel: &'a AtomicBool,
    send: F,
    last_update: Instant,
    batch: Batch,
    total: usize,
}

impl<F: Fn(Batch) -> bool> Scan<'_, F> {
    fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Relaxed) || self.batch.progress.limited
    }

    fn flush(&mut self) {
        let progress = self.batch.progress;
        if !(self.send)(std::mem::take(&mut self.batch)) {
            self.cancel.store(true, Ordering::Relaxed);
        }
        self.batch.progress = progress;
        self.last_update = Instant::now();
    }

    fn skip(&mut self) {
        self.batch.progress.skipped += 1;
        if self.last_update.elapsed() >= Duration::from_millis(60) {
            self.flush();
        }
    }

    fn search(&mut self, text: &str, source: Source) {
        self.batch.progress.scanned += 1;
        let source = Arc::new(source);
        let mut position = Position::default();
        let mut start = 0;
        let mut first = true;
        let width = self.query.chars().count();
        while start < text.len() && !self.stopped() {
            // Each window owns complete matches. Retry only the unfinished
            // suffix, never a start inside the previous non-overlapping hit.
            let end = text.floor_char_boundary(start + STEP);
            let mut next = start;
            for found in editing::byte_matches(&text[start..end], self.query, self.match_case) {
                if self.total == LIMIT {
                    self.batch.progress.limited = true;
                    return;
                }
                next = start + found.end;
                let bytes = start + found.start..next;
                if first {
                    first = false;
                    self.batch.progress.matched_files += 1;
                }
                self.total += 1;
                let hit = position.hit(text, bytes, width, source.clone());
                self.batch.hits.push(hit);
                if self.total == 1 {
                    self.flush();
                }
            }
            if self.last_update.elapsed() >= Duration::from_millis(60) {
                self.flush();
            }
            if end == text.len() {
                break;
            }
            start = next.max(text.ceil_char_boundary(end + 1 - self.query.len()));
        }
    }
}

// Count each prefix once, even on a megabyte-long line with hundreds of hits.
#[derive(Default)]
struct Position {
    bytes: usize,
    chars: usize,
    lines: usize,
    column: usize,
}

impl Position {
    fn hit(&mut self, text: &str, bytes: Range<usize>, width: usize, source: Arc<Source>) -> Hit {
        let prefix = &text[self.bytes..bytes.start];
        let chars = prefix.chars().count();
        self.chars += chars;
        self.bytes = bytes.start;
        self.column = match prefix.rsplit_once('\n') {
            Some((rest, tail)) => {
                self.lines += 1 + rest.bytes().filter(|&b| b == b'\n').count();
                tail.chars().count()
            }
            None => self.column + chars,
        };
        // Slice a small, UTF-8-safe neighborhood before walking graphemes.
        // Never search the entire remainder of a generated single-line file.
        let left = text.ceil_char_boundary(bytes.start.saturating_sub(192));
        let right = text.floor_char_boundary(bytes.end + 320);
        let head = text[left..bytes.start].rsplit('\n').next().unwrap();
        let tail = text[bytes.end..right].split('\n').next().unwrap();
        let start = head
            .grapheme_indices(true)
            .rev()
            .nth(11)
            .map_or(0, |(i, _)| i);
        let end = tail
            .grapheme_indices(true)
            .nth(48)
            .map_or(tail.len(), |(i, _)| i);
        let mut before = head[start..].replace('\t', "  ");
        let mut after = tail[..end].replace('\t', "  ");
        if bytes.start - head.len() + start > 0
            && !text[..bytes.start - head.len() + start].ends_with('\n')
        {
            before.insert(0, '…');
        }
        if bytes.end + end < text.len() && !text[bytes.end + end..].starts_with('\n') {
            after.push('…');
        }
        Hit {
            source,
            selection: self.chars..self.chars + width,
            line: self.lines + 1,
            column: self.column + 1,
            before,
            matched: text[bytes].replace('\t', "  "),
            after,
        }
    }
}

/// One outstanding reader per app. Changing the query signals cancellation
/// immediately, then drains any late batches before starting another reader.
#[derive(Default)]
pub(crate) struct Worker {
    pending: Option<(Arc<AtomicBool>, Receiver<Batch>)>,
}

impl Worker {
    pub fn start(
        &mut self,
        request: Request,
        wake: impl Fn() + Send + 'static,
    ) -> Result<(), String> {
        if self.pending.is_some() {
            return Err("上次搜索仍在结束中".into());
        }
        let (send, receive) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = cancel.clone();
        thread::Builder::new()
            .name("rupora-search".into())
            .spawn(move || {
                request.run(&signal, |batch| {
                    let sent = send.send(batch).is_ok();
                    if sent {
                        wake();
                    }
                    sent
                });
                drop(send);
                wake();
            })
            .map_err(|e| format!("无法启动工作区搜索：{e}"))?;
        self.pending = Some((cancel, receive));
        Ok(())
    }

    pub fn running(&self) -> bool {
        self.pending.is_some()
    }

    pub fn cancel(&self) {
        if let Some((signal, _)) = &self.pending {
            signal.store(true, Ordering::Relaxed);
        }
    }

    pub fn poll(&mut self) -> Result<Option<Batch>, String> {
        let Some((signal, rx)) = &self.pending else {
            return Ok(None);
        };
        let cancelled = signal.load(Ordering::Relaxed);
        loop {
            match rx.try_recv() {
                Ok(batch) if !cancelled => {
                    if batch.progress.done {
                        self.pending = None;
                    }
                    return Ok(Some(batch));
                }
                Ok(_) => {}
                Err(TryRecvError::Empty) => return Ok(None),
                Err(TryRecvError::Disconnected) => {
                    self.pending = None;
                    return if cancelled {
                        Ok(None)
                    } else {
                        Err("工作区搜索意外中断，请重试".into())
                    };
                }
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel();
    }
}
