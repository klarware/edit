use std::io;
use std::path::PathBuf;

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use klar_edit_core::{Command, Editor, Motion};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Normal,
    Insert,
    Visual,
    VisualLine,
    Command,
    Search,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Visual => "VISUAL",
            Mode::VisualLine => "V-LINE",
            Mode::Command => "COMMAND",
            Mode::Search => "SEARCH",
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct VisualRow {
    line_idx: usize,
    start_col: usize,
    end_col: usize,
    is_first_segment: bool,
}

enum LazyClipboard {
    Uninit,
    Ready(arboard::Clipboard),
    Disabled,
}

impl LazyClipboard {
    fn get_mut(&mut self) -> Option<&mut arboard::Clipboard> {
        if matches!(self, Self::Uninit) {
            *self = match arboard::Clipboard::new() {
                Ok(cb) => Self::Ready(cb),
                Err(_) => Self::Disabled,
            };
        }
        match self {
            Self::Ready(cb) => Some(cb),
            Self::Uninit | Self::Disabled => None,
        }
    }
}

struct TuiApp {
    editor: Editor,
    mode: Mode,
    scroll_y: usize,
    scroll_x: usize,
    word_wrap: bool,
    pending_key: Option<char>,
    count_buf: usize,
    visual_line_anchor: Option<usize>,
    visual_line_cursor: usize,
    command_buf: String,
    search_buf: String,
    last_search: String,
    search_backward: bool,
    status_msg: String,
    yank_buf: String,
    yank_linewise: bool,
    clipboard: LazyClipboard,
    should_quit: bool,
}

impl TuiApp {
    fn new(editor: Editor) -> Self {
        Self {
            editor,
            mode: Mode::Normal,
            scroll_y: 0,
            scroll_x: 0,
            word_wrap: false,
            pending_key: None,
            count_buf: 0,
            visual_line_anchor: None,
            visual_line_cursor: 0,
            command_buf: String::new(),
            search_buf: String::new(),
            last_search: String::new(),
            search_backward: false,
            status_msg: String::new(),
            yank_buf: String::new(),
            yank_linewise: false,
            clipboard: LazyClipboard::Uninit,
            should_quit: false,
        }
    }

    fn take_count(&mut self) -> usize {
        let c = self.count_buf.max(1);
        self.count_buf = 0;
        c
    }

    fn take_explicit_count(&mut self) -> Option<usize> {
        if self.count_buf > 0 {
            let c = self.count_buf;
            self.count_buf = 0;
            Some(c)
        } else {
            None
        }
    }

    fn push_count_digit(&mut self, c: char) {
        if let Some(d) = c.to_digit(10) {
            self.count_buf = self
                .count_buf
                .saturating_mul(10)
                .saturating_add(d as usize)
                .min(100_000);
        }
    }

    fn copy_to_clipboard(&mut self, text: String, linewise: bool) {
        self.yank_buf = text.clone();
        self.yank_linewise = linewise;
        if let Some(cb) = self.clipboard.get_mut() {
            let _ = cb.set_text(text);
        }
    }

    fn paste_text(&mut self) -> (String, bool) {
        if let Some(cb) = self.clipboard.get_mut()
            && let Ok(text) = cb.get_text()
            && !text.is_empty()
        {
            let linewise = self.yank_linewise && text == self.yank_buf;
            return (text, linewise);
        }
        (self.yank_buf.clone(), self.yank_linewise)
    }

    fn handle_key(&mut self, key: KeyEvent, viewport_height: usize, text_width: usize) {
        if key.kind != KeyEventKind::Press {
            return;
        }
        self.status_msg.clear();

        match self.mode {
            Mode::Normal => self.handle_normal(key, viewport_height, text_width),
            Mode::Insert => self.handle_insert(key, viewport_height),
            Mode::Visual | Mode::VisualLine => self.handle_visual(key, viewport_height),
            Mode::Command => self.handle_command(key),
            Mode::Search => self.handle_search(key),
        }
    }

    fn handle_normal(&mut self, key: KeyEvent, viewport_height: usize, text_width: usize) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        // Pending single-character replacement (`r<char>`) or two-key sequences (`gg`, `dd`, `dw`, `db`, `cc`, `cw`, `cb`, `yy`, `zz`)
        if let Some(pending) = self.pending_key.take() {
            if pending == 'r' {
                if let KeyCode::Char(c) = key.code
                    && !ctrl
                {
                    let count = self.take_count();
                    let (line, col) = self.editor.cursor_line_col();
                    let avail = self.editor.line_display_len(line).saturating_sub(col);
                    let n = count.min(avail);
                    if n > 0 {
                        // Select n chars and replace atomically in a single undo step
                        self.editor.apply(Command::ClearSelection);
                        for _ in 0..n {
                            self.move_visual(Motion::Right);
                        }
                        let rep: String = std::iter::repeat_n(c, n).collect();
                        self.editor.apply(Command::InsertText(rep));
                        self.move_normal(Motion::Left);
                    }
                } else {
                    self.count_buf = 0;
                }
                return;
            }

            match (pending, key.code) {
                ('g', KeyCode::Char('g')) => {
                    let target = self
                        .take_explicit_count()
                        .map(|n| n.saturating_sub(1))
                        .unwrap_or(0);
                    self.move_normal(Motion::LineCol {
                        line: target,
                        col: 0,
                    });
                    return;
                }
                ('d', KeyCode::Char('d')) => {
                    let count = self.take_count();
                    let (start_line, _) = self.editor.cursor_line_col();
                    let nl = self.editor.line_ending().as_str();
                    let mut yanked = String::new();
                    for i in 0..count {
                        if let Some(text) = self.editor.line_display(start_line + i) {
                            yanked.push_str(&text);
                            yanked.push_str(nl);
                        }
                    }
                    if !yanked.is_empty() {
                        self.copy_to_clipboard(yanked, true);
                    }
                    for _ in 0..count {
                        self.editor.apply(Command::DeleteLine);
                    }
                    return;
                }
                ('d', KeyCode::Char('w')) => {
                    let count = self.take_count();
                    for _ in 0..count {
                        self.editor.apply(Command::DeleteWordForward);
                    }
                    return;
                }
                ('d', KeyCode::Char('b')) => {
                    let count = self.take_count();
                    for _ in 0..count {
                        self.editor.apply(Command::DeleteWordBackward);
                    }
                    return;
                }
                ('c', KeyCode::Char('c')) => {
                    self.count_buf = 0;
                    self.move_normal(Motion::LineStart);
                    self.move_visual(Motion::LineEnd);
                    if !self.editor.selection().is_empty() {
                        self.editor.apply(Command::DeleteBackward);
                    }
                    self.mode = Mode::Insert;
                    return;
                }
                ('c', KeyCode::Char('w')) => {
                    let count = self.take_count();
                    for _ in 0..count {
                        self.editor.apply(Command::DeleteWordForward);
                    }
                    self.mode = Mode::Insert;
                    return;
                }
                ('c', KeyCode::Char('b')) => {
                    let count = self.take_count();
                    for _ in 0..count {
                        self.editor.apply(Command::DeleteWordBackward);
                    }
                    self.mode = Mode::Insert;
                    return;
                }
                ('y', KeyCode::Char('y')) => {
                    let count = self.take_count();
                    let (start_line, _) = self.editor.cursor_line_col();
                    let nl = self.editor.line_ending().as_str();
                    let mut yanked = String::new();
                    let mut lines_yanked = 0;
                    for i in 0..count {
                        if let Some(text) = self.editor.line_display(start_line + i) {
                            yanked.push_str(&text);
                            yanked.push_str(nl);
                            lines_yanked += 1;
                        }
                    }
                    if !yanked.is_empty() {
                        self.copy_to_clipboard(yanked, true);
                        self.status_msg = format!("Yanked {lines_yanked} line(s)");
                    }
                    return;
                }
                ('z', KeyCode::Char('z')) => {
                    self.count_buf = 0;
                    let cur_vrow = if self.word_wrap {
                        let vrows = self.build_visual_rows(text_width);
                        self.cursor_visual_pos(&vrows).0
                    } else {
                        self.editor.cursor_line_col().0
                    };
                    self.scroll_y = cur_vrow.saturating_sub(viewport_height / 2);
                    return;
                }
                _ => {
                    self.count_buf = 0;
                }
            }
        }

