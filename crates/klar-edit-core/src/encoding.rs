use crate::error::CoreError;

/// Supported unambiguous text encodings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16LeBom,
    Utf16BeBom,
}

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 BOM",
            Encoding::Utf16LeBom => "UTF-16 LE",
            Encoding::Utf16BeBom => "UTF-16 BE",
        }
    }
}

/// Default line ending inserted when pressing Enter.
/// Existing line endings in the document are always preserved verbatim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum LineEnding {
    Lf,
    CrLf,
}

impl LineEnding {
    pub fn os_default() -> Self {
        if cfg!(windows) {
            LineEnding::CrLf
        } else {
            LineEnding::Lf
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LineEnding::Lf => "LF",
            LineEnding::CrLf => "CRLF",
        }
    }

    /// Detect the dominant line ending in `text`, sampling up to the first 64 KiB
    /// (or 128 line breaks) so opening multi-hundred-megabyte files stays O(1).
    pub fn detect(text: &str) -> Self {
        let mut lf = 0usize;
        let mut crlf = 0usize;
        let bytes = text.as_bytes();
        let limit = bytes.len().min(64 * 1024);
        let mut i = 0;
        while i < limit && (lf + crlf) < 128 {
            if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                crlf += 1;
                i += 2;
            } else if bytes[i] == b'\n' {
                lf += 1;
                i += 1;
            } else {
                i += 1;
            }
        }
        if crlf == 0 && lf == 0 {
            Self::os_default()
        } else if crlf > lf {
            LineEnding::CrLf
        } else {
            LineEnding::Lf
        }
    }
}

const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
const UTF16_LE_BOM: [u8; 2] = [0xFF, 0xFE];
const UTF16_BE_BOM: [u8; 2] = [0xFE, 0xFF];

/// Strictly decode raw file bytes into a Rust `String` and its detected `Encoding`.
/// Refuses invalid encodings and binary files (NUL bytes in non-UTF-16 streams)
/// so files can never be silently corrupted.
pub fn decode_bytes(bytes: &[u8]) -> Result<(String, Encoding), CoreError> {
    if bytes.starts_with(&UTF8_BOM) {
        let rest = &bytes[UTF8_BOM.len()..];
        if rest.contains(&0) {
            return Err(CoreError::BinaryFile);
        }
        let s = std::str::from_utf8(rest).map_err(|_| CoreError::UnsupportedEncoding)?;
        return Ok((s.to_owned(), Encoding::Utf8Bom));
    }

    if bytes.starts_with(&UTF16_LE_BOM) {
        let rest = &bytes[UTF16_LE_BOM.len()..];
        let (chunks, rem) = rest.as_chunks::<2>();
        if !rem.is_empty() {
            return Err(CoreError::UnsupportedEncoding);
        }
        let units = chunks.iter().map(|&c| u16::from_le_bytes(c));
        let mut out = String::with_capacity(chunks.len());
        for decoded in char::decode_utf16(units) {
            let ch = decoded.map_err(|_| CoreError::UnsupportedEncoding)?;
            if ch == '\0' {
                return Err(CoreError::BinaryFile);
            }
            out.push(ch);
        }
        return Ok((out, Encoding::Utf16LeBom));
    }

    if bytes.starts_with(&UTF16_BE_BOM) {
        let rest = &bytes[UTF16_BE_BOM.len()..];
        let (chunks, rem) = rest.as_chunks::<2>();
        if !rem.is_empty() {
            return Err(CoreError::UnsupportedEncoding);
        }
        let units = chunks.iter().map(|&c| u16::from_be_bytes(c));
        let mut out = String::with_capacity(chunks.len());
        for decoded in char::decode_utf16(units) {
            let ch = decoded.map_err(|_| CoreError::UnsupportedEncoding)?;
            if ch == '\0' {
                return Err(CoreError::BinaryFile);
            }
            out.push(ch);
        }
        return Ok((out, Encoding::Utf16BeBom));
    }

    if bytes.contains(&0) {
        return Err(CoreError::BinaryFile);
    }

    let s = std::str::from_utf8(bytes).map_err(|_| CoreError::UnsupportedEncoding)?;
    Ok((s.to_owned(), Encoding::Utf8))
}

/// Encode `text` into raw bytes using the specified `Encoding`.
pub fn encode_text(text: &str, encoding: Encoding) -> Vec<u8> {
    match encoding {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf8Bom => {
            let mut out = Vec::with_capacity(UTF8_BOM.len() + text.len());
            out.extend_from_slice(&UTF8_BOM);
            out.extend_from_slice(text.as_bytes());
            out
        }
        Encoding::Utf16LeBom => {
            let mut out = Vec::with_capacity(UTF16_LE_BOM.len() + text.len() * 2);
            out.extend_from_slice(&UTF16_LE_BOM);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            out
        }
        Encoding::Utf16BeBom => {
            let mut out = Vec::with_capacity(UTF16_BE_BOM.len() + text.len() * 2);
            out.extend_from_slice(&UTF16_BE_BOM);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_be_bytes());
            }
            out
        }
    }
}
