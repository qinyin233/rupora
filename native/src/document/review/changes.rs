//! Line numbers and byte spans for the comparison sheet. Keep the two
//! source buffers as the authority, including the final newline on each side.
use std::ops::Range;

#[derive(Debug)]
pub(crate) struct Passage {
    pub first: usize,
    pub bytes: Range<usize>,
    // Absolute byte ranges of runs of inserted/deleted lines.
    pub changed: Vec<Range<usize>>,
}

impl Passage {
    fn at(offsets: &[usize], range: diffy::HunkRange, skipped: usize) -> Self {
        let i = if range.is_empty() {
            range.start()
        } else {
            range.start().saturating_sub(1)
        };
        let at = offsets[i];
        Self {
            first: skipped + i + 1,
            bytes: at..at,
            changed: Vec::new(),
        }
    }

    fn append(&mut self, line: &str, changed: bool) {
        let at = self.bytes.end;
        self.bytes.end += line.len();
        if changed {
            if let Some(last) = self.changed.last_mut()
                && last.end == at
            {
                last.end = self.bytes.end;
            } else {
                self.changed.push(at..self.bytes.end);
            }
        }
    }
}

#[derive(Debug)]
pub(crate) struct Hunk {
    pub local: Passage,
    pub disk: Passage,
}

#[derive(Debug, Default)]
pub(crate) struct Changes {
    pub hunks: Vec<Hunk>,
    pub removed: usize,
    pub added: usize,
}

// Trim equal, complete lines from the display patch and edit estimate.
// Retain extra context for duplicate lines and the estimator's lookahead.
// The actual merge and its byte and line limits always use the full texts.
fn shared_ends(left: &str, right: &str) -> (usize, usize) {
    if left.len() + right.len() < 256 * 1024 {
        return (0, 0);
    }
    let prefix = crate::editing::shared_prefix_bytes(left, right);
    let suffix = crate::editing::shared_suffix_bytes(&left[prefix..], &right[prefix..]);
    let start = left[..prefix]
        .rmatch_indices('\n')
        .nth(16)
        .map_or(0, |(i, _)| i + 1);
    let trim = left[left.len() - suffix..]
        .match_indices('\n')
        .nth(16)
        .map_or(0, |(i, _)| suffix - i - 1);
    (start, trim)
}

fn newline_count(text: &str) -> usize {
    text.bytes().filter(|&b| b == b'\n').count()
}

fn offsets(text: &str, mut at: usize) -> Vec<usize> {
    std::iter::once(at)
        .chain(text.split_inclusive('\n').map(|line| {
            at += line.len();
            at
        }))
        .collect()
}

impl Changes {
    pub(super) fn between(local: &str, disk: &str) -> Self {
        let mut result = Self::default();
        if local == disk {
            return result;
        }
        let (start, trim) = shared_ends(local, disk);
        let skipped = newline_count(&local[..start]);
        let local = &local[start..local.len() - trim];
        let disk = &disk[start..disk.len() - trim];
        let left = offsets(local, start);
        let right = offsets(disk, start);
        for h in diffy::create_patch(local, disk).hunks() {
            let mut a = Passage::at(&left, h.old_range(), skipped);
            let mut b = Passage::at(&right, h.new_range(), skipped);
            for line in h.lines() {
                match line {
                    diffy::Line::Context(s) => {
                        a.append(s, false);
                        b.append(s, false);
                    }
                    diffy::Line::Delete(s) => {
                        a.append(s, true);
                        result.removed += 1;
                    }
                    diffy::Line::Insert(s) => {
                        b.append(s, true);
                        result.added += 1;
                    }
                }
            }
            result.hunks.push(Hunk { local: a, disk: b });
        }
        result
    }
}

