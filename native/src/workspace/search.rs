//! Quick Open searches names and relative paths only. Build normalized search
//! keys alongside directory enumeration so typing never reads the filesystem.
use super::{Workspace, WorkspaceEntry};
use indexmap::IndexMap;
use std::{
    borrow::Cow,
    collections::HashSet,
    path::{Path, PathBuf},
};

#[derive(Debug, Default)]
pub(crate) struct FileIndex {
    // Keys remain exact filesystem paths, in scan order. Only the search text is folded.
    files: IndexMap<PathBuf, FileKey>,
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

    /// Use the same normalized relative path as Quick Open. An open
    /// document can be outside the last scan or newly saved under the root.
    pub(super) fn matches_path(&self, path: &Path, query: &FileQuery) -> bool {
        if let Some(key) = self.files.get(path) {
            return query.score(key).is_some();
        }
        let relative = self
            .roots
            .as_ref()
            .and_then(|(_, root)| path.strip_prefix(root).ok())
            .unwrap_or(path);
        query.rank(&relative.to_string_lossy()).is_some()
    }

    pub(super) fn paths(&self) -> impl Iterator<Item = &Path> {
        self.files.keys().map(PathBuf::as_path)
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
                self.files.insert(
                    entry.path.clone(),
                    FileKey::new(&relative.to_string_lossy()),
                );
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
        // Resolve the few open or recent paths once, instead of hashing every match.
        let mut skipped: Vec<_> = exclude
            .iter()
            .filter_map(|p| self.files.get_index_of(p.as_ref()))
            .collect();
        skipped.sort_unstable_by(|a, b| b.cmp(a));
        let count = self.files.len() - skipped.len();
        let candidates = self.files.iter().enumerate().filter_map(|(i, file)| {
            if skipped.last() == Some(&i) {
                skipped.pop();
                None
            } else {
                Some(file)
            }
        });
        if query.text.is_empty() {
            return (
                count,
                candidates
                    .take(limit)
                    .map(|(path, _)| (0, path.as_path()))
                    .collect(),
            );
        }
        let mut total = 0;
        // One bounded bucket per score, in stable directory order. A better match
        // can still appear at the end of a 20,000-entry workspace.
        let mut best: [Vec<&Path>; 6] = Default::default();
        for (path, key) in candidates {
            if let Some(score) = query.score(key) {
                total += 1;
                let bucket = &mut best[score as usize];
                if bucket.len() < limit {
                    bucket.push(path);
                }
            }
        }
        let hits = (0u8..)
            .zip(best)
            .flat_map(|(rank, paths)| paths.into_iter().map(move |p| (rank, p)))
            .take(limit)
            .collect();
        (total, hits)
    }
}

// Compose canonically equivalent names after lowercasing without changing
// the paths used to open files, including case-sensitive siblings.
fn normalize(text: &str) -> String {
    use unicode_normalization::{IsNormalized, UnicodeNormalization, is_nfc_quick};
    let lower = if text.contains('\\') {
        text.replace('\\', "/").to_lowercase()
    } else {
        text.to_lowercase()
    };
    if is_nfc_quick(lower.chars()) == IsNormalized::Yes {
        lower
    } else {
        lower.nfc().collect()
    }
}

#[derive(Debug)]
struct FileKey {
    text: String,
    name_start: usize,
}

impl FileKey {
    fn new(path: &str) -> Self {
        let text = normalize(path);
        let name_start = text.rfind('/').map_or(0, |n| n + 1);
        Self { text, name_start }
    }
}

pub(crate) struct FileQuery {
    text: String,
    words: Vec<String>,
    includes_separator: bool,
}

impl FileQuery {
    pub fn new(text: &str) -> Self {
        let text = normalize(text.trim());
        let mut words: Vec<_> = text.split_whitespace().map(str::to_owned).collect();
        words.sort_unstable();
        words.dedup();
        let includes_separator = text.contains('/');
        Self {
            text,
            words,
            includes_separator,
        }
    }

    /// The byte offset of a useful excerpt in the *original* label. Case
    /// conversion and NFC may change byte counts, even before the match.
    pub fn matching_grapheme(&self, label: &str) -> Option<usize> {
        use unicode_segmentation::UnicodeSegmentation;

        if self.text.is_empty() {
            return None;
        }
        let key = normalize(label);
        let at = key.rfind(&self.text).or_else(|| {
            self.words
                .iter()
                .flat_map(|word| word.split('/'))
                .filter(|word| !word.is_empty())
                .filter_map(|word| key.rfind(word))
                .max()
        })?;
        let (index, _) = key
            .grapheme_indices(true)
            .enumerate()
            .take_while(|(_, (start, _))| *start <= at)
            .last()?;
        label
            .grapheme_indices(true)
            .nth(index)
            .map(|(byte, _)| byte)
    }

