//! Encode v4 documents once. The checksum covers the exact compact JSON
//! array that will be written, including its brackets. A rejected document
//! rolls back its comma and all partially emitted string escapes.
use super::{MAX_RECOVERY_BYTES, RECOVERY_VERSION};
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use std::io::{self, Write};

const PAYLOAD_LIMIT: usize = MAX_RECOVERY_BYTES as usize - 1_024;

pub(super) struct Encoder {
    json: Vec<u8>,
    array: usize,
    limit: usize,
    exceeded: bool,
}

impl Encoder {
    pub fn new(saved_at_unix_ms: u128) -> Self {
        // Only program-generated integers and hex use the fixed envelope.
        // All paths, strings and document fields go through serde_json.
        let mut json = format!(
            r#"{{"version":{RECOVERY_VERSION},"saved_at_unix_ms":{saved_at_unix_ms},"documents":"#
        )
        .into_bytes();
        let array = json.len();
        json.push(b'[');
        Self {
            json,
            array,
            limit: array + PAYLOAD_LIMIT,
            exceeded: false,
        }
    }

    pub fn remaining(&self) -> usize {
        self.limit.saturating_sub(self.json.len())
    }

    pub fn reset(&mut self) {
        self.json.truncate(self.array + 1);
    }

    pub fn append(&mut self, entry: &impl Serialize) -> Result<bool, String> {
        let start = self.json.len();
        if self.remaining() == 0 {
            return Ok(false);
        }
        if start > self.array + 1 {
            self.json.push(b',');
        }
        self.exceeded = false;
        if let Err(error) = serde_json::to_writer(&mut *self, entry) {
            self.json.truncate(start);
            if self.exceeded {
                return Ok(false);
            }
            return Err(format!("无法编码恢复条目：{error}"));
        }
        Ok(true)
    }

    pub fn finish(mut self) -> (Vec<u8>, String) {
        self.json.push(b']');
        let checksum = format!("{:x}", Sha256::digest(&self.json[self.array..]));
        write!(
            self.json,
            r#","checksum":null,"checksum_sha256":"{checksum}"}}"#
        )
        .expect("writing to a Vec cannot fail");
        (self.json, checksum)
    }
}

impl Write for Encoder {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.len() > self.remaining() {
            self.exceeded = true;
            return Err(io::Error::other("serialized recovery entry is too large"));
        }
        // Keep growth bounded even for a single multi-megabyte string
        // followed by one more small field. The payload cap leaves space
        // for the envelope and is below the 64 MiB power-of-two ceiling.
        let needed = self.json.len() + buffer.len();
        if needed > self.json.capacity() {
            self.json
                .reserve_exact(needed.next_power_of_two() - self.json.len());
        }
        self.json.extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recovery::{
        RecoveryEntry, RecoveryEntryRef, RecoveryPath, RecoverySnapshot, entries_sha256,
    };

    fn entry(text: &str) -> RecoveryEntry {
        RecoveryEntry {
            path: None,
            path_native: None,
            content: text.to_owned(),
            base_content: Some("旧版\u{0}\r\n\"第一次\"".to_owned()),
            encoding: Some("UTF-8 BOM".to_owned()),
            line_ending: Some("CRLF".to_owned()),
        }
    }

    fn reference(documents: Vec<RecoveryEntry>, saved_at_unix_ms: u128) -> (Vec<u8>, String) {
        let checksum = entries_sha256(&documents).unwrap();
        let snapshot = RecoverySnapshot {
            version: RECOVERY_VERSION,
            saved_at_unix_ms,
            documents,
            checksum: None,
            checksum_sha256: Some(checksum.clone()),
        };
        (serde_json::to_vec(&snapshot).unwrap(), checksum)
    }

    #[test]
    fn single_encoding_matches_the_existing_v4_wire_format_byte_for_byte() {
        let mut native = entry("转义\"}]\\\n\r\t🙂\u{0}\u{1f}");
        native.path_native = Some(RecoveryPath::encode(std::path::Path::new("草稿.md")).unwrap());
        for saved_at in [0, 1_735_000_000_000, u128::MAX] {
            let entries = [native.clone(), entry(""), entry("最后一项")];
            let mut encoder = Encoder::new(saved_at);
            for draft in &entries {
                let borrowed = RecoveryEntryRef {
                    path: None,
                    path_native: draft.path_native.as_ref(),
                    content: &draft.content,
                    base_content: draft.base_content.as_deref(),
                    encoding: draft.encoding.as_deref(),
                    line_ending: draft.line_ending.as_deref(),
                };
                assert!(encoder.append(&borrowed).unwrap());
            }
            assert_eq!(encoder.finish(), reference(entries.to_vec(), saved_at));
        }
    }

    #[test]
    fn every_partial_write_rolls_back_the_entry_and_its_separator() {
        let initial = entry("甲");
        let larger = entry(&"\0\"\\💡".repeat(5));
        let last = entry("乙");
        let bytes = serde_json::to_vec(&larger).unwrap().len();
        for budget in 0..=bytes + 1 {
            let mut encoder = Encoder::new(7);
            assert!(encoder.append(&initial).unwrap());
            encoder.limit = encoder.json.len() + budget;
            let fits = encoder.append(&larger).unwrap();
            assert_eq!(fits, budget == bytes + 1);
            encoder.limit = encoder.array + PAYLOAD_LIMIT;
            assert!(encoder.append(&last).unwrap());
            let mut expected = vec![initial.clone()];
            if fits {
                expected.push(larger.clone());
            }
            expected.push(last.clone());
            assert_eq!(encoder.finish(), reference(expected, 7), "budget {budget}");
        }
        let mut encoder = Encoder::new(9);
        encoder.limit = encoder.array + bytes;
        assert!(!encoder.append(&larger).unwrap());
        assert!(encoder.append(&initial).unwrap());
        encoder.reset();
        assert!(encoder.append(&last).unwrap());
        assert_eq!(encoder.finish(), reference(vec![last], 9));
    }
}
