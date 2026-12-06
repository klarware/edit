//! Dead-simple, obviously-correct reference implementation of `Editor`.
//!
//! Backed by a flat `Vec<char>` and full-buffer snapshots for undo/redo.
//! Used as the differential oracle for `proptest` and `cargo-fuzz` to verify
//! that `Editor` never corrupts text, cursor/selection state, or dirty tracking.

use crate::command::{Command, Motion};
use crate::editor::{CharClass, Selection, char_class, find_all_in_chars, is_line_break};
use crate::encoding::LineEnding;

#[derive(Debug, Clone)]
struct UndoEntry {
    before_chars: Vec<char>,
    before_sel: Selection,
    before_rev: u64,
    after_chars: Vec<char>,
    after_sel: Selection,
    after_rev: u64,
}

#[derive(Debug, Clone)]
pub struct ReferenceEditor {
    chars: Vec<char>,
    selection: Selection,
    preferred_col: Option<usize>,
    undo_stack: Vec<UndoEntry>,
    redo_stack: Vec<UndoEntry>,
    current_rev: u64,
    next_rev: u64,
    saved_rev: u64,
    line_ending: LineEnding,
}

impl ReferenceEditor {
    pub fn from_text(text: &str) -> Self {
        let cleaned: String = text.chars().filter(|&c| c != '\0').collect();
        let line_ending = LineEnding::detect(&cleaned);
        Self {
            chars: cleaned.chars().collect(),
            selection: Selection::caret(0),
            preferred_col: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            current_rev: 0,
            next_rev: 1,
            saved_rev: 0,
            line_ending,
        }
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    pub fn cursor(&self) -> usize {
        self.selection.head
    }

    pub fn is_dirty(&self) -> bool {
        self.current_rev != self.saved_rev
    }

    pub fn mark_saved(&mut self) {
        self.saved_rev = self.current_rev;
    }

    /// Compute `(line_start, line_end_excl_break, line_end_incl_break)` for every line.
    fn line_spans(&self) -> Vec<(usize, usize, usize)> {
        let mut spans = Vec::new();
        let mut start = 0usize;
        let mut i = 0usize;
        while i < self.chars.len() {
            if self.chars[i] == '\r' && i + 1 < self.chars.len() && self.chars[i + 1] == '\n' {
                spans.push((start, i, i + 2));
                i += 2;
                start = i;
            } else if is_line_break(self.chars[i]) {
                spans.push((start, i, i + 1));
                i += 1;
                start = i;
            } else {
                i += 1;
            }
        }
        spans.push((start, self.chars.len(), self.chars.len()));
        spans
    }

    pub fn len_lines(&self) -> usize {
        self.line_spans().len()
    }

    pub fn cursor_line_col(&self) -> (usize, usize) {
        let spans = self.line_spans();
        let pos = self.selection.head.min(self.chars.len());
        for (idx, &(start, _, end_incl)) in spans.iter().enumerate() {
            let is_last = idx + 1 == spans.len();
            if pos >= start && (pos < end_incl || (is_last && pos == end_incl)) {
                return (idx, pos - start);
            }
        }
        let last = spans.len() - 1;
        (last, pos - spans[last].0)
    }

    pub fn apply(&mut self, cmd: Command) {
        match cmd {
            Command::InsertChar(ch) => {
                if ch == '\0' {
                    return;
                }
                self.replace_selection(&[ch]);
            }
            Command::InsertText(s) => {
                let cleaned: Vec<char> = s.chars().filter(|&c| c != '\0').collect();
                if cleaned.is_empty() {
                    return;
                }
                self.replace_selection(&cleaned);
            }
            Command::InsertNewline => {
                let nl: Vec<char> = self.line_ending.as_str().chars().collect();
                self.replace_selection(&nl);
            }
            Command::DeleteBackward => {
                if !self.selection.is_empty() {
                    self.delete_range(self.selection.start(), self.selection.end());
                } else if self.selection.head > 0 {
                    let start = self.step_left(self.selection.head);
                    self.delete_range(start, self.selection.head);
                }
            }
            Command::DeleteForward => {
                if !self.selection.is_empty() {
                    self.delete_range(self.selection.start(), self.selection.end());
                } else if self.selection.head < self.chars.len() {
                    let end = self.step_right(self.selection.head);
                    self.delete_range(self.selection.head, end);
                }
            }
            Command::DeleteWordBackward => {
                if !self.selection.is_empty() {
                    self.delete_range(self.selection.start(), self.selection.end());
                } else if self.selection.head > 0 {
                    let start = self.word_left(self.selection.head);
                    self.delete_range(start, self.selection.head);
                }
            }
            Command::DeleteWordForward => {
                if !self.selection.is_empty() {
                    self.delete_range(self.selection.start(), self.selection.end());
                } else if self.selection.head < self.chars.len() {
                    let end = self.word_right(self.selection.head);
                    self.delete_range(self.selection.head, end);
                }
            }
            Command::DeleteLine => {
                let spans = self.line_spans();
                let (line, _) = self.cursor_line_col();
                let (start, _, end) = spans[line];
                if start < end {
                    self.delete_range(start, end);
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
                let spans = self.line_spans();
                let target_line = line.min(spans.len() - 1);
                let (line_start, line_end, _) = spans[target_line];
                let line_len = line_end - line_start;
                if line_len == 0 {
                    self.selection = Selection::caret(line_start);
                    return;
                }
                let clamped_col = col.min(line_len - 1);
                let pos = line_start + clamped_col;
                let cls = char_class(self.chars[pos]);
                let mut start = pos;
                while start > line_start && char_class(self.chars[start - 1]) == cls {
                    start -= 1;
                }
                let mut end = pos + 1;
                while end < line_end && char_class(self.chars[end]) == cls {
                    end += 1;
                }
                self.selection = Selection {
                    anchor: start,
                    head: end,
                };
            }
            Command::SelectLineAt { line } => {
                self.preferred_col = None;
                let spans = self.line_spans();
                let target_line = line.min(spans.len() - 1);
                let (start, end, _) = spans[target_line];
                self.selection = Selection {
                    anchor: start,
                    head: end,
                };
            }
            Command::SelectAll => {
                self.preferred_col = None;
                self.selection = Selection {
                    anchor: 0,
                    head: self.chars.len(),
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
                let matches = find_all_in_chars(&self.chars, &needle, case_sensitive);
                if matches.is_empty() {
                    return;
                }
                let cleaned_rep: Vec<char> = replacement.chars().filter(|&c| c != '\0').collect();
                let before_chars = self.chars.clone();
                let before_sel = self.selection;
                let span_start = matches.first().unwrap().start;
                let span_end = matches.last().unwrap().end;

                let mut inserted = Vec::new();
                let mut prev = span_start;
                for m in &matches {
                    if m.start > prev {
                        inserted.extend_from_slice(&self.chars[prev..m.start]);
                    }
                    inserted.extend_from_slice(&cleaned_rep);
                    prev = m.end;
                }
                let new_pos = span_start + inserted.len();
                self.preferred_col = None;
                self.chars.splice(span_start..span_end, inserted);
                self.selection = Selection::caret(new_pos);
                self.record_edit(before_chars, before_sel);
            }
            Command::Undo => {
                if let Some(entry) = self.undo_stack.pop() {
                    self.preferred_col = None;
                    self.chars = entry.before_chars.clone();
                    self.selection = entry.before_sel;
                    self.current_rev = entry.before_rev;
                    self.redo_stack.push(entry);
                }
            }
            Command::Redo => {
                if let Some(entry) = self.redo_stack.pop() {
                    self.preferred_col = None;
                    self.chars = entry.after_chars.clone();
                    self.selection = entry.after_sel;
                    self.current_rev = entry.after_rev;
                    self.undo_stack.push(entry);
                }
            }
        }
    }

    fn record_edit(&mut self, before_chars: Vec<char>, before_sel: Selection) {
        let before_rev = self.current_rev;
        let after_rev = self.next_rev;
        self.next_rev += 1;
        self.current_rev = after_rev;
        self.undo_stack.push(UndoEntry {
            before_chars,
            before_sel,
            before_rev,
            after_chars: self.chars.clone(),
            after_sel: self.selection,
            after_rev,
        });
        self.redo_stack.clear();
    }

    fn replace_selection(&mut self, text: &[char]) {
        self.preferred_col = None;
        let before_chars = self.chars.clone();
        let before_sel = self.selection;
        let start = self.selection.start();
        let end = self.selection.end();
        self.chars.splice(start..end, text.iter().copied());
        self.selection = Selection::caret(start + text.len());
        self.record_edit(before_chars, before_sel);
    }

    fn delete_range(&mut self, start: usize, end: usize) {
        if start >= end {
            return;
        }
        self.preferred_col = None;
        let before_chars = self.chars.clone();
        let before_sel = self.selection;
        self.chars.drain(start..end);
        self.selection = Selection::caret(start);
        self.record_edit(before_chars, before_sel);
    }

    fn apply_motion(&mut self, motion: Motion, extend: bool) {
        let is_vertical = matches!(
            motion,
            Motion::Up | Motion::Down | Motion::PageUp(_) | Motion::PageDown(_)
        );
        if !is_vertical {
            self.preferred_col = None;
        }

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

        let spans = self.line_spans();
        let new_head = match motion {
            Motion::Left => self.step_left(self.selection.head),
            Motion::Right => self.step_right(self.selection.head),
            Motion::Up => self.move_vertical(-1, &spans),
            Motion::Down => self.move_vertical(1, &spans),
            Motion::PageUp(n) => self.move_vertical(-(n.max(1) as isize), &spans),
            Motion::PageDown(n) => self.move_vertical(n.max(1) as isize, &spans),
            Motion::LineStart => {
                let (line, _) = self.cursor_line_col();
                spans[line].0
            }
            Motion::LineEnd => {
                let (line, _) = self.cursor_line_col();
                spans[line].1
            }
            Motion::WordLeft => self.word_left(self.selection.head),
            Motion::WordRight => self.word_right(self.selection.head),
            Motion::DocStart => 0,
            Motion::DocEnd => self.chars.len(),
            Motion::LineCol { line, col } => {
                let target_line = line.min(spans.len() - 1);
                let (start, end_excl, _) = spans[target_line];
                start + col.min(end_excl - start)
            }
        };

        if extend {
            self.selection.head = new_head;
        } else {
            self.selection = Selection::caret(new_head);
        }
    }

    fn move_vertical(&mut self, delta: isize, spans: &[(usize, usize, usize)]) -> usize {
        let (cur_line, cur_col) = self.cursor_line_col();
        let target_col = *self.preferred_col.get_or_insert(cur_col);
        let max_line = spans.len() - 1;
        let target_line = if delta < 0 {
            cur_line.saturating_sub(delta.unsigned_abs())
        } else {
            (cur_line.saturating_add(delta as usize)).min(max_line)
        };
        let (start, end_excl, _) = spans[target_line];
        start + target_col.min(end_excl - start)
    }

    fn step_left(&self, pos: usize) -> usize {
        if pos == 0 {
            return 0;
        }
        if pos >= 2 && self.chars[pos - 2] == '\r' && self.chars[pos - 1] == '\n' {
            pos - 2
        } else {
            pos - 1
        }
    }

    fn step_right(&self, pos: usize) -> usize {
        if pos >= self.chars.len() {
            return self.chars.len();
        }
        if pos + 1 < self.chars.len() && self.chars[pos] == '\r' && self.chars[pos + 1] == '\n' {
            pos + 2
        } else {
            pos + 1
        }
    }

    fn word_left(&self, mut pos: usize) -> usize {
        while pos > 0 {
            let prev = self.step_left(pos);
            if char_class(self.chars[prev]) == CharClass::Whitespace {
                pos = prev;
            } else {
                break;
            }
        }
        if pos == 0 {
            return 0;
        }
        let target_class = char_class(self.chars[self.step_left(pos)]);
        while pos > 0 {
            let prev = self.step_left(pos);
            if char_class(self.chars[prev]) == target_class {
                pos = prev;
            } else {
                break;
            }
        }
        pos
    }

    fn word_right(&self, mut pos: usize) -> usize {
        let len = self.chars.len();
        if pos >= len {
            return len;
        }
        let start_class = char_class(self.chars[pos]);
        if start_class != CharClass::Whitespace {
            while pos < len && char_class(self.chars[pos]) == start_class {
                pos = self.step_right(pos);
            }
        }
        while pos < len && char_class(self.chars[pos]) == CharClass::Whitespace {
            pos = self.step_right(pos);
        }
        pos
    }
}
