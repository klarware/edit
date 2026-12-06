use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::mouse;
use iced::widget::canvas::{self, Canvas, Geometry, Path, Program, Text};
use iced::widget::{button, column, container, horizontal_space, row, text, text_input};
use iced::{
    Color, Element, Font, Length, Point, Rectangle, Renderer, Size, Subscription, Task, Theme,
};
use klar_edit_core::{Command, Editor, Motion};

const FONT_SIZE: f32 = 15.0;
const LINE_HEIGHT: f32 = 22.0;
const CHAR_WIDTH: f32 = 9.0;
const GUTTER_PADDING: f32 = 14.0;
const TEXT_PADDING_TOP: f32 = 8.0;
const SCROLLBAR_SIZE: f32 = 14.0;
const MIN_THUMB_LEN: f32 = 28.0;

#[derive(Debug, Clone)]
enum Message {
    KeyPressed(Key, Modifiers),
    NewFile,
    OpenFile,
    SaveFile,
    SaveFileAs,
    Copy,
    Cut,
    Paste,
    Undo,
    Redo,
    ToggleWordWrap,
    OpenFind { show_replace: bool },
    CloseFind,
    FindQueryChanged(String),
    ReplaceQueryChanged(String),
    ToggleCaseSensitive,
    FindNext,
    FindPrev,
    ReplaceCurrent,
    ReplaceAll,
    ClickAt { line: usize, col: usize },
    ScrollYDelta(isize),
    ScrollXDelta(isize),
    SetScrollY(usize),
    SetScrollX(usize),
}

struct GuiApp {
    editor: Editor,
    scroll_y: usize,
    scroll_x: usize,
    word_wrap: bool,
    status_msg: String,
    find_open: bool,
    replace_open: bool,
    find_focused: bool,
    find_query: String,
    replace_query: String,
    case_sensitive: bool,
    find_input_id: text_input::Id,
}

impl GuiApp {
    fn new(editor: Editor) -> Self {
        Self {
            editor,
            scroll_y: 0,
            scroll_x: 0,
            word_wrap: false,
            status_msg: String::new(),
            find_open: false,
            replace_open: false,
            find_focused: false,
            find_query: String::new(),
            replace_query: String::new(),
            case_sensitive: false,
            find_input_id: text_input::Id::unique(),
        }
    }

    fn title(&self) -> String {
        let name = self
            .editor
            .path()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".to_owned());
        let dirty = if self.editor.is_dirty() { "*" } else { "" };
        format!("{name}{dirty} — Klar Edit")
    }

