use super::*;
use crate::recovery::RecoveryStore;

#[test]
fn a_conflict_keeps_the_exact_draft_and_ancestor_through_repeated_restarts() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("西堤.md");
    let snapshot = tmp.path().join("recovery.json");
    let base = "河岸\n\n# 白鹭\n\n两只\n";
    let local = "河畔\n\n# 白鹭\n\n五只🕊️\n";
    let disk = "河岸\n\n# 白鹭\n\n三只\n";
    fs::write(&path, base).unwrap();
    {
        let mut doc = Document::open(&path).unwrap();
        doc.content = local.into();
        doc.update_after_edit();
        RecoveryStore::at(snapshot.clone()).save(&[doc]).unwrap();
    }
    fs::write(&path, disk).unwrap();
    for n in 0..3 {
        let store = RecoveryStore::at(snapshot.clone());
        let entry = store.load().unwrap().pop().unwrap();
        assert_eq!(entry.content, local);
        assert_eq!(entry.base_content.as_deref(), Some(base));
        let outcome = Document::recover_with(
            entry.path,
            entry.content,
            entry.base_content,
            entry.encoding.as_deref(),
            entry.line_ending.as_deref(),
            1,
            ConflictHandling::Review,
        );
        assert_eq!(outcome.conflicts, 1, "restart {n}");
        let mut doc = outcome.document;
        assert_eq!(doc.content, local);
        assert!(doc.dirty && doc.has_external_changes().unwrap());
        assert_eq!(doc.recovery_base_content(), base);
        assert!(doc.save(false).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), disk);
        assert!(Document::open(&path).is_err());
        store.save(&[doc]).unwrap();
    }
}

fn recover(path: &Path, base: &str, local: &str, disk: &str) -> RecoveryOutcome {
    fs::write(path, disk).unwrap();
    Document::recover_with(
        Some(path.into()),
        local.into(),
        Some(base.into()),
        None,
        None,
        1,
        ConflictHandling::Review,
    )
}

#[test]
fn unreconciled_drafts_cannot_overwrite_the_file_via_worker_and_can_be_saved_as_copies() {
    use super::saving::{SaveError, SaveJob};
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("复原.md");
    let mut doc = recover(&path, "原文", "草稿", "新版本").document;
    assert!(doc.awaiting_review() && doc.external_change_hint().unwrap());
    for exists in [true, false] {
        if !exists {
            fs::remove_file(&path).unwrap();
        }
        let observed = watch::FileCheck::capture(&doc)
            .unwrap()
            .inspect()
            .reconcile(&doc);
        let expected = if exists {
            watch::Change::Modified
        } else {
            watch::Change::Missing
        };
        assert!(matches!(observed,Some(watch::Observed::Conflict(change)) if change==expected));
        let background = SaveJob::start(&doc, doc.snapshot()).unwrap();
        assert!(
            matches!(background.finish(&mut doc),Err(SaveError::Conflict{exists:flag}) if flag==exists)
        );
        assert!(doc.awaiting_review() && doc.dirty);
        assert!(doc.save(false).is_err());
        assert_eq!(path.exists(), exists);
        if exists {
            assert_eq!(fs::read_to_string(&path).unwrap(), "新版本");
        }
    }

    fs::write(&path, "再次变化").unwrap();
    assert!(doc.save_as(path.clone(), false).is_err());
    assert!(doc.awaiting_review());
    let copy = temp.path().join("草稿的副本.md");
    doc.save_as(copy.clone(), false).unwrap();
    assert!(!doc.awaiting_review() && !doc.dirty && !doc.has_external_changes().unwrap());
    assert_eq!(doc.recovery_base_content(), "草稿");
    assert_eq!(fs::read_to_string(&path).unwrap(), "再次变化");
    assert_eq!(fs::read_to_string(&copy).unwrap(), "草稿");
    assert!(Document::open(&path).is_ok());
}

