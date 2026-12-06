/// Cursor movement targets understood by `Editor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    LineStart,
    LineEnd,
    WordLeft,
    WordRight,
    DocStart,
    DocEnd,
    PageUp(u16),
    PageDown(u16),
    /// Move to a specific 0-based `(line, col)` in display characters.
    LineCol {
        line: usize,
        col: usize,
    },
}

/// Pure editing commands that drive `Editor` from any frontend (GUI, TUI, tests, fuzzer).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum Command {
    /// Insert a single character (NUL is ignored to preserve text-file safety).
    InsertChar(char),
    /// Insert a string (NUL bytes stripped).
    InsertText(String),
    /// Insert the document's active line ending (`\n` or `\r\n`).
    InsertNewline,
    /// Backspace: delete selection if active, otherwise delete one character (or `\r\n`) before cursor.
    DeleteBackward,
    /// Delete: delete selection if active, otherwise delete one character (or `\r\n`) after cursor.
    DeleteForward,
    /// Ctrl+Backspace: delete selection if active, otherwise delete from previous word boundary to cursor.
    DeleteWordBackward,
    /// Ctrl+Delete: delete selection if active, otherwise delete from cursor to next word boundary.
    DeleteWordForward,
    /// Delete the entire current line including its line ending.
    DeleteLine,
    /// Move cursor; if `extend_selection` is true, keep the selection anchor fixed.
    Move {
        motion: Motion,
        extend_selection: bool,
    },
    /// Select the word (or contiguous token) at 0-based `(line, col)`.
    SelectWordAt { line: usize, col: usize },
    /// Select the entire line at 0-based `line` (excluding trailing line break).
    SelectLineAt { line: usize },
    /// Select the entire document.
    SelectAll,
    /// Collapse selection to the cursor head without moving.
    ClearSelection,
    /// Replace all non-overlapping occurrences of `needle` with `replacement` as a single undoable edit.
    ReplaceAll {
        needle: String,
        replacement: String,
        case_sensitive: bool,
    },
    /// Undo the last edit.
    Undo,
    /// Redo the last undone edit.
    Redo,
}
