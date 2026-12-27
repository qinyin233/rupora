//! Observe the destination before rendering and verify it again after syncing
//! the temporary file. Exported PDFs can be larger than editable documents.
use std::{
    io::Read,
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::document::{DocumentLock, canonical_save_target, open_readonly_bounded, write_verified};
use sha2::{Digest, Sha256};

pub(crate) struct OutputFile {
    // Share the editor's per-path lock, including aliases and other
    // instances. Ordinary external writers are handled by the version check.
    _lock: DocumentLock,
    selected: PathBuf,
    resolved: PathBuf,
    version: Option<Version>,
}

impl OutputFile {
    pub(crate) fn capture(path: &Path) -> Result<Self, String> {
        let resolved = canonical_save_target(path)?;
        let lock = DocumentLock::acquire(&resolved)?;
        let version = version(&resolved)?;
        Ok(Self {
            _lock: lock,
            selected: path.to_owned(),
            resolved,
            version,
        })
    }

    pub(crate) fn exists(&self) -> bool {
        self.version.is_some()
    }

    pub(crate) fn write(self, bytes: &[u8]) -> Result<(), String> {
        write_verified(&self.resolved, bytes, self.version.is_some(), || {
            if canonical_save_target(&self.selected)? != self.resolved
                || version(&self.resolved)? != self.version
            {
                return Err(format!(
                    "处理期间目标文件发生变化，已保留磁盘上的版本。请检查后重试：{}",
                    self.selected.display()
                ));
            }
            Ok(())
        })
    }
}

#[derive(Eq, PartialEq)]
struct Version {
    modified: Option<SystemTime>,
    hash: [u8; 32],
}

fn version(path: &Path) -> Result<Option<Version>, String> {
    let file = match open_readonly_bounded(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("无法读取输出目标 {}：{e}", path.display())),
    };
    let meta = file
        .metadata()
        .map_err(|e| format!("无法检查输出目标 {}：{e}", path.display()))?;
    let limit = super::MAX_PDF_BYTES.max(super::MAX_HTML_EXPORT_BYTES) as u64;
    if !meta.is_file() || meta.len() > limit {
        return Err(format!(
            "输出目标不是普通文件或超过 {} MiB，请换一个文件名：{}",
            limit / 1024 / 1024,
            path.display()
        ));
    }
    // The existing file may itself be hundreds of MiB. Hash it as a stream.
    let mut hash = Sha256::new();
    let read = std::io::copy(&mut file.take(limit + 1), &mut hash)
        .map_err(|e| format!("无法校验输出目标 {}：{e}", path.display()))?;
    if read != meta.len() {
        return Err(format!("输出目标正在变化，请稍后重试：{}", path.display()));
    }
    Ok(Some(Version {
        modified: meta.modified().ok(),
        hash: hash.finalize().into(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn exports_and_documents_share_the_destination_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shared.html");
        fs::write(&path, "original").unwrap();
        let job = OutputFile::capture(&path).unwrap();
        assert!(crate::document::Document::open(&path).is_err());
        assert!(OutputFile::capture(&path).is_err());
        drop(job);
        let doc = crate::document::Document::open(&path).unwrap();
        assert!(OutputFile::capture(&path).is_err());
        assert_eq!(doc.content, "original");
        drop(doc);
        OutputFile::capture(&path).unwrap().write(b"done").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"done");
    }

    #[test]
    fn export_preserves_replaced_deleted_and_newly_created_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.html");
        let job = OutputFile::capture(&path).unwrap();
        fs::write(&path, b"notes").unwrap();
        assert!(job.write(b"export").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"notes");

        let original = fs::metadata(&path).unwrap().modified().unwrap();
        let job = OutputFile::capture(&path).unwrap();
        fs::write(&path, b"other").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(original)
            .unwrap();
        assert!(
            job.write(b"export")
                .unwrap_err()
                .contains("目标文件发生变化")
        );
        assert_eq!(fs::read(&path).unwrap(), b"other");

        let job = OutputFile::capture(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(job.write(b"export").is_err());
        assert!(!path.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn export_replaces_only_unchanged_files_and_rejects_oversized_targets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("paper.pdf");
        OutputFile::capture(&path).unwrap().write(b"one").unwrap();
        OutputFile::capture(&path).unwrap().write(b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(super::super::MAX_PDF_BYTES as u64 + 1)
            .unwrap();
        assert!(OutputFile::capture(&path).is_err());
        assert!(OutputFile::capture(dir.path()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn export_detects_retargeted_links_without_replacing_either_file() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("report.pdf");
        let a = dir.path().join("a.pdf");
        let b = dir.path().join("b.pdf");
        fs::write(&a, b"one").unwrap();
        fs::write(&b, b"two").unwrap();
        symlink(&a, &link).unwrap();
        let job = OutputFile::capture(&link).unwrap();
        fs::remove_file(&link).unwrap();
        symlink(&b, &link).unwrap();
        assert!(job.write(b"export").is_err());
        assert_eq!(fs::read(&a).unwrap(), b"one");
        assert_eq!(fs::read(&b).unwrap(), b"two");
        OutputFile::capture(&link)
            .unwrap()
            .write(b"updated")
            .unwrap();
        assert_eq!(fs::read(&b).unwrap(), b"updated");
        assert!(link.is_symlink());
    }
}