        if ctrl {
            self.count_buf = 0;
            match key.code {
                KeyCode::Char('r') => self.editor.apply(Command::Redo),
                KeyCode::Char('u') => self.editor.apply(Command::Move {
                    motion: Motion::PageUp((viewport_height / 2).max(1) as u16),
                    extend_selection: false,
                }),
                KeyCode::Char('d') => self.editor.apply(Command::Move {
                    motion: Motion::PageDown((viewport_height / 2).max(1) as u16),
                    extend_selection: false,
                }),
                KeyCode::Char('f') => {
                    self.move_normal(Motion::PageDown(viewport_height.max(1) as u16))
                }
                KeyCode::Char('b') => {
                    self.move_normal(Motion::PageUp(viewport_height.max(1) as u16))
                }
                KeyCode::Char('s') => self.try_save(),
                _ => {}
            }
            return;
        }

        // Numeric count prefix
        if let KeyCode::Char(c) = key.code
            && c.is_ascii_digit()
            && (c != '0' || self.count_buf > 0)
        {
            self.push_count_digit(c);
            return;
        }

        match key.code {
            KeyCode::Esc => {
                self.count_buf = 0;
                self.editor.apply(Command::ClearSelection);
            }
            KeyCode::Char('h') | KeyCode::Left => self.repeat_motion(Motion::Left, false),
            KeyCode::Char('l') | KeyCode::Right => self.repeat_motion(Motion::Right, false),
            KeyCode::Char('k') | KeyCode::Up => self.repeat_motion(Motion::Up, false),
            KeyCode::Char('j') | KeyCode::Down => self.repeat_motion(Motion::Down, false),
            KeyCode::Char('w') => self.repeat_motion(Motion::WordRight, false),
            KeyCode::Char('b') => self.repeat_motion(Motion::WordLeft, false),
            KeyCode::Char('0') | KeyCode::Home => {
                self.count_buf = 0;
                self.move_normal(Motion::LineStart);
            }
            KeyCode::Char('^') => {
                self.count_buf = 0;
                self.move_first_non_blank(false);
            }
            KeyCode::Char('$') | KeyCode::End => {
                self.count_buf = 0;
                self.move_normal(Motion::LineEnd);
            }
            KeyCode::Char('G') => {
                if let Some(n) = self.take_explicit_count() {
                    self.move_normal(Motion::LineCol {
                        line: n.saturating_sub(1),
                        col: 0,
                    });
                } else {
                    self.move_normal(Motion::DocEnd);
                }
            }
            KeyCode::PageUp => {
                self.count_buf = 0;
                self.move_normal(Motion::PageUp(viewport_height.max(1) as u16));
            }
            KeyCode::PageDown => {
                self.count_buf = 0;
                self.move_normal(Motion::PageDown(viewport_height.max(1) as u16));
            }
            KeyCode::Char('g') => self.pending_key = Some('g'),
            KeyCode::Char('d') => self.pending_key = Some('d'),
            KeyCode::Char('c') => self.pending_key = Some('c'),
            KeyCode::Char('y') => self.pending_key = Some('y'),
            KeyCode::Char('z') => self.pending_key = Some('z'),
            KeyCode::Char('r') => self.pending_key = Some('r'),
            KeyCode::Char('D') => {
                self.count_buf = 0;
                self.delete_to_line_end();
            }
            KeyCode::Char('C') => {
                self.count_buf = 0;
                self.delete_to_line_end();
                self.mode = Mode::Insert;
            }
            KeyCode::Char('x') | KeyCode::Delete => {
                let count = self.take_count();
                for _ in 0..count {
                    self.editor.apply(Command::DeleteForward);
                }
            }
            KeyCode::Char('u') => {
                let count = self.take_count();
                for _ in 0..count {
                    self.editor.apply(Command::Undo);
                }
            }
            KeyCode::Char('p') => {
                let count = self.take_count();
                let (text, linewise) = self.paste_text();
                if !text.is_empty() {
                    let nl = self.editor.line_ending().as_str().to_owned();
                    for _ in 0..count {
                        if linewise {
                            self.move_normal(Motion::LineEnd);
                            let trimmed = strip_one_trailing_newline(&text);
                            self.editor
                                .apply(Command::InsertText(format!("{nl}{trimmed}")));
                            self.move_normal(Motion::LineStart);
                        } else {
                            let (line, col) = self.editor.cursor_line_col();
                            if col < self.editor.line_display_len(line) {
                                self.move_normal(Motion::Right);
                            }
                            self.editor.apply(Command::InsertText(text.clone()));
                        }
                    }
                }
            }
            KeyCode::Char('P') => {
                let count = self.take_count();
                let (text, linewise) = self.paste_text();
                if !text.is_empty() {
                    let nl = self.editor.line_ending().as_str().to_owned();
                    for _ in 0..count {
                        if linewise {
                            self.move_normal(Motion::LineStart);
                            let trimmed = strip_one_trailing_newline(&text);
                            self.editor
                                .apply(Command::InsertText(format!("{trimmed}{nl}")));
                            self.move_normal(Motion::Up);
                            self.move_normal(Motion::LineStart);
                        } else {
                            self.editor.apply(Command::InsertText(text.clone()));
                        }
                    }
                }
            }
            KeyCode::Char('i') => {
                self.count_buf = 0;
                self.mode = Mode::Insert;
            }
            KeyCode::Char('a') => {
                self.count_buf = 0;
                let (line, col) = self.editor.cursor_line_col();
                if col < self.editor.line_display_len(line) {
                    self.move_normal(Motion::Right);
                }
                self.mode = Mode::Insert;
            }
            KeyCode::Char('I') => {
                self.count_buf = 0;
                self.move_first_non_blank(false);
                self.mode = Mode::Insert;
            }
            KeyCode::Char('A') => {
                self.count_buf = 0;
                self.move_normal(Motion::LineEnd);
                self.mode = Mode::Insert;
            }
            KeyCode::Char('o') => {
                self.count_buf = 0;
                self.move_normal(Motion::LineEnd);
                self.editor.apply(Command::InsertNewline);
                self.mode = Mode::Insert;
            }
            KeyCode::Char('O') => {
                self.count_buf = 0;
                self.move_normal(Motion::LineStart);
                self.editor.apply(Command::InsertNewline);
                self.move_normal(Motion::Up);
                self.mode = Mode::Insert;
            }
            KeyCode::Char('v') => {
                self.count_buf = 0;
                self.visual_line_anchor = None;
                self.editor.apply(Command::ClearSelection);
                self.mode = Mode::Visual;
            }
            KeyCode::Char('V') => {
                self.count_buf = 0;
                let (line, _) = self.editor.cursor_line_col();
                self.visual_line_anchor = Some(line);
                self.visual_line_cursor = line;
                self.editor.apply(Command::SelectLineAt { line });
                self.mode = Mode::VisualLine;
            }
            KeyCode::Char('/') => {
                self.count_buf = 0;
                self.search_buf.clear();
                self.search_backward = false;
                self.mode = Mode::Search;
            }
            KeyCode::Char('?') => {
                self.count_buf = 0;
                self.search_buf.clear();
                self.search_backward = true;
                self.mode = Mode::Search;
            }
            KeyCode::Char('*') => {
                self.count_buf = 0;
                let (line, col) = self.editor.cursor_line_col();
                self.editor.apply(Command::SelectWordAt { line, col });
                if let Some(word) = self.editor.selected_text() {
                    let trimmed = word.trim();
                    if !trimmed.is_empty() {
                        self.last_search = trimmed.to_owned();
                        self.search_backward = false;
                        if self.editor.find_next(&self.last_search, false) {
                            let start = self.editor.selection().start();
                            let (l, c) = self.editor.char_to_line_col(start);
                            self.move_normal(Motion::LineCol { line: l, col: c });
                        }
                    }
                }
            }
            KeyCode::Char('n') => {
                let count = self.take_count();
                if !self.last_search.is_empty() {
                    for _ in 0..count {
                        let found = if self.search_backward {
                            self.editor.find_prev(&self.last_search, false)
                        } else {
                            let from = self.editor.selection().end().saturating_add(1);
                            self.editor.find_next_from(from, &self.last_search, false)
                        };
                        if found {
                            let start = self.editor.selection().start();
                            let (l, c) = self.editor.char_to_line_col(start);
                            self.move_normal(Motion::LineCol { line: l, col: c });
                        } else {
                            self.status_msg = format!("Pattern not found: {}", self.last_search);
                            break;
                        }
                    }
                }
            }
            KeyCode::Char('N') => {
                let count = self.take_count();
                if !self.last_search.is_empty() {
                    for _ in 0..count {
                        let found = if self.search_backward {
                            let from = self.editor.selection().end().saturating_add(1);
                            self.editor.find_next_from(from, &self.last_search, false)
                        } else {
                            self.editor.find_prev(&self.last_search, false)
                        };
                        if found {
                            let start = self.editor.selection().start();
                            let (l, c) = self.editor.char_to_line_col(start);
                            self.move_normal(Motion::LineCol { line: l, col: c });
                        } else {
                            self.status_msg = format!("Pattern not found: {}", self.last_search);
                            break;
                        }
                    }
                }
            }
            KeyCode::Char(':') => {
                self.count_buf = 0;
                self.command_buf.clear();
                self.mode = Mode::Command;
            }
            _ => {
                self.count_buf = 0;
            }
        }
    }

    fn delete_to_line_end(&mut self) {
        self.editor.apply(Command::ClearSelection);
        self.move_visual(Motion::LineEnd);
        if let Some(sel) = self.editor.selected_text() {
            self.copy_to_clipboard(sel, false);
            self.editor.apply(Command::DeleteBackward);
        }
    }

    fn move_first_non_blank(&mut self, extend: bool) {
        let (line, _) = self.editor.cursor_line_col();
        let text = self.editor.line_display(line).unwrap_or_default();
        let col = text.chars().position(|c| !c.is_whitespace()).unwrap_or(0);
        self.editor.apply(Command::Move {
            motion: Motion::LineCol { line, col },
            extend_selection: extend,
        });
    }

    fn repeat_motion(&mut self, motion: Motion, extend: bool) {
        let count = self.take_count();
        for _ in 0..count {
            self.editor.apply(Command::Move {
                motion,
                extend_selection: extend,
            });
        }
    }

    fn sync_visual_line_selection(&mut self, target_line: usize) {
        let max_line = self.editor.len_lines().saturating_sub(1);
        let target = target_line.min(max_line);
        self.visual_line_cursor = target;
        let anchor_line = self.visual_line_anchor.unwrap_or(target).min(max_line);
        let (start_line, end_line) = if anchor_line <= target {
            (anchor_line, target)
        } else {
            (target, anchor_line)
        };
        let end_col = self.editor.line_display_len(end_line);
        self.editor.apply(Command::Move {
            motion: Motion::LineCol {
                line: start_line,
                col: 0,
            },
            extend_selection: false,
        });
        self.editor.apply(Command::Move {
            motion: Motion::LineCol {
                line: end_line,
                col: end_col,
            },
            extend_selection: true,
        });
    }

    fn handle_insert(&mut self, key: KeyEvent, viewport_height: usize) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl {
            match key.code {
                KeyCode::Char('s') => self.try_save(),
                KeyCode::Char('z') => self.editor.apply(Command::Undo),
                KeyCode::Char('y') => self.editor.apply(Command::Redo),
                KeyCode::Char('v') => {
                    let (text, _) = self.paste_text();
                    if !text.is_empty() {
                        self.editor.apply(Command::InsertText(text));
                    }
                }
                _ => {}
            }
            return;
        }

        match key.code {
            KeyCode::Esc => {
                self.editor.apply(Command::ClearSelection);
                self.mode = Mode::Normal;
            }
            KeyCode::Enter => self.editor.apply(Command::InsertNewline),
            KeyCode::Backspace => self.editor.apply(Command::DeleteBackward),
            KeyCode::Delete => self.editor.apply(Command::DeleteForward),
            KeyCode::Tab => self.editor.apply(Command::InsertChar('\t')),
            KeyCode::Left => self.move_normal(Motion::Left),
            KeyCode::Right => self.move_normal(Motion::Right),
            KeyCode::Up => self.move_normal(Motion::Up),
            KeyCode::Down => self.move_normal(Motion::Down),
            KeyCode::Home => self.move_normal(Motion::LineStart),
            KeyCode::End => self.move_normal(Motion::LineEnd),
            KeyCode::PageUp => self.move_normal(Motion::PageUp(viewport_height.max(1) as u16)),
            KeyCode::PageDown => self.move_normal(Motion::PageDown(viewport_height.max(1) as u16)),
            KeyCode::Char(c) => self.editor.apply(Command::InsertChar(c)),
            _ => {}
        }
    }

    fn handle_visual(&mut self, key: KeyEvent, viewport_height: usize) {
        let is_line_mode = self.mode == Mode::VisualLine;

        if key.modifiers.contains(KeyModifiers::CONTROL) {
            self.count_buf = 0;
            let delta: isize = match key.code {
                KeyCode::Char('u') => -((viewport_height / 2).max(1) as isize),
                KeyCode::Char('d') => (viewport_height / 2).max(1) as isize,
                KeyCode::Char('b') => -(viewport_height.max(1) as isize),
                KeyCode::Char('f') => viewport_height.max(1) as isize,
                _ => return,
            };
            if is_line_mode {
                let cur_line = self.visual_line_cursor;
                let next = if delta < 0 {
                    cur_line.saturating_sub(delta.unsigned_abs())
                } else {
                    cur_line.saturating_add(delta as usize)
                };
                self.sync_visual_line_selection(next);
            } else if delta < 0 {
                self.move_visual(Motion::PageUp(delta.unsigned_abs() as u16));
            } else {
                self.move_visual(Motion::PageDown(delta as u16));
            }
            return;
        }

        if let KeyCode::Char(c) = key.code
            && c.is_ascii_digit()
            && (c != '0' || self.count_buf > 0)
        {
            self.push_count_digit(c);
            return;
        }

        match key.code {
            KeyCode::Esc => {
                self.count_buf = 0;
                self.visual_line_anchor = None;
                self.editor.apply(Command::ClearSelection);
                self.mode = Mode::Normal;
            }
            KeyCode::Char('v') if !is_line_mode => {
                self.count_buf = 0;
                self.editor.apply(Command::ClearSelection);
                self.mode = Mode::Normal;
            }
            KeyCode::Char('V') if is_line_mode => {
                self.count_buf = 0;
                self.visual_line_anchor = None;
                self.editor.apply(Command::ClearSelection);
                self.mode = Mode::Normal;
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if is_line_mode {
                    let count = self.take_count();
                    let next = self.visual_line_cursor.saturating_sub(count);
                    self.sync_visual_line_selection(next);
                } else {
                    self.repeat_motion(Motion::Up, true);
                }
            }
            KeyCode::Char('j') | KeyCode::Down => {
                if is_line_mode {
                    let count = self.take_count();
                    let next = self.visual_line_cursor.saturating_add(count);
                    self.sync_visual_line_selection(next);
                } else {
                    self.repeat_motion(Motion::Down, true);
                }
            }
            KeyCode::Char('h') | KeyCode::Left if !is_line_mode => {
                self.repeat_motion(Motion::Left, true);
            }
            KeyCode::Char('l') | KeyCode::Right if !is_line_mode => {
                self.repeat_motion(Motion::Right, true);
            }
            KeyCode::Char('w') if !is_line_mode => self.repeat_motion(Motion::WordRight, true),
            KeyCode::Char('b') if !is_line_mode => self.repeat_motion(Motion::WordLeft, true),
            KeyCode::Char('0') | KeyCode::Home if !is_line_mode => {
                self.count_buf = 0;
                self.move_visual(Motion::LineStart);
            }
            KeyCode::Char('^') if !is_line_mode => {
                self.count_buf = 0;
                self.move_first_non_blank(true);
            }
            KeyCode::Char('$') | KeyCode::End if !is_line_mode => {
                self.count_buf = 0;
                self.move_visual(Motion::LineEnd);
            }
            KeyCode::Char('G') => {
                if is_line_mode {
                    let target = self
                        .take_explicit_count()
                        .map(|n| n.saturating_sub(1))
                        .unwrap_or_else(|| self.editor.len_lines().saturating_sub(1));
                    self.sync_visual_line_selection(target);
                } else if let Some(n) = self.take_explicit_count() {
                    self.move_visual(Motion::LineCol {
                        line: n.saturating_sub(1),
                        col: 0,
                    });
                } else {
                    self.move_visual(Motion::DocEnd);
                }
            }
            KeyCode::PageUp => {
                self.count_buf = 0;
                if is_line_mode {
                    let next = self
                        .visual_line_cursor
                        .saturating_sub(viewport_height.max(1));
                    self.sync_visual_line_selection(next);
                } else {
                    self.move_visual(Motion::PageUp(viewport_height.max(1) as u16));
                }
            }
            KeyCode::PageDown => {
                self.count_buf = 0;
                if is_line_mode {
                    let next = self
                        .visual_line_cursor
                        .saturating_add(viewport_height.max(1));
                    self.sync_visual_line_selection(next);
                } else {
                    self.move_visual(Motion::PageDown(viewport_height.max(1) as u16));
                }
            }
            KeyCode::Char('y') => {
                self.count_buf = 0;
                if let Some(sel) = self.editor.selected_text() {
                    let text = if is_line_mode {
                        format!("{sel}{}", self.editor.line_ending().as_str())
                    } else {
                        sel
                    };
                    self.copy_to_clipboard(text, is_line_mode);
                    self.status_msg = "Yanked selection".to_owned();
                }
                self.visual_line_anchor = None;
                self.editor.apply(Command::ClearSelection);
                self.mode = Mode::Normal;
            }
            KeyCode::Char('d') | KeyCode::Char('x') | KeyCode::Backspace | KeyCode::Delete => {
                self.count_buf = 0;
                if let Some(sel) = self.editor.selected_text() {
                    let text = if is_line_mode {
                        format!("{sel}{}", self.editor.line_ending().as_str())
                    } else {
                        sel
                    };
                    self.copy_to_clipboard(text, is_line_mode);
                }
                if is_line_mode {
                    let sel = self.editor.selection();
                    let (sl, _) = self.editor.char_to_line_col(sel.start());
                    let (el, _) = self.editor.char_to_line_col(sel.end());
                    self.move_normal(Motion::LineCol { line: sl, col: 0 });
                    for _ in sl..=el {
                        self.editor.apply(Command::DeleteLine);
                    }
                } else {
                    self.editor.apply(Command::DeleteBackward);
                }
                self.visual_line_anchor = None;
                self.mode = Mode::Normal;
            }
            _ => {
                self.count_buf = 0;
            }
        }
    }

    fn handle_search(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.search_buf.clear();
                self.mode = Mode::Normal;
            }
            KeyCode::Backspace => {
                if self.search_buf.pop().is_none() {
                    self.mode = Mode::Normal;
                }
            }
            KeyCode::Enter => {
                let query = self.search_buf.clone();
                self.mode = Mode::Normal;
                if !query.is_empty() {
                    self.last_search = query;
                    let found = if self.search_backward {
                        self.editor.find_prev(&self.last_search, false)
                    } else {
                        self.editor.find_next(&self.last_search, false)
                    };
                    if found {
                        let start = self.editor.selection().start();
                        let (l, c) = self.editor.char_to_line_col(start);
                        self.move_normal(Motion::LineCol { line: l, col: c });
                    } else {
                        self.status_msg = format!("Pattern not found: {}", self.last_search);
                    }
                }
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.search_buf.push(c);
            }
            _ => {}
        }
    }

    fn handle_command(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.command_buf.clear();
                self.mode = Mode::Normal;
            }
            KeyCode::Backspace => {
                if self.command_buf.pop().is_none() {
                    self.mode = Mode::Normal;
                }
            }
            KeyCode::Enter => {
                let cmd = self.command_buf.trim().to_owned();
                self.command_buf.clear();
                self.mode = Mode::Normal;
                self.execute_ex_command(&cmd);
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.command_buf.push(c);
            }
            _ => {}
        }
    }

    fn execute_ex_command(&mut self, cmd: &str) {
        if cmd.is_empty() {
            return;
        }
        if let Ok(line_num) = cmd.parse::<usize>() {
            let target = line_num.saturating_sub(1);
            self.move_normal(Motion::LineCol {
                line: target,
                col: 0,
            });
            return;
        }

        // Vim substitute: :%s/old/new/g or :%s/old/new/gi
        if let Some(rest) = cmd.strip_prefix("%s/") {
            let parts: Vec<&str> = rest.split('/').collect();
            if parts.len() >= 2 {
                let needle = parts[0].to_owned();
                let replacement = parts[1].to_owned();
                let flags = parts.get(2).copied().unwrap_or("");
                let case_sensitive = !flags.contains('i');
                let count = self
                    .editor
                    .replace_all(&needle, &replacement, case_sensitive);
                self.status_msg = format!("Replaced {count} occurrence(s)");
                return;
            }
        }

        match cmd {
            "set wrap" => {
                self.word_wrap = true;
                self.scroll_x = 0;
                self.status_msg = "Word wrap enabled".to_owned();
                return;
            }
            "set nowrap" => {
                self.word_wrap = false;
                self.status_msg = "Word wrap disabled".to_owned();
                return;
            }
            "noh" | "nohlsearch" => {
                self.last_search.clear();
                return;
            }
            _ => {}
        }

        let mut parts = cmd.splitn(2, char::is_whitespace);
        let verb = parts.next().unwrap_or("");
        let arg = parts.next().map(str::trim).filter(|s| !s.is_empty());

        match verb {
            "w" => {
                if let Some(path) = arg {
                    match self.editor.save_as(PathBuf::from(path)) {
                        Ok(()) => self.status_msg = format!("Saved {path}"),
                        Err(e) => self.status_msg = format!("Save failed: {e}"),
                    }
                } else {
                    self.try_save();
                }
            }
            "q" => {
                if self.editor.is_dirty() {
                    self.status_msg =
                        "Unsaved changes! Use :w to save or :q! to quit without saving".to_owned();
                } else {
                    self.should_quit = true;
                }
            }
            "q!" => {
                self.should_quit = true;
            }
            "wq" | "x" => {
                let res = if let Some(path) = arg {
                    self.editor.save_as(PathBuf::from(path))
                } else {
                    self.editor.save()
                };
                match res {
                    Ok(()) => self.should_quit = true,
                    Err(e) => self.status_msg = format!("Save failed: {e}"),
                }
            }
            _ => {
                self.status_msg = format!("Unknown command: :{cmd}");
            }
        }
    }

    fn try_save(&mut self) {
        match self.editor.save() {
            Ok(()) => {
                let name = self
                    .editor
                    .path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "[untitled]".to_owned());
                self.status_msg = format!("Saved {name}");
            }
            Err(e) => {
                self.status_msg = format!("Save failed: {e} (use :w <filename>)");
            }
        }
    }

    fn move_normal(&mut self, motion: Motion) {
        self.editor.apply(Command::Move {
            motion,
            extend_selection: false,
        });
    }

    fn move_visual(&mut self, motion: Motion) {
        self.editor.apply(Command::Move {
            motion,
            extend_selection: true,
        });
    }

    fn build_visual_rows(&self, text_width: usize) -> Vec<VisualRow> {
        let max_cols = text_width.max(4);
        let mut rows = Vec::with_capacity(self.editor.len_lines());
        for line_idx in 0..self.editor.len_lines() {
            let content = self.editor.line_display(line_idx).unwrap_or_default();
            let chars: Vec<char> = content.chars().collect();
            if !self.word_wrap || chars.len() <= max_cols {
                rows.push(VisualRow {
                    line_idx,
                    start_col: 0,
                    end_col: chars.len(),
                    is_first_segment: true,
                });
            } else {
                let mut start = 0;
                let mut first = true;
                while start < chars.len() {
                    let limit = (start + max_cols).min(chars.len());
                    let mut end = limit;
                    if limit < chars.len()
                        && let Some(rel) =
                            chars[start..limit].iter().rposition(|c| c.is_whitespace())
                        && rel > 0
                    {
                        end = start + rel + 1;
                    }
                    rows.push(VisualRow {
                        line_idx,
                        start_col: start,
                        end_col: end,
                        is_first_segment: first,
                    });
                    start = end;
                    first = false;
                }
            }
        }
        rows
    }

    fn cursor_visual_pos(&self, rows: &[VisualRow]) -> (usize, usize) {
        let (cur_line, cur_col) = self.editor.cursor_line_col();
        for (idx, r) in rows.iter().enumerate() {
            if r.line_idx == cur_line {
                let is_last_seg = rows
                    .get(idx + 1)
                    .is_none_or(|next| next.line_idx != cur_line);
                if cur_col >= r.start_col && (cur_col < r.end_col || is_last_seg) {
                    return (idx, cur_col - r.start_col);
                }
            }
        }
        (0, 0)
    }

    fn update_scroll(
        &mut self,
        cur_vrow: usize,
        cur_vcol: usize,
        viewport_height: usize,
        text_width: usize,
    ) {
        if cur_vrow < self.scroll_y {
            self.scroll_y = cur_vrow;
        } else if viewport_height > 0 && cur_vrow >= self.scroll_y + viewport_height {
            self.scroll_y = cur_vrow + 1 - viewport_height;
        }

        if self.word_wrap {
            self.scroll_x = 0;
        } else if text_width > 0 {
            if cur_vcol < self.scroll_x {
                self.scroll_x = cur_vcol;
            } else if cur_vcol >= self.scroll_x + text_width {
                self.scroll_x = cur_vcol + 1 - text_width;
            }
        }
    }

    fn draw(&mut self, frame: &mut ratatui::Frame<'_>) {
        let area = frame.area();
        let doc_lines = self.editor.len_lines();
        let total_lines = doc_lines.max(1);
        let gutter_width = total_lines.to_string().len().max(3);
        let viewport_height = area.height.saturating_sub(2) as usize;
        let text_width = (area.width as usize).saturating_sub(gutter_width + 1);
        let wrapped_vrows = if self.word_wrap {
            Some(self.build_visual_rows(text_width))
        } else {
            None
        };
        let (cur_vrow, cur_vcol) = if let Some(ref vrows) = wrapped_vrows {
            self.cursor_visual_pos(vrows)
        } else {
            self.editor.cursor_line_col()
        };
        self.update_scroll(cur_vrow, cur_vcol, viewport_height, text_width);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(1),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .split(area);

        let visible_rows = chunks[0].height as usize;

        let sel = self.editor.selection();
        let sel_bounds = if sel.is_empty() {
            None
        } else {
            Some((
                self.editor.char_to_line_col(sel.start()),
                self.editor.char_to_line_col(sel.end()),
            ))
        };

        let mut lines = Vec::with_capacity(visible_rows);
        for screen_row in 0..visible_rows {
            let vrow_idx = self.scroll_y + screen_row;
            let vrow = if let Some(ref vrows) = wrapped_vrows {
                vrows.get(vrow_idx).copied()
            } else if vrow_idx < doc_lines {
                Some(VisualRow {
                    line_idx: vrow_idx,
                    start_col: 0,
                    end_col: usize::MAX,
                    is_first_segment: true,
                })
            } else {
                None
            };
            if let Some(vrow) = vrow {
                let gutter = if vrow.is_first_segment {
                    format!("{:>width$} ", vrow.line_idx + 1, width = gutter_width)
                } else {
                    format!("{:>width$} ", "", width = gutter_width)
                };
                let content = self.editor.line_display(vrow.line_idx).unwrap_or_default();
                let chars: Vec<char> = content.chars().collect();

                let (seg_start, seg_end) = if self.word_wrap {
                    (
                        vrow.start_col.min(chars.len()),
                        vrow.end_col.min(chars.len()),
                    )
                } else {
                    let s = self.scroll_x.min(chars.len());
                    let e = (s + text_width).min(chars.len());
                    (s, e)
                };

                let mut spans = vec![Span::styled(gutter, Style::default().fg(Color::DarkGray))];

                let seg_len = seg_end.saturating_sub(seg_start);
                let mut styles = vec![Style::default(); seg_len];

                if !self.last_search.is_empty() {
                    for (mc_start, mc_end) in
                        self.editor
                            .find_in_line(vrow.line_idx, &self.last_search, false)
                    {
                        let vis_from = mc_start.max(seg_start).min(seg_end);
                        let vis_to = mc_end.max(vis_from).min(seg_end);
                        for slot in &mut styles[(vis_from - seg_start)..(vis_to - seg_start)] {
                            *slot = Style::default().bg(Color::Yellow).fg(Color::Black);
                        }
                    }
                }

                if let Some(((sl, sc), (el, ec))) = sel_bounds
                    && vrow.line_idx >= sl
                    && vrow.line_idx <= el
                {
                    let s_from = if vrow.line_idx == sl { sc } else { 0 };
                    let s_to = if vrow.line_idx == el { ec } else { chars.len() };
                    let vis_from = s_from.max(seg_start).min(seg_end);
                    let vis_to = s_to.max(vis_from).min(seg_end);
                    for slot in &mut styles[(vis_from - seg_start)..(vis_to - seg_start)] {
                        *slot = Style::default().bg(Color::Blue).fg(Color::White);
                    }
                }

                let mut i = 0;
                while i < seg_len {
                    let st = styles[i];
                    let mut j = i + 1;
                    while j < seg_len && styles[j] == st {
                        j += 1;
                    }
                    let run: String = chars[seg_start + i..seg_start + j].iter().collect();
                    spans.push(Span::styled(run, st));
                    i = j;
                }

                lines.push(Line::from(spans));
            } else {
                lines.push(Line::from(Span::styled(
                    format!("{:>width$} ", "~", width = gutter_width),
                    Style::default().fg(Color::DarkGray),
                )));
            }
        }

        frame.render_widget(Paragraph::new(lines), chunks[0]);

        let (cur_line, cur_col) = self.editor.cursor_line_col();
        let file_name = self
            .editor
            .path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "[No Name]".to_owned());
        let dirty = if self.editor.is_dirty() { " [+]" } else { "" };
        let pending = match (self.count_buf > 0, self.pending_key) {
            (true, Some(k)) => format!(" [{}{k}]", self.count_buf),
            (true, None) => format!(" [{}]", self.count_buf),
            (false, Some(k)) => format!(" [{k}]"),
            (false, None) => String::new(),
        };
        let status_left = format!(" {} | {file_name}{dirty}{pending}", self.mode.label());
        let status_right = format!(
            "{} | {} | {} | Ln {}, Col {} ",
            if self.word_wrap { "Wrap" } else { "NoWrap" },
            self.editor.encoding().label(),
            self.editor.line_ending().label(),
            cur_line + 1,
            cur_col + 1
        );
        let width = chunks[1].width as usize;
        let pad = width.saturating_sub(status_left.len() + status_right.len());
        let status_line = format!("{status_left}{}{status_right}", " ".repeat(pad));
        frame.render_widget(
            Paragraph::new(status_line).style(
                Style::default()
                    .bg(Color::DarkGray)
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            chunks[1],
        );

        let bottom_text = match self.mode {
            Mode::Command => format!(":{}", self.command_buf),
            Mode::Search => {
                let prefix = if self.search_backward { '?' } else { '/' };
                format!("{prefix}{}", self.search_buf)
            }
            _ => self.status_msg.clone(),
        };
        frame.render_widget(Paragraph::new(bottom_text), chunks[2]);

        match self.mode {
            Mode::Command => {
                let cx = (1 + self.command_buf.chars().count()) as u16;
                frame.set_cursor_position((
                    chunks[2].x + cx.min(chunks[2].width.saturating_sub(1)),
                    chunks[2].y,
                ));
            }
            Mode::Search => {
                let cx = (1 + self.search_buf.chars().count()) as u16;
                frame.set_cursor_position((
                    chunks[2].x + cx.min(chunks[2].width.saturating_sub(1)),
                    chunks[2].y,
                ));
            }
            _ => {
                let screen_y = cur_vrow.saturating_sub(self.scroll_y) as u16;
                let col_offset = if self.word_wrap {
                    cur_vcol
                } else {
                    cur_vcol.saturating_sub(self.scroll_x)
                };
                let screen_x = (gutter_width + 1 + col_offset) as u16;
                frame.set_cursor_position((
                    chunks[0].x + screen_x.min(chunks[0].width.saturating_sub(1)),
                    chunks[0].y + screen_y.min(chunks[0].height.saturating_sub(1)),
                ));
            }
        }
    }
}