#[test]
fn review_resolves_against_the_saved_ancestor_and_the_latest_disk_bytes() {
    use super::review::{Operation, Target};
    use crate::merge::plan::Side;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("清晨.md");
    let local = "新标题\n\n五只\n\n北岸";
    let mut doc = recover(&path, "标题\n\n两只\n\n北岸", local, "标题\n\n三只\n\n北岸").document;
    let disk = "标题\r\n\r\n四只\r\n\r\n西岸";
    fs::write(&path, disk).unwrap();
    let target = Target::capture(&doc).unwrap();
    let mut review = target
        .request(&doc, &Operation::Merge)
        .unwrap()
        .read()
        .unwrap();
    assert_eq!(review.conflicts(), 1);
    assert_eq!(review.sides(0), Some(("五只\n", "两只\n", "四只\n")));
    let choices = [Some(Side::Disk)];
    review.propose(&choices).unwrap();
    let merged = "新标题\n\n四只\n\n西岸";
    assert_eq!(review.comparison(true).0, merged);
    review
        .prepare(&choices)
        .unwrap()
        .install(&mut doc, Some(2..3))
        .unwrap();
    assert_eq!(doc.content, merged);
    assert!(doc.dirty && !doc.awaiting_review());
    assert_eq!(doc.recovery_base_content(), "标题\n\n四只\n\n西岸");
    assert!(!doc.external_change_hint().unwrap());
    assert_eq!(doc.undo().unwrap().selection, Some(2..3));
    assert_eq!(doc.content, local);
    assert!(!doc.awaiting_review());
    assert_eq!(fs::read_to_string(&path).unwrap(), disk);
    doc.redo().unwrap();
    doc.save(false).unwrap();
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        merged.replace('\n', "\r\n")
    );
}

#[test]
fn unrelated_changes_and_one_sided_recovery_keep_the_correct_saved_baseline() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("auto.md");
    let base = "标题\n\n原文";
    for (draft, disk, result) in [
        (base, "外部", "外部"),
        ("本地", base, "本地"),
        ("同稿", "同稿", "同稿"),
        ("新标题\n\n原文", "标题\n\n更改", "新标题\n\n更改"),
    ] {
        let outcome = recover(&path, base, draft, disk);
        assert_eq!(outcome.conflicts, 0);
        let doc = outcome.document;
        assert!(!doc.awaiting_review() && !doc.has_external_changes().unwrap());
        assert_eq!(doc.content, result);
        assert_eq!(doc.dirty, result != disk);
        assert_eq!(doc.recovery_base_content(), disk);
    }
}

#[test]
fn complete_rewrites_enter_whole_document_review_before_diffing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rewrite.md");
    let local = "本地改写\n".repeat(14_000);
    let base = "初稿\n".repeat(14_000);
    let disk = "外部改写\n".repeat(14_000);
    let outcome = recover(&path, &base, &local, &disk);
    assert_eq!(outcome.conflicts, 1);
    assert!(outcome.warning.unwrap().contains("大范围改动"));
    assert_eq!(outcome.document.content, local);
    assert_eq!(outcome.document.recovery_base_content(), base);
    assert!(outcome.document.awaiting_review());
    assert_eq!(fs::read_to_string(path).unwrap(), disk);
}

#[test]
fn recovery_preserves_a_missing_file_until_it_is_explicitly_recreated() {
    use super::saving::{SaveError, SaveJob};
    let temp = tempfile::tempdir().unwrap();
    let path = canonical_save_target(&temp.path().join("失联.md")).unwrap();
    let mut doc = Document::recover_with(
        Some(path.clone()),
        "修改".into(),
        Some("原文".into()),
        None,
        None,
        1,
        ConflictHandling::Review,
    )
    .document;
    assert!(doc.needs_recreation() && doc.has_external_changes().unwrap());
    assert_eq!(doc.recovery_base_content(), "原文");
    let scan = watch::FileCheck::capture(&doc)
        .unwrap()
        .inspect()
        .reconcile(&doc);
    assert!(matches!(
        scan,
        Some(watch::Observed::Conflict(watch::Change::Missing))
    ));
    let worker = SaveJob::start(&doc, doc.snapshot()).unwrap();
    assert!(matches!(
        worker.finish(&mut doc),
        Err(SaveError::Conflict { exists: false })
    ));
    assert!(!path.exists());
    fs::write(&path, "重新出现").unwrap();
    assert!(doc.save_as(path.clone(), false).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "重新出现");
    fs::remove_file(&path).unwrap();
    doc.save_as(path.clone(), false).unwrap();
    assert!(!doc.dirty && !doc.awaiting_review());
    assert_eq!(fs::read_to_string(&path).unwrap(), "修改");
}
