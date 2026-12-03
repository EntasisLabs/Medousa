//! Text classification and byte-preserving conversion for plain folders.

use medousa_types::folders::{FolderEncoding as Encoding, FolderLineEnding as LineEnding};
use sha2::{Digest, Sha256};

pub(crate) const MAX_BYTES: usize = 8 * 1024 * 1024;
const BOM: &[u8] = b"\xef\xbb\xbf";

fn detect_line_ending(content: &str) -> LineEnding {
        use LineEnding::*;
        let mut bytes = content.bytes().peekable();
        let mut style = LineEnding::None;
        while let Some(byte) = bytes.next() {
            let next = match byte {
                b'\n' => Lf,
                b'\r' if bytes.next_if_eq(&b'\n').is_some() => CrLf,
                b'\r' => Cr,
                _ => continue,
            };
            if style != None && style != next {
                return Mixed;
            }
            style = next;
        }
        style
}

pub(crate) struct Text<'a> {
    pub(crate) content: &'a str,
    pub(crate) encoding: Encoding,
    pub(crate) line_ending: LineEnding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextError {
    Binary,
    TooLarge,
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Text<'_>, TextError> {
    if bytes.len() > MAX_BYTES {
        return Err(TextError::TooLarge);
    }
    let (bytes, encoding) = match bytes.strip_prefix(BOM) {
        Some(bytes) => (bytes, Encoding::Utf8Bom),
        None => (bytes, Encoding::Utf8),
    };
    if bytes.contains(&0) {
        return Err(TextError::Binary);
    }
    let content = std::str::from_utf8(bytes).map_err(|_| TextError::Binary)?;
    Ok(Text {
        content,
        encoding,
        line_ending: detect_line_ending(content),
    })
}

// For mixed files there is no unambiguous convention for new lines. Preserve
// the separators in the payload, rather than normalizing the entire file.
pub(crate) fn encode(
    content: &str,
    encoding: Encoding,
    style: LineEnding,
) -> Result<Vec<u8>, TextError> {
    if content.len() > MAX_BYTES {
        return Err(TextError::TooLarge);
    }
    if content.as_bytes().contains(&0) {
        return Err(TextError::Binary);
    }
    let mut out = Vec::with_capacity(content.len());
    if encoding == Encoding::Utf8Bom {
        out.extend_from_slice(BOM);
    }
    let separator: &[u8] = match style {
        LineEnding::Lf => b"\n",
        LineEnding::Cr => b"\r",
        LineEnding::CrLf => b"\r\n",
        LineEnding::Mixed | LineEnding::None => {
            if out.len() + content.len() > MAX_BYTES {
                return Err(TextError::TooLarge);
            }
            out.extend_from_slice(content.as_bytes());
            return Ok(out);
        }
    };
    let mut bytes = content.bytes().peekable();
    while let Some(byte) = bytes.next() {
        let segment = match byte {
            b'\r' => {
                bytes.next_if_eq(&b'\n');
                separator
            }
            b'\n' => separator,
            _ => std::slice::from_ref(&byte),
        };
        if out.len() + segment.len() > MAX_BYTES {
            return Err(TextError::TooLarge);
        }
        out.extend_from_slice(segment);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_preserves_bom_and_newlines() {
        let original = b"\xef\xbb\xbfA\r\nB\r\n";
        let text = decode(original).unwrap();
        assert_eq!(text.content, "A\r\nB\r\n");
        assert_eq!(text.encoding, Encoding::Utf8Bom);
        assert_eq!(text.line_ending, LineEnding::CrLf);
        assert_eq!(
            encode("C\nD\n", text.encoding, text.line_ending).unwrap(),
            b"\xef\xbb\xbfC\r\nD\r\n",
        );
        assert_ne!(digest(original), digest(text.content.as_bytes()));
    }

    #[test]
    fn supports_cr_and_does_not_normalize_mixed_input() {
        for (bytes, style) in [
            (b"A\rB".as_slice(), LineEnding::Cr),
            (b"A\nB\r\nC\r".as_slice(), LineEnding::Mixed),
        ] {
            let text = decode(bytes).unwrap();
            assert_eq!(text.line_ending, style);
            assert_eq!(encode(text.content, text.encoding, style).unwrap(), bytes);
        }
    }

    #[test]
    fn rejects_binary_and_caps_emitted_bytes() {
        assert!(matches!(decode(b"A\0B"), Err(TextError::Binary)));
        assert!(matches!(decode(b"\xff"), Err(TextError::Binary)));
        let exact = "a".repeat(MAX_BYTES);
        assert!(decode(exact.as_bytes()).is_ok());
        assert_eq!(
            encode(&exact, Encoding::Utf8Bom, LineEnding::None),
            Err(TextError::TooLarge),
        );
        assert_eq!(
            encode(&"\n".repeat(MAX_BYTES / 2 + 1), Encoding::Utf8, LineEnding::CrLf),
            Err(TextError::TooLarge),
        );
    }
}
