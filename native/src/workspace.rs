use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(crate) mod content;
mod loader;
mod search;
pub(crate) use loader::WorkspaceLoader;
pub(crate) use search::{FileIndex, FileQuery};

const MAX_DEPTH: usize = 32;
const MAX_ENTRIES: usize = 20_000;

#[derive(Clone, Debug)]
pub struct WorkspaceEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub children: Vec<WorkspaceEntry>,
}

#[derive(Clone, Debug)]
pub struct Workspace {
    pub root: PathBuf,
    pub entries: Vec<WorkspaceEntry>,
    pub truncated: bool,
    pub skipped_directories: usize,
}

impl Workspace {
    pub fn open(root: PathBuf) -> Result<Self, String> {
        Self::read(root, Scan::default())
    }

    fn read(root: PathBuf, mut scan: Scan) -> Result<Self, String> {
        if !root.is_dir() {
            return Err(format!("工作区不是目录：{}", root.display()));
        }
        let entries = scan.directory(&root, 0)?;
        if scan.cancelled() {
            return Err("工作区扫描已取消".to_owned());
        }
        Ok(Self {
            root,
            entries,
            truncated: scan.truncated,
            skipped_directories: scan.skipped_directories,
        })
    }

    pub fn refresh(&mut self) -> Result<(), String> {
        let refreshed = Self::open(self.root.clone())?;
        *self = refreshed;
        Ok(())
    }
}

#[derive(Default)]
struct Scan {
    count: usize,
    truncated: bool,
    skipped_directories: usize,
    cancel: Arc<AtomicBool>,
}

impl Scan {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn directory(&mut self, directory: &Path, depth: usize) -> Result<Vec<WorkspaceEntry>, String> {
        if self.cancelled() {
            return Ok(Vec::new());
        }
        if depth >= MAX_DEPTH || self.count >= MAX_ENTRIES {
            self.truncated = true;
            return Ok(Vec::new());
        }

        let read_dir = fs::read_dir(directory)
            .map_err(|error| format!("无法读取目录 {}：{error}", directory.display()))?;
        let mut entries = Vec::new();
        for result in read_dir {
            if self.cancelled() {
                return Ok(Vec::new());
            }
            if self.count >= MAX_ENTRIES {
                self.truncated = true;
                break;
            }
            // Bound filesystem work, including entries that will not be shown.
            // Charge directories before recursion so ancestors cannot exceed it.
            self.count += 1;
            let Ok(entry) = result else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            if should_ignore(&name) {
                continue;
            }
            // Directory enumeration usually has this information already. Like
            // symlink_metadata, file_type does not follow symbolic links.
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if file_type.is_dir() {
                let children = self.child(&path, depth + 1);
                if !children.is_empty() {
                    entries.push(WorkspaceEntry {
                        name,
                        path,
                        is_dir: true,
                        children,
                    });
                }
            } else if file_type.is_file() && is_markdown_path(&path) {
                entries.push(WorkspaceEntry {
                    name,
                    path,
                    is_dir: false,
                    children: Vec::new(),
                });
            }
        }

        entries.sort_by_cached_key(|entry| (!entry.is_dir, entry.name.to_lowercase()));
        Ok(entries)
    }

    fn child(&mut self, directory: &Path, depth: usize) -> Vec<WorkspaceEntry> {
        match self.directory(directory, depth) {
            Ok(children) => children,
            Err(_) => {
                self.skipped_directories += 1;
                Vec::new()
            }
        }
    }
}

fn should_ignore(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name.to_ascii_lowercase().as_str(),
            "node_modules" | "target" | "dist" | "vendor"
        )
}

fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "md" | "markdown" | "mdown" | "mkd" | "txt"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_markdown_recursively_and_ignores_build_directories() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("README.md"), "# root").unwrap();
        fs::write(directory.path().join("image.png"), "not markdown").unwrap();
        fs::create_dir(directory.path().join("notes")).unwrap();
        fs::write(directory.path().join("notes").join("two.MD"), "# nested").unwrap();
        fs::create_dir(directory.path().join("target")).unwrap();
        fs::write(
            directory.path().join("target").join("ignored.md"),
            "ignored",
        )
        .unwrap();

        let workspace = Workspace::open(directory.path().to_path_buf()).unwrap();
        assert_eq!(workspace.entries.len(), 2);
        assert!(workspace.entries[0].is_dir);
        assert_eq!(workspace.entries[0].children[0].name, "two.MD");
        assert_eq!(workspace.entries[1].name, "README.md");
        assert!(!workspace.truncated);
        assert_eq!(workspace.skipped_directories, 0);
    }

    #[test]
    fn lists_directories_first_and_orders_names_case_insensitively() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["zeta", "Beta"] {
            let folder = directory.path().join(name);
            fs::create_dir(&folder).unwrap();
            fs::write(folder.join("note.md"), "").unwrap();
        }
        for name in [
            "Alpha.txt",
            "ZEIT.MD",
            "beta.markdown",
            "Øresund.mkd",
            "中文.mdown",
        ] {
            fs::write(directory.path().join(name), "").unwrap();
        }
        let workspace = Workspace::open(directory.path().to_owned()).unwrap();
        let names: Vec<_> = workspace
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "Beta",
                "zeta",
                "Alpha.txt",
                "beta.markdown",
                "ZEIT.MD",
                "Øresund.mkd",
                "中文.mdown"
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn does_not_list_symlinked_files_or_descend_into_symlinked_directories() {
        use std::os::unix::fs::symlink;
        let directory = tempfile::tempdir().unwrap();
        let notes = directory.path().join("notes");
        fs::create_dir(&notes).unwrap();
        let outside = directory.path().join("external.md");
        fs::write(&outside, "outside").unwrap();
        symlink(&outside, notes.join("alias.md")).unwrap();
        symlink(directory.path(), notes.join("loop")).unwrap();
        let workspace = Workspace::open(notes).unwrap();
        assert!(workspace.entries.is_empty());
        assert!(!workspace.truncated);
    }

    #[test]
    fn omits_directories_without_supported_documents() {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir(directory.path().join("empty")).unwrap();
        fs::create_dir(directory.path().join("images")).unwrap();
        fs::write(directory.path().join("images").join("one.png"), "image").unwrap();

        let workspace = Workspace::open(directory.path().to_path_buf()).unwrap();
        assert!(workspace.entries.is_empty());
    }

    #[test]
    fn unreadable_or_disappearing_child_directories_do_not_abort_the_scan() {
        let directory = tempfile::tempdir().unwrap();
        let mut scan = Scan::default();
        let entries = scan.child(&directory.path().join("missing"), 1);
        assert!(entries.is_empty());
        assert_eq!(scan.skipped_directories, 1);
    }

    #[test]
    fn unsupported_files_and_empty_directories_consume_the_scan_budget() {
        for empty_directories in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            for index in 0..3 {
                let path = directory.path().join(format!("entry-{index}.png"));
                if empty_directories {
                    fs::create_dir(path).unwrap();
                } else {
                    fs::write(path, "image").unwrap();
                }
            }
            let mut scan = Scan {
                count: MAX_ENTRIES - 2,
                ..Default::default()
            };
            let entries = scan.directory(directory.path(), 0).unwrap();
            assert!(entries.is_empty());
            assert_eq!(scan.count, MAX_ENTRIES);
            assert!(scan.truncated);
            assert_eq!(scan.skipped_directories, 0);
        }
    }

    #[test]
    fn a_subtree_without_markdown_consumes_the_shared_scan_budget() {
        let directory = tempfile::tempdir().unwrap();
        let images = directory.path().join("images");
        fs::create_dir(&images).unwrap();
        for index in 0..3 {
            fs::write(images.join(format!("image-{index}.png")), "image").unwrap();
        }
        let mut scan = Scan {
            count: MAX_ENTRIES - 3,
            ..Default::default()
        };
        let entries = scan.directory(directory.path(), 0).unwrap();
        assert!(entries.is_empty());
        assert_eq!(scan.count, MAX_ENTRIES);
        assert!(scan.truncated);
        assert_eq!(scan.skipped_directories, 0);
    }

    #[test]
    fn ancestors_do_not_exceed_the_scan_budget_after_the_last_document() {
        let directory = tempfile::tempdir().unwrap();
        let notes = directory.path().join("notes");
        fs::create_dir(&notes).unwrap();
        fs::write(notes.join("last.md"), "# last").unwrap();
        for remaining in [1, 2] {
            let mut scan = Scan {
                count: MAX_ENTRIES - remaining,
                ..Default::default()
            };
            let entries = scan.directory(directory.path(), 0).unwrap();
            assert_eq!(scan.count, MAX_ENTRIES);
            assert_eq!(scan.truncated, remaining == 1);
            assert_eq!(entries.len(), usize::from(remaining == 2));
            if remaining == 2 {
                assert_eq!(entries[0].children[0].name, "last.md");
            }
        }
    }
}
