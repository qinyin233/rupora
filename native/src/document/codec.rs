//! Explicit decoders are opt-in for a single file. Preview and apply read
//! independently, so a slow dialog cannot accept unreviewed replacement bytes.
use super::*;

const CHANGED: &str = "文件在预览期间发生了变化，请关闭预览后重新检查";
const EXCERPT_CHARS: usize = 2_048;
pub(super) const MANUAL: &str = "manual:";

pub(crate) const CHOICES: &[Option<TextEncoding>] = &[
    None,
    Some(TextEncoding::Utf8),
    Some(TextEncoding::Legacy(GBK)),
    Some(TextEncoding::Legacy(GB18030)),
    Some(TextEncoding::Legacy(encoding_rs::BIG5)),
    Some(TextEncoding::Legacy(encoding_rs::SHIFT_JIS)),
    Some(TextEncoding::Legacy(encoding_rs::EUC_JP)),
    Some(TextEncoding::Legacy(encoding_rs::EUC_KR)),
    Some(TextEncoding::Legacy(encoding_rs::WINDOWS_1252)),
    Some(TextEncoding::Utf16Le),
    Some(TextEncoding::Utf16Be),
];

fn family(encoding: &TextEncoding) -> &TextEncoding {
    match encoding {
        TextEncoding::Utf8Bom => &TextEncoding::Utf8,
        TextEncoding::Utf16LeNoBom => &TextEncoding::Utf16Le,
        TextEncoding::Utf16BeNoBom => &TextEncoding::Utf16Be,
        _ => encoding,
    }
}

// An encoder can report success for aliases (for example Shift_JIS
// maps a yen sign to a backslash). Verify the actual text before any
// write, without allocating a second decoded copy of a large document.
pub(super) fn legacy_round_trips(
    encoding: &'static Encoding,
    mut bytes: &[u8],
    text: &str,
) -> bool {
    use encoding_rs::DecoderResult;
    if Encoding::for_bom(bytes).is_some() {
        return false;
    }
    let mut decoder = encoding.new_decoder_without_bom_handling();
    let mut expected = text.as_bytes();
    let mut buffer = [0; 8 * 1024];
    loop {
        let (result, read, written) =
            decoder.decode_to_utf8_without_replacement(bytes, &mut buffer, true);
        let Some(rest) = expected.strip_prefix(&buffer[..written]) else {
            return false;
        };
        expected = rest;
        bytes = &bytes[read..];
        match result {
            DecoderResult::InputEmpty => return expected.is_empty() && bytes.is_empty(),
            DecoderResult::OutputFull if read > 0 || written > 0 => {}
            _ => return false,
        }
    }
}

pub(super) fn decode_prefix(path: &Path) -> String {
    format!("无法安全解码 {}：", path.display())
}

pub(crate) fn decode_issue<'a>(path: &Path, error: &'a str) -> Option<&'a str> {
    error.strip_prefix(&decode_prefix(path))
}

pub(super) fn decode_as(
    bytes: Vec<u8>,
    choice: Option<&TextEncoding>,
) -> Result<DecodedText, String> {
    let Some(choice) = choice else {
        return decode_bytes(bytes);
    };
    // A BOM is part of the file format. Never show its bytes as mojibake
    // or silently change the byte order on the next save.
    if Encoding::for_bom(&bytes).is_some() {
        let decoded = decode_bytes(bytes)?;
        if family(&decoded.encoding) != family(choice) {
            return Err(format!(
                "文件带有 {} 标记，请选择自动识别",
                decoded.encoding.label()
            ));
        }
        return Ok(decoded);
    }
    let (text, encoding) = match choice {
        TextEncoding::Utf8 | TextEncoding::Utf8Bom => (
            String::from_utf8(bytes).map_err(|_| "文件包含无效的 UTF-8 字节")?,
            TextEncoding::Utf8,
        ),
        TextEncoding::Utf16Le | TextEncoding::Utf16LeNoBom => {
            (decode_utf16(&bytes, true)?, TextEncoding::Utf16LeNoBom)
        }
        TextEncoding::Utf16Be | TextEncoding::Utf16BeNoBom => {
            (decode_utf16(&bytes, false)?, TextEncoding::Utf16BeNoBom)
        }
        TextEncoding::Legacy(encoding) => {
            let text = encoding
                .decode_without_bom_handling_and_without_replacement(&bytes)
                .ok_or_else(|| {
                    format!(
                        "文件包含 {} 无法识别的字节，请尝试其他编码",
                        encoding.name()
                    )
                })?;
            let (encoded, _, errors) = encoding.encode(&text);
            if errors || encoded.as_ref() != bytes {
                return Err(format!(
                    "使用 {} 会改变文件中的字节，请尝试其他编码",
                    encoding.name()
                ));
            }
            (text.into_owned(), choice.clone())
        }
    };
    Ok(DecodedText { text, encoding })
}

