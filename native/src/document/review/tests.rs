use super::*;
use tempfile::tempdir;

fn inspect(doc: &Document) -> Review {
    Target::capture(doc)
        .unwrap()
        .request(doc, &Operation::Merge)
        .unwrap()
        .read()
        .unwrap()
}

fn local(doc: &mut Document, source: &str) {
    doc.edit(EditKind::Other, None, |text| {
        *text = source.to_owned();
        None
    });
}

#[test]
fn accept_updates_the_baseline_but_never_writes_and_can_be_undone() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("随笔.md");
    fs::write(&path, "# 风\n\n记录\n\n尾声").unwrap();
    let mut doc = Document::open(&path).unwrap();
    let original = "# 风\n\n霜降🙂\n\n尾声";
    local(&mut doc, original);
    let stamp = doc.snapshot_token();
    let current = Target::capture(&doc).unwrap();
    let disk = "# 北风\r\n\r\n记录\r\n\r\n尾声";
    fs::write(&path, disk).unwrap();
    let review = inspect(&doc);
    assert_eq!(review.conflicts(), 0);
    assert_eq!(review.encoding(), ("UTF-8", "CRLF"));
    assert!(current.current(&doc));
    let prepared = review.prepare(&[]).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), disk);
    let selection = EditSelection::new(Some(5..7), true);
    let after = prepared.install(&mut doc, selection.clone()).unwrap();
    assert_ne!(doc.snapshot_token(), stamp);
    assert!(!current.current(&doc));
    assert_eq!(doc.content, "# 北风\n\n霜降🙂\n\n尾声");
    assert!(!doc.derived_state_is_stale());
    assert!(doc.dirty && doc.lock.is_some());
    assert!(!doc.has_external_changes().unwrap());
    assert_eq!(doc.undo_selection(), Some(selection));
    assert_eq!(doc.content, original);
    assert_eq!(doc.redo().unwrap().selection, after.range);
    assert_eq!(fs::read_to_string(&path).unwrap(), disk);
    doc.save(false).unwrap();
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "# 北风\r\n\r\n霜降🙂\r\n\r\n尾声"
    );
}

#[test]
fn conflicting_sources_reject_partial_choices_and_preserve_the_manual_decoder() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("古诗.md");
    let encode = |s: &str| GBK.encode(s).0.into_owned();
    fs::write(&path, encode("原文\r\n间隔\r\n诗词")).unwrap();
    let mut doc = *codec::Preview::read(path.clone(), Some(TextEncoding::Legacy(GBK)))
        .unwrap()
        .prepare(false)
        .unwrap();
    local(&mut doc, "本地\n间隔\n题词");
    let disk = encode("风雨\r\n间隔\r\n新诗");
    fs::write(&path, &disk).unwrap();
    let review = inspect(&doc);
    assert_eq!(review.conflicts(), 2);
    assert_eq!(review.sides(1), Some(("题词", "诗词", "新诗")));
    assert!(review.prepare(&[Some(Side::Disk), None]).is_err());
    assert_eq!(doc.content, "本地\n间隔\n题词");
    let prepared = inspect(&doc)
        .prepare(&[Some(Side::Disk), Some(Side::Both)])
        .unwrap();
    prepared.install(&mut doc, None).unwrap();
    assert_eq!(doc.content, "风雨\n间隔\n题词\n新诗");
    assert_eq!(doc.encoding_choice(), 2);
    assert_eq!(fs::read(&path).unwrap(), disk);
    doc.save(false).unwrap();
    assert_eq!(
        fs::read(path).unwrap(),
        encode("风雨\r\n间隔\r\n题词\r\n新诗")
    );
}

#[test]
fn equal_size_and_timestamp_rewrites_and_returning_to_same_text_expire_the_review() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("a.md");
    fs::write(&path, "a").unwrap();
    let mut doc = Document::open(&path).unwrap();
    local(&mut doc, "b");
    fs::write(&path, "c").unwrap();
    let reviewed = inspect(&doc);
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    fs::write(&path, "d").unwrap();
    OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert!(matches!(reviewed.prepare(&[Some(Side::Local)]),Err(error) if error==STALE));
    let older = inspect(&doc).prepare(&[Some(Side::Disk)]).unwrap();
    local(&mut doc, "e");
    doc.undo().unwrap();
    assert_eq!(doc.content, "b");
    assert_eq!(older.install(&mut doc, None), Err(CHANGED));
    let prepared = inspect(&doc).prepare(&[Some(Side::Disk)]).unwrap();
    doc.save_as(dir.path().join("copy.md"), false).unwrap();
    assert_eq!(prepared.install(&mut doc, None), Err(CHANGED));
    assert_eq!(doc.content, "b");
    assert_eq!(fs::read(&path).unwrap(), b"d");
}