    fn ensure_cursor_visible(&mut self, estimated_rows: usize, estimated_cols: usize) {
        let (line, col) = self.editor.cursor_line_col();
        if line < self.scroll_y {
            self.scroll_y = line;
        } else if line >= self.scroll_y + estimated_rows {
            self.scroll_y = line + 1 - estimated_rows;
        }

        if self.word_wrap {
            self.scroll_x = 0;
        } else if col < self.scroll_x {
            self.scroll_x = col;
        } else if col >= self.scroll_x + estimated_cols {
            self.scroll_x = col + 1 - estimated_cols;
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        self.status_msg.clear();
        match message {
            Message::KeyPressed(key, modifiers) => {
                if let Some(task) = self.handle_key(key, modifiers) {
                    return task;
                }
                if !self.find_focused {
                    self.ensure_cursor_visible(26, 70);
                }
            }
            Message::NewFile => {
                self.editor = Editor::new();
                self.scroll_y = 0;
                self.scroll_x = 0;
                self.find_focused = false;
                self.status_msg = "New document".to_owned();
            }
            Message::OpenFile => {
                if let Some(path) = rfd::FileDialog::new().pick_file() {
                    match Editor::open(&path) {
                        Ok(ed) => {
                            self.editor = ed;
                            self.scroll_y = 0;
                            self.scroll_x = 0;
                            self.find_focused = false;
                            self.status_msg = format!("Opened {}", path.display());
                        }
                        Err(e) => {
                            self.status_msg = format!("Cannot open file: {e}");
                        }
                    }
                }
            }
            Message::SaveFile => {
                if self.editor.path().is_some() {
                    match self.editor.save() {
                        Ok(()) => self.status_msg = "Saved".to_owned(),
                        Err(e) => self.status_msg = format!("Save failed: {e}"),
                    }
                } else {
                    return self.update(Message::SaveFileAs);
                }
            }
            Message::SaveFileAs => {
                if let Some(path) = rfd::FileDialog::new().save_file() {
                    match self.editor.save_as(&path) {
                        Ok(()) => self.status_msg = format!("Saved {}", path.display()),
                        Err(e) => self.status_msg = format!("Save failed: {e}"),
                    }
                }
            }
            Message::Copy => {
                if let Some(sel) = self.editor.selected_text()
                    && let Ok(mut cb) = arboard::Clipboard::new()
                {
                    let _ = cb.set_text(sel);
                }
            }
            Message::Cut => {
                if let Some(sel) = self.editor.selected_text() {
                    if let Ok(mut cb) = arboard::Clipboard::new() {
                        let _ = cb.set_text(sel);
                    }
                    self.editor.apply(Command::DeleteBackward);
                }
            }
            Message::Paste => {
                if let Ok(mut cb) = arboard::Clipboard::new()
                    && let Ok(text) = cb.get_text()
                    && !text.is_empty()
                {
                    self.editor.apply(Command::InsertText(text));
                    self.ensure_cursor_visible(26, 70);
                }
            }
            Message::Undo => {
                self.editor.apply(Command::Undo);
                self.ensure_cursor_visible(26, 70);
            }
            Message::Redo => {
                self.editor.apply(Command::Redo);
                self.ensure_cursor_visible(26, 70);
            }
            Message::ToggleWordWrap => {
                self.word_wrap = !self.word_wrap;
                self.scroll_x = 0;
                self.scroll_y = 0;
                self.ensure_cursor_visible(26, 70);
            }
            Message::OpenFind { show_replace } => {
                self.find_open = true;
                self.replace_open = show_replace;
                self.find_focused = true;
                if let Some(sel) = self.editor.selected_text()
                    && !sel.contains('\n')
                    && !sel.is_empty()
                {
                    self.find_query = sel;
                }
                return text_input::focus(self.find_input_id.clone());
            }
            Message::CloseFind => {
                self.find_open = false;
                self.replace_open = false;
                self.find_focused = false;
            }
            Message::FindQueryChanged(q) => {
                self.find_focused = true;
                self.find_query = q;
            }
            Message::ReplaceQueryChanged(q) => {
                self.find_focused = true;
                self.replace_query = q;
            }
            Message::ToggleCaseSensitive => {
                self.case_sensitive = !self.case_sensitive;
            }
            Message::FindNext => {
                if self.editor.find_next(&self.find_query, self.case_sensitive) {
                    self.ensure_cursor_visible(26, 70);
                } else if !self.find_query.is_empty() {
                    self.status_msg = "No matches found".to_owned();
                }
            }
            Message::FindPrev => {
                if self.editor.find_prev(&self.find_query, self.case_sensitive) {
                    self.ensure_cursor_visible(26, 70);
                } else if !self.find_query.is_empty() {
                    self.status_msg = "No matches found".to_owned();
                }
            }
            Message::ReplaceCurrent => {
                if self.editor.replace_current_and_find_next(
                    &self.find_query,
                    &self.replace_query,
                    self.case_sensitive,
                ) {
                    self.ensure_cursor_visible(26, 70);
                }
            }
            Message::ReplaceAll => {
                let count = self
                    .editor
                    .find_all(&self.find_query, self.case_sensitive)
                    .len();
                self.editor.apply(Command::ReplaceAll {
                    needle: self.find_query.clone(),
                    replacement: self.replace_query.clone(),
                    case_sensitive: self.case_sensitive,
                });
                self.status_msg = format!("Replaced {count} occurrence(s)");
                self.ensure_cursor_visible(26, 70);
            }
            Message::ClickAt { line, col } => {
                self.find_focused = false;
                self.editor.apply(Command::Move {
                    motion: Motion::LineCol { line, col },
                    extend_selection: false,
                });
            }
            Message::ScrollYDelta(delta) => {
                if delta < 0 {
                    self.scroll_y = self.scroll_y.saturating_sub(delta.unsigned_abs());
                } else {
                    self.scroll_y = self.scroll_y.saturating_add(delta as usize);
                }
            }
            Message::ScrollXDelta(delta) => {
                if !self.word_wrap {
                    let max_x = self.editor.max_line_display_len();
                    if delta < 0 {
                        self.scroll_x = self.scroll_x.saturating_sub(delta.unsigned_abs());
                    } else {
                        self.scroll_x = self.scroll_x.saturating_add(delta as usize).min(max_x);
                    }
                }
            }
            Message::SetScrollY(y) => {
                self.scroll_y = y;
            }
            Message::SetScrollX(x) => {
                if !self.word_wrap {
                    self.scroll_x = x.min(self.editor.max_line_display_len());
                }
            }
        }
        Task::none()
    }

    fn handle_key(&mut self, key: Key, modifiers: Modifiers) -> Option<Task<Message>> {
        let cmd_mod = modifiers.command();
        let shift = modifiers.shift();
        let alt = modifiers.alt();

        if alt
            && let Key::Character(ref ch) = key
            && ch.eq_ignore_ascii_case("z")
        {
            return Some(self.update(Message::ToggleWordWrap));
        }

        if cmd_mod && let Key::Character(ref ch) = key {
            match ch.to_lowercase().as_str() {
                "f" => {
                    return Some(self.update(Message::OpenFind {
                        show_replace: false,
                    }));
                }
                "h" => return Some(self.update(Message::OpenFind { show_replace: true })),
                "n" => return Some(self.update(Message::NewFile)),
                "o" => return Some(self.update(Message::OpenFile)),
                "s" => {
                    let msg = if shift {
                        Message::SaveFileAs
                    } else {
                        Message::SaveFile
                    };
                    return Some(self.update(msg));
                }
                _ => {}
            }
        }

        // When typing inside the Find/Replace text inputs, only intercept Esc/F3
        if self.find_focused {
            if let Key::Named(Named::Escape) = key {
                return Some(self.update(Message::CloseFind));
            }
            if let Key::Named(Named::F3) = key {
                let msg = if shift {
                    Message::FindPrev
                } else {
                    Message::FindNext
                };
                return Some(self.update(msg));
            }
            return None;
        }

        if cmd_mod && let Key::Character(ref ch) = key {
            match ch.to_lowercase().as_str() {
                "a" => {
                    self.editor.apply(Command::SelectAll);
                    return None;
                }
                "c" => return Some(self.update(Message::Copy)),
                "x" => return Some(self.update(Message::Cut)),
                "v" => return Some(self.update(Message::Paste)),
                "z" => {
                    if shift {
                        self.editor.apply(Command::Redo);
                    } else {
                        self.editor.apply(Command::Undo);
                    }
                    return None;
                }
                "y" => {
                    self.editor.apply(Command::Redo);
                    return None;
                }
                _ => {}
            }
        }

        match key {
            Key::Named(named) => match named {
                Named::Enter => self.editor.apply(Command::InsertNewline),
                Named::Backspace => self.editor.apply(Command::DeleteBackward),
                Named::Delete => self.editor.apply(Command::DeleteForward),
                Named::Tab => self.editor.apply(Command::InsertChar('\t')),
                Named::Space => self.editor.apply(Command::InsertChar(' ')),
                Named::Escape => {
                    if self.find_open {
                        return Some(self.update(Message::CloseFind));
                    }
                    self.editor.apply(Command::ClearSelection);
                }
                Named::F3 => {
                    let msg = if shift {
                        Message::FindPrev
                    } else {
                        Message::FindNext
                    };
                    return Some(self.update(msg));
                }
                Named::ArrowLeft => self.editor.apply(Command::Move {
                    motion: if cmd_mod {
                        Motion::WordLeft
                    } else {
                        Motion::Left
                    },
                    extend_selection: shift,
                }),
                Named::ArrowRight => self.editor.apply(Command::Move {
                    motion: if cmd_mod {
                        Motion::WordRight
                    } else {
                        Motion::Right
                    },
                    extend_selection: shift,
                }),
                Named::ArrowUp => self.editor.apply(Command::Move {
                    motion: Motion::Up,
                    extend_selection: shift,
                }),
                Named::ArrowDown => self.editor.apply(Command::Move {
                    motion: Motion::Down,
                    extend_selection: shift,
                }),
                Named::Home => self.editor.apply(Command::Move {
                    motion: if cmd_mod {
                        Motion::DocStart
                    } else {
                        Motion::LineStart
                    },
                    extend_selection: shift,
                }),
                Named::End => self.editor.apply(Command::Move {
                    motion: if cmd_mod {
                        Motion::DocEnd
                    } else {
                        Motion::LineEnd
                    },
                    extend_selection: shift,
                }),
                Named::PageUp => self.editor.apply(Command::Move {
                    motion: Motion::PageUp(25),
                    extend_selection: shift,
                }),
                Named::PageDown => self.editor.apply(Command::Move {
                    motion: Motion::PageDown(25),
                    extend_selection: shift,
                }),
                _ => {}
            },
            Key::Character(s) => {
                if !cmd_mod && !alt {
                    let s_str = s.as_str();
                    if !s_str.is_empty() && !s_str.chars().all(|c| c.is_control()) {
                        self.editor.apply(Command::InsertText(s_str.to_owned()));
                    }
                }
            }
            Key::Unidentified => {}
        }
        None
    }

    fn subscription(&self) -> Subscription<Message> {
        keyboard::on_key_press(|key, modifiers| Some(Message::KeyPressed(key, modifiers)))
    }

    fn view(&self) -> Element<'_, Message> {
        let wrap_label = if self.word_wrap {
            "Wrap: On"
        } else {
            "Wrap: Off"
        };

        let toolbar = container(
            row![
                button(text("New").size(13)).on_press(Message::NewFile),
                button(text("Open").size(13)).on_press(Message::OpenFile),
                button(text("Save").size(13)).on_press(Message::SaveFile),
                button(text("Save As").size(13)).on_press(Message::SaveFileAs),
                button(text("Undo").size(13)).on_press(Message::Undo),
                button(text("Redo").size(13)).on_press(Message::Redo),
                button(text("Find").size(13)).on_press(Message::OpenFind { show_replace: true }),
                button(text(wrap_label).size(13)).on_press(Message::ToggleWordWrap),
                horizontal_space(),
                text(&self.status_msg).size(13),
            ]
            .spacing(6)
            .padding([4, 8]),
        )
        .width(Length::Fill);

        let mut layout_col = column![toolbar].width(Length::Fill).height(Length::Fill);

        if self.find_open {
            let match_count = if self.find_query.is_empty() {
                String::new()
            } else {
                let n = self
                    .editor
                    .find_all(&self.find_query, self.case_sensitive)
                    .len();
                format!("{n} match(es)")
            };
            let case_label = if self.case_sensitive { "Aa: On" } else { "Aa" };

            let find_row = row![
                text_input("Find...", &self.find_query)
                    .id(self.find_input_id.clone())
                    .on_input(Message::FindQueryChanged)
                    .on_submit(Message::FindNext)
                    .width(Length::Fixed(240.0))
                    .size(13),
                button(text("Prev").size(13)).on_press(Message::FindPrev),
                button(text("Next").size(13)).on_press(Message::FindNext),
                button(text(case_label).size(13)).on_press(Message::ToggleCaseSensitive),
                text(match_count).size(12),
                horizontal_space(),
                button(text("×").size(13)).on_press(Message::CloseFind),
            ]
            .spacing(6)
            .padding([4, 8]);

            layout_col = layout_col.push(find_row);

            if self.replace_open {
                let replace_row = row![
                    text_input("Replace with...", &self.replace_query)
                        .on_input(Message::ReplaceQueryChanged)
                        .on_submit(Message::ReplaceCurrent)
                        .width(Length::Fixed(240.0))
                        .size(13),
                    button(text("Replace").size(13)).on_press(Message::ReplaceCurrent),
                    button(text("Replace All").size(13)).on_press(Message::ReplaceAll),
                ]
                .spacing(6)
                .padding([2, 8]);
                layout_col = layout_col.push(replace_row);
            }
        }

        let canvas_view = Canvas::new(EditorCanvas {
            editor: &self.editor,
            scroll_y: self.scroll_y,
            scroll_x: self.scroll_x,
            word_wrap: self.word_wrap,
            highlight_query: if self.find_open && !self.find_query.is_empty() {
                Some((&self.find_query, self.case_sensitive))
            } else {
                None
            },
        })
        .width(Length::Fill)
        .height(Length::Fill);

        let (line, col) = self.editor.cursor_line_col();
        let file_label = self
            .editor
            .path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Untitled".to_owned());
        let dirty = if self.editor.is_dirty() {
            " • Modified"
        } else {
            ""
        };

        let status_bar = container(
            row![
                text(format!("{file_label}{dirty}")).size(12),
                horizontal_space(),
                text(format!(
                    "{}  |  {}  |  {}  |  Ln {}, Col {}",
                    if self.word_wrap { "Wrap" } else { "No Wrap" },
                    self.editor.encoding().label(),
                    self.editor.line_ending().label(),
                    line + 1,
                    col + 1
                ))
                .size(12),
            ]
            .padding([4, 10]),
        )
        .width(Length::Fill);

        layout_col.push(canvas_view).push(status_bar).into()
    }
}