pub(crate) struct Preview {
    path: PathBuf,
    canonical: PathBuf,
    version: FileFingerprint,
    choice: Option<TextEncoding>,
    pub encoding: TextEncoding,
    pub ending: LineEnding,
    pub excerpt: String,
    pub clipped: bool,
}

impl Preview {
    pub fn read(path: PathBuf, choice: Option<TextEncoding>) -> Result<Self, String> {
        let canonical = canonical_document_path(&path)?;
        let mut remaining = MAX_DOCUMENT_BYTES;
        let file =
            read_text_as(&canonical, &mut remaining, choice.as_ref()).map_err(|message| {
                decode_issue(&canonical, &message)
                    .map(str::to_owned)
                    .unwrap_or(message)
            })?;
        let mut chars = file.content.chars();
        let excerpt = chars
            .by_ref()
            .take(EXCERPT_CHARS)
            .collect::<String>()
            .replace('\0', "␀");
        Ok(Self {
            path,
            canonical,
            choice,
            version: file.fingerprint,
            encoding: file.encoding,
            ending: file.line_ending,
            excerpt,
            clipped: chars.next().is_some(),
        })
    }

    pub fn bytes(&self) -> u64 {
        self.version.length
    }

    pub fn matches(&self, document: &Document) -> bool {
        document.path.as_ref() == Some(&self.canonical) && document.matches_file(&self.version)
    }

    /// For a reopen the live tab owns the lock continuously. An unopened
    /// path needs its own lock before we build the new document.
    pub fn prepare(self, reopen: bool) -> Result<Box<Document>, String> {
        if canonical_document_path(&self.path)? != self.canonical {
            return Err(CHANGED.into());
        }
        let lock = if reopen {
            None
        } else {
            Some(DocumentLock::acquire(&self.canonical)?)
        };
        let document = Document::open_with_lock(&self.canonical, lock, self.choice.as_ref())?;
        if !self.matches(&document)
            || canonical_document_path(&self.path)? != self.canonical
            || document.has_external_changes()?
        {
            return Err(CHANGED.into());
        }
        Ok(Box::new(document))
    }
}

impl Document {
    pub(crate) fn encoding_override(&self) -> Option<&TextEncoding> {
        self.manual_encoding.then_some(&self.encoding)
    }

