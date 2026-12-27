//! Side-effect-free snapshots for reviewing an external file. Reading,
//! comparing, resolving, parsing and the final disk check run on a worker.
//! Only the original tab can accept a prepared result, with its lock intact.
use super::*;
use crate::merge::plan::{Plan, Side};
mod changes;
#[cfg(test)]
mod tests;
pub(crate) use changes::{Changes, Passage};

const STALE: &str = "磁盘文件又有变化，请重新比较。";
const CHANGED: &str = "当前文稿或保存位置已更改，请重新比较。";

#[derive(Clone)]
pub(crate) struct Target {
    token: SnapshotToken,
    path: PathBuf,
    baseline: Option<Arc<FileFingerprint>>,
    decoder: Option<TextEncoding>,
}

impl Target {
    pub(crate) fn capture(doc: &Document) -> Result<Self, &'static str> {
        Ok(Self {
            token: doc.snapshot_token(),
            path: doc.path.clone().ok_or(CHANGED)?,
            baseline: doc.file_fingerprint.clone(),
            decoder: doc.encoding_override().cloned(),
        })
    }

    pub(crate) fn current(&self, doc: &Document) -> bool {
        self.token == doc.snapshot_token()
            && doc.path.as_ref() == Some(&self.path)
            && doc.lock.is_some()
            && doc.has_baseline(&self.baseline)
            && doc.encoding_override() == self.decoder.as_ref()
    }

    pub(crate) fn request(
        &self,
        doc: &Document,
        operation: &Operation,
    ) -> Result<Request, &'static str> {
        if !self.current(doc) {
            return Err(CHANGED);
        }
        Ok(Request {
            target: self.clone(),
            local: doc.content.clone(),
            base: if matches!(operation, Operation::Reload) {
                String::new()
            } else {
                doc.recovery_base_content().to_owned()
            },
            operation: operation.clone(),
        })
    }
}

#[derive(Clone)]
pub(crate) enum Operation {
    Merge,
    Reload,
    Relink(PathBuf),
}

// During a relink keep both locks. The old path belongs to the live
// document until confirmation. Dropping a preview releases the candidate.
struct Destination {
    path: PathBuf,
    alias: Option<PathBuf>,
    lock: Option<DocumentLock>,
}

impl Destination {
    fn open(current: &Path, operation: &Operation) -> Result<Self, String> {
        let alias = match operation {
            Operation::Relink(path) => Some(path.clone()),
            _ => None,
        };
        let path = canonical_document_path(alias.as_deref().unwrap_or(current))?;
        let lock = if path == current {
            None
        } else if alias.is_some() {
            Some(DocumentLock::acquire(&path)?)
        } else {
            return Err("原路径已指向其他文件，请先重新定位。".into());
        };
        Ok(Self { path, alias, lock })
    }

    fn check_disk(&self, expected: &FileFingerprint) -> Result<(), String> {
        if let Some(alias) = &self.alias
            && canonical_document_path(alias)? != self.path
        {
            return Err(STALE.into());
        }
        if canonical_document_path(&self.path)? != self.path
            || fingerprint(&self.path)?.as_ref() != Some(expected)
        {
            return Err(STALE.into());
        }
        Ok(())
    }
}

pub(crate) struct Request {
    target: Target,
    operation: Operation,
    local: String,
    base: String,
}

pub(crate) struct Review {
    target: Target,
    destination: Destination,
    pub local: String,
    disk: FileText,
    pub changes: Option<Changes>,
    proposed: Option<Proposal>,
    merge: Merge,
}

struct Proposal {
    choices: Vec<Option<Side>>,
    text: String,
    dirty: bool,
    changes: Option<Changes>,
}

impl Proposal {
    fn new(local: &str, disk: &str, text: String, choices: Vec<Option<Side>>) -> Self {
        let dirty = text != disk;
        let changes =
            (dirty && changes::within_budget(local, &text)).then(|| Changes::between(local, &text));
        Self {
            choices,
            text,
            dirty,
            changes,
        }
    }
}

enum Merge {
    Pending { base: String },
    Automatic,
    Detailed(Plan),
    Whole { base: String },
}

