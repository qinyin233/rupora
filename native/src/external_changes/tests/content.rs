use super::*;

fn set_modified(path: &Path, modified: std::time::SystemTime) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), modified);
}

fn rewrite_preserving_stamp(path: &Path, text: &str) {
    let before = fs::metadata(path).unwrap();
    assert_eq!(before.len(), text.len() as u64);
    fs::write(path, text).unwrap();
    set_modified(path, before.modified().unwrap());
}

#[test]
fn identical_metadata_does_not_hide_a_clean_or_dirty_rewrite() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = DocumentSession::default();
    let clean = dir.path().join("清晨.md");
    let dirty = dir.path().join("黄昏.md");
    let first = open(&mut session, &clean, "山。🙂\r\n");
    let second = open(&mut session, &dirty, "山。🙂\r\n");
    edit(&mut session, second, "新山。🙂\n");
    let local = session.get(second).unwrap().snapshot();
    let now = Instant::now();
    let mut changes = ExternalChanges::new(now);
    assert!(changes.scan(&mut session, now + SCAN_INTERVAL).is_empty());
    for path in [&clean, &dirty] {
        rewrite_preserving_stamp(path, "湖。🙂\r\n");
    }
    let events = changes.scan(&mut session, now + SCAN_INTERVAL * 2);
    assert_eq!(events.len(), 2);
    assert_eq!(session.get(first).unwrap().content, "湖。🙂\n");
    assert!(!session.get(first).unwrap().dirty);
    assert_eq!(session.get(second).unwrap().snapshot(), local);
    assert!(changes.has_conflict(second));
    assert_eq!(session.active_id(), Some(second));
    assert!(
        changes
            .scan(&mut session, now + SCAN_INTERVAL * 3)
            .is_empty()
    );
    assert!(changes.has_conflict(second));
    rewrite_preserving_stamp(&dirty, "山。🙂\r\n");
    assert!(
        changes
            .scan(&mut session, now + SCAN_INTERVAL * 4)
            .is_empty()
    );
    assert!(!changes.has_conflict(second));
    assert_eq!(session.get(second).unwrap().snapshot(), local);
}

#[test]
fn a_byte_order_change_cannot_hide_behind_identical_normalized_text() {
    use crate::document::TextEncoding;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unicode.md");
    let text = "\u{feff}山。🙂\r\n";
    let le: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let be: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
    fs::write(&path, &le).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let mut session = DocumentSession::default();
    let id = session.insert(Document::open(&path).unwrap());
    assert_eq!(session.get(id).unwrap().encoding, TextEncoding::Utf16Le);
    fs::write(&path, &be).unwrap();
    set_modified(&path, modified);
    let now = Instant::now();
    let events = ExternalChanges::new(now).scan(&mut session, now + SCAN_INTERVAL);
    assert!(
        matches!(events.as_slice(), [ExternalEvent::Reloaded {document_id, ..}] if *document_id == id)
    );
    let doc = session.get_mut(id).unwrap();
    assert_eq!(doc.content, "山。🙂\n");
    assert_eq!(doc.encoding, TextEncoding::Utf16Be);
    doc.save(false).unwrap();
    assert_eq!(fs::read(&path).unwrap(), be);
}

#[test]
fn timestamp_only_updates_preserve_identity_edits_and_history() {
    for dirty in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unchanged.md");
        let mut session = DocumentSession::default();
        let id = open(&mut session, &path, "山。🙂\r\n");
        if dirty {
            edit(&mut session, id, "新山。🙂\n");
        }
        let original = session.get(id).unwrap().snapshot();
        set_modified(
            &path,
            std::time::UNIX_EPOCH + Duration::from_secs(1700000000),
        );
        let now = Instant::now();
        let mut changes = ExternalChanges::new(now);
        assert!(changes.scan(&mut session, now + SCAN_INTERVAL).is_empty());
        assert!(!changes.has_conflict(id));
        let doc = session.get_mut(id).unwrap();
        assert_eq!(doc.snapshot(), original);
        assert!(!doc.has_external_changes().unwrap());
        if dirty {
            doc.undo().unwrap();
            assert_eq!(doc.content, "山。🙂\n");
        }
        assert_eq!(fs::read(&path).unwrap(), "山。🙂\r\n".as_bytes());
    }
}

#[test]
fn a_later_save_conflict_survives_an_in_flight_unchanged_result() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stamp.md");
    let mut session = DocumentSession::default();
    let id = open(&mut session, &path, "山。");
    edit(&mut session, id, "新山。");
    let now = Instant::now();
    let mut changes = ExternalChanges::new(now);
    changes.mark_save_conflict(id, true);
    let (tx, rx) = std::sync::mpsc::channel();
    assert!(
        changes
            .poll(&mut session, now + SCAN_INTERVAL, move || {
                let _ = tx.send(());
            })
            .is_empty()
    );
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
    rewrite_preserving_stamp(&path, "湖。");
    changes.mark_save_conflict(id, true);
    assert!(changes.scan(&mut session, now + SCAN_INTERVAL).is_empty());
    assert!(changes.has_conflict(id));
    assert!(
        changes
            .scan(&mut session, now + SCAN_INTERVAL * 2)
            .is_empty()
    );
    assert!(changes.has_conflict(id));
    rewrite_preserving_stamp(&path, "山。");
    assert!(
        changes
            .scan(&mut session, now + SCAN_INTERVAL * 3)
            .is_empty()
    );
    assert!(!changes.has_conflict(id));
}

