//! Quick Open searches names and relative paths only. Build normalized search
//! keys alongside directory enumeration so typing never reads the filesystem.
use super::{Workspace, WorkspaceEntry};
use std::{
    borrow::Cow,
    collections::HashSet,
    path::{Path, PathBuf},
};

#[derive(Debug, Default)]
pub(crate) struct FileIndex {
    files: Vec<(PathBuf, String)>,
    roots: Option<(PathBuf, PathBuf)>,
}

impl FileIndex {
    pub fn new(workspace: &Workspace) -> Self {
        // Documents use canonical paths. Preserve the user's chosen root in
        // the shelf, even when it is a symlink, without statting every file.
        let roots = crate::document::canonical_document_path(&workspace.root)
            .ok()
            .map(|canonical| (canonical, workspace.root.clone()));
        let mut index = Self {
            roots,
            ..Self::default()
        };
        index.add(&workspace.root, &workspace.entries);
        index
    }

    pub fn workspace_path<'a>(&self, path: &'a Path) -> Cow<'a, Path> {
        if let Some((canonical, chosen)) = &self.roots
            && !path.starts_with(chosen)
            && let Ok(relative) = path.strip_prefix(canonical)
        {
            return Cow::Owned(chosen.join(relative));
        }
        Cow::Borrowed(path)
    }

    pub(super) fn folder(&self, path: &Path) -> String {
        let parent = path.parent().unwrap_or(Path::new(""));
        let folder = self
            .roots
            .as_ref()
            .and_then(|(_, root)| parent.strip_prefix(root).ok())
            .unwrap_or(parent);
        folder.to_string_lossy().into_owned()
    }

    pub(super) fn paths(&self) -> impl Iterator<Item = &Path> {
        self.files.iter().map(|(path, _)| path.as_path())
    }

    /// The root may itself be an alias. No entry below it was a symlink
    /// during enumeration. Reject redirections introduced since then.
    pub(super) fn resolve(&self, path: &Path) -> Option<PathBuf> {
        let (canonical, chosen) = self.roots.as_ref()?;
        let expected = canonical.join(path.strip_prefix(chosen).ok()?);
        (crate::document::canonical_document_path(path).ok()? == expected).then_some(expected)
    }

    fn add(&mut self, root: &Path, entries: &[WorkspaceEntry]) {
        for entry in entries {
            if entry.is_dir {
                self.add(root, &entry.children);
            } else {
                let relative = entry.path.strip_prefix(root).unwrap_or(&entry.path);
                self.files
                    .push((entry.path.clone(), normalize(&relative.to_string_lossy())));
            }
        }
    }

    /// Return the best matches in stable tree order and the full count.
    /// Only materialize paths for the visible shortlist.
    pub fn search<'a>(
        &'a self,
        query: &FileQuery,
        exclude: &HashSet<Cow<'_, Path>>,
        limit: usize,
    ) -> (usize, Vec<(u8, &'a Path)>) {
        let mut matches = Vec::new();
        for (i, (path, key)) in self.files.iter().enumerate() {
            if let Some(score) = query.score(key)
                && !exclude.contains(path.as_path())
            {
                matches.push((score, i));
            }
        }
        let total = matches.len();
        if matches.len() > limit {
            matches.select_nth_unstable(limit);
            matches.truncate(limit);
        }
        matches.sort_unstable();
        (
            total,
            matches
                .into_iter()
                .map(|(score, i)| (score, self.files[i].0.as_path()))
                .collect(),
        )
    }
}

fn normalize(text: &str) -> String {
    text.replace('\\', "/").to_lowercase()
}

pub(crate) struct FileQuery {
    text: String,
    words: Vec<String>,
}

impl FileQuery {
    pub fn new(text: &str) -> Self {
        let text = normalize(text.trim());
        let mut words: Vec<_> = text.split_whitespace().map(str::to_owned).collect();
        words.sort_unstable();
        words.dedup();
        Self { text, words }
    }

    pub fn rank(&self, text: &str) -> Option<u8> {
        self.score(&normalize(text))
    }

    fn score(&self, key: &str) -> Option<u8> {
        if self.text.is_empty() {
            return Some(0);
        }
        let name = key.rsplit('/').next().unwrap_or(key);
        if self.text == key || self.text == name {
            Some(0)
        } else if name
            .rsplit_once('.')
            .is_some_and(|(stem, _)| stem == self.text)
        {
            Some(1)
        } else if name.starts_with(&self.text) {
            Some(2)
        } else if name.contains(&self.text) {
            Some(3)
        } else if key.contains(&self.text) {
            Some(4)
        } else if self.words.first().is_some_and(|first| *first != self.text)
            && self.words.iter().all(|part| key.contains(part))
        {
            Some(5)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_names_before_paths_ignores_case_and_does_not_read_file_contents() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let folder = root.join("Rust 中文");
        std::fs::create_dir(&folder).unwrap();
        for path in [
            folder.join("指南.md"),
            root.join("myRust.md"),
            root.join("Rustacean.md"),
            root.join("RUST.md"),
        ] {
            std::fs::write(path, "secret text").unwrap();
        }
        let index = FileIndex::new(&Workspace::open(root.to_owned()).unwrap());
        let empty = HashSet::new();
        let (total, items) = index.search(&FileQuery::new("rust"), &empty, 3);
        assert_eq!(total, 4);
        assert_eq!(
            items
                .iter()
                .map(|(_, path)| path.file_name().unwrap().to_str().unwrap())
                .collect::<Vec<_>>(),
            ["RUST.md", "Rustacean.md", "myRust.md"]
        );
        let skip = HashSet::from([Cow::Borrowed(items[0].1)]);
        assert_eq!(index.search(&FileQuery::new(""), &skip, 2).0, 3);
        for term in [r"rUsT 中文\指南", "指南 rust", "中文/指"] {
            assert_eq!(
                index.search(&FileQuery::new(term), &empty, 10).1[0].1,
                folder.join("指南.md")
            );
        }
        assert_eq!(
            index.search(&FileQuery::new("secret text"), &empty, 10).0,
            0
        );
        assert_eq!(
            index.search(&FileQuery::new("rust"), &empty, 0),
            (4, vec![])
        );
    }
}