impl Request {
    pub(crate) fn read(self) -> Result<Review, String> {
        let mut review = self.compare()?;
        review.plan()?;
        Ok(review)
    }

    // A side-by-side comparison should not wait for a three-way merge.
    pub(crate) fn compare(self) -> Result<Review, String> {
        let Self {
            target,
            local,
            base,
            operation,
        } = self;
        let destination = Destination::open(&target.path, &operation)?;
        let mut remaining = MAX_DOCUMENT_BYTES;
        let disk = read_text_as(&destination.path, &mut remaining, target.decoder.as_ref())?;
        let changes = changes::within_budget(&local, &disk.content)
            .then(|| Changes::between(&local, &disk.content));
        let (merge, proposed) = if matches!(operation, Operation::Reload) {
            (
                Merge::Automatic,
                Some(Proposal::new(
                    &local,
                    &disk.content,
                    disk.content.clone(),
                    vec![],
                )),
            )
        } else {
            (Merge::Pending { base }, None)
        };
        destination.check_disk(&disk.fingerprint)?;
        Ok(Review {
            target,
            destination,
            local,
            disk,
            changes,
            proposed,
            merge,
        })
    }
}

pub(super) fn can_merge(base: &str, local: &str, disk: &str) -> bool {
    changes::within_budget(local, disk)
        && changes::within_budget(base, local)
        && changes::within_budget(base, disk)
}

impl Review {
    pub(crate) fn needs_plan(&self) -> bool {
        matches!(self.merge, Merge::Pending { .. })
    }

    pub(crate) fn plan(&mut self) -> Result<(), String> {
        let Merge::Pending { base } = &mut self.merge else {
            return Ok(());
        };
        let local = self.local.as_str();
        let disk = self.disk.content.as_str();
        self.merge = if local == disk
            || base == local
            || base == disk
            || (self.changes.is_some()
                && changes::within_budget(base, local)
                && changes::within_budget(base, disk))
        {
            match Plan::build(base, local, disk)?.into_clean() {
                Ok(text) => {
                    self.proposed = Some(Proposal::new(local, disk, text, Vec::new()));
                    Merge::Automatic
                }
                Err(plan) => Merge::Detailed(plan),
            }
        } else {
            Merge::Whole {
                base: std::mem::take(base),
            }
        };
        Ok(())
    }

    pub(crate) fn conflicts(&self) -> usize {
        match &self.merge {
            Merge::Pending { .. } | Merge::Automatic => 0,
            Merge::Detailed(plan) => plan.count(),
            Merge::Whole { .. } => 1,
        }
    }

    pub(crate) fn whole(&self) -> bool {
        matches!(self.merge, Merge::Whole { .. })
    }

    pub(crate) fn sides(&self, index: usize) -> Option<(&str, &str, &str)> {
        match &self.merge {
            Merge::Pending { .. } | Merge::Automatic => None,
            Merge::Detailed(plan) => plan.sides(index),
            Merge::Whole { base } => {
                (index == 0).then_some((&self.local, base, &self.disk.content))
            }
        }
    }

    pub(crate) fn comparison(&self, preview: bool) -> (&str, Option<&Changes>) {
        if preview
            && let Some(result) = &self.proposed
            && result.dirty
        {
            return (&result.text, result.changes.as_ref());
        }
        (&self.disk.content, self.changes.as_ref())
    }

    pub(crate) fn preview_dirty(&self) -> bool {
        self.proposed.as_ref().is_some_and(|result| result.dirty)
    }

    pub(crate) fn encoding(&self) -> (&'static str, &'static str) {
        (self.disk.encoding.label(), self.disk.line_ending.label())
    }

    /// Build exactly the text the user will be asked to accept. A corrected
    /// choice invalidates the proposal, even if the same tab is still open.
    pub(crate) fn propose(&mut self, choices: &[Option<Side>]) -> Result<(), String> {
        if self.proposed.as_ref().is_some_and(|p| p.choices == choices) {
            return Ok(());
        }
        let text = match &self.merge {
            Merge::Pending { .. } => return Err("请先预览合并结果".into()),
            Merge::Automatic => return Err("当前文稿没有冲突".into()),
            Merge::Detailed(plan) => plan.resolved(choices)?,
            Merge::Whole { .. } => match choices {
                [Some(Side::Local)] => self.local.clone(),
                [Some(Side::Disk)] => self.disk.content.clone(),
                _ => return Err("请选择要保留的整篇文稿".into()),
            },
        };
        self.proposed = Some(Proposal::new(
            &self.local,
            &self.disk.content,
            text,
            choices.to_vec(),
        ));
        Ok(())
    }

