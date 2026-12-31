use super::*;
use crate::{
    document::{EditKind, canonical_document_path},
    workspace::Workspace,
};
use std::{fs, path::Path};

fn index(root: &Path) -> Arc<FileIndex> {
    Arc::new(FileIndex::new(&Workspace::open(root.to_owned()).unwrap()))
}

fn collect(request: Request) -> Batch {
    let mut worker = Worker::default();
    worker.start(request, || {}).unwrap();
    let start = Instant::now();
    let mut all = Batch::default();
    while worker.running() {
        if let Some(batch) = worker.poll().unwrap() {
            all.hits.extend(batch.hits);
            all.progress = batch.progress;
        } else {
            assert!(start.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(1));
        }
    }
    assert!(all.progress.done);
    all
}

#[test]
fn query_changes_share_unchanged_snapshots_and_release_stale_text() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("南岸.md");
    let second = dir.path().join("北岸.md");
    fs::write(&first, "南风").unwrap();
    fs::write(&second, "北风🌊").unwrap();
    let mut docs = [
        Document::open(&first).unwrap(),
        Document::open(&second).unwrap(),
    ];
    let files = index(dir.path());
    let mut cache = TabSnapshots::default();
    let mut options = SearchOptions::default();
    let request = cache.capture("风", &options, &files, &docs, None).unwrap();
    let south = Arc::downgrade(&request.tabs[0].0);
    let north = Arc::downgrade(&request.tabs[1].0);
    assert_eq!(collect(request).hits.len(), 2);

    docs[1].commit_edit(EditKind::Other, None, None, "北风🙂".into());
    let request = cache
        .capture("北风", &options, &files, &docs, Some(docs[1].id()))
        .unwrap();
    assert!(north.upgrade().is_none());
    assert!(Arc::ptr_eq(&south.upgrade().unwrap(), &request.tabs[1].0));
    assert_eq!(request.tabs[0].0.text(), "北风🙂");
    let edited = Arc::downgrade(&request.tabs[0].0);
    assert!(collect(request).hits[0].source.dirty);

    options.file_filter = "北岸".into();
    let request = cache.capture("🙂", &options, &files, &docs, None).unwrap();
    assert!(south.upgrade().is_none());
    assert!(Arc::ptr_eq(&edited.upgrade().unwrap(), &request.tabs[0].0));
    assert_eq!(collect(request).hits[0].selection, 2..3);
    cache.clear();
    assert!(edited.upgrade().is_none());
}

#[test]
fn tabs_override_saved_text_and_untitled_drafts_take_priority() {
    let dir = tempfile::tempdir().unwrap();
    let child = dir.path().join("子文件夹");
    fs::create_dir(&child).unwrap();
    let path = child.join("在写.md");
    fs::write(&path, "stored").unwrap();
    fs::write(dir.path().join("other.txt"), "DRAFT").unwrap();
    let files = index(&child.join(".."));
    let mut docs = [Document::open(&path).unwrap(), Document::untitled(2)];
    for doc in &mut docs {
        doc.commit_edit(EditKind::Other, None, None, "草稿 Draft".into());
    }
    let active = Some(docs[1].id());
    let stale = TabSnapshots::default()
        .capture("stored", &SearchOptions::default(), &files, &docs, active)
        .unwrap();
    let request = TabSnapshots::default()
        .capture("draft", &SearchOptions::default(), &files, &docs, active)
        .unwrap();
    docs[0].commit_edit(EditKind::Other, None, None, "later".into());
    assert!(collect(stale).hits.is_empty());
    let results = collect(request);
    assert_eq!(results.progress.scanned, 3);
    assert_eq!(results.progress.matched_files, 3);
    assert_eq!(results.hits.len(), 3);
    let first = &results.hits[0];
    assert!(first.source.dirty);
    assert_eq!(first.source.title, docs[1].title());
    assert_eq!(first.selection, 3..8);
    assert_eq!(first.matched, "Draft");
    assert!(matches!(first.source.target,Target::Tab(id) if id==docs[1].snapshot_token()));
    assert!(
        matches!(results.hits[1].source.target,Target::Tab(id) if id!=docs[0].snapshot_token())
    );
    assert_eq!(results.hits[1].source.folder, "子文件夹");
    assert_eq!(results.hits[2].matched, "DRAFT");
    assert!(
        collect(
            TabSnapshots::default()
                .capture(
                    "draft",
                    &SearchOptions {
                        match_case: true,
                        ..Default::default()
                    },
                    &files,
                    &docs,
                    active
                )
                .unwrap()
        )
        .hits
        .is_empty()
    );
}

