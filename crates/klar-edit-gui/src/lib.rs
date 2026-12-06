use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::mouse;
use iced::widget::canvas::{self, Canvas, Geometry, Path, Program, Text};
use iced::widget::{button, column, container, horizontal_space, row, text};
use iced::{
    Color, Element, Font, Length, Point, Rectangle, Renderer, Size, Subscription, Task, Theme,
};
use klar_edit_core::{Command, Editor, Motion};

const FONT_SIZE: f32 = 15.0;
const LINE_HEIGHT: f32 = 22.0;
const CHAR_WIDTH: f32 = 9.0;
const GUTTER_PADDING: f32 = 14.0;
const TEXT_PADDING_TOP: f32 = 8.0;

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
    ClickAt { line: usize, col: usize },
    ScrollLines(isize),
}

struct GuiApp {
    editor: Editor,
    scroll_y: usize,
    status_msg: String,
}

impl GuiApp {
    fn new(editor: Editor) -> Self {
        Self {
            editor,
            scroll_y: 0,
            status_msg: String::new(),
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

    fn ensure_cursor_visible(&mut self, estimated_rows: usize) {
        let (line, _) = self.editor.cursor_line_col();
        if line < self.scroll_y {
            self.scroll_y = line;
        } else if line >= self.scroll_y + estimated_rows {
            self.scroll_y = line + 1 - estimated_rows;
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        self.status_msg.clear();
        match message {
            Message::KeyPressed(key, modifiers) => {
                self.handle_key(key, modifiers);
                self.ensure_cursor_visible(28);
            }
            Message::NewFile => {
                self.editor = Editor::new();
                self.scroll_y = 0;
                self.status_msg = "New document".to_owned();
            }
            Message::OpenFile => {
                if let Some(path) = rfd::FileDialog::new().pick_file() {
                    match Editor::open(&path) {
                        Ok(ed) => {
                            self.editor = ed;
                            self.scroll_y = 0;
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
                    self.ensure_cursor_visible(28);
                }
            }
            Message::Undo => {
                self.editor.apply(Command::Undo);
                self.ensure_cursor_visible(28);
            }
            Message::Redo => {
                self.editor.apply(Command::Redo);
                self.ensure_cursor_visible(28);
            }
            Message::ClickAt { line, col } => {
                self.editor.apply(Command::Move {
                    motion: Motion::LineCol { line, col },
                    extend_selection: false,
                });
            }
            Message::ScrollLines(delta) => {
                let max_scroll = self.editor.len_lines().saturating_sub(1);
                if delta < 0 {
                    self.scroll_y = self.scroll_y.saturating_sub(delta.unsigned_abs());
                } else {
                    self.scroll_y = (self.scroll_y + delta as usize).min(max_scroll);
                }
            }
        }
        Task::none()
    }

    fn handle_key(&mut self, key: Key, modifiers: Modifiers) {
        let cmd_mod = modifiers.command();
        let shift = modifiers.shift();

        if cmd_mod && let Key::Character(ref ch) = key {
            match ch.to_lowercase().as_str() {
                "n" => {
                    let _ = self.update(Message::NewFile);
                    return;
                }
                "o" => {
                    let _ = self.update(Message::OpenFile);
                    return;
                }
                "s" => {
                    let msg = if shift {
                        Message::SaveFileAs
                    } else {
                        Message::SaveFile
                    };
                    let _ = self.update(msg);
                    return;
                }
                "a" => {
                    self.editor.apply(Command::SelectAll);
                    return;
                }
                "c" => {
                    let _ = self.update(Message::Copy);
                    return;
                }
                "x" => {
                    let _ = self.update(Message::Cut);
                    return;
                }
                "v" => {
                    let _ = self.update(Message::Paste);
                    return;
                }
                "z" => {
                    if shift {
                        self.editor.apply(Command::Redo);
                    } else {
                        self.editor.apply(Command::Undo);
                    }
                    return;
                }
                "y" => {
                    self.editor.apply(Command::Redo);
                    return;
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
                Named::Escape => self.editor.apply(Command::ClearSelection),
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
                if !cmd_mod && !modifiers.alt() {
                    let s_str = s.as_str();
                    if !s_str.is_empty() && !s_str.chars().all(|c| c.is_control()) {
                        self.editor.apply(Command::InsertText(s_str.to_owned()));
                    }
                }
            }
            Key::Unidentified => {}
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        keyboard::on_key_press(|key, modifiers| Some(Message::KeyPressed(key, modifiers)))
    }

    fn view(&self) -> Element<'_, Message> {
        let toolbar = container(
            row![
                button(text("New").size(13)).on_press(Message::NewFile),
                button(text("Open").size(13)).on_press(Message::OpenFile),
                button(text("Save").size(13)).on_press(Message::SaveFile),
                button(text("Save As").size(13)).on_press(Message::SaveFileAs),
                button(text("Undo").size(13)).on_press(Message::Undo),
                button(text("Redo").size(13)).on_press(Message::Redo),
                horizontal_space(),
                text(&self.status_msg).size(13),
            ]
            .spacing(6)
            .padding([4, 8]),
        )
        .width(Length::Fill);

        let canvas_view = Canvas::new(EditorCanvas {
            editor: &self.editor,
            scroll_y: self.scroll_y,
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
                    "{}  |  {}  |  Ln {}, Col {}",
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

        column![toolbar, canvas_view, status_bar]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

struct EditorCanvas<'a> {
    editor: &'a Editor,
    scroll_y: usize,
}

impl<'a> EditorCanvas<'a> {
    fn gutter_width(&self) -> f32 {
        let digits = self.editor.len_lines().max(1).to_string().len().max(3);
        digits as f32 * CHAR_WIDTH + GUTTER_PADDING * 2.0
    }
}

impl<'a> Program<Message> for EditorCanvas<'a> {
    type State = ();

    fn update(
        &self,
        _state: &mut Self::State,
        event: canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> (canvas::event::Status, Option<Message>) {
        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_in(bounds) {
                    let row = ((pos.y - TEXT_PADDING_TOP).max(0.0) / LINE_HEIGHT) as usize;
                    let line = self.scroll_y + row;
                    let text_x = (pos.x - self.gutter_width() - 8.0).max(0.0);
                    let col = (text_x / CHAR_WIDTH).round() as usize;
                    return (
                        canvas::event::Status::Captured,
                        Some(Message::ClickAt { line, col }),
                    );
                }
            }
            canvas::Event::Mouse(mouse::Event::WheelScrolled { delta })
                if cursor.is_over(bounds) =>
            {
                let dy = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => -(y.round() as isize) * 3,
                    mouse::ScrollDelta::Pixels { y, .. } => -(y / LINE_HEIGHT).round() as isize,
                };
                if dy != 0 {
                    return (
                        canvas::event::Status::Captured,
                        Some(Message::ScrollLines(dy)),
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
        let caret_color = Color::from_rgb8(0xFF, 0xFF, 0xFF);

        // Background
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), bg);
        let gutter_w = self.gutter_width();
        frame.fill_rectangle(Point::ORIGIN, Size::new(gutter_w, bounds.height), gutter_bg);

        let visible_rows = (bounds.height / LINE_HEIGHT).ceil() as usize + 1;
        let text_x = gutter_w + 8.0;

        let sel = self.editor.selection();
        let sel_bounds = if sel.is_empty() {
            None
        } else {
            Some((
                self.editor.char_to_line_col(sel.start()),
                self.editor.char_to_line_col(sel.end()),
            ))
        };

        for row in 0..visible_rows {
            let line_idx = self.scroll_y + row;
            if line_idx >= self.editor.len_lines() {
                break;
            }
            let y = TEXT_PADDING_TOP + row as f32 * LINE_HEIGHT;
            let content = self.editor.line_display(line_idx).unwrap_or_default();

            // Selection highlight for this line
            if let Some(((sl, sc), (el, ec))) = sel_bounds
                && line_idx >= sl
                && line_idx <= el
            {
                let line_chars = content.chars().count();
                let from = if line_idx == sl { sc } else { 0 };
                let to = if line_idx == el { ec } else { line_chars + 1 };
                if to > from {
                    frame.fill_rectangle(
                        Point::new(text_x + from as f32 * CHAR_WIDTH, y),
                        Size::new((to - from) as f32 * CHAR_WIDTH, LINE_HEIGHT),
                        sel_bg,
                    );
                }
            }

            // Line number
            frame.fill_text(Text {
                content: format!("{}", line_idx + 1),
                position: Point::new(GUTTER_PADDING * 0.6, y + 2.0),
                color: gutter_fg,
                size: FONT_SIZE.into(),
                font: Font::MONOSPACE,
                ..Text::default()
            });

            // Line text
            frame.fill_text(Text {
                content,
                position: Point::new(text_x, y + 2.0),
                color: fg,
                size: FONT_SIZE.into(),
                font: Font::MONOSPACE,
                ..Text::default()
            });
        }

        // Caret
        let (cur_line, cur_col) = self.editor.cursor_line_col();
        if cur_line >= self.scroll_y && cur_line < self.scroll_y + visible_rows {
            let cy = TEXT_PADDING_TOP + (cur_line - self.scroll_y) as f32 * LINE_HEIGHT;
            let cx = text_x + cur_col as f32 * CHAR_WIDTH;
            let caret =
                Path::rectangle(Point::new(cx, cy + 1.0), Size::new(2.0, LINE_HEIGHT - 2.0));
            frame.fill(&caret, caret_color);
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
