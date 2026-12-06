use crate::error::CoreError;

/// Supported unambiguous text encodings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16LeBom,
    Utf16BeBom,
    Windows1252,
}

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 BOM",
            Encoding::Utf16LeBom => "UTF-16 LE",
            Encoding::Utf16BeBom => "UTF-16 BE",
            Encoding::Windows1252 => "Windows-1252",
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

const WIN1252_C1: [Option<char>; 32] = [
    Some('\u{20AC}'), // 0x80 €
    None,             // 0x81 undefined
    Some('\u{201A}'), // 0x82 ‚
    Some('\u{0192}'), // 0x83 ƒ
    Some('\u{201E}'), // 0x84 „
    Some('\u{2026}'), // 0x85 …
    Some('\u{2020}'), // 0x86 †
    Some('\u{2021}'), // 0x87 ‡
    Some('\u{02C6}'), // 0x88 ˆ
    Some('\u{2030}'), // 0x89 ‰
    Some('\u{0160}'), // 0x8A Š
    Some('\u{2039}'), // 0x8B ‹
    Some('\u{0152}'), // 0x8C Œ
    None,             // 0x8D undefined
    Some('\u{017D}'), // 0x8E Ž
    None,             // 0x8F undefined
    None,             // 0x90 undefined
    Some('\u{2018}'), // 0x91 ‘
    Some('\u{2019}'), // 0x92 ’
    Some('\u{201C}'), // 0x93 “
    Some('\u{201D}'), // 0x94 ”
    Some('\u{2022}'), // 0x95 •
    Some('\u{2013}'), // 0x96 –
    Some('\u{2014}'), // 0x97 —
    Some('\u{02DC}'), // 0x98 ˜
    Some('\u{2122}'), // 0x99 ™
    Some('\u{0161}'), // 0x9A š
    Some('\u{203A}'), // 0x9B ›
    Some('\u{0153}'), // 0x9C œ
    None,             // 0x9D undefined
    Some('\u{017E}'), // 0x9E ž
    Some('\u{0178}'), // 0x9F Ÿ
];

pub fn decode_win1252_byte(b: u8) -> Option<char> {
    match b {
        0x00 => None,
        0x01..=0x7F | 0xA0..=0xFF => Some(b as char),
        0x80..=0x9F => WIN1252_C1[(b - 0x80) as usize],
    }
}

pub fn encode_win1252_char(c: char) -> Option<u8> {
    let code = c as u32;
    if code <= 0x7F || (0xA0..=0xFF).contains(&code) {
        return Some(code as u8);
    }
    WIN1252_C1
        .iter()
        .position(|&slot| slot == Some(c))
        .map(|i| 0x80 + i as u8)
}

pub fn decode_windows_1252(bytes: &[u8]) -> Result<String, CoreError> {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if b == 0 {
            return Err(CoreError::BinaryFile);
        }
        let ch = decode_win1252_byte(b).ok_or(CoreError::UnsupportedEncoding)?;
        out.push(ch);
    }
    Ok(out)
}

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

    if let Ok(s) = std::str::from_utf8(bytes) {
        return Ok((s.to_owned(), Encoding::Utf8));
    }

    let s = decode_windows_1252(bytes)?;
    Ok((s, Encoding::Windows1252))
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
        Encoding::Windows1252 => {
            let mut out = Vec::with_capacity(text.len());
            for c in text.chars() {
                match encode_win1252_char(c) {
                    Some(b) => out.push(b),
                    None => return text.as_bytes().to_vec(),
                }
            }
            out
        }
    }
}
