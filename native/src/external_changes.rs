//! Coordinates external-file changes by document identity, independently of dialogs and views.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::{Duration, Instant},
};

use crate::{
    document::{
        EditSelection,
        review::Prepared,
        watch::{Change, FileCheck, Observed, ReloadEdit, Review},
    },
    session::DocumentSession,
};

mod reader;

const SCAN_INTERVAL: Duration = Duration::from_secs(2);
const MAX_RESULTS_PER_FRAME: usize = 4;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ExternalEvent {
    Reloaded {
        document_id: u64,
        path: PathBuf,
        edit: Option<ReloadEdit>,
    },
    Conflict {
        document_id: u64,
        path: PathBuf,
    },
    Error {
        document_id: u64,
        error: String,
    },
    Unavailable(String),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ExternalResolutionResult {
    pub document_id: u64,
    pub previous_path: Option<PathBuf>,
    pub path: PathBuf,
    pub selection: EditSelection,
}

pub(crate) struct ExternalChanges {
    conflicts: HashMap<u64, Change>,
    reported_errors: HashMap<u64, String>,
    // A failed save supersedes both queued results and partial disk reads.
    restart: HashSet<u64>,
    last_scan: Instant,
    reader: Option<reader::Reader>,
}

impl ExternalChanges {
    pub fn new(now: Instant) -> Self {
        Self {
            conflicts: HashMap::new(),
            reported_errors: HashMap::new(),
            restart: HashSet::new(),
            last_scan: now,
            reader: None,
        }
    }

    pub fn has_conflict(&self, document_id: u64) -> bool {
        self.conflicts.contains_key(&document_id)
    }

    #[cfg(test)]
    pub fn mark_conflict(&mut self, document_id: u64) {
        self.conflicts
            .entry(document_id)
            .or_insert(Change::Modified);
    }

    /// Return the next *other* tab with an unresolved file change in shelf order.
    /// The active tab already has the full set of review actions.
    pub fn next_conflict(&self, session: &DocumentSession) -> Option<(usize, usize)> {
        if self.conflicts.is_empty() {
            return None;
        }
        let current = session.active_index()?;
        let next = (current + 1..session.documents().len())
            .chain(0..current)
            .find(|&i| self.has_conflict(session[i].id()))?;
        Some((next, self.conflicts.len()))
    }

    pub fn missing(&self, document_id: u64) -> bool {
        self.conflicts.get(&document_id) == Some(&Change::Missing)
    }

    pub fn mark_save_conflict(&mut self, document_id: u64, exists: bool) {
        self.restart.insert(document_id);
        self.conflicts.insert(
            document_id,
            if exists {
                Change::Modified
            } else {
                Change::Missing
            },
        );
    }

    /// Call after a document is closed or saved, including a successful Save As.
    pub fn forget(&mut self, document_id: u64) {
        self.restart.remove(&document_id);
        self.conflicts.remove(&document_id);
        self.reported_errors.remove(&document_id);
    }

    pub fn pending(&self) -> bool {
        self.reader.as_ref().is_some_and(|reader| reader.busy)
    }

    #[cfg(test)]
    pub fn poll(
        &mut self,
        session: &mut DocumentSession,
        now: Instant,
        wake: impl Fn() + Send + 'static,
    ) -> Vec<ExternalEvent> {
        self.poll_excluding_saves(session, now, |_| false, wake)
    }

    /// Never install a read under a pending write. Other documents continue
    /// to reconcile even while a slow save is waiting on another filesystem.
    pub fn poll_excluding_saves(
        &mut self,
        session: &mut DocumentSession,
        now: Instant,
        saving: impl Fn(u64) -> bool,
        wake: impl Fn() + Send + 'static,
    ) -> Vec<ExternalEvent> {
        if !self.conflicts.is_empty() || !self.reported_errors.is_empty() {
            let tracked = session
                .documents()
                .iter()
                .filter(|document| document.path.is_some())
                .map(|document| document.id())
                .collect::<HashSet<_>>();
            self.conflicts.retain(|id, _| tracked.contains(id));
            self.reported_errors.retain(|id, _| tracked.contains(id));
            self.restart.retain(|id| tracked.contains(id));
        }
        let mut events = Vec::new();
        if let Some(mut reader) = self.reader.take_if(|reader| reader.busy) {
            for _ in 0..MAX_RESULTS_PER_FRAME {
                match reader.poll() {
                    Ok(Some(review))
                        if saving(review.check.id())
                            || self.restart.contains(&review.check.id()) =>
                    {
                        continue;
                    }
                    Ok(Some(review)) => self.apply(session, review, &mut events),
                    Ok(None) => break,
                    Err(error) => {
                        self.last_scan = now;
                        events.push(ExternalEvent::Unavailable(error));
                        return events;
                    }
                }
            }
            self.reader = Some(reader);
        } else if now.saturating_duration_since(self.last_scan) >= SCAN_INTERVAL {
            self.last_scan = now;
            if let Err(error) = self.submit(session, saving, wake) {
                events.push(ExternalEvent::Unavailable(error));
            }
        }
        events
    }

    fn submit(
        &mut self,
        session: &DocumentSession,
        saving: impl Fn(u64) -> bool,
        wake: impl Fn() + Send + 'static,
    ) -> Result<(), String> {
        let batch: Vec<_> = session
            .documents()
            .iter()
            .filter(|doc| !saving(doc.id()))
            .filter_map(FileCheck::capture)
            .map(|check| {
                let id = check.id();
                // Previously reported errors and conflicts also need a
                // notification when the file returns to its saved state.
                let tracked = self.has_conflict(id) || self.reported_errors.contains_key(&id);
                reader::Scan {
                    check,
                    tracked,
                    restart: self.restart.remove(&id),
                }
            })
            .collect();
        if batch.is_empty() {
            return Ok(());
        }
        let mut reader = match self.reader.take() {
            Some(reader) => reader,
            None => reader::Reader::start(wake)?,
        };
        reader.submit(batch)?;
        self.reader = Some(reader);
        Ok(())
    }

    fn apply(
        &mut self,
        session: &mut DocumentSession,
        review: Review,
        events: &mut Vec<ExternalEvent>,
    ) {
        let document_id = review.check.id();
        let Some(document) = session.get_mut(document_id) else {
            self.forget(document_id);
            return;
        };
        let Some(observed) = review.reconcile(document) else {
            return;
        };
        let Some(path) = document.path.clone() else {
            return;
        };
        match observed {
            Observed::Unchanged => self.forget(document_id),
            Observed::Touched(modified) => {
                document.refresh_file_time(modified);
                self.forget(document_id);
            }
            Observed::Conflict(change) => {
                if change == Change::Missing && !document.dirty {
                    self.record_error(
                        document_id,
                        format!("磁盘文件已被移动或删除：{}", path.display()),
                        events,
                    );
                } else {
                    self.reported_errors.remove(&document_id);
                }
                self.record_conflict(document_id, path, change, events);
            }
            Observed::Reload(Ok((replacement, edit))) => {
                document.install_reload(*replacement);
                self.forget(document_id);
                events.push(ExternalEvent::Reloaded {
                    document_id,
                    path,
                    edit,
                });
            }
            Observed::Reload(Err(error)) => {
                self.record_conflict(document_id, path, Change::Modified, events);
                self.record_error(document_id, error, events);
            }
            Observed::Error(error) => self.record_error(document_id, error, events),
        }
    }

    #[cfg(test)]
    pub fn scan(&mut self, session: &mut DocumentSession, now: Instant) -> Vec<ExternalEvent> {
        let mut events = self.poll(session, now, || {});
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.pending() {
            assert!(Instant::now() < deadline, "file scan timed out");
            std::thread::sleep(Duration::from_millis(1));
            events.extend(self.poll(session, now, || {}));
        }
        events
    }

    /// Install a checked worker reply in its original tab without disk IO.
    pub fn resolve(
        &mut self,
        session: &mut DocumentSession,
        prepared: Prepared,
        selection: impl Into<EditSelection>,
    ) -> Result<ExternalResolutionResult, String> {
        let document_id = prepared.document_id();
        let Some(document) = session.get_mut(document_id) else {
            self.forget(document_id);
            return Err("目标文档已关闭".to_owned());
        };
        let previous_path = document.path.clone();
        let selection = prepared.install(document, selection)?;
        let path = document.path.clone().expect("a reviewed file has a path");
        self.forget(document_id);
        Ok(ExternalResolutionResult {
            document_id,
            previous_path,
            path,
            selection,
        })
    }

    fn record_conflict(
        &mut self,
        document_id: u64,
        path: PathBuf,
        change: Change,
        events: &mut Vec<ExternalEvent>,
    ) {
        if self.conflicts.insert(document_id, change).is_none() {
            events.push(ExternalEvent::Conflict { document_id, path });
        }
    }

    fn record_error(&mut self, document_id: u64, error: String, events: &mut Vec<ExternalEvent>) {
        if self.reported_errors.get(&document_id) != Some(&error) {
            self.reported_errors.insert(document_id, error.clone());
            events.push(ExternalEvent::Error { document_id, error });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use crate::document::{
        Document, EditKind,
        review::{Operation, Target},
    };

    use super::*;

    fn prepare(session: &DocumentSession, id: u64, op: Operation) -> Result<Prepared, String> {
        let doc = session.get(id).unwrap();
        Target::capture(doc)?
            .request(doc, &op)?
            .read()?
            .prepare(&[])
    }

    fn open(session: &mut DocumentSession, path: &Path, content: &str) -> u64 {
        fs::write(path, content).unwrap();
        session.insert(Document::open(path).unwrap())
    }

    fn edit(session: &mut DocumentSession, id: u64, content: &str) {
        let document = session.get_mut(id).unwrap();
        let before = std::mem::replace(&mut document.content, content.to_owned());
        assert!(document.record_edit(before, None, None, EditKind::Other));
    }

    fn error_ids(events: &[ExternalEvent]) -> Vec<u64> {
        let mut ids = events
            .iter()
            .filter_map(|event| match event {
                ExternalEvent::Error { document_id, .. } => Some(*document_id),
                _ => None,
            })
            .collect::<Vec<_>>();
        ids.sort_unstable();
        ids
    }

    fn inspect(session: &DocumentSession, id: u64) -> Review {
        FileCheck::capture(session.get(id).unwrap())
            .unwrap()
            .inspect()
    }

    mod content;

    #[test]
    fn in_flight_reload_becomes_a_conflict_if_the_user_edited_the_tab() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("race.md");
        let mut session = DocumentSession::default();
        let id = open(&mut session, &path, "saved");
        fs::write(&path, "external update").unwrap();
        let pending = inspect(&session, id);
        edit(&mut session, id, "new local draft");
        let mut changes = ExternalChanges::new(Instant::now());
        let mut events = Vec::new();
        changes.apply(&mut session, pending, &mut events);
        assert!(
            matches!(events.as_slice(), [ExternalEvent::Conflict { document_id, .. }] if *document_id == id)
        );
        assert!(changes.has_conflict(id));
        let document = session.get_mut(id).unwrap();
        assert_eq!(document.content, "new local draft");
        assert!(document.dirty);
        assert!(document.save(false).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "external update");
        document.undo().unwrap();
        assert_eq!(document.content, "saved");
    }

    #[test]
    fn a_completed_save_invalidates_an_older_read_even_without_a_text_revision_change() {
        let directory = tempfile::tempdir().unwrap();
        let mut session = DocumentSession::default();
        let path = directory.path().join("saved.md");
        let id = open(&mut session, &path, "preserve");
        let token = session.get(id).unwrap().snapshot_token();
        fs::write(&path, "external text").unwrap();
        let stale = inspect(&session, id);
        session.get_mut(id).unwrap().save(true).unwrap();
        assert_eq!(session.get(id).unwrap().snapshot_token(), token);
        let mut changes = ExternalChanges::new(Instant::now());
        let mut events = Vec::new();
        changes.apply(&mut session, stale, &mut events);
        assert!(events.is_empty());
        assert!(!changes.has_conflict(id));
        assert_eq!(session.get(id).unwrap().content, "preserve");
        assert_eq!(fs::read_to_string(&path).unwrap(), "preserve");
    }

    #[test]
    fn old_paths_cannot_target_a_saved_as_or_reopened_document() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("original.md");
        let target = directory.path().join("new.md");
        let mut session = DocumentSession::default();
        let id = open(&mut session, &path, "original");
        fs::write(&path, "old external update").unwrap();
        let stale = inspect(&session, id);
        session
            .get_mut(id)
            .unwrap()
            .save_as(target.clone(), false)
            .unwrap();
        let mut changes = ExternalChanges::new(Instant::now());
        let mut events = Vec::new();
        changes.apply(&mut session, stale, &mut events);
        assert!(events.is_empty());
        assert_eq!(session.get(id).unwrap().content, "original");
        assert!(Document::open(&target).is_err());
        fs::remove_file(&target).unwrap();
        let stale = inspect(&session, id);
        drop(session.remove(id).unwrap());
        let fresh = open(&mut session, &target, "新稿");
        changes.apply(&mut session, stale, &mut events);
        assert!(events.is_empty());
        assert_ne!(fresh, id);
        assert!(!changes.has_conflict(id));
        assert!(!changes.has_conflict(fresh));
        assert_eq!(session.get(fresh).unwrap().content, "新稿");
    }

    #[test]
    fn an_old_failure_cannot_revive_a_resolved_conflict() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("original.md");
        let mut session = DocumentSession::default();
        let id = open(&mut session, &path, "before");
        fs::remove_file(&path).unwrap();
        let stale = inspect(&session, id);
        let mut changes = ExternalChanges::new(Instant::now());
        let mut events = Vec::new();
        let missing = inspect(&session, id);
        changes.apply(&mut session, missing, &mut events);
        assert!(changes.missing(id));
        fs::write(&path, "restored").unwrap();
        let prepared = prepare(&session, id, Operation::Reload).unwrap();
        changes.resolve(&mut session, prepared, None).unwrap();
        events.clear();
        changes.apply(&mut session, stale, &mut events);
        assert!(events.is_empty());
        assert!(!changes.has_conflict(id));
        assert_eq!(session.get(id).unwrap().content, "restored");
        assert!(Document::open(&path).is_err());
    }

    #[test]
    fn missing_dirty_file_can_reappear_without_a_second_conflict_or_polling_from_the_banner() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("removed.md");
        let mut session = DocumentSession::default();
        let id = open(&mut session, &path, "before");
        edit(&mut session, id, "local");
        let now = Instant::now();
        let mut changes = ExternalChanges::new(now);
        fs::remove_file(&path).unwrap();
        assert_eq!(changes.scan(&mut session, now + SCAN_INTERVAL).len(), 1);
        assert!(changes.missing(id));
        fs::write(&path, "different disk text").unwrap();
        assert!(
            changes
                .scan(&mut session, now + SCAN_INTERVAL * 2)
                .is_empty()
        );
        assert!(changes.has_conflict(id));
        assert!(!changes.missing(id));
        assert_eq!(session.get(id).unwrap().content, "local");
    }

    #[test]
    fn a_batch_returns_before_applying_results_and_keeps_identity_and_locks() {
        let directory = tempfile::tempdir().unwrap();
        let mut session = DocumentSession::default();
        let now = Instant::now();
        let mut changes = ExternalChanges::new(now);
        let files = (0..10)
            .map(|n| {
                let path = directory.path().join(format!("doc-{n}.md"));
                let id = open(&mut session, &path, "old");
                let token = session.get(id).unwrap().snapshot_token();
                fs::write(&path, format!("revised {n}")).unwrap();
                (id, token, path)
            })
            .collect::<Vec<_>>();
        let (tx, rx) = std::sync::mpsc::channel();
        let due = now + SCAN_INTERVAL;
        assert!(
            changes
                .poll(&mut session, due, move || {
                    let _ = tx.send(());
                })
                .is_empty()
        );
        assert!(changes.pending());
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(session.documents().iter().all(|d| d.content == "old"));
        let first = changes.poll(&mut session, due, || {});
        assert!(!first.is_empty() && first.len() <= MAX_RESULTS_PER_FRAME);
        let tail = changes.scan(&mut session, due);
        assert_eq!(first.len() + tail.len(), files.len());
        assert!(!changes.pending());
        for (n, (id, token, path)) in files.into_iter().enumerate() {
            let doc = session.get(id).unwrap();
            assert_ne!(doc.snapshot_token(), token);
            assert_eq!(doc.content, format!("revised {n}"));
            assert!(!doc.dirty);
            assert!(Document::open(&path).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_redirected_path_cannot_silently_transfer_its_document_lock() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("original.md");
        let other = directory.path().join("other.md");
        let mut session = DocumentSession::default();
        let id = open(&mut session, &path, "original");
        // A redirect is a conflict even with matching length and bytes.
        fs::write(&other, "original").unwrap();
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&other, &path).unwrap();
        let now = Instant::now();
        let mut changes = ExternalChanges::new(now);
        assert_eq!(
            error_ids(&changes.scan(&mut session, now + SCAN_INTERVAL)),
            vec![id]
        );
        assert!(changes.has_conflict(id));
        assert_eq!(session.get(id).unwrap().content, "original");
        assert!(Document::open(&other).is_ok());
    }

    #[test]
    fn failures_are_deduplicated_per_document_regardless_of_healthy_tab_order() {
        for healthy_first in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let mut session = DocumentSession::default();
            if healthy_first {
                open(
                    &mut session,
                    &directory.path().join("healthy.md"),
                    "healthy",
                );
            }
            let first_path = directory.path().join("first.md");
            let first = open(&mut session, &first_path, "first");
            let second_path = directory.path().join("second.md");
            let second = open(&mut session, &second_path, "second");
            if !healthy_first {
                open(
                    &mut session,
                    &directory.path().join("healthy.md"),
                    "healthy",
                );
            }
            fs::remove_file(&first_path).unwrap();
            fs::remove_file(&second_path).unwrap();
            let now = Instant::now();
            let mut changes = ExternalChanges::new(now);
            let mut expected = vec![first, second];
            expected.sort_unstable();
            assert_eq!(
                error_ids(&changes.scan(&mut session, now + SCAN_INTERVAL)),
                expected
            );
            assert!(changes.has_conflict(first));
            assert!(changes.has_conflict(second));
            assert!(
                changes
                    .scan(&mut session, now + SCAN_INTERVAL * 2)
                    .is_empty()
            );

            fs::write(&first_path, "first is available again").unwrap();
            let recovered = changes.scan(&mut session, now + SCAN_INTERVAL * 3);
            assert!(
                matches!(recovered.as_slice(), [ExternalEvent::Reloaded { document_id, .. }] if *document_id == first)
            );
            assert!(!changes.has_conflict(first));
            assert!(changes.has_conflict(second));
            fs::remove_file(first_path).unwrap();
            assert_eq!(
                error_ids(&changes.scan(&mut session, now + SCAN_INTERVAL * 4)),
                vec![first],
                "recovery permits a fresh report without repeating another document's failure"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn metadata_errors_do_not_reset_each_other_when_a_healthy_file_is_scanned() {
        use std::os::unix::fs::symlink;

        for healthy_first in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let mut session = DocumentSession::default();
            if healthy_first {
                open(
                    &mut session,
                    &directory.path().join("healthy.md"),
                    "healthy",
                );
            }
            let path = directory.path().join("loop.md");
            let id = open(&mut session, &path, "original");
            if !healthy_first {
                open(
                    &mut session,
                    &directory.path().join("healthy.md"),
                    "healthy",
                );
            }
            fs::remove_file(&path).unwrap();
            symlink(&path, &path).unwrap();
            assert!(session.get(id).unwrap().external_change_hint().is_err());
            let now = Instant::now();
            let mut changes = ExternalChanges::new(now);
            assert_eq!(
                error_ids(&changes.scan(&mut session, now + SCAN_INTERVAL)),
                vec![id]
            );
            assert!(
                changes
                    .scan(&mut session, now + SCAN_INTERVAL * 2)
                    .is_empty()
            );
            assert_eq!(session.get(id).unwrap().content, "original");
        }
    }

    #[test]
    fn scans_wait_until_due_and_reload_clean_documents_without_changing_active_identity() {
        let directory = tempfile::tempdir().unwrap();
        let mut session = DocumentSession::default();
        let path = directory.path().join("background.md");
        let id = open(&mut session, &path, "before");
        let document_path = session.get(id).unwrap().path.clone().unwrap();
        let active = open(&mut session, &directory.path().join("active.md"), "active");
        let now = Instant::now();
        let mut changes = ExternalChanges::new(now);
        fs::write(&path, "after 中文🙂").unwrap();
        assert!(
            changes
                .scan(&mut session, now + SCAN_INTERVAL - Duration::from_millis(1))
                .is_empty()
        );
        assert_eq!(session.get(id).unwrap().content, "before");
        assert_eq!(
            changes.scan(&mut session, now + SCAN_INTERVAL),
            vec![ExternalEvent::Reloaded {
                document_id: id,
                path: document_path,
                edit: ReloadEdit::between("before", "after 中文🙂"),
            }]
        );
        assert_eq!(session.get(id).unwrap().content, "after 中文🙂");
        assert_eq!(session.active_id(), Some(active));
        assert!(changes.scan(&mut session, now + SCAN_INTERVAL).is_empty());
    }

    #[test]
    fn dirty_conflicts_preserve_local_edits_until_a_successful_merge() {
        let directory = tempfile::tempdir().unwrap();
        let mut session = DocumentSession::default();
        let path = directory.path().join("merge.md");
        let id = open(&mut session, &path, "one\nmiddle\ntwo\n");
        let document_path = session.get(id).unwrap().path.clone().unwrap();
        edit(&mut session, id, "LOCAL\nmiddle\ntwo\n");
        fs::write(&path, "one\nmiddle\nEXTERNAL\n").unwrap();
        let now = Instant::now();
        let mut changes = ExternalChanges::new(now);
        assert_eq!(
            changes.scan(&mut session, now + SCAN_INTERVAL),
            vec![ExternalEvent::Conflict {
                document_id: id,
                path: document_path
            }]
        );
        assert_eq!(session.get(id).unwrap().content, "LOCAL\nmiddle\ntwo\n");
        assert!(changes.has_conflict(id));
        assert!(
            changes
                .scan(&mut session, now + SCAN_INTERVAL * 2)
                .is_empty()
        );
        let prepared = prepare(&session, id, Operation::Merge).unwrap();
        let result = changes.resolve(&mut session, prepared, None).unwrap();
        assert_eq!(result.document_id, id);
        assert!(!changes.has_conflict(id));
        let document = session.get_mut(id).unwrap();
        assert_eq!(document.content, "LOCAL\nmiddle\nEXTERNAL\n");
        assert!(document.dirty);
        assert!(!document.has_external_changes().unwrap());
        document.undo().unwrap();
        assert_eq!(document.content, "LOCAL\nmiddle\ntwo\n");
    }

    #[test]
    fn failed_resolutions_keep_content_history_path_lock_and_conflict() {
        let directory = tempfile::tempdir().unwrap();
        let mut session = DocumentSession::default();
        let path = directory.path().join("missing.md");
        let id = open(&mut session, &path, "saved");
        edit(&mut session, id, "local change");
        let original_path = session.get(id).unwrap().path.clone();
        fs::remove_file(&path).unwrap();
        let mut changes = ExternalChanges::new(Instant::now());
        changes.mark_conflict(id);
        for action in [
            Operation::Merge,
            Operation::Reload,
            Operation::Relink(directory.path().join("also-missing.md")),
        ] {
            assert!(prepare(&session, id, action).is_err());
            assert!(changes.has_conflict(id));
            assert_eq!(session.get(id).unwrap().content, "local change");
            assert_eq!(session.get(id).unwrap().path, original_path);
            assert_eq!(session.active_id(), Some(id));
            assert!(session.get(id).unwrap().dirty);
        }
        fs::write(&path, "saved").unwrap();
        assert!(
            Document::open(&path).is_err(),
            "failed resolution must retain the original document lock"
        );
        session.get_mut(id).unwrap().undo().unwrap();
        assert_eq!(session.get(id).unwrap().content, "saved");
    }

    #[test]
    fn successful_relink_and_reload_clear_conflicts_and_preserve_identity() {
        let directory = tempfile::tempdir().unwrap();
        let mut session = DocumentSession::default();
        let old = directory.path().join("old.md");
        let id = open(&mut session, &old, "saved\n");
        edit(&mut session, id, "local\n");
        let replacement = directory.path().join("moved.md");
        fs::write(&replacement, "saved\n").unwrap();
        let previous_path = session.get(id).unwrap().path.clone();
        let mut changes = ExternalChanges::new(Instant::now());
        changes.mark_conflict(id);
        let prepared = prepare(&session, id, Operation::Relink(replacement.clone())).unwrap();
        let result = changes.resolve(&mut session, prepared, None).unwrap();
        assert_eq!(result.previous_path, previous_path);
        assert_eq!(
            result.path.canonicalize().unwrap(),
            replacement.canonicalize().unwrap()
        );
        assert_eq!(session.get(id).unwrap().content, "local\n");
        assert_eq!(session.active_id(), Some(id));
        assert!(!changes.has_conflict(id));
        changes.mark_conflict(id);
        let prepared = prepare(&session, id, Operation::Reload).unwrap();
        let result = changes.resolve(&mut session, prepared, None).unwrap();
        assert_eq!(result.document_id, id);
        assert_eq!(session.get(id).unwrap().content, "saved\n");
        assert!(!session.get(id).unwrap().dirty);
        assert!(!changes.has_conflict(id));
        assert_eq!(session.active_id(), Some(id));
    }

    #[test]
    fn closed_documents_are_forgotten_even_before_the_next_disk_scan() {
        let mut session = DocumentSession::default();
        let directory = tempfile::tempdir().unwrap();
        let closed = open(&mut session, &directory.path().join("closed.md"), "closed");
        let active = open(&mut session, &directory.path().join("active.md"), "active");
        let now = Instant::now();
        let mut changes = ExternalChanges::new(now);
        changes.mark_conflict(closed);
        changes.mark_conflict(active);
        let prepared = prepare(&session, closed, Operation::Reload).unwrap();
        session.remove(closed).unwrap();
        assert!(changes.scan(&mut session, now).is_empty());
        assert!(!changes.has_conflict(closed));
        assert!(changes.has_conflict(active));
        assert_eq!(session.active_id(), Some(active));
        assert!(changes.resolve(&mut session, prepared, None).is_err());
        changes.forget(active);
        assert!(!changes.has_conflict(active));
    }
}
