use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

use ropey::{Rope, RopeBuilder};

use crate::command::{Command, Motion};
use crate::encoding::{
    Encoding, LineEnding, decode_bytes, decode_win1252_byte, encode_text, encode_win1252_char,
};
use crate::error::CoreError;
use crate::io::atomic_write_with;

/// A cursor/selection represented by character indices into the document.
/// When `anchor == head`, there is no active selection (just a caret at `head`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn caret(pos: usize) -> Self {
        Self {
            anchor: pos,
            head: pos,
        }
    }

    pub fn is_empty(self) -> bool {
        self.anchor == self.head
    }

    pub fn start(self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn end(self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn range(self) -> Range<usize> {
        self.start()..self.end()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EditEntry {
    start_char: usize,
    deleted: String,
    inserted: String,
    before_sel: Selection,
    after_sel: Selection,
    before_rev: u64,
    after_rev: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CharClass {
    Whitespace,
    Word,
    Punct,
}

pub(crate) fn char_class(c: char) -> CharClass {
    if c.is_whitespace() {
        CharClass::Whitespace
    } else if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

pub(crate) fn is_line_break(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{000B}' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
    )
}

/// A match range in character indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    pub start: usize,
    pub end: usize,
}

pub(crate) fn find_all_in_chars(
    haystack: &[char],
    needle: &str,
    case_sensitive: bool,
) -> Vec<Match> {
    let needle_chars: Vec<char> = needle.chars().collect();
    if needle_chars.is_empty() || needle_chars.len() > haystack.len() {
        return Vec::new();
    }
    let mut matches = Vec::new();
    let nlen = needle_chars.len();
    let mut i = 0;
    while i + nlen <= haystack.len() {
        let eq = if case_sensitive {
            haystack[i..i + nlen] == needle_chars[..]
        } else {
            haystack[i..i + nlen]
                .iter()
                .zip(needle_chars.iter())
                .all(|(a, b)| a.to_lowercase().eq(b.to_lowercase()))
        };
        if eq {
            matches.push(Match {
                start: i,
                end: i + nlen,
            });
            i += nlen;
        } else {
            i += 1;
        }
    }
    matches
}

/// Core text editor state, completely independent of any GUI or TUI framework.
#[derive(Debug, Clone)]
pub struct Editor {
    rope: Rope,
    selection: Selection,
    preferred_col: Option<usize>,
    undo_stack: Vec<EditEntry>,
    redo_stack: Vec<EditEntry>,
    current_rev: u64,
    next_rev: u64,
    saved_rev: u64,
    encoding: Encoding,
    line_ending: LineEnding,
    path: Option<PathBuf>,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl Editor {
    pub fn new() -> Self {
        Self {
            rope: Rope::new(),
            selection: Selection::caret(0),
            preferred_col: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            current_rev: 0,
            next_rev: 1,
            saved_rev: 0,
            encoding: Encoding::Utf8,
            line_ending: LineEnding::os_default(),
            path: None,
        }
    }

    /// Create a new empty document associated with `path` (without touching disk until saved).
    pub fn with_path(path: PathBuf) -> Self {
        let mut ed = Self::new();
        ed.path = Some(path);
        ed
    }

    /// Construct an editor from an in-memory UTF-8 string (useful for tests/fuzzing).
    pub fn from_text(text: &str) -> Self {
        let cleaned: String = text.chars().filter(|&c| c != '\0').collect();
        let line_ending = LineEnding::detect(&cleaned);
        Self {
            rope: Rope::from_str(&cleaned),
            selection: Selection::caret(0),
            preferred_col: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            current_rev: 0,
            next_rev: 1,
            saved_rev: 0,
            encoding: Encoding::Utf8,
            line_ending,
            path: None,
        }
    }

    /// Decode raw file bytes strictly and construct an editor preserving encoding & line endings.
    pub fn from_bytes(bytes: &[u8], path: Option<PathBuf>) -> Result<Self, CoreError> {
        let (text, encoding) = decode_bytes(bytes)?;
        let line_ending = LineEnding::detect(&text);
        Ok(Self {
            rope: Rope::from_str(&text),
            selection: Selection::caret(0),
            preferred_col: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            current_rev: 0,
            next_rev: 1,
            saved_rev: 0,
            encoding,
            line_ending,
            path,
        })
    }

    /// Open a file from disk with strict encoding validation.
    /// Streams UTF-8 files directly into `RopeBuilder` in 64 KiB chunks to avoid
    /// allocating full-file intermediate `Vec<u8>` and `String` buffers.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, CoreError> {
        let path = path.as_ref();
        let mut file = match std::fs::File::open(path) {
            Ok(f) => f,
            Err(e) => {
                crate::diag::error(&format!("open read failed '{}': {e}", path.display()));
                return Err(e.into());
            }
        };

        // Peek first 3 bytes for BOM detection
        let mut header = [0u8; 3];
        let mut header_len = 0usize;
        while header_len < header.len() {
            let n = file.read(&mut header[header_len..])?;
            if n == 0 {
                break;
            }
            header_len += n;
        }
        let head = &header[..header_len];

        // UTF-16 BOM files are uncommon; decode via existing strict path.
        if head.starts_with(&[0xFF, 0xFE]) || head.starts_with(&[0xFE, 0xFF]) {
            let mut bytes = head.to_vec();
            file.read_to_end(&mut bytes)?;
            return match Self::from_bytes(&bytes, Some(path.to_path_buf())) {
                Ok(ed) => {
                    crate::diag::info(&format!(
                        "opened '{}' ({} bytes, {}, {}, {} lines)",
                        path.display(),
                        bytes.len(),
                        ed.encoding.label(),
                        ed.line_ending.label(),
                        ed.len_lines()
                    ));
                    Ok(ed)
                }
                Err(e) => {
                    crate::diag::error(&format!("open decode failed '{}': {e}", path.display()));
                    Err(e)
                }
            };
        }

        let (encoding, initial_slice): (Encoding, &[u8]) = if head == [0xEF, 0xBB, 0xBF] {
            (Encoding::Utf8Bom, &[])
        } else {
            (Encoding::Utf8, head)
        };

        let mut total_bytes = header_len;
        let mut builder = RopeBuilder::new();
        let mut buf = vec![0u8; 64 * 1024 + 4];
        let mut pending = 0usize;
        if !initial_slice.is_empty() {
            buf[..initial_slice.len()].copy_from_slice(initial_slice);
            pending = initial_slice.len();
        }
        let mut detected_le: Option<LineEnding> = None;
        let mut prev_ended_with_cr = false;
        let mut fallback_win1252 = false;

        loop {
            let n = file.read(&mut buf[pending..pending + 64 * 1024])?;
            total_bytes += n;
            let end = pending + n;
            if end == 0 {
                break;
            }
            let chunk = &buf[..end];
            if chunk.contains(&0) {
                crate::diag::error(&format!(
                    "open decode failed '{}': binary file",
                    path.display()
                ));
                return Err(CoreError::BinaryFile);
            }

            let mut record_le = |valid: &str, is_eof: bool| {
                if detected_le.is_none() {
                    if prev_ended_with_cr && valid.starts_with('\n') {
                        detected_le = Some(LineEnding::CrLf);
                    } else if valid.contains('\n') || is_eof {
                        detected_le = Some(LineEnding::detect(valid));
                    }
                }
                prev_ended_with_cr = valid.ends_with('\r');
            };

            match std::str::from_utf8(chunk) {
                Ok(valid) => {
                    record_le(valid, n == 0);
                    builder.append(valid);
                    pending = 0;
                }
                Err(e) => {
                    let valid_up_to = e.valid_up_to();
                    if valid_up_to > 0 {
                        let valid = std::str::from_utf8(&chunk[..valid_up_to])
                            .map_err(|_| CoreError::UnsupportedEncoding)?;
                        record_le(valid, false);
                        builder.append(valid);
                    }
                    if e.error_len().is_some() || n == 0 {
                        if encoding == Encoding::Utf8 {
                            fallback_win1252 = true;
                            break;
                        }
                        crate::diag::error(&format!(
                            "open decode failed '{}': invalid UTF-8",
                            path.display()
                        ));
                        return Err(CoreError::UnsupportedEncoding);
                    }
                    let rem = end - valid_up_to;
                    buf.copy_within(valid_up_to..end, 0);
                    pending = rem;
                }
            }

            if n == 0 {
                break;
            }
        }

        if fallback_win1252 {
            file.seek(SeekFrom::Start(0))?;
            let mut w_builder = RopeBuilder::new();
            let mut w_buf = vec![0u8; 64 * 1024];
            let mut w_str = String::with_capacity(64 * 1024);
            let mut w_le: Option<LineEnding> = None;
            let mut w_prev_cr = false;
            let mut w_total = 0usize;

            loop {
                let n = file.read(&mut w_buf)?;
                if n == 0 {
                    break;
                }
                w_total += n;
                w_str.clear();
                for &b in &w_buf[..n] {
                    if b == 0 {
                        crate::diag::error(&format!(
                            "open decode failed '{}': binary file",
                            path.display()
                        ));
                        return Err(CoreError::BinaryFile);
                    }
                    let Some(ch) = decode_win1252_byte(b) else {
                        crate::diag::error(&format!(
                            "open decode failed '{}': invalid UTF-8 / Windows-1252",
                            path.display()
                        ));
                        return Err(CoreError::UnsupportedEncoding);
                    };
                    w_str.push(ch);
                }
                if w_le.is_none() {
                    if w_prev_cr && w_str.starts_with('\n') {
                        w_le = Some(LineEnding::CrLf);
                    } else if w_str.contains('\n') {
                        w_le = Some(LineEnding::detect(&w_str));
                    }
                }
                w_prev_cr = w_str.ends_with('\r');
                w_builder.append(&w_str);
            }

            let rope = w_builder.finish();
            let line_ending = w_le.unwrap_or_else(LineEnding::os_default);
            let ed = Self {
                rope,
                selection: Selection::caret(0),
                preferred_col: None,
                undo_stack: Vec::new(),
                redo_stack: Vec::new(),
                current_rev: 0,
                next_rev: 1,
                saved_rev: 0,
                encoding: Encoding::Windows1252,
                line_ending,
                path: Some(path.to_path_buf()),
            };
            crate::diag::info(&format!(
                "opened '{}' ({} bytes, {}, {}, {} lines)",
                path.display(),
                w_total,
                ed.encoding.label(),
                ed.line_ending.label(),
                ed.len_lines()
            ));
            return Ok(ed);
        }

        let rope = builder.finish();
        let line_ending = detected_le.unwrap_or_else(LineEnding::os_default);
        let ed = Self {
            rope,
            selection: Selection::caret(0),
            preferred_col: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            current_rev: 0,
            next_rev: 1,
            saved_rev: 0,
            encoding,
            line_ending,
            path: Some(path.to_path_buf()),
        };
        crate::diag::info(&format!(
            "opened '{}' ({} bytes, {}, {}, {} lines)",
            path.display(),
            total_bytes,
            ed.encoding.label(),
            ed.line_ending.label(),
            ed.len_lines()
        ));
        Ok(ed)
    }

    /// Encode the current document using its active `Encoding`.
    pub fn to_bytes(&self) -> Vec<u8> {
        encode_text(&self.text(), self.encoding)
    }

    /// Atomically save to the current file path.
    pub fn save(&mut self) -> Result<(), CoreError> {
        let path = self.path.clone().ok_or(CoreError::NoFilePath)?;
        self.save_as(path)
    }

    /// Atomically save to `path` by streaming rope chunks directly to disk
    /// (avoiding full-file intermediate `String`/`Vec<u8>` allocations)
    /// and update the document's associated path.
    pub fn save_as(&mut self, path: impl AsRef<Path>) -> Result<(), CoreError> {
        let path = path.as_ref();
        // If a Windows-1252 document now contains characters outside Windows-1252,
        // upgrade to UTF-8 so no user-typed characters are lost.
        if self.encoding == Encoding::Windows1252
            && !self
                .rope
                .chunks()
                .all(|c| c.chars().all(|ch| encode_win1252_char(ch).is_some()))
        {
            self.encoding = Encoding::Utf8;
        }
        let encoding = self.encoding;
        let written = match atomic_write_with(path, |w| {
            let mut total = 0usize;
            match encoding {
                Encoding::Utf8 => {
                    for chunk in self.rope.chunks() {
                        w.write_all(chunk.as_bytes())?;
                        total += chunk.len();
                    }
                }
                Encoding::Utf8Bom => {
                    const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
                    w.write_all(&BOM)?;
                    total += BOM.len();
                    for chunk in self.rope.chunks() {
                        w.write_all(chunk.as_bytes())?;
                        total += chunk.len();
                    }
                }
                Encoding::Utf16LeBom => {
                    const BOM: [u8; 2] = [0xFF, 0xFE];
                    w.write_all(&BOM)?;
                    total += BOM.len();
                    for chunk in self.rope.chunks() {
                        for unit in chunk.encode_utf16() {
                            w.write_all(&unit.to_le_bytes())?;
                            total += 2;
                        }
                    }
                }
                Encoding::Utf16BeBom => {
                    const BOM: [u8; 2] = [0xFE, 0xFF];
                    w.write_all(&BOM)?;
                    total += BOM.len();
                    for chunk in self.rope.chunks() {
                        for unit in chunk.encode_utf16() {
                            w.write_all(&unit.to_be_bytes())?;
                            total += 2;
                        }
                    }
                }
                Encoding::Windows1252 => {
                    let mut tmp = Vec::with_capacity(4096);
                    for chunk in self.rope.chunks() {
                        tmp.clear();
                        for ch in chunk.chars() {
                            if let Some(b) = encode_win1252_char(ch) {
                                tmp.push(b);
                            }
                        }
                        w.write_all(&tmp)?;
                        total += tmp.len();
                    }
                }
            }
            Ok(total)
        }) {
            Ok(n) => n,
            Err(e) => {
                crate::diag::error(&format!("save failed '{}': {e}", path.display()));
                return Err(e);
            }
        };
        self.path = Some(path.to_path_buf());
        self.saved_rev = self.current_rev;
        crate::diag::info(&format!(
            "saved '{}' ({} bytes, {}, {})",
            path.display(),
            written,
            self.encoding.label(),
            self.line_ending.label()
        ));
        Ok(())
    }

    pub fn revision(&self) -> u64 {
        self.current_rev
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    pub fn set_encoding(&mut self, encoding: Encoding) {
        if self.encoding != encoding {
            self.encoding = encoding;
            // Mark dirty by advancing revision outside undo stack? Keep simple:
            // changing encoding marks file dirty until saved.
            self.saved_rev = u64::MAX;
        }
    }

    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    pub fn set_line_ending(&mut self, line_ending: LineEnding) {
        self.line_ending = line_ending;
    }

    pub fn is_dirty(&self) -> bool {
        self.current_rev != self.saved_rev
    }

    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len_chars() == 0
    }

    pub fn len_lines(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    pub fn cursor(&self) -> usize {
        self.selection.head
    }

    pub fn selected_text(&self) -> Option<String> {
        if self.selection.is_empty() {
            None
        } else {
            Some(self.rope.slice(self.selection.range()).to_string())
        }
    }

    /// Return the 0-based `(line, col)` of the cursor head (in characters).
    pub fn cursor_line_col(&self) -> (usize, usize) {
        self.char_to_line_col(self.selection.head)
    }

    pub fn char_to_line_col(&self, char_idx: usize) -> (usize, usize) {
        let idx = char_idx.min(self.rope.len_chars());
        let line = self.rope.char_to_line(idx);
        let line_start = self.rope.line_to_char(line);
        (line, idx - line_start)
    }

    /// Return the display text of `line_idx` with any trailing line break stripped.
    pub fn line_display(&self, line_idx: usize) -> Option<String> {
        if line_idx >= self.rope.len_lines() {
            return None;
        }
        let s = self.rope.line(line_idx).to_string();
        Some(strip_trailing_line_break(&s).to_owned())
    }

    /// Character length of `line_idx` excluding any trailing line break.
    pub fn line_display_len(&self, line_idx: usize) -> usize {
        let line = self.rope.line(line_idx);
        let mut len = line.len_chars();
        if len >= 2 && line.char(len - 2) == '\r' && line.char(len - 1) == '\n' {
            len -= 2;
        } else if len >= 1 && is_line_break(line.char(len - 1)) {
            len -= 1;
        }
        len
    }

    /// Maximum display length across all lines in the document.
    pub fn max_line_display_len(&self) -> usize {
        (0..self.rope.len_lines())
            .map(|i| self.line_display_len(i))
            .max()
            .unwrap_or(0)
    }

    /// Find non-overlapping matches of a single-line `needle` within `line_idx`,
    /// returning `(start_col, end_col)` character column ranges relative to that line.
    pub fn find_in_line(
        &self,
        line_idx: usize,
        needle: &str,
        case_sensitive: bool,
    ) -> Vec<(usize, usize)> {
        if needle.is_empty() || needle.chars().any(is_line_break) {
            return Vec::new();
        }
        let Some(line) = self.line_display(line_idx) else {
            return Vec::new();
        };
        if case_sensitive && line.is_ascii() && needle.is_ascii() {
            let mut out = Vec::new();
            let mut pos = 0;
            while let Some(rel) = line[pos..].find(needle) {
                let start = pos + rel;
                let end = start + needle.len();
                out.push((start, end));
                pos = end;
            }
            return out;
        }
        let chars: Vec<char> = line.chars().collect();
        find_all_in_chars(&chars, needle, case_sensitive)
            .into_iter()
            .map(|m| (m.start, m.end))
            .collect()
    }

    /// Count non-overlapping matches of `needle` up to `cap`, returning `(count, truncated)`.
    pub fn count_matches_capped(
        &self,
        needle: &str,
        case_sensitive: bool,
        cap: usize,
    ) -> (usize, bool) {
        if needle.is_empty() {
            return (0, false);
        }
        if !needle.chars().any(is_line_break) {
            let mut count = 0usize;
            for line_idx in 0..self.rope.len_lines() {
                count += self.find_in_line(line_idx, needle, case_sensitive).len();
                if count > cap {
                    return (cap, true);
                }
            }
            return (count, false);
        }
        let total = self.find_all(needle, case_sensitive).len();
        if total > cap {
            (cap, true)
        } else {
            (total, false)
        }
    }

    /// Find all non-overlapping matches of `needle` as character-index ranges.
    pub fn find_all(&self, needle: &str, case_sensitive: bool) -> Vec<Match> {
        if needle.is_empty() {
            return Vec::new();
        }
        if !needle.chars().any(is_line_break) {
            let mut out = Vec::new();
            for line_idx in 0..self.rope.len_lines() {
                let line_start = self.rope.line_to_char(line_idx);
                for (sc, ec) in self.find_in_line(line_idx, needle, case_sensitive) {
                    out.push(Match {
                        start: line_start + sc,
                        end: line_start + ec,
                    });
                }
            }
            return out;
        }
        let chars: Vec<char> = self.rope.chars().collect();
        find_all_in_chars(&chars, needle, case_sensitive)
    }

    /// Jump to and select the next match at or after `from_char` (wrapping around).
    pub fn find_next_from(&mut self, from_char: usize, needle: &str, case_sensitive: bool) -> bool {
        if needle.is_empty() {
            return false;
        }
        let after = from_char.min(self.rope.len_chars());
        if !needle.chars().any(is_line_break) {
            let total_lines = self.rope.len_lines();
            if total_lines == 0 {
                return false;
            }
            let start_line = self.rope.char_to_line(after);
            let start_col = after.saturating_sub(self.rope.line_to_char(start_line));

            let mut found: Option<Match> = None;
            for offset in 0..=total_lines {
                let line_idx = (start_line + offset) % total_lines;
                let line_char = self.rope.line_to_char(line_idx);
                for (sc, ec) in self.find_in_line(line_idx, needle, case_sensitive) {
                    if offset == 0 && sc < start_col {
                        continue;
                    }
                    found = Some(Match {
                        start: line_char + sc,
                        end: line_char + ec,
                    });
                    break;
                }
                if found.is_some() {
                    break;
                }
            }
            if let Some(m) = found {
                self.preferred_col = None;
                self.selection = Selection {
                    anchor: m.start,
                    head: m.end,
                };
                return true;
            }
            return false;
        }

        let matches = self.find_all(needle, case_sensitive);
        if matches.is_empty() {
            return false;
        }
        let target = matches
            .iter()
            .find(|m| m.start >= after)
            .or_else(|| matches.first())
            .copied();
        if let Some(m) = target {
            self.preferred_col = None;
            self.selection = Selection {
                anchor: m.start,
                head: m.end,
            };
            true
        } else {
            false
        }
    }

    /// Jump to and select the next match after the current selection (wrapping around).
    pub fn find_next(&mut self, needle: &str, case_sensitive: bool) -> bool {
        self.find_next_from(self.selection.end(), needle, case_sensitive)
    }

    /// Jump to and select the previous match before the current selection (wrapping around).
    pub fn find_prev(&mut self, needle: &str, case_sensitive: bool) -> bool {
        if needle.is_empty() {
            return false;
        }
        let before = self.selection.start();
        if !needle.chars().any(is_line_break) {
            let total_lines = self.rope.len_lines();
            if total_lines == 0 {
                return false;
            }
            let start_line = self.rope.char_to_line(before.min(self.rope.len_chars()));
            let start_col = before.saturating_sub(self.rope.line_to_char(start_line));

            let mut found: Option<Match> = None;
            for offset in 0..=total_lines {
                let line_idx = (start_line + total_lines - (offset % total_lines)) % total_lines;
                let line_char = self.rope.line_to_char(line_idx);
                for (sc, ec) in self
                    .find_in_line(line_idx, needle, case_sensitive)
                    .into_iter()
                    .rev()
                {
                    if offset == 0 && ec > start_col {
                        continue;
                    }
                    found = Some(Match {
                        start: line_char + sc,
                        end: line_char + ec,
                    });
                    break;
                }
                if found.is_some() {
                    break;
                }
            }
            if let Some(m) = found {
                self.preferred_col = None;
                self.selection = Selection {
                    anchor: m.start,
                    head: m.end,
                };
                return true;
            }
            return false;
        }

        let matches = self.find_all(needle, case_sensitive);
        if matches.is_empty() {
            return false;
        }
        let target = matches
            .iter()
            .rev()
            .find(|m| m.end <= before)
            .or_else(|| matches.last())
            .copied();
        if let Some(m) = target {
            self.preferred_col = None;
            self.selection = Selection {
                anchor: m.start,
                head: m.end,
            };
            true
        } else {
            false
        }
    }

    /// If the current selection matches `needle`, replace it with `replacement`, then advance to the next match.
    pub fn replace_current_and_find_next(
        &mut self,
        needle: &str,
        replacement: &str,
        case_sensitive: bool,
    ) -> bool {
        if needle.is_empty() {
            return false;
        }
        let matches_sel = self.selected_text().is_some_and(|sel| {
            if case_sensitive {
                sel == needle
            } else {
                sel.chars()
                    .zip(needle.chars())
                    .all(|(a, b)| a.to_lowercase().eq(b.to_lowercase()))
                    && sel.chars().count() == needle.chars().count()
            }
        });
        if matches_sel {
            let cleaned: String = replacement.chars().filter(|&c| c != '\0').collect();
            if cleaned.is_empty() {
                self.apply(Command::DeleteBackward);
            } else {
                self.apply(Command::InsertText(cleaned));
            }
        }
        self.find_next(needle, case_sensitive)
    }

    /// Apply a pure editing `Command`.
    pub fn apply(&mut self, cmd: Command) {
        match cmd {
            Command::InsertChar(ch) => {
                if ch == '\0' {
                    return;
                }
                let mut buf = [0u8; 4];
                let s = ch.encode_utf8(&mut buf);
                self.replace_selection(s);
            }
            Command::InsertText(text) => {
                let cleaned: String = text.chars().filter(|&c| c != '\0').collect();
                if cleaned.is_empty() && self.selection.is_empty() {
                    return;
                }
                if cleaned.is_empty() {
                    return;
                }
                self.replace_selection(&cleaned);
            }
            Command::InsertNewline => {
                let nl = self.line_ending.as_str();
                self.replace_selection(nl);
            }
            Command::DeleteBackward => {
                if !self.selection.is_empty() {
                    self.delete_range(self.selection.range());
                } else if self.selection.head > 0 {
                    let start = self.step_left(self.selection.head);
                    self.delete_range(start..self.selection.head);
                }
            }
            Command::DeleteForward => {
                if !self.selection.is_empty() {
                    self.delete_range(self.selection.range());
                } else if self.selection.head < self.rope.len_chars() {
                    let end = self.step_right(self.selection.head);
                    self.delete_range(self.selection.head..end);
                }
            }
            Command::DeleteWordBackward => {
                if !self.selection.is_empty() {
                    self.delete_range(self.selection.range());
                } else if self.selection.head > 0 {
                    let start = self.word_left(self.selection.head);
                    self.delete_range(start..self.selection.head);
                }
            }
            Command::DeleteWordForward => {
                if !self.selection.is_empty() {
                    self.delete_range(self.selection.range());
                } else if self.selection.head < self.rope.len_chars() {
                    let end = self.word_right(self.selection.head);
                    self.delete_range(self.selection.head..end);
                }
            }
            Command::DeleteLine => {
                let (line, _) = self.cursor_line_col();
                let start = self.rope.line_to_char(line);
                let end = if line + 1 < self.rope.len_lines() {
                    self.rope.line_to_char(line + 1)
                } else {
                    self.rope.len_chars()
                };
                if start < end {
                    self.delete_range(start..end);
                }
            }
            Command::Move {
                motion,
                extend_selection,
            } => {
                self.apply_motion(motion, extend_selection);
            }
            Command::SelectWordAt { line, col } => {
                self.preferred_col = None;
                let target_line = line.min(self.rope.len_lines().saturating_sub(1));
                let line_start = self.rope.line_to_char(target_line);
                let line_len = self.line_display_len(target_line);
                if line_len == 0 {
                    self.selection = Selection::caret(line_start);
                    return;
                }
                let clamped_col = col.min(line_len.saturating_sub(1));
                let pos = line_start + clamped_col;
                let cls = char_class(self.rope.char(pos));
                let mut start = pos;
                while start > line_start && char_class(self.rope.char(start - 1)) == cls {
                    start -= 1;
                }
                let line_end = line_start + line_len;
                let mut end = pos + 1;
                while end < line_end && char_class(self.rope.char(end)) == cls {
                    end += 1;
                }
                self.selection = Selection {
                    anchor: start,
                    head: end,
                };
            }
            Command::SelectLineAt { line } => {
                self.preferred_col = None;
                let target_line = line.min(self.rope.len_lines().saturating_sub(1));
                let start = self.rope.line_to_char(target_line);
                let end = start + self.line_display_len(target_line);
                self.selection = Selection {
                    anchor: start,
                    head: end,
                };
            }
            Command::SelectAll => {
                self.preferred_col = None;
                self.selection = Selection {
                    anchor: 0,
                    head: self.rope.len_chars(),
                };
            }
            Command::ClearSelection => {
                self.preferred_col = None;
                self.selection = Selection::caret(self.selection.head);
            }
            Command::ReplaceAll {
                needle,
                replacement,
                case_sensitive,
            } => {
                self.replace_all(&needle, &replacement, case_sensitive);
            }
            Command::Undo => {
                self.undo();
            }
            Command::Redo => {
                self.redo();
            }
        }
    }

    fn replace_selection(&mut self, text: &str) {
        self.preferred_col = None;
        let range = self.selection.range();
        let before_sel = self.selection;
        let deleted = self.rope.slice(range.clone()).to_string();
        let start = range.start;

        if !range.is_empty() {
            self.rope.remove(range);
        }
        self.rope.insert(start, text);

        let inserted_chars = text.chars().count();
        let new_pos = start + inserted_chars;
        let after_sel = Selection::caret(new_pos);

        let before_rev = self.current_rev;
        let after_rev = self.next_rev;
        self.next_rev += 1;
        self.current_rev = after_rev;
        self.selection = after_sel;

        self.undo_stack.push(EditEntry {
            start_char: start,
            deleted,
            inserted: text.to_owned(),
            before_sel,
            after_sel,
            before_rev,
            after_rev,
        });
        self.redo_stack.clear();
    }

    /// Replace all non-overlapping occurrences of `needle` with `replacement` in a single
    /// undoable step, returning the number of replacements made.
    pub fn replace_all(&mut self, needle: &str, replacement: &str, case_sensitive: bool) -> usize {
        let matches = self.find_all(needle, case_sensitive);
        let count = matches.len();
        if count == 0 {
            return 0;
        }
        let cleaned_rep: String = replacement.chars().filter(|&c| c != '\0').collect();
        let span_start = matches.first().unwrap().start;
        let span_end = matches.last().unwrap().end;
        let before_sel = self.selection;
        let deleted = self.rope.slice(span_start..span_end).to_string();

        let mut inserted = String::new();
        let mut prev = span_start;
        for m in &matches {
            if m.start > prev {
                inserted.push_str(&self.rope.slice(prev..m.start).to_string());
            }
            inserted.push_str(&cleaned_rep);
            prev = m.end;
        }

        self.preferred_col = None;
        self.rope.remove(span_start..span_end);
        self.rope.insert(span_start, &inserted);

        let new_pos = span_start + inserted.chars().count();
        let after_sel = Selection::caret(new_pos);

        let before_rev = self.current_rev;
        let after_rev = self.next_rev;
        self.next_rev += 1;
        self.current_rev = after_rev;
        self.selection = after_sel;

        self.undo_stack.push(EditEntry {
            start_char: span_start,
            deleted,
            inserted,
            before_sel,
            after_sel,
            before_rev,
            after_rev,
        });
        self.redo_stack.clear();
        count
    }

    fn delete_range(&mut self, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        self.preferred_col = None;
        let before_sel = self.selection;
        let deleted = self.rope.slice(range.clone()).to_string();
        let start = range.start;

        self.rope.remove(range);

        let after_sel = Selection::caret(start);
        let before_rev = self.current_rev;
        let after_rev = self.next_rev;
        self.next_rev += 1;
        self.current_rev = after_rev;
        self.selection = after_sel;

        self.undo_stack.push(EditEntry {
            start_char: start,
            deleted,
            inserted: String::new(),
            before_sel,
            after_sel,
            before_rev,
            after_rev,
        });
        self.redo_stack.clear();
    }

    fn undo(&mut self) {
        let Some(entry) = self.undo_stack.pop() else {
            return;
        };
        self.preferred_col = None;
        let inserted_chars = entry.inserted.chars().count();
        if inserted_chars > 0 {
            self.rope
                .remove(entry.start_char..(entry.start_char + inserted_chars));
        }
        if !entry.deleted.is_empty() {
            self.rope.insert(entry.start_char, &entry.deleted);
        }
        self.selection = entry.before_sel;
        self.current_rev = entry.before_rev;
        self.redo_stack.push(entry);
    }

    fn redo(&mut self) {
        let Some(entry) = self.redo_stack.pop() else {
            return;
        };
        self.preferred_col = None;
        let deleted_chars = entry.deleted.chars().count();
        if deleted_chars > 0 {
            self.rope
                .remove(entry.start_char..(entry.start_char + deleted_chars));
        }
        if !entry.inserted.is_empty() {
            self.rope.insert(entry.start_char, &entry.inserted);
        }
        self.selection = entry.after_sel;
        self.current_rev = entry.after_rev;
        self.undo_stack.push(entry);
    }

    fn apply_motion(&mut self, motion: Motion, extend: bool) {
        let is_vertical = matches!(
            motion,
            Motion::Up | Motion::Down | Motion::PageUp(_) | Motion::PageDown(_)
        );
        if !is_vertical {
            self.preferred_col = None;
        }

        // Standard collapse behavior for Left/Right on an active selection
        if !extend && !self.selection.is_empty() {
            match motion {
                Motion::Left => {
                    self.selection = Selection::caret(self.selection.start());
                    return;
                }
                Motion::Right => {
                    self.selection = Selection::caret(self.selection.end());
                    return;
                }
                _ => {}
            }
        }

        let new_head = match motion {
            Motion::Left => self.step_left(self.selection.head),
            Motion::Right => self.step_right(self.selection.head),
            Motion::Up => self.move_vertical(-1),
            Motion::Down => self.move_vertical(1),
            Motion::PageUp(n) => self.move_vertical(-(n.max(1) as isize)),
            Motion::PageDown(n) => self.move_vertical(n.max(1) as isize),
            Motion::LineStart => {
                let (line, _) = self.cursor_line_col();
                self.rope.line_to_char(line)
            }
            Motion::LineEnd => {
                let (line, _) = self.cursor_line_col();
                self.rope.line_to_char(line) + self.line_display_len(line)
            }
            Motion::WordLeft => self.word_left(self.selection.head),
            Motion::WordRight => self.word_right(self.selection.head),
            Motion::DocStart => 0,
            Motion::DocEnd => self.rope.len_chars(),
            Motion::LineCol { line, col } => {
                let target_line = line.min(self.rope.len_lines().saturating_sub(1));
                let target_col = col.min(self.line_display_len(target_line));
                self.rope.line_to_char(target_line) + target_col
            }
        };

        if extend {
            self.selection.head = new_head;
        } else {
            self.selection = Selection::caret(new_head);
        }
    }

    fn move_vertical(&mut self, delta: isize) -> usize {
        let (cur_line, cur_col) = self.cursor_line_col();
        let target_col = *self.preferred_col.get_or_insert(cur_col);
        let max_line = self.rope.len_lines().saturating_sub(1);
        let target_line = if delta < 0 {
            cur_line.saturating_sub(delta.unsigned_abs())
        } else {
            (cur_line.saturating_add(delta as usize)).min(max_line)
        };
        let clamped_col = target_col.min(self.line_display_len(target_line));
        self.rope.line_to_char(target_line) + clamped_col
    }

    fn step_left(&self, pos: usize) -> usize {
        if pos == 0 {
            return 0;
        }
        if pos >= 2 && self.rope.char(pos - 2) == '\r' && self.rope.char(pos - 1) == '\n' {
            pos - 2
        } else {
            pos - 1
        }
    }

    fn step_right(&self, pos: usize) -> usize {
        let len = self.rope.len_chars();
        if pos >= len {
            return len;
        }
        if pos + 1 < len && self.rope.char(pos) == '\r' && self.rope.char(pos + 1) == '\n' {
            pos + 2
        } else {
            pos + 1
        }
    }

    fn word_left(&self, mut pos: usize) -> usize {
        while pos > 0 {
            let prev = self.step_left(pos);
            if char_class(self.rope.char(prev)) == CharClass::Whitespace {
                pos = prev;
            } else {
                break;
            }
        }
        if pos == 0 {
            return 0;
        }
        let target_class = char_class(self.rope.char(self.step_left(pos)));
        while pos > 0 {
            let prev = self.step_left(pos);
            if char_class(self.rope.char(prev)) == target_class {
                pos = prev;
            } else {
                break;
            }
        }
        pos
    }

    fn word_right(&self, mut pos: usize) -> usize {
        let len = self.rope.len_chars();
        if pos >= len {
            return len;
        }
        let start_class = char_class(self.rope.char(pos));
        if start_class != CharClass::Whitespace {
            while pos < len && char_class(self.rope.char(pos)) == start_class {
                pos = self.step_right(pos);
            }
        }
        while pos < len && char_class(self.rope.char(pos)) == CharClass::Whitespace {
            pos = self.step_right(pos);
        }
        pos
    }
}

pub(crate) fn strip_trailing_line_break(s: &str) -> &str {
    if let Some(stripped) = s.strip_suffix("\r\n") {
        return stripped;
    }
    if let Some(last) = s.chars().next_back()
        && is_line_break(last)
    {
        return &s[..s.len() - last.len_utf8()];
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn crlf_navigation_and_backspace_never_splits_crlf() {
        let mut ed = Editor::from_text("ab\r\ncd");
        // Move right: a -> b -> past \r\n -> c
        ed.apply(Command::Move {
            motion: Motion::Right,
            extend_selection: false,
        });
        ed.apply(Command::Move {
            motion: Motion::Right,
            extend_selection: false,
        });
        assert_eq!(ed.cursor_line_col(), (0, 2));
        ed.apply(Command::Move {
            motion: Motion::Right,
            extend_selection: false,
        });
        assert_eq!(ed.cursor_line_col(), (1, 0));

        // Backspace at start of line 2 deletes the entire \r\n as one unit
        ed.apply(Command::DeleteBackward);
        assert_eq!(ed.text(), "abcd");
        assert_eq!(ed.cursor_line_col(), (0, 2));

        // Undo restores exact \r\n
        ed.apply(Command::Undo);
        assert_eq!(ed.text(), "ab\r\ncd");
        assert_eq!(ed.cursor_line_col(), (1, 0));
    }

    #[test]
    fn word_motion_and_word_delete_boundaries() {
        let mut ed = Editor::from_text("foo_bar(baz)  qux");
        ed.apply(Command::DeleteWordForward);
        assert_eq!(ed.text(), "(baz)  qux");

        ed.apply(Command::Move {
            motion: Motion::DocEnd,
            extend_selection: false,
        });
        ed.apply(Command::DeleteWordBackward);
        assert_eq!(ed.text(), "(baz)  ");
    }

    #[test]
    fn delete_line_first_middle_last_and_only() {
        let mut ed = Editor::from_text("one\ntwo\nthree");
        ed.apply(Command::Move {
            motion: Motion::Down,
            extend_selection: false,
        });
        ed.apply(Command::DeleteLine);
        assert_eq!(ed.text(), "one\nthree");

        ed.apply(Command::DeleteLine);
        assert_eq!(ed.text(), "one\n");

        ed.apply(Command::Move {
            motion: Motion::DocStart,
            extend_selection: false,
        });
        ed.apply(Command::DeleteLine);
        assert_eq!(ed.text(), "");
    }

    #[test]
    fn select_word_at_and_select_line_at() {
        let mut ed = Editor::from_text("hello world_123!\nsecond line");
        ed.apply(Command::SelectWordAt { line: 0, col: 8 });
        assert_eq!(ed.selected_text().as_deref(), Some("world_123"));

        ed.apply(Command::SelectLineAt { line: 1 });
        assert_eq!(ed.selected_text().as_deref(), Some("second line"));
    }

    #[test]
    fn undo_redo_branching_and_dirty_flag() {
        let mut ed = Editor::from_text("abc");
        assert!(!ed.is_dirty());

        ed.apply(Command::InsertChar('X'));
        assert!(ed.is_dirty());

        ed.apply(Command::Undo);
        assert!(!ed.is_dirty());
        assert_eq!(ed.text(), "abc");

        // Branching edit after undo marks dirty and clears redo
        ed.apply(Command::InsertChar('Y'));
        assert!(ed.is_dirty());
        ed.apply(Command::Redo);
        assert_eq!(ed.text(), "Yabc");
    }

    #[test]
    fn atomic_save_failure_leaves_existing_file_untouched() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("note.txt");
        std::fs::write(&file, "original").unwrap();

        let mut ed = Editor::open(&file).unwrap();
        ed.apply(Command::InsertText("modified ".to_owned()));

        // Saving to a nonexistent directory must fail cleanly
        let bad_path = dir.path().join("no_such_dir").join("note.txt");
        assert!(ed.save_as(&bad_path).is_err());
        assert!(ed.is_dirty());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "original");
    }

    #[test]
    fn streaming_open_handles_multibyte_chunk_boundary_and_fast_find() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("chunk_boundary.txt");

        // Place a 4-byte emoji right across the 64 KiB read boundary
        let mut content = "a".repeat(64 * 1024 - 2);
        content.push('🦀');
        content.push_str("\nsecond line with Needle\nthird line with needle\n");
        std::fs::write(&file, &content).unwrap();

        let mut ed = Editor::open(&file).unwrap();
        assert_eq!(ed.text(), content);
        assert_eq!(ed.len_lines(), 4);

        // Line-level find and capped count
        assert_eq!(ed.find_in_line(1, "needle", false), vec![(17, 23)]);
        assert_eq!(ed.find_in_line(1, "needle", true), vec![]);
        assert_eq!(ed.count_matches_capped("needle", false, 1), (1, true));
        assert_eq!(ed.count_matches_capped("needle", false, 10), (2, false));

        assert!(ed.find_next("needle", false));
        assert_eq!(ed.selected_text().as_deref(), Some("Needle"));
        assert!(ed.find_next("needle", false));
        assert_eq!(ed.selected_text().as_deref(), Some("needle"));
        assert!(ed.find_prev("needle", false));
        assert_eq!(ed.selected_text().as_deref(), Some("Needle"));

        // Streaming save_as round-trips cleanly
        let out_file = dir.path().join("saved.txt");
        ed.save_as(&out_file).unwrap();
        assert_eq!(std::fs::read_to_string(&out_file).unwrap(), content);
    }

    #[test]
    fn search_handles_unicode_line_break_in_needle() {
        let mut ed = Editor::from_text("foo\u{2028}bar");
        let matches = ed.find_all("o\u{2028}b", true);
        assert_eq!(matches.len(), 1);
        assert!(ed.find_next("o\u{2028}b", true));
        assert_eq!(ed.selected_text().as_deref(), Some("o\u{2028}b"));
    }

    #[test]
    fn windows_1252_open_and_save_round_trips_losslessly() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("readme.txt");
        // Includes Windows-1252 copyright (0xA9), euro (0x80), smart quotes (0x93/0x94), CRLF
        let raw = b"Copyright \xa9 2026 \x80 \x93Klar\x94\r\nLine 2\r\n";
        std::fs::write(&file, raw).unwrap();

        let mut ed = Editor::open(&file).unwrap();
        assert_eq!(ed.encoding(), Encoding::Windows1252);
        assert_eq!(ed.line_ending(), LineEnding::CrLf);
        assert_eq!(ed.text(), "Copyright © 2026 € “Klar”\r\nLine 2\r\n");

        // Saving preserves Windows-1252 bytes verbatim
        let out = dir.path().join("out.txt");
        ed.save_as(&out).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), raw);

        // Typing a non-Windows-1252 character upgrades cleanly to UTF-8 on save
        ed.apply(Command::InsertText("🦀".to_owned()));
        ed.save_as(&out).unwrap();
        assert_eq!(ed.encoding(), Encoding::Utf8);
        assert!(std::fs::read_to_string(&out).unwrap().starts_with('🦀'));
    }
}
