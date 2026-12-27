//! Recover saved drafts without turning unresolved conflicts into document text.
use super::*;

pub(crate) enum ConflictHandling {
    Markers,
    Review,
}

impl Document {
    /// Retain the public API's inline conflict markers for library clients.
    pub fn recover(
        path: Option<PathBuf>,
        content: String,
        base_content: Option<String>,
        encoding: Option<&str>,
        line_ending: Option<&str>,
        untitled_id: usize,
    ) -> RecoveryOutcome {
        Self::recover_with(
            path,
            content,
            base_content,
            encoding,
            line_ending,
            untitled_id,
            ConflictHandling::Markers,
        )
    }

    pub(crate) fn recover_with(
        path: Option<PathBuf>,
        content: String,
        base_content: Option<String>,
        encoding: Option<&str>,
        line_ending: Option<&str>,
        untitled_id: usize,
        conflicts: ConflictHandling,
    ) -> RecoveryOutcome {
        let Some(path) = path else {
            return RecoveryOutcome {
                document: recovered_copy(content, encoding, line_ending, untitled_id),
                conflicts: 0,
                warning: None,
            };
        };

        // Missing files can be recreated. An unknown file must be opened and checked.
        if path.try_exists().unwrap_or(true) {
            return match OpenedFile::read_for_recovery(&path, encoding) {
                Ok(document) => {
                    if let Some(base_content) = base_content {
                        document.restore_content(base_content, content, conflicts)
                    } else if document.text.content == content {
                        RecoveryOutcome {
                            document: document.into_document(Some(content)),
                            conflicts: 0,
                            warning: None,
                        }
                    } else {
                        RecoveryOutcome {
                            document: recovered_copy(content, encoding, line_ending, untitled_id),
                            conflicts: 0,
                            warning: Some(format!(
                                "旧版恢复快照无法验证磁盘基线，已将 {} 作为未命名副本打开",
                                path.display()
                            )),
                        }
                    }
                }
                Err(error) => RecoveryOutcome {
                    document: recovered_copy(content, encoding, line_ending, untitled_id),
                    conflicts: 0,
                    warning: Some(format!(
                        "无法安全重新关联 {}（{error}），已作为未命名副本打开",
                        path.display()
                    )),
                },
            };
        }

        let mut document = recovered_copy(content, encoding, line_ending, untitled_id);
        match DocumentLock::acquire(&path) {
            Ok(lock) => {
                document.path = Some(path.clone());
                document.lock = Some(lock);
                let base = base_content.unwrap_or_default();
                match conflicts {
                    ConflictHandling::Review => {
                        // There is no on-disk baseline. Even an empty replacement
                        // is unsaved and needs approval before re-creation.
                        document.recovery_ancestor = Some(base);
                        document.dirty = true;
                    }
                    ConflictHandling::Markers => {
                        document.saved_content = Arc::new(base);
                        document.dirty = document.content != *document.saved_content;
                    }
                }
                RecoveryOutcome {
                    document,
                    conflicts: 0,
                    warning: Some(format!(
                        "原文件 {} 已不存在，保存需要重新创建该文件",
                        path.display()
                    )),
                }
            }
            Err(error) => RecoveryOutcome {
                document,
                conflicts: 0,
                warning: Some(format!(
                    "无法锁定恢复目标 {}（{error}），已作为未命名副本打开",
                    path.display()
                )),
            },
        }
    }
}

impl OpenedFile {
    fn read_for_recovery(path: &Path, label: Option<&str>) -> Result<Self, String> {
        let choice = if label.is_some_and(|value| value.starts_with(codec::MANUAL)) {
            Some(recovery_encoding(label).ok_or("草稿指定的编码不可用")?)
        } else {
            None
        };
        let canonical = canonical_document_path(path)?;
        let lock = DocumentLock::acquire(&canonical)?;
        Self::read(&canonical, Some(lock), choice.as_ref())
    }

    fn restore_content(
        self,
        base: String,
        local: String,
        handling: ConflictHandling,
    ) -> RecoveryOutcome {
        let disk = &self.text.content;
        let mut conflicts = 0;
        let draft = if local == *disk || base == *disk {
            Some(local)
        } else if local == base {
            None
        } else {
            match handling.merge(&base, &local, disk) {
                Ok(result) => {
                    conflicts = result.conflicts;
                    Some(result.content)
                }
                Err(pending) => {
                    let mut document = self.into_document(Some(local));
                    document.recovery_ancestor = Some(base);
                    return RecoveryOutcome {
                        document,
                        conflicts: pending.count,
                        warning: pending.reason.map(str::to_owned),
                    };
                }
            }
        };
        RecoveryOutcome {
            document: self.into_document(draft),
            conflicts,
            warning: None,
        }
    }
}

struct Pending {
    count: usize,
    reason: Option<&'static str>,
}

impl Pending {
    fn whole(reason: &'static str) -> Self {
        Self {
            count: 1,
            reason: Some(reason),
        }
    }
}

impl ConflictHandling {
    fn merge(self, base: &str, local: &str, disk: &str) -> Result<merge::MergeResult, Pending> {
        if !review::can_merge(base, local, disk) {
            return Err(Pending::whole(
                "大范围改动已保留为待核对的草稿。请比较后选择要保留的版本。",
            ));
        }
        // Only a preview needs the exact spans and editable alternatives.
        // Drop diagnostic text on conflict and plan that review on demand.
        let merged = merge::three_way_merge(base, local, disk);
        if matches!(self, Self::Review) && merged.conflicts > 0 {
            return Err(Pending {
                count: merged.conflicts,
                reason: None,
            });
        }
        if merged.content.len() > MAX_DOCUMENT_BYTES as usize {
            return Err(Pending::whole("合并后文稿过大，已保留草稿。请先另存为。"));
        }
        Ok(merged)
    }
}