#[test]
fn same_content_acceptance_does_not_discard_existing_undo_or_fake_a_new_edit() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("a.md");
    fs::write(&path, "a").unwrap();
    let mut doc = Document::open(&path).unwrap();
    local(&mut doc, "b");
    fs::write(&path, "b").unwrap();
    let review = inspect(&doc);
    assert_eq!(review.changes.as_ref().unwrap().hunks.len(), 0);
    review
        .prepare(&[])
        .unwrap()
        .install(&mut doc, None)
        .unwrap();
    assert!(!doc.dirty);
    doc.undo().unwrap();
    assert_eq!(doc.content, "a");
    assert!(doc.dirty);
}

#[test]
fn near_total_rewrites_offer_whole_file_choices_without_guessing_an_alignment() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("a.md");
    fs::write(&path, "原文\n".repeat(12000)).unwrap();
    let mut doc = Document::open(&path).unwrap();
    local(&mut doc, &"本地\n".repeat(12000));
    let disk = "外部\n".repeat(12000);
    fs::write(&path, &disk).unwrap();
    let review = inspect(&doc);
    assert!(review.whole());
    assert!(review.changes.is_none());
    assert_eq!(review.conflicts(), 1);
    assert!(review.prepare(&[Some(Side::Both)]).is_err());
    inspect(&doc)
        .prepare(&[Some(Side::Disk)])
        .unwrap()
        .install(&mut doc, None)
        .unwrap();
    assert_eq!(doc.content, disk);
    assert!(!doc.dirty);
    doc.undo().unwrap();
    assert_eq!(doc.content, "本地\n".repeat(12000));
}

#[test]
fn a_reply_delayed_by_a_hidden_window_revalidates_the_same_file() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("a.md");
    fs::write(&path, "旧").unwrap();
    let mut doc = Document::open(&path).unwrap();
    local(&mut doc, "新");
    fs::write(&path, "影").unwrap();
    let mut prepared = inspect(&doc).prepare(&[Some(Side::Disk)]).unwrap();
    prepared.checked -= Duration::from_secs(5);
    assert!(prepared.needs_recheck());
    fs::write(&path, "变").unwrap();
    assert_eq!(prepared.recheck(), Err(STALE.into()));
    assert_eq!(doc.content, "新");
    assert!(doc.has_external_changes().unwrap());
}

#[test]
fn a_missing_recovery_target_can_be_reviewed_when_it_returns() {
    let dir = tempdir().unwrap();
    let path = canonical_save_target(&dir.path().join("原稿.md")).unwrap();
    let mut doc = Document::recover(
        Some(path.clone()),
        "旧稿补充".into(),
        Some("旧稿".into()),
        None,
        None,
        1,
    )
    .document;
    assert!(doc.file_fingerprint.is_none() && doc.lock.is_some());
    fs::write(&path, "找回的版本").unwrap();
    let preview = inspect(&doc);
    assert_eq!(preview.conflicts(), 1);
    preview
        .prepare(&[Some(Side::Local)])
        .unwrap()
        .install(&mut doc, None)
        .unwrap();
    assert!(doc.dirty && !doc.has_external_changes().unwrap());
    assert_eq!(doc.content, "旧稿补充");
    assert_eq!(doc.saved_content.as_str(), "找回的版本");
    assert_eq!(fs::read_to_string(path).unwrap(), "找回的版本");
}

#[test]
fn a_relink_target_rewritten_during_review_is_not_adopted() {
    let dir = tempdir().unwrap();
    let old = dir.path().join("old.md");
    let moved = dir.path().join("moved.md");
    fs::write(&old, "source").unwrap();
    let mut doc = Document::open(&old).unwrap();
    local(&mut doc, "draft");
    fs::rename(&old, &moved).unwrap();
    let target = Target::capture(&doc).unwrap();
    let review = target
        .request(&doc, &Operation::Relink(moved.clone()))
        .unwrap()
        .read()
        .unwrap();
    assert!(Document::open(&moved).is_err());
    fs::write(&moved, "edited").unwrap();
    assert!(matches!(review.prepare(&[]),Err(e) if e==STALE));
    assert_eq!(doc.content, "draft");
    assert!(target.current(&doc));
    assert!(Document::open(&moved).is_ok());
}

#[cfg(unix)]
#[test]
fn a_redirected_alias_cannot_relink_to_an_unreviewed_file() {
    use std::os::unix::fs::symlink;
    let dir = tempdir().unwrap();
    let [old, a, b, alias] = ["old", "a", "b", "alias"].map(|s| dir.path().join(s));
    for path in [&old, &a, &b] {
        fs::write(path, "unchanged").unwrap();
    }
    let doc = Document::open(&old).unwrap();
    symlink(&a, &alias).unwrap();
    let review = Target::capture(&doc)
        .unwrap()
        .request(&doc, &Operation::Relink(alias.clone()))
        .unwrap()
        .read()
        .unwrap();
    fs::remove_file(&alias).unwrap();
    symlink(&b, &alias).unwrap();
    assert!(matches!(review.prepare(&[]),Err(e) if e==STALE));
    assert!(Document::open(old).is_err());
    assert!(Document::open(a).is_ok());
    assert!(Document::open(b).is_ok());
}
