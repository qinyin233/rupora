//! Decode Markdown paths once, before any filesystem lookup. A document on
//! an explicitly opened share can use relative resources, but a reference
//! cannot select another network share or device namespace.
use std::path::{Path, PathBuf};

pub(crate) fn local_path(destination: &str) -> Result<PathBuf, &'static str> {
    let raw = destination.split(['?', '#']).next().unwrap_or_default();
    if raw.is_empty() {
        return Err("路径为空");
    }
    let decoded = decode_uri_component(raw).ok_or("路径编码无效")?;
    if decoded.contains(char::is_control) {
        return Err("路径包含控制字符");
    }
    // Older Windows builds used the canonical disk prefix across drives.
    #[cfg(windows)]
    let decoded = decoded
        .strip_prefix("//?/")
        .filter(|path| matches!(path.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', b'/', ..]))
        .unwrap_or(&decoded);
    if matches!(decoded.as_bytes(), [b'/' | b'\\', b'/' | b'\\', ..]) {
        return Err("不支持直接引用网络共享或设备路径");
    }
    let first = decoded.split(['/', '\\']).next().unwrap_or_default();
    if first.contains(':') && !Path::new(&decoded).is_absolute() {
        return Err("请使用本地文件路径");
    }
    Ok(PathBuf::from(decoded))
}

pub(crate) fn decode_uri_component(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        if bytes[cursor] == b'%' {
            let high = bytes.get(cursor + 1).and_then(|value| hex_value(*value))?;
            let low = bytes.get(cursor + 2).and_then(|value| hex_value(*value))?;
            decoded.push((high << 4) | low);
            cursor += 3;
        } else {
            decoded.push(bytes[cursor]);
            cursor += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

const fn hex_value(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_checked_after_decoding_and_before_resolution() {
        for raw in [
            "//share/name",
            r"\\share\name",
            "/%5Cshare/name",
            "%2F%2Fshare",
            "%5C%5Cshare",
            "%2F%5Cname",
            "%00",
            "a%0Ab",
            "%FF",
            "%XX",
            "https://example.invalid/image.png",
            "data:image/png",
            "file:///notes.md",
        ] {
            assert!(local_path(raw).is_err(), "{raw}");
        }
        assert_eq!(
            local_path("notes/My%20Note%23%25.md?x#part").unwrap(),
            Path::new("notes/My Note#%.md")
        );
        assert_eq!(
            local_path("%252F%252F.png").unwrap(),
            Path::new("%2F%2F.png")
        );
    }

    #[cfg(windows)]
    #[test]
    fn previous_cross_drive_links_remain_local() {
        assert_eq!(
            local_path("//%3F/D:/照片%20备忘.png").unwrap(),
            Path::new("D:/照片 备忘.png")
        );
        assert!(local_path("//%3F/UNC/share/image.png").is_err());
    }
}
