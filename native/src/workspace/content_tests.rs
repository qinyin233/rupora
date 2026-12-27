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
    let stale = Request::capture("stored", false, &files, &docs, active);
    let request = Request::capture("draft", false, &files, &docs, active);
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
        collect(Request::capture("draft", true, &files, &docs, active))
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
    let all = collect(Request::capture("汉字", false, &files, &[], None));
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
        let all = collect(Request::capture(term, false, &Arc::default(), &[doc], None));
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
    let request = |query: &str| Request::capture(query, false, &Arc::default(), &docs, None);
    let found = collect(request("文"));
    assert_eq!(found.hits.len(), LIMIT);
    assert!(found.progress.limited);
    assert_eq!(found.hits.last().unwrap().selection, LIMIT - 1..LIMIT);
    let mut worker = Worker::default();
    for bad in ["", "\n", &"字".repeat(MAX_QUERY + 1)] {
        assert!(worker.start(request(bad), || {}).is_err());
    }
    let (send, receive) = mpsc::channel();
    worker
        .start(request("文"), move || {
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
    worker.start(request("missing"), || {}).unwrap();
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
    let all = collect(Request::capture("hit", false, &files, &[], None));
    assert!(all.hits.is_empty());
    assert_eq!(all.progress.skipped, 1);
}