/// RAII guard that unconditionally restores terminal raw mode and alternate screen on drop/panic.
struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, crossterm::cursor::Show);
    }
}

fn strip_one_trailing_newline(s: &str) -> &str {
    s.strip_suffix("\r\n")
        .or_else(|| s.strip_suffix('\n'))
        .or_else(|| s.strip_suffix('\r'))
        .unwrap_or(s)
}

/// Launch the Vim-style TUI frontend.
pub fn run(editor: Editor) -> io::Result<()> {
    // Ensure terminal raw mode / alternate screen are restored even with `panic = "abort"`.
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, crossterm::cursor::Show);
        prev_hook(info);
    }));

    enable_raw_mode()?;
    let _guard = TerminalGuard;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = TuiApp::new(editor);
    run_loop(&mut terminal, &mut app)
}

fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut TuiApp,
) -> io::Result<()> {
    while !app.should_quit {
        let area = terminal.size()?;
        let total_lines = app.editor.len_lines().max(1);
        let gutter_width = total_lines.to_string().len().max(3);
        let viewport_height = area.height.saturating_sub(2) as usize;
        let text_width = (area.width as usize).saturating_sub(gutter_width + 1);

        terminal.draw(|frame| app.draw(frame))?;

        if let Event::Key(key) = event::read()? {
            app.handle_key(key, viewport_height, text_width);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app(text: &str) -> TuiApp {
        let mut app = TuiApp::new(Editor::from_text(text));
        // Keep unit tests deterministic and independent of the OS clipboard
        app.clipboard = LazyClipboard::Disabled;
        app
    }

    fn press(app: &mut TuiApp, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), 20, 80);
    }

    fn press_ctrl(app: &mut TuiApp, ch: char) {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL),
            20,
            80,
        );
    }

    fn type_chars(app: &mut TuiApp, s: &str) {
        for c in s.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    #[test]
    fn vim_insert_and_escape_to_normal() {
        let mut app = test_app("world");
        press(&mut app, KeyCode::Char('i'));
        assert_eq!(app.mode, Mode::Insert);
        type_chars(&mut app, "hello ");
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.mode, Mode::Normal);
        assert_eq!(app.editor.text(), "hello world");
    }

    #[test]
    fn vim_counted_dd_and_linewise_paste_p_and_upper_p() {
        let mut app = test_app("l1\nl2\nl3\nl4");
        type_chars(&mut app, "2dd");
        assert_eq!(app.editor.text(), "l3\nl4");

        // Linewise `p` pastes below current line
        press(&mut app, KeyCode::Char('p'));
        assert_eq!(app.editor.text(), "l3\nl1\nl2\nl4");

        // Undo and test `P` pastes above current line
        press(&mut app, KeyCode::Char('u'));
        press(&mut app, KeyCode::Char('P'));
        assert_eq!(app.editor.text(), "l1\nl2\nl3\nl4");
    }

    #[test]
    fn vim_yy_delete_change_and_replace_char() {
        let mut app = test_app("alpha beta gamma");
        // `rA` replaces 'a' with 'A'
        type_chars(&mut app, "rA");
        assert_eq!(app.editor.text(), "Alpha beta gamma");

        // `dw` deletes first word + space
        type_chars(&mut app, "dw");
        assert_eq!(app.editor.text(), "beta gamma");

        // `D` deletes to end of line
        press(&mut app, KeyCode::Char('w'));
        press(&mut app, KeyCode::Char('D'));
        assert_eq!(app.editor.text(), "beta ");

        // `cc` clears line and enters Insert mode
        type_chars(&mut app, "cc");
        assert_eq!(app.mode, Mode::Insert);
        type_chars(&mut app, "fresh");
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.editor.text(), "fresh");

        // `yy` + `p` duplicates line
        type_chars(&mut app, "yyp");
        assert_eq!(app.editor.text(), "fresh\nfresh");
    }

    #[test]
    fn vim_visual_line_select_and_delete() {
        let mut app = test_app("a\nb\nc\nd");
        press(&mut app, KeyCode::Char('j')); // on "b"
        press(&mut app, KeyCode::Char('V'));
        assert_eq!(app.mode, Mode::VisualLine);
        press(&mut app, KeyCode::Char('j')); // selects "b" and "c"
        press(&mut app, KeyCode::Char('d'));
        assert_eq!(app.mode, Mode::Normal);
        assert_eq!(app.editor.text(), "a\nd");
    }

    #[test]
    fn vim_counted_motions_line_jump_and_caret() {
        let mut app = test_app("line1\n  indented\nline3\nline4\nline5");
        type_chars(&mut app, "3j");
        assert_eq!(app.editor.cursor_line_col().0, 3);

        type_chars(&mut app, "2G");
        assert_eq!(app.editor.cursor_line_col(), (1, 0));

        press(&mut app, KeyCode::Char('^'));
        assert_eq!(app.editor.cursor_line_col(), (1, 2));

        type_chars(&mut app, "gg");
        assert_eq!(app.editor.cursor_line_col(), (0, 0));

        press_ctrl(&mut app, 'f');
        assert_eq!(app.editor.cursor_line_col().0, 4);
    }

    #[test]
    fn vim_search_and_substitute_commands() {
        let mut app = test_app("foo bar foo baz foo");
        press(&mut app, KeyCode::Char('/'));
        type_chars(&mut app, "foo");
        press(&mut app, KeyCode::Enter);
        // Cursor jumps to match start without leaving text selected in Normal mode
        assert_eq!(app.editor.cursor_line_col(), (0, 0));
        assert!(app.editor.selection().is_empty());

        // `:%s/foo/qux/g` replaces all
        press(&mut app, KeyCode::Char(':'));
        type_chars(&mut app, "%s/foo/qux/g");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.editor.text(), "qux bar qux baz qux");

        // `:noh` clears search highlight
        press(&mut app, KeyCode::Char(':'));
        type_chars(&mut app, "noh");
        press(&mut app, KeyCode::Enter);
        assert!(app.last_search.is_empty());
    }

    #[test]
    fn vim_visual_line_extends_upward_and_counted_replace_is_atomic() {
        let mut app = test_app("l1\nl2\nl3\nl4\nl5");
        type_chars(&mut app, "4G"); // on l4
        press(&mut app, KeyCode::Char('V'));
        press(&mut app, KeyCode::Char('k')); // l3..=l4
        press(&mut app, KeyCode::Char('k')); // l2..=l4
        press(&mut app, KeyCode::Char('d'));
        assert_eq!(app.editor.text(), "l1\nl5");

        // Counted replace `2rX` replaces 2 consecutive chars and undoes in 1 step
        let mut app2 = test_app("abcd");
        type_chars(&mut app2, "2rX");
        assert_eq!(app2.editor.text(), "XXcd");
        press(&mut app2, KeyCode::Char('u'));
        assert_eq!(app2.editor.text(), "abcd");

        // `a` at end of line stays on the same line (does not cross onto line 2)
        let mut app3 = test_app("ab\ncd");
        press(&mut app3, KeyCode::Char('$'));
        press(&mut app3, KeyCode::Char('a'));
        type_chars(&mut app3, "!");
        press(&mut app3, KeyCode::Esc);
        assert_eq!(app3.editor.text(), "ab!\ncd");
    }

    #[test]
    fn vim_quit_guard_when_dirty_and_force_quit() {
        let mut app = test_app("hello");
        press(&mut app, KeyCode::Char('x')); // make dirty
        assert!(app.editor.is_dirty());

        // `:q` refuses when dirty
        press(&mut app, KeyCode::Char(':'));
        press(&mut app, KeyCode::Char('q'));
        press(&mut app, KeyCode::Enter);
        assert!(!app.should_quit);

        // `:q!` quits anyway
        press(&mut app, KeyCode::Char(':'));
        type_chars(&mut app, "q!");
        press(&mut app, KeyCode::Enter);
        assert!(app.should_quit);
    }

    fn buffer_row(terminal: &Terminal<ratatui::backend::TestBackend>, row: u16) -> String {
        let buf = terminal.backend().buffer();
        (0..buf.area.width)
            .map(|x| buf[(x, row)].symbol())
            .collect::<String>()
    }

    #[test]
    fn tui_test_backend_renders_gutter_text_status_and_cursor() {
        let mut app = test_app("hello\nworld");
        let backend = ratatui::backend::TestBackend::new(60, 6);
        let mut terminal = Terminal::new(backend).unwrap();

        terminal.draw(|f| app.draw(f)).unwrap();

        assert!(buffer_row(&terminal, 0).starts_with("  1 hello"));
        assert!(buffer_row(&terminal, 1).starts_with("  2 world"));
        assert!(buffer_row(&terminal, 2).starts_with("  ~"));
        let status = buffer_row(&terminal, 4);
        assert!(status.contains("NORMAL"));
        assert!(status.contains("Ln 1, Col 1"));
        // Gutter is "  1 " (4 chars), so Col 1 starts at x=4, y=0
        assert_eq!(terminal.get_cursor_position().unwrap(), (4, 0).into());
    }

    #[test]
    fn tui_test_backend_renders_search_highlights_and_word_wrap() {
        let mut app = test_app("alpha beta alpha gamma");
        press(&mut app, KeyCode::Char('/'));
        type_chars(&mut app, "alpha");
        press(&mut app, KeyCode::Enter);
        // Clear selection so search highlight (Yellow) is visible on both matches
        press(&mut app, KeyCode::Esc);

        // Enable word wrap in a narrow 16-col terminal (gutter=4, text_width=12)
        press(&mut app, KeyCode::Char(':'));
        type_chars(&mut app, "set wrap");
        press(&mut app, KeyCode::Enter);

        let backend = ratatui::backend::TestBackend::new(16, 6);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();

        // First row starts with line number "  1 alpha" and second row is wrapped continuation ("    ...")
        assert!(buffer_row(&terminal, 0).starts_with("  1 alpha"));
        assert!(buffer_row(&terminal, 1).starts_with("    "));
        // First char of "alpha" at x=4, y=0 has Yellow search highlight background
        assert_eq!(terminal.backend().buffer()[(4, 0)].bg, Color::Yellow);
    }

    #[test]
    fn tui_search_n_advances_to_subsequent_matches() {
        let mut app = test_app("foo bar foo baz foo");
        press(&mut app, KeyCode::Char('/'));
        type_chars(&mut app, "foo");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.editor.cursor_line_col(), (0, 0));

        // Pressing `n` must advance to the second match at col 8, not stay stuck at col 0
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.editor.cursor_line_col(), (0, 8));

        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.editor.cursor_line_col(), (0, 16));

        // Pressing `N` moves back to col 8
        press(&mut app, KeyCode::Char('N'));
        assert_eq!(app.editor.cursor_line_col(), (0, 8));
    }
}