#[test]
fn search_uses_the_document_decoder_and_does_not_claim_or_write_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let text = "标题\r\n前汉字后\r汉字";
    let utf16: Vec<_> = std::iter::once(0xfeffu16)
        .chain(text.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    let gbk = encoding_rs::GBK.encode(text).0;
    for (name, bytes) in [
        ("a.md", utf16.as_slice()),
        ("b.mkd", &gbk),
        ("c.txt", text.as_bytes()),
    ] {
        fs::write(root.join(name), bytes).unwrap();
    }
    fs::write(root.join("bad.md"), [0xef, 0xbb, 0xbf, 0xfe]).unwrap();
    fs::write(root.join("ignored.rs"), text).unwrap();
    let locked = Document::open(root.join("a.md")).unwrap();
    let files = index(root);
    let all = collect(
        TabSnapshots::default()
            .capture("汉字", &SearchOptions::default(), &files, &[], None)
            .unwrap(),
    );
    assert_eq!(all.progress.skipped, 1);
    assert_eq!(all.progress.scanned, 3);
    assert_eq!(all.hits.len(), 6);
    for chunk in all.hits.chunks_exact(2) {
        let a = &chunk[0];
        let b = &chunk[1];
        assert_eq!((a.line, a.column, a.selection.clone()), (2, 2, 4..6));
        assert_eq!((b.line, b.column, b.selection.clone()), (3, 1, 8..10));
        assert_eq!((&*a.before, &*a.matched, &*a.after), ("前", "汉字", "后"));
        let Target::File(path, fingerprint) = &a.source.target else {
            panic!()
        };
        if a.source.title == "a.md" {
            assert!(locked.matches_file(fingerprint));
        } else {
            assert!(Document::open(path).unwrap().matches_file(fingerprint));
        }
    }
    assert_eq!(fs::read(root.join("b.mkd")).unwrap(), gbk.as_ref());
    let mut budget = 4;
    assert!(document::read_text(&root.join("bad.md"), &mut budget).is_err());
    assert_eq!(budget, 0);
    assert!(document::read_text(&root.join("a.md"), &mut budget).is_err());
}

#[test]
fn path_and_tab_filters_apply_before_snapshots_reads_and_result_limits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let sub = root.join("资料");
    fs::create_dir(&sub).unwrap();
    let current = sub.join("Cafe\u{301}.md");
    fs::write(&current, "旧文 hit").unwrap();
    fs::write(sub.join("café.txt"), "第二份 hit").unwrap();
    fs::write(root.join("café.md"), "hit ".repeat(LIMIT + 1)).unwrap();
    let missing = root.join("gone.md");
    fs::write(&missing, "hit").unwrap();
    let files = index(root);
    fs::remove_file(&missing).unwrap();
    let mut docs = [Document::open(&current).unwrap(), Document::untitled(1)];
    docs[0].commit_edit(EditKind::Other, None, None, "已改 hit".into());
    docs[1].commit_edit(EditKind::Other, None, None, "hit ".repeat(LIMIT + 1));
    let request = |filter: &str, open_only: bool| {
        let options = SearchOptions {
            file_filter: filter.to_owned(),
            open_only,
            ..Default::default()
        };
        TabSnapshots::default()
            .capture("hit", &options, &files, &docs, Some(docs[1].id()))
            .unwrap()
    };

    let filtered = request("CAFÉ 资料", false);
    assert_eq!(filtered.tabs.len(), 1);
    let batch = collect(filtered);
    assert_eq!(batch.progress.scanned, 2);
    assert_eq!(batch.progress.skipped, 0);
    assert_eq!(batch.hits.len(), 2);
    assert!(!batch.progress.limited);
    assert!(batch.hits[0].source.dirty);
    assert_eq!(batch.hits[0].before, "已改 ");
    assert_eq!(batch.hits[1].source.title, "café.txt");

    let opened = collect(request("资料\\CAFÉ", true));
    assert_eq!(opened.progress.scanned, 1);
    assert_eq!(opened.hits.len(), 1);
    assert!(matches!(opened.hits[0].source.target, Target::Tab(_)));
    let gone = collect(request("gone", true));
    assert_eq!((gone.progress.scanned, gone.progress.skipped), (0, 0));
    let draft = collect(request("未命名", false));
    assert_eq!(draft.progress.scanned, 1);
    assert!(draft.progress.limited);
    assert!(draft.hits[0].source.dirty);
}

