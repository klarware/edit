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
use ratatui::widgets::{Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Normal,
    Insert,
    Visual,
    Command,
    Search,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Visual => "VISUAL",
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

struct TuiApp {
    editor: Editor,
    mode: Mode,
    scroll_y: usize,
    scroll_x: usize,
    word_wrap: bool,
    pending_key: Option<char>,
    command_buf: String,
    search_buf: String,
    last_search: String,
    status_msg: String,
    yank_buf: String,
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
            command_buf: String::new(),
            search_buf: String::new(),
            last_search: String::new(),
            status_msg: String::new(),
            yank_buf: String::new(),
            should_quit: false,
        }
    }

    fn copy_to_clipboard(&mut self, text: String) {
        self.yank_buf = text.clone();
        if let Ok(mut cb) = arboard::Clipboard::new() {
            let _ = cb.set_text(text);
        }
    }

    fn paste_text(&self) -> String {
        if let Ok(mut cb) = arboard::Clipboard::new()
            && let Ok(text) = cb.get_text()
            && !text.is_empty()
        {
            return text;
        }
        self.yank_buf.clone()
    }

    fn handle_key(&mut self, key: KeyEvent, viewport_height: usize) {
        if key.kind != KeyEventKind::Press {
            return;
        }
        self.status_msg.clear();

        match self.mode {
            Mode::Normal => self.handle_normal(key, viewport_height),
            Mode::Insert => self.handle_insert(key, viewport_height),
            Mode::Visual => self.handle_visual(key, viewport_height),
            Mode::Command => self.handle_command(key),
            Mode::Search => self.handle_search(key),
        }
    }

    fn handle_normal(&mut self, key: KeyEvent, viewport_height: usize) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        if let Some(pending) = self.pending_key.take() {
            match (pending, key.code) {
                ('g', KeyCode::Char('g')) => {
                    self.editor.apply(Command::Move {
                        motion: Motion::DocStart,
                        extend_selection: false,
                    });
                    return;
                }
                ('d', KeyCode::Char('d')) => {
                    let (line, _) = self.editor.cursor_line_col();
                    if let Some(text) = self.editor.line_display(line) {
                        self.copy_to_clipboard(format!(
                            "{text}{}",
                            self.editor.line_ending().as_str()
                        ));
                    }
                    self.editor.apply(Command::DeleteLine);
                    return;
                }
                _ => {}
            }
        }

        if ctrl {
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
                KeyCode::Char('s') => self.try_save(),
                _ => {}
            }
            return;
        }

        match key.code {
            KeyCode::Char('h') | KeyCode::Left => self.move_normal(Motion::Left),
            KeyCode::Char('l') | KeyCode::Right => self.move_normal(Motion::Right),
            KeyCode::Char('k') | KeyCode::Up => self.move_normal(Motion::Up),
            KeyCode::Char('j') | KeyCode::Down => self.move_normal(Motion::Down),
            KeyCode::Char('w') => self.move_normal(Motion::WordRight),
            KeyCode::Char('b') => self.move_normal(Motion::WordLeft),
            KeyCode::Char('0') | KeyCode::Home => self.move_normal(Motion::LineStart),
            KeyCode::Char('$') | KeyCode::End => self.move_normal(Motion::LineEnd),
            KeyCode::Char('G') => self.move_normal(Motion::DocEnd),
            KeyCode::PageUp => self.move_normal(Motion::PageUp(viewport_height.max(1) as u16)),
            KeyCode::PageDown => self.move_normal(Motion::PageDown(viewport_height.max(1) as u16)),
            KeyCode::Char('g') => self.pending_key = Some('g'),
            KeyCode::Char('d') => self.pending_key = Some('d'),
            KeyCode::Char('x') | KeyCode::Delete => self.editor.apply(Command::DeleteForward),
            KeyCode::Char('u') => self.editor.apply(Command::Undo),
            KeyCode::Char('p') => {
                let text = self.paste_text();
                if !text.is_empty() {
                    self.editor.apply(Command::InsertText(text));
                }
            }
            KeyCode::Char('i') => self.mode = Mode::Insert,
            KeyCode::Char('a') => {
                self.move_normal(Motion::Right);
                self.mode = Mode::Insert;
            }
            KeyCode::Char('I') => {
                self.move_normal(Motion::LineStart);
                self.mode = Mode::Insert;
            }
            KeyCode::Char('A') => {
                self.move_normal(Motion::LineEnd);
                self.mode = Mode::Insert;
            }
            KeyCode::Char('o') => {
                self.move_normal(Motion::LineEnd);
                self.editor.apply(Command::InsertNewline);
                self.mode = Mode::Insert;
            }
            KeyCode::Char('O') => {
                self.move_normal(Motion::LineStart);
                self.editor.apply(Command::InsertNewline);
                self.move_normal(Motion::Up);
                self.mode = Mode::Insert;
            }
            KeyCode::Char('v') => {
                self.editor.apply(Command::ClearSelection);
                self.mode = Mode::Visual;
            }
            KeyCode::Char('/') => {
                self.search_buf.clear();
                self.mode = Mode::Search;
            }
            KeyCode::Char('n') => {
                if !self.last_search.is_empty() && !self.editor.find_next(&self.last_search, false)
                {
                    self.status_msg = format!("Pattern not found: {}", self.last_search);
                }
            }
            KeyCode::Char('N') => {
                if !self.last_search.is_empty() && !self.editor.find_prev(&self.last_search, false)
                {
                    self.status_msg = format!("Pattern not found: {}", self.last_search);
                }
            }
            KeyCode::Char(':') => {
                self.command_buf.clear();
                self.mode = Mode::Command;
            }
            _ => {}
        }
    }

    fn handle_insert(&mut self, key: KeyEvent, viewport_height: usize) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl {
            match key.code {
                KeyCode::Char('s') => self.try_save(),
                KeyCode::Char('z') => self.editor.apply(Command::Undo),
                KeyCode::Char('y') => self.editor.apply(Command::Redo),
                KeyCode::Char('v') => {
                    let text = self.paste_text();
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
        match key.code {
            KeyCode::Esc | KeyCode::Char('v') => {
                self.editor.apply(Command::ClearSelection);
                self.mode = Mode::Normal;
            }
            KeyCode::Char('h') | KeyCode::Left => self.move_visual(Motion::Left),
            KeyCode::Char('l') | KeyCode::Right => self.move_visual(Motion::Right),
            KeyCode::Char('k') | KeyCode::Up => self.move_visual(Motion::Up),
            KeyCode::Char('j') | KeyCode::Down => self.move_visual(Motion::Down),
            KeyCode::Char('w') => self.move_visual(Motion::WordRight),
            KeyCode::Char('b') => self.move_visual(Motion::WordLeft),
            KeyCode::Char('0') | KeyCode::Home => self.move_visual(Motion::LineStart),
            KeyCode::Char('$') | KeyCode::End => self.move_visual(Motion::LineEnd),
            KeyCode::Char('G') => self.move_visual(Motion::DocEnd),
            KeyCode::PageUp => self.move_visual(Motion::PageUp(viewport_height.max(1) as u16)),
            KeyCode::PageDown => self.move_visual(Motion::PageDown(viewport_height.max(1) as u16)),
            KeyCode::Char('y') => {
                if let Some(sel) = self.editor.selected_text() {
                    self.copy_to_clipboard(sel);
                    self.status_msg = "Yanked selection".to_owned();
                }
                self.editor.apply(Command::ClearSelection);
                self.mode = Mode::Normal;
            }
            KeyCode::Char('d') | KeyCode::Char('x') | KeyCode::Backspace | KeyCode::Delete => {
                if let Some(sel) = self.editor.selected_text() {
                    self.copy_to_clipboard(sel);
                }
                self.editor.apply(Command::DeleteBackward);
                self.mode = Mode::Normal;
            }
            _ => {}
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
                    if !self.editor.find_next(&self.last_search, false) {
                        self.status_msg = format!("Pattern not found: {}", self.last_search);
                    }
                }
            }
            KeyCode::Char(c) => self.search_buf.push(c),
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
            KeyCode::Char(c) => self.command_buf.push(c),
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
                let count = self.editor.find_all(&needle, case_sensitive).len();
                self.editor.apply(Command::ReplaceAll {
                    needle,
                    replacement,
                    case_sensitive,
                });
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

    fn update_scroll(&mut self, rows: &[VisualRow], viewport_height: usize, text_width: usize) {
        let (cur_vrow, cur_vcol) = self.cursor_visual_pos(rows);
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
}

/// Launch the Vim-style TUI frontend.
pub fn run(editor: Editor) -> io::Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = TuiApp::new(editor);
    let res = run_loop(&mut terminal, &mut app);

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    res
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
        // Reserve 1 col for vertical scrollbar
        let text_width = (area.width as usize).saturating_sub(gutter_width + 2);
        let vrows = app.build_visual_rows(text_width);
        app.update_scroll(&vrows, viewport_height, text_width);

        terminal.draw(|frame| {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Min(1),
                    Constraint::Length(1),
                    Constraint::Length(1),
                ])
                .split(frame.area());

            let editor_chunks = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Min(1), Constraint::Length(1)])
                .split(chunks[0]);

            let visible_rows = editor_chunks[0].height as usize;

            let sel = app.editor.selection();
            let sel_bounds = if sel.is_empty() {
                None
            } else {
                Some((
                    app.editor.char_to_line_col(sel.start()),
                    app.editor.char_to_line_col(sel.end()),
                ))
            };

            let mut lines = Vec::with_capacity(visible_rows);
            for screen_row in 0..visible_rows {
                let vrow_idx = app.scroll_y + screen_row;
                if let Some(vrow) = vrows.get(vrow_idx) {
                    let gutter = if vrow.is_first_segment {
                        format!("{:>width$} ", vrow.line_idx + 1, width = gutter_width)
                    } else {
                        format!("{:>width$} ", "", width = gutter_width)
                    };
                    let content = app.editor.line_display(vrow.line_idx).unwrap_or_default();
                    let chars: Vec<char> = content.chars().collect();

                    let (seg_start, seg_end) = if app.word_wrap {
                        (
                            vrow.start_col.min(chars.len()),
                            vrow.end_col.min(chars.len()),
                        )
                    } else {
                        let s = app.scroll_x.min(chars.len());
                        let e = (s + text_width).min(chars.len());
                        (s, e)
                    };

                    let mut spans =
                        vec![Span::styled(gutter, Style::default().fg(Color::DarkGray))];

                    if let Some(((sl, sc), (el, ec))) = sel_bounds
                        && vrow.line_idx >= sl
                        && vrow.line_idx <= el
                    {
                        let s_from = if vrow.line_idx == sl { sc } else { 0 };
                        let s_to = if vrow.line_idx == el { ec } else { chars.len() };
                        let vis_from = s_from.max(seg_start).min(seg_end);
                        let vis_to = s_to.max(vis_from).min(seg_end);
                        let before: String = chars[seg_start..vis_from].iter().collect();
                        let mid: String = chars[vis_from..vis_to].iter().collect();
                        let after: String = chars[vis_to..seg_end].iter().collect();
                        if !before.is_empty() {
                            spans.push(Span::raw(before));
                        }
                        if !mid.is_empty() {
                            spans.push(Span::styled(
                                mid,
                                Style::default().bg(Color::Blue).fg(Color::White),
                            ));
                        }
                        if !after.is_empty() {
                            spans.push(Span::raw(after));
                        }
                    } else {
                        let slice: String = chars[seg_start..seg_end].iter().collect();
                        spans.push(Span::raw(slice));
                    }

                    lines.push(Line::from(spans));
                } else {
                    lines.push(Line::from(Span::styled(
                        format!("{:>width$} ", "~", width = gutter_width),
                        Style::default().fg(Color::DarkGray),
                    )));
                }
            }

            frame.render_widget(Paragraph::new(lines), editor_chunks[0]);

            // Vertical scrollbar
            let mut sb_state = ScrollbarState::new(vrows.len()).position(app.scroll_y);
            frame.render_stateful_widget(
                Scrollbar::new(ScrollbarOrientation::VerticalRight)
                    .begin_symbol(None)
                    .end_symbol(None),
                editor_chunks[1],
                &mut sb_state,
            );

            // Status bar
            let (cur_line, cur_col) = app.editor.cursor_line_col();
            let file_name = app
                .editor
                .path()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "[No Name]".to_owned());
            let dirty = if app.editor.is_dirty() { " [+]" } else { "" };
            let status_left = format!(" {} | {file_name}{dirty}", app.mode.label());
            let status_right = format!(
                "{} | {} | {} | Ln {}, Col {} ",
                if app.word_wrap { "Wrap" } else { "NoWrap" },
                app.editor.encoding().label(),
                app.editor.line_ending().label(),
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

            // Command / search / message bar
            let bottom_text = match app.mode {
                Mode::Command => format!(":{}", app.command_buf),
                Mode::Search => format!("/{}", app.search_buf),
                _ => app.status_msg.clone(),
            };
            frame.render_widget(Paragraph::new(bottom_text), chunks[2]);

            // Position terminal cursor
            match app.mode {
                Mode::Command => {
                    let cx = (1 + app.command_buf.chars().count()) as u16;
                    frame.set_cursor_position((
                        chunks[2].x + cx.min(chunks[2].width.saturating_sub(1)),
                        chunks[2].y,
                    ));
                }
                Mode::Search => {
                    let cx = (1 + app.search_buf.chars().count()) as u16;
                    frame.set_cursor_position((
                        chunks[2].x + cx.min(chunks[2].width.saturating_sub(1)),
                        chunks[2].y,
                    ));
                }
                _ => {
                    let (cur_vrow, cur_vcol) = app.cursor_visual_pos(&vrows);
                    let screen_y = cur_vrow.saturating_sub(app.scroll_y) as u16;
                    let col_offset = if app.word_wrap {
                        cur_vcol
                    } else {
                        cur_vcol.saturating_sub(app.scroll_x)
                    };
                    let screen_x = (gutter_width + 1 + col_offset) as u16;
                    frame.set_cursor_position((
                        editor_chunks[0].x + screen_x.min(editor_chunks[0].width.saturating_sub(1)),
                        editor_chunks[0].y
                            + screen_y.min(editor_chunks[0].height.saturating_sub(1)),
                    ));
                }
            }
        })?;

        if let Event::Key(key) = event::read()? {
            app.handle_key(key, viewport_height);
        }
    }
    Ok(())
}
