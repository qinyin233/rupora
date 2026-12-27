//! A clipboard read belongs to the native gesture. Encoding, bulk writes
//! and file sync belong to a single worker. Automatic files keep a private
//! temporary name until the editor has a safe insertion point.
use std::{
    fs,
    io::{BufWriter, Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

use arboard::ImageData;
use image::{ImageEncoder, codecs::png::PngEncoder};
use tempfile::NamedTempFile;

use crate::{
    document::{canonical_document_path, sync_parent_directory},
    export::OutputFile,
};

pub(crate) enum Target {
    Assets(PathBuf, u128),
    Selected {
        path: PathBuf,
        original: Option<(u64, Option<SystemTime>)>,
    },
}

impl Target {
    pub(crate) fn selected(mut path: PathBuf) -> Result<Self, String> {
        // An extension added here was not covered by the native overwrite prompt.
        let original = if path.extension().is_none() {
            path.set_extension("png");
            None
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        {
            selected_version(&path)?
        } else {
            return Err("请选择 .png 文件名。".into());
        };
        Ok(Self::Selected { path, original })
    }
}

// Sample inexpensive metadata while the native overwrite decision is fresh.
// Reading and hashing an existing file still belong to the worker.
fn selected_version(path: &Path) -> Result<Option<(u64, Option<SystemTime>)>, String> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Ok(Some((m.len(), m.modified().ok()))),
        Ok(_) => Err("请选择普通 PNG 文件，不能写入链接或目录。".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("无法检查 {}：{e}", path.display())),
    }
}

enum Storage {
    Staged {
        temp: NamedTempFile,
        base: PathBuf,
        stamp: u128,
    },
    // The user chose Save in a native dialog. Never delete their output.
    Saved(PathBuf),
}

pub(crate) struct Prepared {
    storage: Storage,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub preview: image::RgbaImage,
    modified: Option<SystemTime>,
}

fn check_directory(base: &Path) -> Result<PathBuf, String> {
    let dir = base.join("assets");
    let meta = fs::symlink_metadata(&dir)
        .map_err(|e| format!("无法检查图片目录 {}：{e}", dir.display()))?;
    // Directory junctions are reparse points on Windows. Some are not symlinks.
    #[cfg(windows)]
    let redirected = std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0;
    #[cfg(not(windows))]
    let redirected = meta.is_symlink();
    if redirected || !meta.is_dir() || canonical_document_path(&dir)?.parent() != Some(base) {
        return Err(format!("需要普通 assets 文件夹：请检查 {}", dir.display()));
    }
    Ok(dir)
}

fn dimensions(image: &ImageData<'_>) -> Result<(u32, u32), String> {
    let (Ok(width), Ok(height)) = (u32::try_from(image.width), u32::try_from(image.height)) else {
        return Err("图片尺寸过大".into());
    };
    let bytes = image
        .width
        .checked_mul(image.height)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || bytes != Some(image.bytes.len()) {
        return Err("剪贴板图片不完整，请重新复制".into());
    }
    // Bound the encoder's working set independently of the smaller export limit.
    if image.bytes.len() > 256 * 1024 * 1024 {
        return Err("剪贴板图片展开后超过 256 MiB，请缩小图片或直接插入原文件".into());
    }
    Ok((width, height))
}

fn stage(
    root: &Path,
    stamp: u128,
    write: impl FnOnce(&mut dyn Write) -> Result<(), String>,
) -> Result<(Storage, fs::Metadata), String> {
    let base = canonical_document_path(root)?;
    let dir = base.join("assets");
    match fs::create_dir(&dir) {
        Ok(()) => sync_parent_directory(&base)?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("无法创建图片目录 {}：{e}", dir.display())),
    }
    let dir = check_directory(&base)?;
    let mut temp = NamedTempFile::new_in(&dir)
        .map_err(|e| format!("无法在 {} 创建临时图片：{e}", dir.display()))?;
    let mut writer = BufWriter::new(temp.as_file_mut());
    write(&mut writer)?;
    writer.flush().map_err(|e| format!("无法写入图片：{e}"))?;
    drop(writer);
    let file = temp.as_file();
    let metadata = file
        .sync_all()
        .and_then(|_| file.metadata())
        .map_err(|e| format!("无法保存图片：{e}"))?;
    Ok((Storage::Staged { temp, base, stamp }, metadata))
}

