//! Compare on-disk bytes on the file worker. Partial reads cannot dismiss
//! a conflict. A completed save (even without edits) replaces the baseline.
use super::*;
use std::{
    collections::HashMap,
    io::{Seek, SeekFrom},
    sync::Weak,
};

mod hint;
use hint::{Hint, hint};

pub(in crate::document) const BLOCK_BYTES: usize = 256 * 1024;
const BYTES_PER_SCAN: usize = 4 * BLOCK_BYTES;
const CHANGED_BYTES_PER_SCAN: usize = 8 * BYTES_PER_SCAN;
const FILES_PER_SCAN: usize = 16;
const RECHECK_AFTER: Duration = Duration::from_secs(60);

pub(super) enum Comparison {
    Pending,
    Same,
    Different,
}

enum Progress {
    Next { offset: usize, expedited: bool },
    Verified(Instant),
}

struct Checkpoint {
    baseline: Weak<FileFingerprint>,
    modified: Option<SystemTime>,
    hint: Option<Hint>,
    progress: Progress,
}

#[derive(Default)]
pub(crate) struct ContentChecks {
    checkpoints: HashMap<u64, Checkpoint>,
    first_deferred: Option<u64>,
    remaining: usize,
    changed: usize,
    files: usize,
    buffer: Vec<u8>,
}

impl ContentChecks {
    pub fn begin_batch(&mut self) -> Option<u64> {
        self.expire(Instant::now());
        self.remaining = BYTES_PER_SCAN;
        self.changed = CHANGED_BYTES_PER_SCAN;
        self.files = FILES_PER_SCAN;
        self.first_deferred.take()
    }

    fn expire(&mut self, now: Instant) {
        self.checkpoints.retain(|_, checkpoint| {
            checkpoint.baseline.strong_count() != 0
                && match checkpoint.progress {
                    Progress::Verified(when) => now.saturating_duration_since(when) < RECHECK_AFTER,
                    Progress::Next { .. } => true,
                }
        });
    }

    pub(crate) fn forget(&mut self, id: u64) {
        self.checkpoints.remove(&id);
    }

    pub(super) fn compare(
        &mut self,
        check: &FileCheck,
        saved: &Arc<FileFingerprint>,
        modified: Option<SystemTime>,
    ) -> Result<Comparison, String> {
        let id = check.id();
        let length = saved.length as usize;
        let baseline = Arc::downgrade(saved);
        let previous = self
            .checkpoints
            .remove(&id)
            .filter(|p| p.baseline.ptr_eq(&baseline) && p.modified == modified);
        if self.files == 0 {
            self.first_deferred.get_or_insert(id);
            if let Some(p) = previous {
                self.checkpoints.insert(id, p);
            }
            return Ok(Comparison::Pending);
        }
        self.files -= 1;
        let path = &check.path;
        check_document_path(path)?;
        let mut file =
            open_readonly_bounded(path).map_err(|e| format!("无法打开 {}：{e}", path.display()))?;
        let metadata = file
            .metadata()
            .map_err(|e| format!("无法检查 {}：{e}", path.display()))?;
        if !metadata.is_file() {
            return Err(format!("文档不是普通文件：{}", path.display()));
        }
        if metadata.len() != saved.length || metadata.modified().ok() != modified {
            // The file changed between stat and open. Recheck its new metadata.
            return Ok(Comparison::Pending);
        }
        // Small documents are always read. On larger documents a detected
        // change of inode or change time also invalidates earlier blocks.
        let hint = (length >= 64 * 1024)
            .then(|| hint(&file, &metadata))
            .flatten();
        let (mut at, expedited) = match previous {
            Some(p) if p.hint == hint => match p.progress {
                Progress::Verified(_) => {
                    self.checkpoints.insert(id, p);
                    return Ok(Comparison::Same);
                }
                Progress::Next { offset, expedited } => (offset, expedited),
            },
            // A new change time or modification time gets its own budget.
            // Don't make a known change queue behind idle verification.
            other => (
                0,
                length > BYTES_PER_SCAN && (other.is_some() || modified != saved.modified),
            ),
        };
        let start = at;
        let budget = if expedited {
            &mut self.changed
        } else {
            &mut self.remaining
        };
        let result = saved
            .compare_blocks(&mut file, &mut at, budget, &mut self.buffer)
            .map_err(|e| format!("无法读取 {}：{e}", path.display()))?;
        let progress = match result {
            Comparison::Pending => {
                if at == start {
                    self.first_deferred.get_or_insert(id);
                }
                Some(Progress::Next {
                    offset: at,
                    expedited,
                })
            }
            // Don't repeatedly expedite an already reported rewrite.
            Comparison::Different if modified != saved.modified && length > BYTES_PER_SCAN => {
                Some(Progress::Next {
                    offset: 0,
                    expedited: false,
                })
            }
            Comparison::Same if hint.is_some() => Some(Progress::Verified(Instant::now())),
            _ => None,
        };
        if let Some(progress) = progress {
            self.checkpoints.insert(
                id,
                Checkpoint {
                    baseline,
                    modified,
                    hint,
                    progress,
                },
            );
        }
        Ok(result)
    }
}