#[test]
fn an_undo_while_a_clean_reload_is_in_flight_still_needs_review() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("in-flight.md");
    let mut session = DocumentSession::default();
    let id = open(&mut session, &path, "山。");
    rewrite_preserving_stamp(&path, "湖。");
    let pending = inspect(&session, id);
    edit(&mut session, id, "新山。");
    session.get_mut(id).unwrap().undo().unwrap();
    let now = Instant::now();
    let mut changes = ExternalChanges::new(now);
    let mut events = Vec::new();
    changes.apply(&mut session, pending, &mut events);
    assert!(changes.has_conflict(id));
    assert!(
        matches!(events.as_slice(),[ExternalEvent::Conflict { document_id,.. }] if *document_id==id)
    );
    for round in 1..=2 {
        assert!(
            changes
                .scan(&mut session, now + SCAN_INTERVAL * round)
                .is_empty()
        );
        assert!(changes.has_conflict(id));
    }
    let document = session.get_mut(id).unwrap();
    assert_eq!(document.content, "山。");
    document.redo().unwrap();
    assert_eq!(document.content, "新山。");
    assert_eq!(fs::read_to_string(path).unwrap(), "湖。");
}

#[test]
fn a_restored_file_clears_the_warning_without_consuming_redo() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("return.md");
    let mut session = DocumentSession::default();
    let id = open(&mut session, &path, "山。");
    edit(&mut session, id, "新山。");
    session.get_mut(id).unwrap().undo().unwrap();
    rewrite_preserving_stamp(&path, "湖。");
    let now = Instant::now();
    let mut changes = ExternalChanges::new(now);
    changes.scan(&mut session, now + SCAN_INTERVAL);
    assert!(changes.has_conflict(id));
    rewrite_preserving_stamp(&path, "山。");
    changes.scan(&mut session, now + SCAN_INTERVAL * 2);
    assert!(!changes.has_conflict(id));
    let doc = session.get_mut(id).unwrap();
    assert!(!doc.dirty);
    doc.redo().unwrap();
    assert_eq!(doc.content, "新山。");
}

#[test]
fn partial_reads_rotate_and_never_clear_a_known_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = DocumentSession::default();
    let big = dir.path().join("large.md");
    let small = dir.path().join("small.md");
    let mut text = "a".repeat(1024 * 1024 + 17);
    let first = open(&mut session, &big, &text);
    let second = open(&mut session, &small, "left");
    edit(&mut session, first, "keep this");
    text.pop();
    text.push('b');
    rewrite_preserving_stamp(&big, &text);
    rewrite_preserving_stamp(&small, "next");
    let now = Instant::now();
    let mut changes = ExternalChanges::new(now);
    changes.mark_save_conflict(first, true);
    assert!(changes.scan(&mut session, now + SCAN_INTERVAL).is_empty());
    assert!(changes.has_conflict(first));
    let events = changes.scan(&mut session, now + SCAN_INTERVAL * 2);
    assert!(
        matches!(events.as_slice(), [ExternalEvent::Reloaded {document_id, ..}] if *document_id == second)
    );
    assert!(changes.has_conflict(first));
    assert_eq!(session.get(second).unwrap().content, "next");
    assert_eq!(session.get(first).unwrap().content, "keep this");
    text.pop();
    text.push('a');
    rewrite_preserving_stamp(&big, &text);
    assert!(
        changes
            .scan(&mut session, now + SCAN_INTERVAL * 3)
            .is_empty()
    );
    assert!(changes.has_conflict(first));
    assert!(
        changes
            .scan(&mut session, now + SCAN_INTERVAL * 4)
            .is_empty()
    );
    assert!(!changes.has_conflict(first));
}

#[test]
fn an_intervening_missing_file_invalidates_partial_checks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.md");
    let mut session = DocumentSession::default();
    let mut text = "a".repeat(1024 * 1024 + 1);
    let id = open(&mut session, &path, &text);
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    edit(&mut session, id, "keep this");
    let now = Instant::now();
    let mut changes = ExternalChanges::new(now);
    assert!(changes.scan(&mut session, now + SCAN_INTERVAL).is_empty());
    fs::remove_file(&path).unwrap();
    changes.scan(&mut session, now + SCAN_INTERVAL * 2);
    assert!(changes.missing(id));
    text.replace_range(..1, "b");
    fs::write(&path, &text).unwrap();
    set_modified(&path, modified);
    changes.scan(&mut session, now + SCAN_INTERVAL * 3);
    assert!(changes.has_conflict(id));
    assert!(!changes.missing(id));
    assert_eq!(session.get(id).unwrap().content, "keep this");
}

#[test]
fn the_file_open_budget_rotates_past_the_first_sixteen_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = DocumentSession::default();
    let ids: Vec<_> = (0..35)
        .map(|i| {
            let path = dir.path().join(format!("{i}.md"));
            let id = open(&mut session, &path, "山。");
            rewrite_preserving_stamp(&path, "湖。");
            id
        })
        .collect();
    let now = Instant::now();
    let mut changes = ExternalChanges::new(now);
    for (round, count) in [(1, 16), (2, 16), (3, 3)] {
        assert_eq!(
            changes
                .scan(&mut session, now + SCAN_INTERVAL * round)
                .len(),
            count
        );
    }
    for id in ids {
        assert_eq!(session.get(id).unwrap().content, "湖。");
    }
}