#[derive(Debug, Clone, Copy)]
struct VisualRow {
    line_idx: usize,
    start_col: usize,
    end_col: usize,
    is_first_segment: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragAxis {
    Vertical,
    Horizontal,
}

#[derive(Default)]
struct CanvasState {
    dragging: Option<DragAxis>,
}

struct EditorCanvas<'a> {
    editor: &'a Editor,
    scroll_y: usize,
    scroll_x: usize,
    word_wrap: bool,
    highlight_query: Option<(&'a str, bool)>,
}

impl<'a> EditorCanvas<'a> {
    fn gutter_width(&self) -> f32 {
        let digits = self.editor.len_lines().max(1).to_string().len().max(3);
        digits as f32 * CHAR_WIDTH + GUTTER_PADDING * 2.0
    }

    fn text_area_width(&self, bounds: Rectangle) -> f32 {
        (bounds.width - self.gutter_width() - SCROLLBAR_SIZE - 12.0).max(CHAR_WIDTH * 8.0)
    }

    fn text_area_height(&self, bounds: Rectangle) -> f32 {
        let h_bar = if self.word_wrap { 0.0 } else { SCROLLBAR_SIZE };
        (bounds.height - h_bar).max(LINE_HEIGHT)
    }

    fn cols_per_row(&self, bounds: Rectangle) -> usize {
        (self.text_area_width(bounds) / CHAR_WIDTH).floor().max(8.0) as usize
    }

