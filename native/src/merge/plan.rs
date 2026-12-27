//! Keep the line merge in diffy while retaining exact editable alternatives.
//! Normal text can include literal conflict markers (e.g. in Markdown fences).
use std::{ops::Range, str::SplitInclusive};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Local,
    Disk,
    Both,
}

#[derive(Debug)]
pub(crate) struct Conflict {
    local: Range<usize>,
    base: Range<usize>,
    disk: Range<usize>,
}

#[derive(Debug)]
pub(crate) struct Plan {
    // Consecutive unmarked spans and triples of alternatives share the buffer.
    text: String,
    conflicts: Vec<Conflict>,
}

// Each input line becomes one complete line. Its first byte distinguishes
// user data from markers and remembers a missing final newline. This mapping
// is injective, so diffy's line equality and alignment stay unchanged.
fn tag(text: &str) -> String {
    let lines = text.bytes().filter(|&b| b == b'\n').count();
    let mut output = String::with_capacity(text.len() + lines + 2);
    for line in text.split_inclusive('\n') {
        if line.ends_with('\n') {
            output.push(' ');
            output.push_str(line);
        } else {
            output.push('~');
            output.push_str(line);
            output.push('\n');
        }
    }
    output
}

const UNEXPECTED: &str = "无法可靠地识别冲突范围，已保留当前文稿。请先另存为。";

fn section<'a>(
    lines: &mut SplitInclusive<'a, char>,
    text: &mut String,
) -> Result<Option<&'a str>, &'static str> {
    for line in lines.by_ref() {
        if let Some(body) = line.strip_prefix(' ') {
            text.push_str(body);
        } else if let Some(body) = line.strip_prefix('~') {
            text.push_str(body.strip_suffix('\n').ok_or(UNEXPECTED)?);
        } else {
            return Ok(Some(line));
        }
    }
    Ok(None)
}

impl Plan {
    pub(crate) fn build(base: &str, local: &str, disk: &str) -> Result<Self, &'static str> {
        let clean = |text| Self {
            text,
            conflicts: Vec::new(),
        };
        if base == local || local == disk {
            return Ok(clean(disk.to_owned()));
        }
        if base == disk {
            return Ok(clean(local.to_owned()));
        }
        let mut plan = clean(String::new());
        let merged = diffy::merge(&tag(base), &tag(local), &tag(disk));
        let conflicted = merged.is_err();
        let data = merged.unwrap_or_else(|text| text);
        plan.text.reserve(data.len());
        let mut lines = data.split_inclusive('\n');
        while let Some(marker) = section(&mut lines, &mut plan.text)? {
            if marker != "<<<<<<< ours\n" {
                return Err(UNEXPECTED);
            }
            let a = plan.text.len();
            if section(&mut lines, &mut plan.text)? != Some("||||||| original\n") {
                return Err(UNEXPECTED);
            }
            let b = plan.text.len();
            if section(&mut lines, &mut plan.text)? != Some("=======\n") {
                return Err(UNEXPECTED);
            }
            let c = plan.text.len();
            if section(&mut lines, &mut plan.text)? != Some(">>>>>>> theirs\n") {
                return Err(UNEXPECTED);
            }
            plan.conflicts.push(Conflict {
                local: a..b,
                base: b..c,
                disk: c..plan.text.len(),
            });
        }
        if conflicted == plan.conflicts.is_empty() {
            return Err(UNEXPECTED);
        }
        Ok(plan)
    }

    pub(crate) fn into_clean(self) -> Result<String, Self> {
        if self.conflicts.is_empty() {
            Ok(self.text)
        } else {
            Err(self)
        }
    }

    pub(crate) fn count(&self) -> usize {
        self.conflicts.len()
    }

    pub(crate) fn sides(&self, i: usize) -> Option<(&str, &str, &str)> {
        let part = self.conflicts.get(i)?;
        Some((
            &self.text[part.local.clone()],
            &self.text[part.base.clone()],
            &self.text[part.disk.clone()],
        ))
    }

    pub(crate) fn resolved(&self, choices: &[Option<Side>]) -> Result<String, &'static str> {
        if choices.len() != self.count() || choices.iter().any(Option::is_none) {
            return Err("请先处理所有冲突");
        }
        if self.conflicts.is_empty() {
            return Ok(self.text.clone());
        }
        let mut result = String::with_capacity(self.text.len());
        let mut cursor = 0;
        for (part, choice) in self.conflicts.iter().zip(choices) {
            result.push_str(&self.text[cursor..part.local.start]);
            let local = &self.text[part.local.clone()];
            let disk = &self.text[part.disk.clone()];
            match choice {
                Some(Side::Local) => result.push_str(local),
                Some(Side::Disk) => result.push_str(disk),
                Some(Side::Both) => {
                    result.push_str(local);
                    if !local.is_empty() && !disk.is_empty() && !local.ends_with('\n') {
                        result.push('\n');
                    }
                    result.push_str(disk);
                }
                None => return Err("缺少冲突处理选项"),
            }
            cursor = part.disk.end;
        }
        result.push_str(&self.text[cursor..]);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alternatives_preserve_literal_markers_and_missing_newlines() {
        let prefix = "~~~\n<<<<<<< ours\n||||||| original\n=======\n>>>>>>> theirs\n~~~\n\n";
        for (local, disk) in [
            ("本地🙂", "外部"),
            ("本地\n", "外部"),
            ("", "外部\n"),
            ("~原文\n", " "),
            ("   ", "🔥\n"),
        ] {
            let build = || {
                Plan::build(
                    &format!("{prefix}原文"),
                    &format!("{prefix}{local}"),
                    &format!("{prefix}{disk}"),
                )
                .unwrap()
            };
            assert_eq!(build().count(), 1);
            assert_eq!(build().sides(0), Some((local, "原文", disk)));
            assert!(build().resolved(&[None]).is_err());
            assert!(build().resolved(&[]).is_err());
            assert_eq!(
                build().resolved(&[Some(Side::Local)]).unwrap(),
                format!("{prefix}{local}")
            );
            assert_eq!(
                build().resolved(&[Some(Side::Disk)]).unwrap(),
                format!("{prefix}{disk}")
            );
            let join = if local.is_empty() || local.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            assert_eq!(
                build().resolved(&[Some(Side::Both)]).unwrap(),
                format!("{prefix}{local}{join}{disk}")
            );
        }
    }

    #[test]
    fn independent_changes_survive_two_distinct_choices() {
        let base = "A\nB\nC\nD\nE\nF\nG";
        let local = "本地甲\nB\nC1\nD\nE1\nF\nG";
        let disk = "A\nB\nC2\nD\nE2\nF\n外部末行";
        let plan = Plan::build(base, local, disk).unwrap();
        assert_eq!(plan.count(), 2);
        assert_eq!(plan.sides(1), Some(("E1\n", "E\n", "E2\n")));
        let choices = [Some(Side::Disk), Some(Side::Local)];
        assert_eq!(
            plan.resolved(&choices).unwrap(),
            "本地甲\nB\nC2\nD\nE1\nF\n外部末行"
        );
    }
}