impl FileFingerprint {
    fn compare_blocks(
        &self,
        file: &mut File,
        at: &mut usize,
        budget: &mut usize,
        buffer: &mut Vec<u8>,
    ) -> std::io::Result<Comparison> {
        if *at != 0 {
            file.seek(SeekFrom::Start(*at as u64))?;
        }
        for expected in &self.blocks[*at / BLOCK_BYTES..] {
            let size = (self.length as usize - *at).min(BLOCK_BYTES);
            if *budget < size {
                return Ok(Comparison::Pending);
            }
            *budget -= size;
            buffer.resize(size, 0);
            file.read_exact(buffer)?;
            if block_hash(buffer) != *expected {
                return Ok(Comparison::Different);
            }
            *at += size;
        }
        Ok(Comparison::Same)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(checks: &mut ContentChecks, document: &Document) -> (usize, Option<Observed>) {
        checks.begin_batch();
        let result = FileCheck::capture(document).unwrap().inspect_with(checks);
        (
            BYTES_PER_SCAN - checks.remaining + (CHANGED_BYTES_PER_SCAN - checks.changed),
            result.map(|review| review.observed),
        )
    }

    #[test]
    fn an_observed_change_uses_a_separate_bounded_pass() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("priority.md");
        let mut bytes = vec![b'a'; CHANGED_BYTES_PER_SCAN + 17];
        let mut doc = Document::untitled(1);
        doc.file_fingerprint = Some(Arc::new(FileFingerprint::new(
            Some(std::time::UNIX_EPOCH),
            &bytes,
        )));
        doc.dirty = true;
        *bytes.last_mut().unwrap() = b'b';
        fs::write(&path, &bytes).unwrap();
        doc.path = Some(canonical_document_path(&path).unwrap());
        let mut checks = ContentChecks::default();
        let (read, result) = check(&mut checks, &doc);
        assert_eq!(read, CHANGED_BYTES_PER_SCAN);
        assert_eq!(checks.remaining, BYTES_PER_SCAN);
        assert!(result.is_none());
        let (read, result) = check(&mut checks, &doc);
        assert_eq!(read, 17);
        assert!(matches!(result, Some(Observed::Conflict(Change::Modified))));
        let (read, result) = check(&mut checks, &doc);
        assert_eq!(read, BYTES_PER_SCAN);
        assert!(result.is_none());
    }

    #[test]
    fn only_recent_complete_comparisons_can_skip_a_read() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("idle.md");
        let size = BYTES_PER_SCAN;
        fs::write(&path, vec![b'a'; size]).unwrap();
        let mut doc = Document::open(&path).unwrap();
        let mut checks = ContentChecks::default();
        let (read, result) = check(&mut checks, &doc);
        assert_eq!(read, size);
        assert!(matches!(result, Some(Observed::Unchanged)));
        let cached = checks.checkpoints.contains_key(&doc.id());
        let mut total = 0;
        for _ in 0..20 {
            let (read, result) = check(&mut checks, &doc);
            assert!(matches!(result, Some(Observed::Unchanged)));
            total += read;
        }
        assert_eq!(total, if cached { 0 } else { size * 20 });
        checks.expire(Instant::now() + RECHECK_AFTER);
        assert_eq!(check(&mut checks, &doc).0, size);
        doc.save(false).unwrap();
        assert_eq!(check(&mut checks, &doc).0, size);
        drop(doc);
        checks.begin_batch();
        assert!(checks.checkpoints.is_empty());
    }

    #[test]
    fn a_new_conflict_resets_cached_and_partial_comparisons() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("partial.md");
        let bytes = vec![b'a'; 2 * BYTES_PER_SCAN + 1];
        fs::write(&path, &bytes).unwrap();
        let doc = Document::open(&path).unwrap();
        let mut checks = ContentChecks::default();
        for _ in 0..2 {
            let (read, result) = check(&mut checks, &doc);
            assert_eq!(read, BYTES_PER_SCAN);
            assert!(result.is_none());
        }
        checks.forget(doc.id());
        for _ in 0..2 {
            let (read, result) = check(&mut checks, &doc);
            assert_eq!(read, BYTES_PER_SCAN);
            assert!(result.is_none());
        }
        let (read, result) = check(&mut checks, &doc);
        assert_eq!(read, 1);
        assert!(matches!(result, Some(Observed::Unchanged)));
        checks.forget(doc.id());
        assert!(check(&mut checks, &doc).1.is_none());
    }
}