    pub(crate) fn prepare(mut self, choices: &[Option<Side>]) -> Result<Prepared, String> {
        self.propose(choices)?;
        let Self {
            target,
            local,
            disk,
            proposed,
            destination,
            ..
        } = self;
        let Proposal {
            text: result,
            dirty,
            ..
        } = proposed.expect("a validated proposal");
        if result.len()
            > local
                .len()
                .max(disk.content.len())
                .max(MAX_DOCUMENT_BYTES as usize)
        {
            return Err("合并内容过大，已保留当前文稿。请先另存为。".into());
        }
        let edit = if local == result {
            None
        } else {
            let patch = TextPatch::between(&local, &result);
            let at = result[..patch.start].chars().count();
            let change = EditTransaction {
                patch,
                before_hash: text_hash(&local),
                after_hash: text_hash(&result),
                selection_before: None.into(),
                selection_after: (at..at).into(),
                kind: EditKind::Other,
                created_at: Instant::now(),
            };
            if change.memory_cost() > MAX_HISTORY_BYTES {
                return Err("这次合并超出可撤销的容量，请先另存为。".into());
            }
            let (blocks, analysis) = BlockIndex::for_document(&result);
            Some(Replacement {
                result,
                change,
                blocks,
                analysis,
            })
        };
        destination.check_disk(&disk.fingerprint)?;
        Ok(Prepared {
            target,
            destination,
            disk,
            edit,
            dirty,
            checked: Instant::now(),
        })
    }
}

struct Replacement {
    result: String,
    change: EditTransaction,
    blocks: BlockIndex,
    analysis: MarkdownAnalysis,
}

pub(crate) struct Prepared {
    target: Target,
    destination: Destination,
    disk: FileText,
    edit: Option<Replacement>,
    dirty: bool,
    checked: Instant,
}

impl Prepared {
    pub(crate) fn document_id(&self) -> u64 {
        self.target.token.document_id()
    }

    // A minimized window may not poll a finished worker for minutes.
    pub(crate) fn needs_recheck(&self) -> bool {
        self.checked.elapsed() >= Duration::from_secs(1)
    }

    pub(crate) fn recheck(&mut self) -> Result<(), String> {
        self.destination.check_disk(&self.disk.fingerprint)?;
        self.checked = Instant::now();
        Ok(())
    }

    /// Accept the disk version as the new saved baseline. Keeping the local
    /// text may change the dirty flag without requiring a new undo step.
    pub(crate) fn install(
        self,
        doc: &mut Document,
        selection: impl Into<EditSelection>,
    ) -> Result<EditSelection, &'static str> {
        let selection = selection.into();
        if !self.target.current(doc) {
            return Err(CHANGED);
        }
        if let Some(lock) = self.destination.lock {
            doc.lock = Some(lock);
            doc.path = Some(self.destination.path);
        }
        doc.recovery_ancestor = None;
        doc.saved_content = Arc::new(self.disk.content);
        doc.file_fingerprint = Some(Arc::new(self.disk.fingerprint));
        doc.encoding = self.disk.encoding;
        doc.line_ending = self.disk.line_ending;
        doc.finish_typing_group();
        let cursor = if let Some(mut edit) = self.edit {
            let at = edit.change.selection_after.clone();
            edit.change.selection_before = selection;
            doc.marks.forward(&edit.change.patch, false);
            doc.undo_history.push(edit.change);
            doc.redo_history.clear();
            trim_history(&mut doc.undo_history);
            doc.content = edit.result;
            doc.block_index = edit.blocks;
            doc.analysis = edit.analysis;
            doc.block_index_stale = false;
            doc.analysis_stale = false;
            doc.live_counts = None;
            doc.last_content_edit = None;
            at
        } else {
            selection
        };
        doc.advance_revision();
        doc.dirty = self.dirty;
        Ok(cursor)
    }
}