    fn visible_rows(&self, bounds: Rectangle) -> usize {
        ((self.text_area_height(bounds) - TEXT_PADDING_TOP) / LINE_HEIGHT)
            .floor()
            .max(1.0) as usize
    }

    fn build_visual_rows(&self, bounds: Rectangle) -> Vec<VisualRow> {
        let mut rows = Vec::with_capacity(self.editor.len_lines());
        let max_cols = self.cols_per_row(bounds);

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
                    if limit < chars.len() {
                        // Prefer breaking at last whitespace within the wrap width
                        if let Some(rel) =
                            chars[start..limit].iter().rposition(|c| c.is_whitespace())
                            && rel > 0
                        {
                            end = start + rel + 1;
                        }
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

    fn vbar_rect(&self, bounds: Rectangle) -> Rectangle {
        Rectangle {
            x: bounds.width - SCROLLBAR_SIZE,
            y: 0.0,
            width: SCROLLBAR_SIZE,
            height: self.text_area_height(bounds),
        }
    }

    fn hbar_rect(&self, bounds: Rectangle) -> Rectangle {
        let gutter_w = self.gutter_width();
        Rectangle {
            x: gutter_w,
            y: bounds.height - SCROLLBAR_SIZE,
            width: (bounds.width - gutter_w - SCROLLBAR_SIZE).max(0.0),
            height: SCROLLBAR_SIZE,
        }
    }

    fn scroll_y_from_pointer(&self, y: f32, bounds: Rectangle, total_rows: usize) -> usize {
        let vis = self.visible_rows(bounds);
        let max_scroll = total_rows.saturating_sub(vis);
        if max_scroll == 0 {
            return 0;
        }
        let track = self.vbar_rect(bounds);
        let ratio = ((y - track.y) / track.height.max(1.0)).clamp(0.0, 1.0);
        (ratio * max_scroll as f32).round() as usize
    }

    fn scroll_x_from_pointer(&self, x: f32, bounds: Rectangle) -> usize {
        let max_cols = self.editor.max_line_display_len();
        let vis = self.cols_per_row(bounds);
        let max_scroll = max_cols.saturating_sub(vis);
        if max_scroll == 0 {
            return 0;
        }
        let track = self.hbar_rect(bounds);
        let ratio = ((x - track.x) / track.width.max(1.0)).clamp(0.0, 1.0);
        (ratio * max_scroll as f32).round() as usize
    }
}

impl<'a> Program<Message> for EditorCanvas<'a> {
    type State = CanvasState;

    fn update(
        &self,
        state: &mut Self::State,
        event: canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> (canvas::event::Status, Option<Message>) {
        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_in(bounds) {
                    let vbar = self.vbar_rect(bounds);
                    if pos.x >= vbar.x && pos.y <= vbar.height {
                        state.dragging = Some(DragAxis::Vertical);
                        let rows = self.build_visual_rows(bounds);
                        let y = self.scroll_y_from_pointer(pos.y, bounds, rows.len());
                        return (
                            canvas::event::Status::Captured,
                            Some(Message::SetScrollY(y)),
                        );
                    }

                    if !self.word_wrap {
                        let hbar = self.hbar_rect(bounds);
                        if pos.y >= hbar.y && pos.x >= hbar.x && pos.x <= hbar.x + hbar.width {
                            state.dragging = Some(DragAxis::Horizontal);
                            let x = self.scroll_x_from_pointer(pos.x, bounds);
                            return (
                                canvas::event::Status::Captured,
                                Some(Message::SetScrollX(x)),
                            );
                        }
                    }

                    let rows = self.build_visual_rows(bounds);
                    let max_scroll = rows.len().saturating_sub(1);
                    let eff_scroll_y = self.scroll_y.min(max_scroll);
                    let rel_row = ((pos.y - TEXT_PADDING_TOP).max(0.0) / LINE_HEIGHT) as usize;
                    let vrow_idx = (eff_scroll_y + rel_row).min(rows.len().saturating_sub(1));
                    if let Some(vrow) = rows.get(vrow_idx) {
                        let text_x = (pos.x - self.gutter_width() - 8.0).max(0.0);
                        let col_in_view = (text_x / CHAR_WIDTH).round() as usize;
                        let col = if self.word_wrap {
                            (vrow.start_col + col_in_view).min(vrow.end_col)
                        } else {
                            self.scroll_x + col_in_view
                        };
                        return (
                            canvas::event::Status::Captured,
                            Some(Message::ClickAt {
                                line: vrow.line_idx,
                                col,
                            }),
                        );
                    }
                }
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some(axis) = state.dragging
                    && let Some(pos) = cursor.position_in(bounds)
                {
                    return match axis {
                        DragAxis::Vertical => {
                            let rows = self.build_visual_rows(bounds);
                            let y = self.scroll_y_from_pointer(pos.y, bounds, rows.len());
                            (
                                canvas::event::Status::Captured,
                                Some(Message::SetScrollY(y)),
                            )
                        }
                        DragAxis::Horizontal => {
                            let x = self.scroll_x_from_pointer(pos.x, bounds);
                            (
                                canvas::event::Status::Captured,
                                Some(Message::SetScrollX(x)),
                            )
                        }
                    };
                }
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.dragging.take().is_some() {
                    return (canvas::event::Status::Captured, None);
                }
            }
            canvas::Event::Mouse(mouse::Event::WheelScrolled { delta })
                if cursor.is_over(bounds) =>
            {
                let (dx, dy) = match delta {
                    mouse::ScrollDelta::Lines { x, y } => {
                        (-(x.round() as isize) * 4, -(y.round() as isize) * 3)
                    }
                    mouse::ScrollDelta::Pixels { x, y } => (
                        -(x / CHAR_WIDTH).round() as isize,
                        -(y / LINE_HEIGHT).round() as isize,
                    ),
                };
                if dx != 0 && !self.word_wrap {
                    return (
                        canvas::event::Status::Captured,
                        Some(Message::ScrollXDelta(dx)),
                    );
                }
                if dy != 0 {
                    return (
                        canvas::event::Status::Captured,
                        Some(Message::ScrollYDelta(dy)),
                    );
                }
            }
            _ => {}
        }
        (canvas::event::Status::Ignored, None)
    }

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());