#[test]
fn filters_handle_tabs_added_after_scanning_and_reject_invalid_input() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("新稿");
    fs::create_dir(&sub).unwrap();
    let files = index(dir.path());
    let path = sub.join("章节.md");
    fs::write(&path, "春天").unwrap();
    let docs = [Document::open(&path).unwrap()];
    let request = |filter: &str| {
        let options = SearchOptions {
            file_filter: filter.to_owned(),
            ..Default::default()
        };
        TabSnapshots::default().capture("春天", &options, &files, &docs, None)
    };
    for filter in ["", "  ", "新稿/章", "章 新稿"] {
        assert_eq!(collect(request(filter).unwrap()).hits.len(), 1);
    }
    for bad in ["换\n行", "换\r行", &"字".repeat(MAX_QUERY + 1)] {
        assert!(request(bad).is_err());
    }
}

#[test]
fn search_windows_preserve_unicode_locations_and_non_overlapping_results() {
    for term in ["abc汉字", "春天", "a", "aaaa", "🌷ABCDEK", "e\u{301}"] {
        let mut doc = Document::untitled(1);
        let text = format!(
            "📁前言\n{}{}{}",
            "x".repeat(STEP - 14),
            term.repeat(3),
            "\n备注"
        );
        doc.commit_edit(EditKind::Other, None, None, text.clone());
        let all = collect(
            TabSnapshots::default()
                .capture(
                    term,
                    &SearchOptions::default(),
                    &Arc::default(),
                    &[doc],
                    None,
                )
                .unwrap(),
        );
        assert_eq!(all.hits.len(), 3, "{term}");
        for (hit, pos) in all.hits.iter().zip(text.match_indices(term)) {
            let chars = text[..pos.0].chars().count();
            assert_eq!(hit.selection, chars..chars + term.chars().count());
            assert_eq!((hit.line, hit.column), (2, chars - 3));
            assert!(hit.before.chars().count() <= 32);
            assert!(!hit.after.contains('\n'));
        }
    }
}

#[test]
fn search_limits_are_explicit_and_cancelled_batches_do_not_escape() {
    let mut doc = Document::untitled(1);
    doc.commit_edit(EditKind::Other, None, None, "文".repeat(LIMIT + 1));
    let docs = [doc];
    let request = |query: &str| {
        TabSnapshots::default().capture(
            query,
            &SearchOptions::default(),
            &Arc::default(),
            &docs,
            None,
        )
    };
    let found = collect(request("文").unwrap());
    assert_eq!(found.hits.len(), LIMIT);
    assert!(found.progress.limited);
    assert_eq!(found.hits.last().unwrap().selection, LIMIT - 1..LIMIT);
    let mut worker = Worker::default();
    for bad in ["", "\n", &"字".repeat(MAX_QUERY + 1)] {
        assert!(request(bad).is_err());
    }
    let (send, receive) = mpsc::channel();
    worker
        .start(request("文").unwrap(), move || {
            let _ = send.send(());
        })
        .unwrap();
    receive.recv_timeout(Duration::from_secs(10)).unwrap();
    worker.cancel();
    let start = Instant::now();
    while worker.running() {
        assert!(worker.poll().unwrap().is_none());
        assert!(start.elapsed() < Duration::from_secs(10));
        thread::yield_now();
    }
    worker.start(request("missing").unwrap(), || {}).unwrap();
    while worker.running() {
        if let Some(batch) = worker.poll().unwrap() {
            assert!(batch.hits.is_empty());
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        thread::yield_now();
    }
}

#[test]
fn removed_and_redirected_files_are_skipped_since_the_index_was_built() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.md");
    fs::write(&path, "hit").unwrap();
    let files = index(dir.path());
    assert_eq!(
        files.resolve(&path),
        Some(canonical_document_path(&path).unwrap())
    );
    fs::remove_file(&path).unwrap();
    let other = tempfile::tempdir().unwrap();
    let outside = other.path().join("external.md");
    fs::write(&outside, "hit").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &path).unwrap();
    #[cfg(windows)]
    let _ = std::os::windows::fs::symlink_file(&outside, &path);
    let all = collect(
        TabSnapshots::default()
            .capture("hit", &SearchOptions::default(), &files, &[], None)
            .unwrap(),
    );
    assert!(all.hits.is_empty());
    assert_eq!(all.progress.skipped, 1);
}