// Myers' worst case is a near-total rewrite. Bound both the number of
// lines to intern and an upper estimate of the edit distance. When the
// estimate is high the UI offers a whole-file comparison instead of
// guessing which blocks can be merged independently.
pub(super) fn within_budget(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    if a.len().saturating_add(b.len()) > 48 * 1024 * 1024 {
        return false;
    }
    let line_count = |s: &str| newline_count(s) + usize::from(!s.is_empty() && !s.ends_with('\n'));
    let lines = line_count(a) + line_count(b);
    if lines > 600_000 {
        return false;
    }
    let limit = (64_000_000 / lines.max(1)).min(8_192);
    if lines <= limit {
        return true;
    }
    // Find a concrete sequence of line edits, not a lower bound. The
    // lookahead handles insertions and deletions in an otherwise long draft.
    let (start, trim) = shared_ends(a, b);
    let mut left = a[start..a.len() - trim].split_inclusive('\n').peekable();
    let mut right = b[start..b.len() - trim].split_inclusive('\n').peekable();
    let mut edits = 0;
    while edits <= limit {
        match (left.peek().copied(), right.peek().copied()) {
            (None, None) => return true,
            (Some(x), Some(y)) if x == y => {
                left.next();
                right.next();
            }
            (Some(x), Some(y)) => {
                let drop = left.clone().take(17).position(|s| s == y);
                let add = right.clone().take(17).position(|s| s == x);
                match (drop, add) {
                    (Some(n), m) if m.is_none_or(|v| n < v) => {
                        left.nth(n - 1);
                        edits += n;
                    }
                    (_, Some(n)) => {
                        right.nth(n - 1);
                        edits += n;
                    }
                    _ => {
                        left.next();
                        right.next();
                        edits += 2;
                    }
                }
            }
            (Some(_), None) => {
                left.next();
                edits += 1;
            }
            (None, Some(_)) => {
                right.next();
                edits += 1;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spans_follow_diffy_including_empty_files_and_mixed_last_lines() {
        for (left, right) in [
            ("", "一\n二\n"),
            ("a", ""),
            ("a\n", "a"),
            ("A\nB\nC\n", "A\nD\nC\n"),
            (
                "a\n1\n2\n3\n4\n5\n6\n7\n8\nb",
                "a\n🪶\n1\n2\n3\n4\n5\n6\n7\n8\nc\n",
            ),
            ("一\n\n二\n\n三\n\n四\n\n五\n", "一\n二\n三\n四\n五\n"),
        ] {
            check_patch(left, right);
        }
    }

    fn check_patch(left: &str, right: &str) {
        let changes = Changes::between(left, right);
        let reference = diffy::create_patch(left, right);
        assert_eq!(changes.hunks.len(), reference.hunks().len());
        for (group, h) in changes.hunks.iter().zip(reference.hunks()) {
            let mut a = String::new();
            let mut b = String::new();
            for line in h.lines() {
                match line {
                    diffy::Line::Context(s) => {
                        a.push_str(s);
                        b.push_str(s);
                    }
                    diffy::Line::Delete(s) => a.push_str(s),
                    diffy::Line::Insert(s) => b.push_str(s),
                }
            }
            assert_eq!(&left[group.local.bytes.clone()], a);
            assert_eq!(&right[group.disk.bytes.clone()], b);
            for (source, passage, range) in [
                (left, &group.local, h.old_range()),
                (right, &group.disk, h.new_range()),
            ] {
                assert_eq!(
                    passage.first,
                    newline_count(&source[..passage.bytes.start]) + 1
                );
                assert_eq!(passage.first, range.start() + usize::from(range.is_empty()));
            }
        }
    }

    #[test]
    fn trimmed_comparisons_preserve_positions_on_both_sides() {
        let part = "窗外飞来一只白鹭。\n\n".repeat(6_000);
        let local = format!("{part}微风\n甲\n{part}余晖\n{part}结束");
        let disk = format!("{part}微雨\n{part}落日\n乙\n{part}结束");
        let (prefix, suffix) = shared_ends(&local, &disk);
        assert!(prefix > 128 * 1024 && suffix > 128 * 1024);
        check_patch(&local, &disk);
        check_patch(&local, &format!("{local}\n"));
        check_patch(&local, &format!("清晨\n{local}"));
        check_patch(&local, &local.replacen('甲', "甲\n甲", 1));
    }

    #[test]
    fn long_documents_with_small_changes_fit_but_mass_rewrites_are_bounded() {
        let text = "原文\n".repeat(100_000);
        let edited = format!("开头\n{text}结尾\n");
        assert!(within_budget(&text, &edited));
        assert!(!within_budget(&text, &"新版\n".repeat(100_000)));
        assert!(!within_budget(&"\n".repeat(650_000), ""));
        let a = format!("{text}甲\n{text}");
        let b = format!("{text}乙\n{text}");
        assert!(within_budget(&a, &b));
        let replacement = format!("{text}{}{text}", "乙\n".repeat(1_000));
        assert!(!within_budget(&a, &replacement));
        // Identical boundaries still consume the full line budget.
        assert!(!within_budget(&format!("{text}{a}"), &format!("{text}{b}")));
    }
}