    // Preserve the explicit choice in the existing, checksummed encoding
    // string. A plain legacy label remains a detection result on recovery.
    pub(crate) fn recovery_label(&self) -> Cow<'static, str> {
        if self.manual_encoding {
            Cow::Owned(format!("{MANUAL}{}", self.encoding.label()))
        } else {
            Cow::Borrowed(self.encoding.label())
        }
    }

    pub(super) fn open_for_recovery(path: &Path, label: Option<&str>) -> Result<Self, String> {
        if label.is_some_and(|value| value.starts_with(MANUAL)) {
            let choice = recovery_encoding(label).ok_or("草稿指定的编码不可用")?;
            let canonical = canonical_document_path(path)?;
            let lock = DocumentLock::acquire(&canonical)?;
            Self::open_with_lock(&canonical, Some(lock), Some(&choice))
        } else {
            Self::open(path)
        }
    }

    pub(crate) fn encoding_choice(&self) -> usize {
        let hint = self.encoding_override().map(family);
        CHOICES
            .iter()
            .position(|value| value.as_ref() == hint)
            .unwrap_or(0)
    }

    /// A changed interpretation resets offsets and undo. Pinning or unpinning
    /// the current interpretation keeps both, but expires older disk reads.
    pub(crate) fn accept_encoding(
        &mut self,
        token: SnapshotToken,
        replacement: Self,
    ) -> Result<bool, String> {
        if self.snapshot_token() != token
            || self.dirty
            || self.path != replacement.path
            || self.file_fingerprint.is_none()
            || self.file_fingerprint != replacement.file_fingerprint
        {
            return Err("文稿已更改，已保留当前内容".into());
        }
        if self.encoding == replacement.encoding {
            if self.manual_encoding != replacement.manual_encoding {
                self.manual_encoding = replacement.manual_encoding;
                self.advance_revision();
            }
            return Ok(false);
        }
        self.install_reload(replacement);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_successful_legacy_encoder_must_preserve_actual_characters_before_writing() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("費用.md");
        for encoding in [encoding_rs::SHIFT_JIS, encoding_rs::EUC_JP] {
            let choice = TextEncoding::Legacy(encoding);
            let normal = "川の記録。".repeat(2_000);
            let original = encode_text(&normal, &choice).unwrap();
            fs::write(&path, &original).unwrap();
            for sign in ["¥", "‾", "−"] {
                let preview = Preview::read(path.clone(), Some(choice.clone())).unwrap();
                let mut document = *preview.prepare(false).unwrap();
                document.edit(EditKind::Typing, None, |text| {
                    text.push_str(sign);
                    None
                });
                assert!(document.save(false).unwrap_err().contains("另存为 UTF-8"));
                assert_eq!(fs::read(&path).unwrap(), original);
                assert!(document.content.ends_with(sign) && document.dirty);
            }
        }
        // These three visible characters in Windows-1252 would be consumed
        // as a UTF-8 BOM on the next open.
        let western = TextEncoding::Legacy(encoding_rs::WINDOWS_1252);
        assert!(encode_text("ï»¿", &western).is_err());
    }

    #[test]
    fn every_explicit_choice_round_trips_its_original_bytes_and_respects_boms() {
        for encoding in CHOICES.iter().flatten() {
            let text = match encoding {
                TextEncoding::Legacy(e) if *e == encoding_rs::WINDOWS_1252 => "Résumé — café",
                TextEncoding::Legacy(e)
                    if *e == encoding_rs::SHIFT_JIS || *e == encoding_rs::EUC_JP =>
                {
                    "雨の日の記録"
                }
                TextEncoding::Legacy(e) if *e == encoding_rs::EUC_KR => "기록 문서",
                TextEncoding::Legacy(e) if *e == encoding_rs::BIG5 => "春天的記錄",
                TextEncoding::Legacy(_) => "中文测试",
                _ => "春天🙂",
            };
            let source = format!("# notes\r\n{text}");
            let raw = encode_text(&source, encoding).unwrap();
            let decoded = decode_as(raw.clone(), Some(encoding)).unwrap();
            assert_eq!(decoded.text, source);
            assert_eq!(encode_text(&decoded.text, &decoded.encoding).unwrap(), raw);
        }
        for encoding in [
            TextEncoding::Utf8Bom,
            TextEncoding::Utf16Le,
            TextEncoding::Utf16Be,
        ] {
            let bytes = encode_text("记事🙂", &encoding).unwrap();
            assert!(decode_as(bytes.clone(), Some(&TextEncoding::Legacy(GBK))).is_err());
            assert_eq!(
                decode_as(bytes, Some(family(&encoding))).unwrap().encoding,
                encoding
            );
        }
        assert!(decode_as(vec![0x81], Some(&TextEncoding::Legacy(GBK))).is_err());
        assert!(decode_as(vec![0x81], Some(&TextEncoding::Utf8)).is_err());
        assert!(decode_as(vec![0, 1, 2], Some(&TextEncoding::Utf16Be)).is_err());
        let supplementary = encode_text("𠀀", &TextEncoding::Legacy(GB18030)).unwrap();
        assert!(decode_as(supplementary, Some(&TextEncoding::Legacy(GBK))).is_err());
    }

    #[test]
    fn unmarked_utf16_survives_save_reload_and_recovery_without_inserting_a_bom() {
        use crate::recovery::RecoveryStore;
        for encoding in [TextEncoding::Utf16LeNoBom, TextEncoding::Utf16BeNoBom] {
            let root = tempfile::tempdir().unwrap();
            let file = root.path().join("无标记.md");
            let store = RecoveryStore::at(root.path().join("backup.json"));
            let seed = encode_text("ABC\r\n", &encoding).unwrap();
            fs::write(&file, &seed).unwrap();
            let preview = Preview::read(file.clone(), Some(family(&encoding).clone())).unwrap();
            assert_eq!(preview.excerpt, "ABC\n");
            assert!(!preview.clipped);
            assert_eq!(preview.bytes(), seed.len() as u64);
            assert_eq!(preview.ending, LineEnding::CrLf);
            assert_eq!(preview.encoding, encoding);
            let mut document = *preview.prepare(false).unwrap();
            assert!(document.encoding_choice() > 0);
            assert!(Document::open(&file).is_err());
            document.edit(EditKind::Typing, None, |text| {
                text.push_str("中文🙂");
                None
            });
            document.save(false).unwrap();
            assert_eq!(
                fs::read(&file).unwrap(),
                encode_text("ABC\r\n中文🙂", &encoding).unwrap()
            );
            document.reload().unwrap();
            assert_eq!(document.content, "ABC\n中文🙂");
            document.edit(EditKind::Typing, None, |text| {
                text.push_str("草稿");
                None
            });
            store.save(std::slice::from_ref(&document)).unwrap();
            drop(document);
            let entry = store.load().unwrap().remove(0);
            let outcome = Document::recover(
                entry.path,
                entry.content,
                entry.base_content,
                entry.encoding.as_deref(),
                entry.line_ending.as_deref(),
                1,
            );
            assert_eq!(outcome.warning, None);
            assert_eq!(outcome.conflicts, 0);
            assert_eq!(outcome.document.content, "ABC\n中文🙂草稿");
            assert_eq!(outcome.document.encoding_override(), Some(&encoding));
            assert!(outcome.document.dirty);
        }
    }

    #[test]
    fn confirming_a_preview_rejects_file_changes_and_reverted_edits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.md");
        fs::write(&path, "ABC").unwrap();
        let pending = Preview::read(path.clone(), Some(TextEncoding::Utf8)).unwrap();
        fs::write(&path, "XYZ").unwrap();
        assert!(pending.prepare(false).is_err());
        let mut doc = Document::open(&path).unwrap();
        let token = doc.snapshot_token();
        let next = Preview::read(path.clone(), Some(TextEncoding::Legacy(GBK)))
            .unwrap()
            .prepare(true)
            .unwrap();
        doc.edit(EditKind::Typing, None, |s| {
            s.push('1');
            None
        });
        doc.undo().unwrap();
        assert!(doc.accept_encoding(token, *next).is_err());
        assert_eq!(doc.content, "XYZ");
        assert!(doc.can_redo());
        assert!(Document::open(&path).is_err());
    }

    #[test]
    fn explicit_decoder_survives_file_watches_merges_and_relink_until_utf8_conversion() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("initial.md");
        let moved = dir.path().join("moved.md");
        let raw = |s: &str| encode_text(s, &TextEncoding::Utf16LeNoBom).unwrap();
        fs::write(&path, raw("One\nTwo\nThree")).unwrap();
        let mut doc = Document::open(&path).unwrap();
        let id = doc.id();
        let next = Preview::read(path.clone(), Some(TextEncoding::Utf16Le))
            .unwrap()
            .prepare(true)
            .unwrap();
        assert!(doc.accept_encoding(doc.snapshot_token(), *next).unwrap());
        assert_eq!(doc.id(), id);
        let check = watch::FileCheck::capture(&doc).unwrap();
        fs::write(&path, raw("First\nTwo\nThree")).unwrap();
        let Some(watch::Observed::Reload(Ok(loaded))) = check.inspect().reconcile(&doc) else {
            panic!()
        };
        doc.install_reload(*loaded);
        assert_eq!(doc.content, "First\nTwo\nThree");
        doc.edit(EditKind::Typing, None, |t| {
            t.push_str("本地");
            None
        });
        fs::write(&path, raw("External\nTwo\nThree")).unwrap();
        assert!(doc.external_diff().unwrap().contains("External"));
        assert_eq!(doc.merge_external().unwrap(), 0);
        fs::rename(&path, &moved).unwrap();
        assert_eq!(doc.relink_external(moved.clone()).unwrap(), 0);
        assert_eq!(doc.content, "External\nTwo\nThree本地");
        assert_eq!(doc.encoding_override(), Some(&TextEncoding::Utf16LeNoBom));
        doc.save_as_with_encoding(moved.clone(), true, TextEncoding::Utf8)
            .unwrap();
        assert_eq!(doc.encoding_override(), None);
        assert_eq!(fs::read_to_string(moved).unwrap(), doc.content);
    }
}