    pub fn rank(&self, text: &str) -> Option<u8> {
        if self.text.is_empty() {
            return Some(0);
        }
        self.score(&FileKey::new(text))
    }

    fn score(&self, key: &FileKey) -> Option<u8> {
        let (dir, name) = key.text.split_at(key.name_start);
        // A term without a separator cannot straddle a directory boundary.
        let path = if self.includes_separator {
            key.text.as_str()
        } else {
            dir
        };
        if self.text == key.text || self.text == name {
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
        } else if path.contains(&self.text) {
            Some(4)
        } else if self.words.first().is_some_and(|first| *first != self.text)
            && self.words.iter().all(|part| key.text.contains(part))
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

    fn virtual_index(names: impl IntoIterator<Item = String>) -> FileIndex {
        let root = Path::new("workspace");
        let entries = names
            .into_iter()
            .map(|name| WorkspaceEntry {
                path: root.join(&name),
                name,
                children: vec![],
                is_dir: false,
            })
            .collect();
        FileIndex::new(&Workspace {
            root: root.to_owned(),
            entries,
            truncated: false,
            skipped_directories: 0,
        })
    }

    #[test]
    fn matching_offsets_use_the_original_graphemes_even_after_normalization() {
        let label = "İ Cafe\u{301}·👩‍💻·湖岸.md";
        for (query, expected) in [
            ("CAFÉ", "Cafe"),
            ("💻", "👩"),
            ("café 岸", "岸"),
            ("笔记/湖岸", "湖岸"),
        ] {
            assert_eq!(
                FileQuery::new(query).matching_grapheme(label),
                label.find(expected),
                "{query}"
            );
        }
        assert!(FileQuery::new("  ").matching_grapheme(label).is_none());
        assert!(FileQuery::new("其他").matching_grapheme(label).is_none());
    }

    #[test]
    fn canonically_equivalent_queries_retain_distinct_original_paths() {
        let names = ["Café.md", "Cafe\u{301}.md", "cafe.md"];
        let index = virtual_index(names.map(str::to_owned));
        let paths: Vec<_> = index.paths().collect();
        assert_eq!(paths.len(), names.len());
        for text in ["CAFÉ", "cafe\u{301}"] {
            let query = FileQuery::new(text);
            assert_eq!(query.rank(names[0]), Some(1));
            assert_eq!(query.rank(names[1]), Some(1));
            assert_eq!(
                index.search(&query, &HashSet::new(), 3),
                (2, vec![(1, paths[0]), (1, paths[1])])
            );
            let exclude = HashSet::from([Cow::Borrowed(paths[1])]);
            assert_eq!(index.search(&query, &exclude, 3), (1, vec![(1, paths[0])]));
        }
    }

    #[test]
    fn limited_search_preserves_total_rank_and_scan_order_after_exclusions() {
        let index = virtual_index(
            (0..600).map(|n| format!("春季/{n} 周报.md")).chain(
                [
                    "周报/目录.md",
                    "周报.md",
                    "夏季/周报.md",
                    "无关.md",
                    "周报2026.md",
                ]
                .map(str::to_owned),
            ),
        );
        let skip: HashSet<_> = index
            .paths()
            .step_by(7)
            .chain([Path::new("outside/周报.md")])
            .map(Cow::Borrowed)
            .collect();
        for term in ["", "周报", "周报.md", "春季 30", "春季/20", "缺失"] {
            let q = FileQuery::new(term);
            let mut all: Vec<_> = index
                .paths()
                .filter(|path| !skip.contains(*path))
                .filter_map(|path| {
                    let relative = path.strip_prefix("workspace").unwrap();
                    q.rank(&relative.to_string_lossy())
                        .map(|score| (score, path))
                })
                .collect();
            all.sort_by_key(|(score, _)| *score);
            for limit in [0, 1, 2, 50, 800, usize::MAX] {
                let (count, hits) = index.search(&q, &skip, limit);
                assert_eq!(count, all.len(), "{term} {limit}");
                assert_eq!(hits, &all[..limit.min(all.len())], "{term} {limit}");
            }
        }
    }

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