        let bg = Color::from_rgb8(0x1E, 0x1F, 0x22);
        let gutter_bg = Color::from_rgb8(0x25, 0x26, 0x2A);
        let fg = Color::from_rgb8(0xE6, 0xE6, 0xE6);
        let gutter_fg = Color::from_rgb8(0x78, 0x7C, 0x85);
        let sel_bg = Color::from_rgb8(0x2E, 0x5B, 0x99);
        let match_bg = Color::from_rgb8(0x6E, 0x52, 0x1E);
        let caret_color = Color::from_rgb8(0xFF, 0xFF, 0xFF);
        let track_color = Color::from_rgb8(0x28, 0x2A, 0x2E);
        let thumb_color = Color::from_rgb8(0x5A, 0x5E, 0x68);

        let gutter_w = self.gutter_width();
        let text_h = self.text_area_height(bounds);
        let text_x = gutter_w + 8.0;
        let vis_cols = self.cols_per_row(bounds);

        frame.fill_rectangle(Point::ORIGIN, bounds.size(), bg);
        frame.fill_rectangle(Point::ORIGIN, Size::new(gutter_w, text_h), gutter_bg);

        let rows = self.build_visual_rows(bounds);
        let vis_rows = self.visible_rows(bounds);
        let max_scroll_y = rows.len().saturating_sub(vis_rows);
        let eff_scroll_y = self.scroll_y.min(max_scroll_y);