pub(crate) fn prepare(image: ImageData<'_>, target: Target) -> Result<Prepared, String> {
    let (width, height) = dimensions(&image)?;
    let encode = |writer: &mut dyn Write| {
        PngEncoder::new(writer)
            .write_image(&image.bytes, width, height, image::ExtendedColorType::Rgba8)
            .map_err(|e| format!("无法编码 PNG：{e}"))
    };
    let (storage, metadata) = match target {
        Target::Assets(base, stamp) => stage(&base, stamp, encode)?,
        Target::Selected { path, original } => {
            if selected_version(&path)? != original {
                return Err("图片目标已发生变化，请重新选择保存位置。".into());
            }
            let file = OutputFile::capture(&path)?;
            if file.exists() != original.is_some() || selected_version(&path)? != original {
                return Err("图片目标已发生变化，请重新选择保存位置。".into());
            }
            let mut bytes = Vec::new();
            encode(&mut bytes)?;
            file.write(&bytes)?;
            let metadata = fs::metadata(&path)
                .map_err(|e| format!("无法检查已保存的图片 {}：{e}", path.display()))?;
            (Storage::Saved(path), metadata)
        }
    };
    // Retain a tiny reminder for a deferred insertion choice. The large
    // clipboard buffer can be released before the UI handles the result.
    let scale = (96. / width as f64).min(56. / height as f64).min(1.);
    let pixels =
        image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(width, height, image.bytes.as_ref())
            .expect("validated RGBA length");
    let preview = image::imageops::thumbnail(
        &pixels,
        (width as f64 * scale).round().max(1.) as u32,
        (height as f64 * scale).round().max(1.) as u32,
    );
    Ok(Prepared {
        storage,
        preview,
        width,
        height,
        bytes: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

impl Prepared {
    pub(crate) fn saved(&self) -> Option<&Path> {
        match &self.storage {
            Storage::Saved(path) => Some(path),
            Storage::Staged { .. } => None,
        }
    }

    fn check_file(&self, path: &Path) -> Result<(), String> {
        if selected_version(path)? != Some((self.bytes, self.modified)) {
            return Err(format!(
                "图片已被移动或修改，未插入链接：{}",
                path.display()
            ));
        }
        Ok(())
    }

    // A Save As can change the document root during encoding. On explicit
    // insertion copy the staged PNG to that root, never the clipboard again.
    pub(crate) fn restage(mut self, root: &Path) -> Result<Self, String> {
        let Storage::Staged { temp, base, stamp } = &self.storage else {
            return Err("已保存的图片不能移到其他目录".into());
        };
        check_directory(base)?;
        self.check_file(temp.path())?;
        let file = temp
            .reopen()
            .map_err(|e| format!("无法重新打开待插入的图片：{e}"))?;
        let (storage, metadata) = stage(root, *stamp, |writer| {
            let copied = std::io::copy(&mut file.take(self.bytes + 1), writer)
                .map_err(|e| format!("无法将图片写入新目录：{e}"))?;
            if copied != self.bytes {
                return Err("待插入的图片已被修改，请重新粘贴。".into());
            }
            Ok(())
        })?;
        self.check_file(temp.path())?;
        self.storage = storage;
        self.modified = metadata.modified().ok();
        Ok(self)
    }

    pub(crate) fn publish(self) -> Result<PathBuf, String> {
        self.check_file(match &self.storage {
            Storage::Saved(path) => path,
            Storage::Staged { temp, .. } => temp.path(),
        })?;
        match self.storage {
            Storage::Saved(path) => Ok(path),
            Storage::Staged {
                mut temp,
                base,
                stamp,
            } => {
                let dir = check_directory(&base)?;
                for number in 1..=100 {
                    let name = if number == 1 {
                        format!("image-{stamp}.png")
                    } else {
                        format!("image-{stamp}-{number}.png")
                    };
                    let path = dir.join(name);
                    match temp.persist_noclobber(&path) {
                        Ok(_) => {
                            sync_parent_directory(&dir)?;
                            return Ok(path);
                        }
                        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                            temp = error.file;
                        }
                        Err(error) => {
                            return Err(format!(
                                "无法保存图片 {}：{}",
                                path.display(),
                                error.error
                            ));
                        }
                    }
                }
                Err("图片文件名冲突，请重新粘贴。".into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ImageData<'static> {
        ImageData {
            width: 2,
            height: 2,
            bytes: vec![0, 1, 2, 3, 0, 64, 128, 255, 1, 1, 1, 0, 245, 244, 243, 177].into(),
        }
    }

    #[test]
    fn invalid_clipboard_dimensions_never_create_assets() {
        let dir = tempfile::tempdir().unwrap();
        for (width, height) in [
            (0, 4),
            (4, 0),
            (1, 2),
            (3, 3),
            (usize::MAX, 2),
            (u32::MAX as usize, u32::MAX as usize),
        ] {
            let mut data = sample();
            data.width = width;
            data.height = height;
            assert!(prepare(data, Target::Assets(dir.path().into(), 0)).is_err());
        }
        assert!(!dir.path().join("assets").exists());
    }

    #[test]
    fn simultaneous_images_use_distinct_names_and_preserve_rgba_and_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let stage = || prepare(sample(), Target::Assets(dir.path().into(), 123)).unwrap();
        let assets = dir.path().join("assets");
        let first = stage();
        let second = stage();
        let original = assets.join("image-123.png");
        assert!(!original.exists());
        fs::write(&original, b"present").unwrap();
        let a = first.publish().unwrap();
        let b = second.publish().unwrap();
        assert_eq!(a.file_name().unwrap(), "image-123-2.png");
        assert_eq!(b.file_name().unwrap(), "image-123-3.png");
        assert_eq!(fs::read(original).unwrap(), b"present");
        for path in [a, b] {
            assert_eq!(
                image::open(path).unwrap().to_rgba8().as_raw().as_slice(),
                sample().bytes.as_ref()
            );
        }
        drop(stage());
        assert_eq!(assets.read_dir().unwrap().count(), 3);
    }

    #[test]
    fn selected_pngs_preserve_later_creations_locks_and_external_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("湖心 (一).png");
        let selected = || Target::selected(path.clone()).unwrap();
        let new = selected();
        fs::write(&path, b"already here").unwrap();
        assert!(prepare(sample(), new).is_err());
        let selected_before_update = selected();
        fs::write(&path, b"new").unwrap();
        assert!(prepare(sample(), selected_before_update).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"new");
        let lock = OutputFile::capture(&path).unwrap();
        assert!(prepare(sample(), selected()).is_err());
        assert!(prepare(sample(), Target::selected(path.with_extension("")).unwrap()).is_err());
        drop(lock);
        assert!(prepare(sample(), Target::selected(path.with_extension("")).unwrap()).is_err());
        assert!(Target::selected(path.with_extension("md")).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"new");
        let ready = prepare(sample(), selected()).unwrap();
        assert_eq!(ready.saved(), Some(path.as_path()));
        assert_eq!(
            image::open(&path).unwrap().to_rgba8().as_raw().as_slice(),
            sample().bytes.as_ref()
        );
        fs::write(&path, b"changed").unwrap();
        assert!(ready.publish().is_err());
        assert_eq!(fs::read(&path).unwrap(), b"changed");
        fs::remove_file(&path).unwrap();
        let ready = prepare(sample(), Target::selected(path.with_extension("")).unwrap()).unwrap();
        assert_eq!(ready.publish().unwrap(), path);
    }

    #[test]
    fn replaced_temporary_image_is_not_linked() {
        let dir = tempfile::tempdir().unwrap();
        let image = prepare(sample(), Target::Assets(dir.path().into(), 1)).unwrap();
        let Storage::Staged { temp, .. } = &image.storage else {
            unreachable!()
        };
        fs::write(temp.path(), b"changed").unwrap();
        assert!(image.publish().is_err());
        assert_eq!(fs::read_dir(dir.path().join("assets")).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn redirected_assets_and_manual_symlinks_are_never_written_through() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        symlink(outside.path(), &assets).unwrap();
        let stage = || prepare(sample(), Target::Assets(dir.path().into(), 123));
        assert!(stage().is_err());
        fs::remove_file(&assets).unwrap();
        let image = stage().unwrap();
        fs::rename(&assets, dir.path().join("old")).unwrap();
        symlink(outside.path(), &assets).unwrap();
        assert!(image.publish().is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
        let selected = dir.path().join("copy.png");
        let original = outside.path().join("original");
        fs::write(&original, b"original").unwrap();
        symlink(&original, &selected).unwrap();
        assert!(Target::selected(selected).is_err());
        assert_eq!(fs::read(original).unwrap(), b"original");
    }
}