        let sel = self.editor.selection();
        let sel_bounds = if sel.is_empty() {
            None
        } else {
            Some((
                self.editor.char_to_line_col(sel.start()),
                self.editor.char_to_line_col(sel.end()),
            ))
        };

        // Precompute search matches in (line, start_col, end_col) for visible highlighting
        let search_matches: Vec<((usize, usize), (usize, usize))> = self
            .highlight_query
            .map(|(q, cs)| {
                self.editor
                    .find_all(q, cs)
                    .into_iter()
                    .map(|m| {
                        (
                            self.editor.char_to_line_col(m.start),
                            self.editor.char_to_line_col(m.end),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();

        let (cur_line, cur_col) = self.editor.cursor_line_col();

        for screen_row in 0..=vis_rows {
            let vrow_idx = eff_scroll_y + screen_row;
            let Some(vrow) = rows.get(vrow_idx) else {
                break;
            };
            let y = TEXT_PADDING_TOP + screen_row as f32 * LINE_HEIGHT;
            if y >= text_h {
                break;
            }

            let full_content = self.editor.line_display(vrow.line_idx).unwrap_or_default();
            let chars: Vec<char> = full_content.chars().collect();

            let (seg_start, seg_end) = if self.word_wrap {
                (
                    vrow.start_col.min(chars.len()),
                    vrow.end_col.min(chars.len()),
                )
            } else {
                let s = self.scroll_x.min(chars.len());
                let e = (s + vis_cols + 2).min(chars.len());
                (s, e)
            };

            // Search match highlights
            for &((ml, mc_start), (ml_end, mc_end)) in &search_matches {
                if vrow.line_idx >= ml && vrow.line_idx <= ml_end {
                    let m_from = if vrow.line_idx == ml { mc_start } else { 0 };
                    let m_to = if vrow.line_idx == ml_end {
                        mc_end
                    } else {
                        chars.len()
                    };
                    let vis_from = m_from.max(seg_start);
                    let vis_to = m_to.min(seg_end);
                    if vis_to > vis_from {
                        frame.fill_rectangle(
                            Point::new(text_x + (vis_from - seg_start) as f32 * CHAR_WIDTH, y),
                            Size::new((vis_to - vis_from) as f32 * CHAR_WIDTH, LINE_HEIGHT),
                            match_bg,
                        );
                    }
                }
            }

            // Selection highlight
            if let Some(((sl, sc), (el, ec))) = sel_bounds
                && vrow.line_idx >= sl
                && vrow.line_idx <= el
            {
                let s_from = if vrow.line_idx == sl { sc } else { 0 };
                let s_to = if vrow.line_idx == el {
                    ec
                } else {
                    chars.len() + 1
                };
                let vis_from = s_from.max(seg_start);
                let vis_to = s_to.min(seg_end.max(seg_start + vis_cols));
                if vis_to > vis_from {
                    frame.fill_rectangle(
                        Point::new(text_x + (vis_from - seg_start) as f32 * CHAR_WIDTH, y),
                        Size::new((vis_to - vis_from) as f32 * CHAR_WIDTH, LINE_HEIGHT),
                        sel_bg,
                    );
                }
            }

            // Line number (only on first segment of a wrapped line)
            if vrow.is_first_segment {
                frame.fill_text(Text {
                    content: format!("{}", vrow.line_idx + 1),
                    position: Point::new(GUTTER_PADDING * 0.6, y + 2.0),
                    color: gutter_fg,
                    size: FONT_SIZE.into(),
                    font: Font::MONOSPACE,
                    ..Text::default()
                });
            }

            // Visible text slice
            let visible_text: String = chars[seg_start..seg_end].iter().collect();
            frame.fill_text(Text {
                content: visible_text,
                position: Point::new(text_x, y + 2.0),
                color: fg,
                size: FONT_SIZE.into(),
                font: Font::MONOSPACE,
                ..Text::default()
            });

            // Caret on this visual row
            let caret_in_row = if self.word_wrap {
                cur_line == vrow.line_idx
                    && cur_col >= vrow.start_col
                    && (cur_col < vrow.end_col
                        || (cur_col == vrow.end_col && vrow.end_col == chars.len()))
            } else {
                cur_line == vrow.line_idx && cur_col >= seg_start && cur_col <= seg_start + vis_cols
            };
            if caret_in_row {
                let cx = text_x + (cur_col - seg_start) as f32 * CHAR_WIDTH;
                let caret =
                    Path::rectangle(Point::new(cx, y + 1.0), Size::new(2.0, LINE_HEIGHT - 2.0));
                frame.fill(&caret, caret_color);
            }
        }

        // Vertical scrollbar
        let vbar = self.vbar_rect(bounds);
        frame.fill_rectangle(Point::new(vbar.x, vbar.y), vbar.size(), track_color);
        if rows.len() > vis_rows {
            let thumb_h = ((vis_rows as f32 / rows.len() as f32) * vbar.height)
                .clamp(MIN_THUMB_LEN, vbar.height);
            let ratio = eff_scroll_y as f32 / max_scroll_y.max(1) as f32;
            let thumb_y = vbar.y + ratio * (vbar.height - thumb_h);
            frame.fill_rectangle(
                Point::new(vbar.x + 2.0, thumb_y),
                Size::new(SCROLLBAR_SIZE - 4.0, thumb_h),
                thumb_color,
            );
        }

        // Horizontal scrollbar (when word wrap is off)
        if !self.word_wrap {
            let hbar = self.hbar_rect(bounds);
            // Bottom-left gutter corner & bottom-right scrollbar corner
            frame.fill_rectangle(
                Point::new(0.0, hbar.y),
                Size::new(gutter_w, SCROLLBAR_SIZE),
                gutter_bg,
            );
            frame.fill_rectangle(Point::new(hbar.x, hbar.y), hbar.size(), track_color);
            frame.fill_rectangle(
                Point::new(vbar.x, hbar.y),
                Size::new(SCROLLBAR_SIZE, SCROLLBAR_SIZE),
                track_color,
            );

            let max_cols = self.editor.max_line_display_len();
            if max_cols > vis_cols {
                let max_scroll_x = max_cols.saturating_sub(vis_cols);
                let eff_scroll_x = self.scroll_x.min(max_scroll_x);
                let thumb_w = ((vis_cols as f32 / max_cols as f32) * hbar.width)
                    .clamp(MIN_THUMB_LEN, hbar.width);
                let ratio = eff_scroll_x as f32 / max_scroll_x.max(1) as f32;
                let thumb_x = hbar.x + ratio * (hbar.width - thumb_w);
                frame.fill_rectangle(
                    Point::new(thumb_x, hbar.y + 2.0),
                    Size::new(thumb_w, SCROLLBAR_SIZE - 4.0),
                    thumb_color,
                );
            }
        }

        vec![frame.into_geometry()]
    }
}

/// Launch the cross-platform `iced` GUI frontend.
pub fn run(editor: Editor) -> iced::Result {
    let initial = GuiApp::new(editor);
    iced::application(GuiApp::title, GuiApp::update, GuiApp::view)
        .subscription(GuiApp::subscription)
        .theme(|_| Theme::Dark)
        .run_with(move || (initial, Task::none()))
}
