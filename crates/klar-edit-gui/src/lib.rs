use std::path::PathBuf;
use std::time::{Duration, Instant};

use iced::event::{self, Event};
use iced::keyboard::{self, Key, Modifiers, key::Code, key::Named, key::Physical};
use iced::mouse;
use iced::widget::canvas::{self, Canvas, Geometry, Path, Program, Text};
use iced::widget::{
    button, center, column, container, horizontal_rule, horizontal_space, mouse_area, opaque, row,
    stack, text, text_input,
};
use iced::{
    Background, Border, Color, Element, Font, Length, Padding, Point, Rectangle, Renderer, Size,
    Subscription, Task, Theme, window,
};
use klar_edit_core::{Command, Editor, Motion};

const BASE_FONT_SIZE: f32 = 14.0;
const MIN_FONT_SIZE: f32 = 10.0;
const MAX_FONT_SIZE: f32 = 32.0;
const HACK_REGULAR_BYTES: &[u8] = include_bytes!("../assets/fonts/Hack-Regular.ttf");
const ICON_RGBA_64: &[u8] = include_bytes!("../assets/klar-edit-64.rgba");
const EDITOR_FONT: Font = Font::with_name("Hack");
const TAB_WIDTH: usize = 4;
const GUTTER_PADDING: f32 = 10.0;
const TEXT_PADDING_TOP: f32 = 6.0;
const SCROLLBAR_SIZE: f32 = 12.0;
const MIN_THUMB_LEN: f32 = 28.0;
const MULTI_CLICK_MS: u64 = 400;

// Theme palette
const BG_EDITOR: Color = Color::from_rgb(0.118, 0.122, 0.133); // #1E1F22
const BG_GUTTER: Color = Color::from_rgb(0.141, 0.145, 0.161); // #242529
const BG_CHROME: Color = Color::from_rgb(0.149, 0.153, 0.169); // #26272B
const BG_MENU: Color = Color::from_rgb(0.169, 0.176, 0.192); // #2B2D31
const BG_HOVER: Color = Color::from_rgb(0.235, 0.251, 0.286); // #3C4049
const BG_ACTIVE: Color = Color::from_rgb(0.200, 0.345, 0.565); // #335890
const BORDER_SUBTLE: Color = Color::from_rgb(0.220, 0.231, 0.255); // #383B41
const BORDER_MENU: Color = Color::from_rgb(0.290, 0.306, 0.341); // #4A4E57
const FG_TEXT: Color = Color::from_rgb(0.902, 0.906, 0.918); // #E6E7EA
const FG_MUTED: Color = Color::from_rgb(0.600, 0.620, 0.667); // #999EAA

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuKind {
    File,
    Edit,
    View,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingAction {
    Exit,
    NewFile,
    OpenDialog,
    OpenPath(PathBuf),
}

#[derive(Debug, Clone)]
enum Message {
    FontLoaded,
    KeyEvent {
        key: Key,
        modified_key: Key,
        physical_key: Physical,
        modifiers: Modifiers,
        text: Option<String>,
        captured: bool,
    },
    ModifiersChanged(Modifiers),
    WindowResized(Size),
    FileDropped(PathBuf),
    ToggleMenu(MenuKind),
    HoverMenu(MenuKind),
    CloseMenu,
    OpenContextMenu(Point),
    CloseContextMenu,
    ConfirmSave,
    ConfirmDiscard,
    ConfirmCancel,
    OpenGoto,
    GotoInputChanged(String),
    SubmitGoto,
    CloseGoto,
    NewFile,
    OpenFile,
    OpenDialogFinished(Option<PathBuf>),
    SaveFile,
    SaveFileAs,
    SaveAsDialogFinished {
        path: Option<PathBuf>,
        after: Option<PendingAction>,
    },
    ExitApp,
    Copy,
    Cut,
    Paste,
    DeleteSelection,
    SelectAll,
    Undo,
    Redo,
    ToggleWordWrap,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    OpenFind {
        show_replace: bool,
    },
    CloseFind,
    FindQueryChanged(String),
    ReplaceQueryChanged(String),
    ToggleCaseSensitive,
    FindNext,
    FindPrev,
    ReplaceCurrent,
    ReplaceAll,
    ClickAt {
        line: usize,
        col: usize,
    },
    DragTo {
        line: usize,
        col: usize,
    },
    DoubleClickAt {
        line: usize,
        col: usize,
    },
    TripleClickAt {
        line: usize,
    },
    ScrollYDelta(isize),
    ScrollXDelta(isize),
    SetScrollY(usize),
    SetScrollX(usize),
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

struct GuiApp {
    editor: Editor,
    scroll_y: usize,
    scroll_x: usize,
    word_wrap: bool,
    font_size: f32,
    char_width: f32,
    window_size: Size,
    modifiers: Modifiers,
    open_menu: Option<MenuKind>,
    context_menu: Option<Point>,
    pending_action: Option<PendingAction>,
    goto_open: bool,
    goto_input: String,
    goto_input_id: text_input::Id,
    status_msg: String,
    find_open: bool,
    replace_open: bool,
    find_focused: bool,
    find_query: String,
    replace_query: String,
    case_sensitive: bool,
    find_input_id: text_input::Id,
    find_count_cache: Option<(String, bool, u64, usize, bool)>,
    clipboard: LazyClipboard,
}

impl GuiApp {
    fn new(editor: Editor) -> Self {
        Self {
            editor,
            scroll_y: 0,
            scroll_x: 0,
            word_wrap: false,
            font_size: BASE_FONT_SIZE,
            char_width: BASE_FONT_SIZE * 0.60,
            window_size: Size::new(1024.0, 768.0),
            modifiers: Modifiers::empty(),
            open_menu: None,
            context_menu: None,
            pending_action: None,
            goto_open: false,
            goto_input: String::new(),
            goto_input_id: text_input::Id::unique(),
            status_msg: String::new(),
            find_open: false,
            replace_open: false,
            find_focused: false,
            find_query: String::new(),
            replace_query: String::new(),
            case_sensitive: false,
            find_input_id: text_input::Id::unique(),
            find_count_cache: None,
            clipboard: LazyClipboard::Uninit,
        }
    }

    fn refresh_find_count_cache(&mut self) {
        if !self.find_open || self.find_query.is_empty() || self.editor.len_chars() > 1_000_000 {
            self.find_count_cache = None;
            return;
        }
        let rev = self.editor.revision();
        if let Some((ref q, cs, cached_rev, _, _)) = self.find_count_cache
            && q == &self.find_query
            && cs == self.case_sensitive
            && cached_rev == rev
        {
            return;
        }
        let (n, truncated) =
            self.editor
                .count_matches_capped(&self.find_query, self.case_sensitive, 10_000);
        self.find_count_cache = Some((
            self.find_query.clone(),
            self.case_sensitive,
            rev,
            n,
            truncated,
        ));
    }

    fn line_height(&self) -> f32 {
        (self.font_size * 1.45).round()
    }

    fn char_width(&self) -> f32 {
        self.char_width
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

    fn canvas_bounds(&self) -> Rectangle {
        let chrome_h = 54.0
            + if self.find_open {
                if self.replace_open { 64.0 } else { 34.0 }
            } else {
                0.0
            };
        Rectangle::new(
            Point::ORIGIN,
            Size::new(
                self.window_size.width.max(200.0),
                (self.window_size.height - chrome_h).max(self.line_height() * 2.0),
            ),
        )
    }

    fn editor_canvas(&self) -> EditorCanvas<'_> {
        EditorCanvas {
            editor: &self.editor,
            scroll_y: self.scroll_y,
            scroll_x: self.scroll_x,
            word_wrap: self.word_wrap,
            shift_held: self.modifiers.shift(),
            font_size: self.font_size,
            line_height: self.line_height(),
            char_width: self.char_width(),
            highlight_query: if self.find_open && !self.find_query.is_empty() {
                Some((&self.find_query, self.case_sensitive))
            } else {
                None
            },
        }
    }

    fn ensure_cursor_visible(&mut self) {
        let bounds = self.canvas_bounds();
        let canvas = self.editor_canvas();
        let vis_rows = canvas.visible_rows(bounds);
        let vis_cols = canvas.cols_per_row(bounds);
        let (line, col) = self.editor.cursor_line_col();

        if self.word_wrap {
            let rows = canvas.build_visual_rows(bounds);
            let line_text = self.editor.line_display(line).unwrap_or_default();
            let raw_chars: Vec<char> = line_text.chars().collect();
            let cur_vcol = char_col_to_visual_col(&raw_chars, col);
            let cur_vrow = rows
                .iter()
                .enumerate()
                .find(|(idx, r)| {
                    if r.line_idx != line {
                        return false;
                    }
                    let is_last = rows.get(idx + 1).is_none_or(|n| n.line_idx != line);
                    cur_vcol >= r.start_vcol && (cur_vcol < r.end_vcol || is_last)
                })
                .map(|(idx, _)| idx)
                .unwrap_or(0);

            if cur_vrow < self.scroll_y {
                self.scroll_y = cur_vrow;
            } else if cur_vrow >= self.scroll_y + vis_rows {
                self.scroll_y = cur_vrow + 1 - vis_rows;
            }
            self.scroll_x = 0;
        } else {
            if line < self.scroll_y {
                self.scroll_y = line;
            } else if line >= self.scroll_y + vis_rows {
                self.scroll_y = line + 1 - vis_rows;
            }

            let line_text = self.editor.line_display(line).unwrap_or_default();
            let chars: Vec<char> = line_text.chars().collect();
            let vcol = char_col_to_visual_col(&chars, col);
            if vcol < self.scroll_x {
                self.scroll_x = vcol;
            } else if vcol >= self.scroll_x + vis_cols {
                self.scroll_x = vcol + 1 - vis_cols;
            }
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match &message {
            Message::FontLoaded
            | Message::ToggleMenu(_)
            | Message::HoverMenu(_)
            | Message::CloseMenu
            | Message::OpenContextMenu(_)
            | Message::CloseContextMenu
            | Message::ModifiersChanged(_)
            | Message::WindowResized(_)
            | Message::KeyEvent { .. } => {}
            _ => {
                self.open_menu = None;
                self.context_menu = None;
                self.status_msg.clear();
            }
        }

        match message {
            Message::FontLoaded => {
                self.char_width = measure_editor_char_width(self.font_size);
            }
            Message::ModifiersChanged(mods) => {
                self.modifiers = mods;
            }
            Message::WindowResized(size) => {
                self.window_size = size;
            }
            Message::FileDropped(path) => {
                if self.editor.is_dirty() {
                    self.pending_action = Some(PendingAction::OpenPath(path));
                } else {
                    return self.execute_pending_action(PendingAction::OpenPath(path));
                }
            }
            Message::ToggleMenu(kind) => {
                self.context_menu = None;
                self.open_menu = if self.open_menu == Some(kind) {
                    None
                } else {
                    Some(kind)
                };
            }
            Message::HoverMenu(kind) => {
                if self.open_menu.is_some() {
                    self.open_menu = Some(kind);
                }
            }
            Message::CloseMenu => {
                self.open_menu = None;
            }
            Message::OpenContextMenu(pos) => {
                self.open_menu = None;
                self.find_focused = false;
                self.context_menu = Some(pos);
            }
            Message::CloseContextMenu => {
                self.context_menu = None;
            }
            Message::ConfirmSave => {
                let Some(action) = self.pending_action.take() else {
                    return Task::none();
                };
                if self.editor.path().is_some() {
                    if self.save_to_current_path() {
                        return self.execute_pending_action(action);
                    }
                    // Save failed; keep document open
                    return Task::none();
                }
                return spawn_save_as_dialog(Some(action));
            }
            Message::ConfirmDiscard => {
                if let Some(action) = self.pending_action.take() {
                    return self.execute_pending_action(action);
                }
            }
            Message::ConfirmCancel => {
                self.pending_action = None;
            }
            Message::OpenGoto => {
                let (cur_line, _) = self.editor.cursor_line_col();
                self.goto_open = true;
                self.goto_input = (cur_line + 1).to_string();
                return text_input::focus(self.goto_input_id.clone());
            }
            Message::GotoInputChanged(val) => {
                self.goto_input = val.chars().filter(|c| c.is_ascii_digit()).collect();
            }
            Message::SubmitGoto => {
                if let Ok(line_num) = self.goto_input.trim().parse::<usize>() {
                    let target = line_num.saturating_sub(1);
                    self.editor.apply(Command::Move {
                        motion: Motion::LineCol {
                            line: target,
                            col: 0,
                        },
                        extend_selection: false,
                    });
                    self.ensure_cursor_visible();
                }
                self.goto_open = false;
                self.find_focused = false;
            }
            Message::CloseGoto => {
                self.goto_open = false;
            }
            Message::KeyEvent {
                key,
                modified_key,
                physical_key,
                modifiers,
                text,
                captured,
            } => {
                self.modifiers = modifiers;
                if let Some(task) =
                    self.handle_key(key, modified_key, physical_key, modifiers, text, captured)
                {
                    return task;
                }
                if !captured {
                    self.ensure_cursor_visible();
                }
            }
            Message::NewFile => {
                if self.editor.is_dirty() {
                    self.pending_action = Some(PendingAction::NewFile);
                } else {
                    return self.execute_pending_action(PendingAction::NewFile);
                }
            }
            Message::OpenFile => {
                if self.editor.is_dirty() {
                    self.pending_action = Some(PendingAction::OpenDialog);
                } else {
                    return self.execute_pending_action(PendingAction::OpenDialog);
                }
            }
            Message::OpenDialogFinished(Some(path)) => {
                self.open_path(path);
            }
            Message::OpenDialogFinished(None) => {}
            Message::SaveFile => {
                if self.editor.path().is_some() {
                    let _ = self.save_to_current_path();
                } else {
                    return spawn_save_as_dialog(None);
                }
            }
            Message::SaveFileAs => {
                return spawn_save_as_dialog(None);
            }
            Message::SaveAsDialogFinished { path, after } => {
                if let Some(path) = path {
                    match self.editor.save_as(&path) {
                        Ok(()) => {
                            self.status_msg = format!("Saved {}", path.display());
                            if let Some(action) = after {
                                return self.execute_pending_action(action);
                            }
                        }
                        Err(e) => {
                            self.status_msg = format!("Save failed: {e}");
                        }
                    }
                }
            }
            Message::ExitApp => {
                if self.editor.is_dirty() {
                    self.pending_action = Some(PendingAction::Exit);
                } else {
                    return fast_exit();
                }
            }
            Message::Copy => {
                if let Some(sel) = self.editor.selected_text()
                    && let Some(cb) = self.clipboard.get_mut()
                {
                    let _ = cb.set_text(sel);
                }
            }
            Message::Cut => {
                if let Some(sel) = self.editor.selected_text() {
                    if let Some(cb) = self.clipboard.get_mut() {
                        let _ = cb.set_text(sel);
                    }
                    self.editor.apply(Command::DeleteBackward);
                }
            }
            Message::Paste => {
                if let Some(cb) = self.clipboard.get_mut()
                    && let Ok(text) = cb.get_text()
                    && !text.is_empty()
                {
                    self.editor.apply(Command::InsertText(text));
                    self.ensure_cursor_visible();
                }
            }
            Message::DeleteSelection => {
                self.editor.apply(Command::DeleteForward);
            }
            Message::SelectAll => {
                self.editor.apply(Command::SelectAll);
            }
            Message::Undo => {
                self.editor.apply(Command::Undo);
                self.ensure_cursor_visible();
            }
            Message::Redo => {
                self.editor.apply(Command::Redo);
                self.ensure_cursor_visible();
            }
            Message::ToggleWordWrap => {
                self.word_wrap = !self.word_wrap;
                self.scroll_x = 0;
                self.scroll_y = 0;
                self.ensure_cursor_visible();
            }
            Message::ZoomIn => {
                self.font_size = (self.font_size + 2.0).min(MAX_FONT_SIZE);
                self.char_width = measure_editor_char_width(self.font_size);
            }
            Message::ZoomOut => {
                self.font_size = (self.font_size - 2.0).max(MIN_FONT_SIZE);
                self.char_width = measure_editor_char_width(self.font_size);
            }
            Message::ZoomReset => {
                self.font_size = BASE_FONT_SIZE;
                self.char_width = measure_editor_char_width(self.font_size);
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
                self.find_focused = false;
                self.case_sensitive = !self.case_sensitive;
            }
            Message::FindNext => {
                self.find_focused = false;
                if self.editor.find_next(&self.find_query, self.case_sensitive) {
                    self.ensure_cursor_visible();
                } else if !self.find_query.is_empty() {
                    self.status_msg = "No matches found".to_owned();
                }
            }
            Message::FindPrev => {
                self.find_focused = false;
                if self.editor.find_prev(&self.find_query, self.case_sensitive) {
                    self.ensure_cursor_visible();
                } else if !self.find_query.is_empty() {
                    self.status_msg = "No matches found".to_owned();
                }
            }
            Message::ReplaceCurrent => {
                self.find_focused = false;
                if self.editor.replace_current_and_find_next(
                    &self.find_query,
                    &self.replace_query,
                    self.case_sensitive,
                ) {
                    self.ensure_cursor_visible();
                }
            }
            Message::ReplaceAll => {
                self.find_focused = false;
                let count = self.editor.replace_all(
                    &self.find_query,
                    &self.replace_query,
                    self.case_sensitive,
                );
                self.status_msg = format!("Replaced {count} occurrence(s)");
                self.ensure_cursor_visible();
            }
            Message::ClickAt { line, col } => {
                self.find_focused = false;
                self.editor.apply(Command::Move {
                    motion: Motion::LineCol { line, col },
                    extend_selection: false,
                });
            }
            Message::DragTo { line, col } => {
                self.find_focused = false;
                self.editor.apply(Command::Move {
                    motion: Motion::LineCol { line, col },
                    extend_selection: true,
                });
            }
            Message::DoubleClickAt { line, col } => {
                self.find_focused = false;
                self.editor.apply(Command::SelectWordAt { line, col });
            }
            Message::TripleClickAt { line } => {
                self.find_focused = false;
                self.editor.apply(Command::SelectLineAt { line });
            }
            Message::ScrollYDelta(delta) => {
                let bounds = self.canvas_bounds();
                let canvas = self.editor_canvas();
                let total_rows = if self.word_wrap {
                    canvas.build_visual_rows(bounds).len()
                } else {
                    self.editor.len_lines()
                };
                let max_y = total_rows.saturating_sub(canvas.visible_rows(bounds));
                if delta < 0 {
                    self.scroll_y = self.scroll_y.saturating_sub(delta.unsigned_abs());
                } else {
                    self.scroll_y = self.scroll_y.saturating_add(delta as usize).min(max_y);
                }
            }
            Message::ScrollXDelta(delta) => {
                if !self.word_wrap {
                    let max_x = self.max_scroll_x();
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
                    self.scroll_x = x.min(self.max_scroll_x());
                }
            }
        }
        self.refresh_find_count_cache();
        Task::none()
    }

    fn max_scroll_x(&self) -> usize {
        let bounds = self.canvas_bounds();
        let canvas = self.editor_canvas();
        let vis_rows = canvas.visible_rows(bounds);
        let vis_cols = canvas.cols_per_row(bounds);
        let start = self.scroll_y.min(self.editor.len_lines());
        let end = (start + vis_rows + 1).min(self.editor.len_lines());
        let vis_max = (start..end)
            .map(|i| {
                let s = self.editor.line_display(i).unwrap_or_default();
                let chars: Vec<char> = s.chars().collect();
                char_col_to_visual_col(&chars, chars.len())
            })
            .max()
            .unwrap_or(0);
        vis_max.saturating_sub(vis_cols)
    }

    fn save_to_current_path(&mut self) -> bool {
        match self.editor.save() {
            Ok(()) => {
                self.status_msg = "Saved".to_owned();
                true
            }
            Err(e) => {
                self.status_msg = format!("Save failed: {e}");
                false
            }
        }
    }

    fn execute_pending_action(&mut self, action: PendingAction) -> Task<Message> {
        match action {
            PendingAction::Exit => fast_exit(),
            PendingAction::NewFile => {
                self.editor = Editor::new();
                self.scroll_y = 0;
                self.scroll_x = 0;
                self.find_focused = false;
                self.status_msg = "New document".to_owned();
                Task::none()
            }
            PendingAction::OpenDialog => Task::perform(
                async {
                    rfd::AsyncFileDialog::new()
                        .pick_file()
                        .await
                        .map(|h| h.path().to_path_buf())
                },
                Message::OpenDialogFinished,
            ),
            PendingAction::OpenPath(path) => {
                self.open_path(path);
                Task::none()
            }
        }
    }

    fn open_path(&mut self, path: PathBuf) {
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

    fn handle_key(
        &mut self,
        key: Key,
        modified_key: Key,
        physical_key: Physical,
        modifiers: Modifiers,
        text: Option<String>,
        captured: bool,
    ) -> Option<Task<Message>> {
        // When the Unsaved Changes dialog is open, block all document input and handle Esc/Enter
        if self.pending_action.is_some() {
            match key {
                Key::Named(Named::Escape) => return Some(self.update(Message::ConfirmCancel)),
                Key::Named(Named::Enter) => return Some(self.update(Message::ConfirmSave)),
                _ => return None,
            }
        }

        // When Go To Line modal is open, only Esc cancels (Enter handled by text_input on_submit)
        if self.goto_open {
            if let Key::Named(Named::Escape) = key {
                return Some(self.update(Message::CloseGoto));
            }
            return None;
        }

        let cmd_mod = modifiers.command();
        let shift = modifiers.shift();
        let alt = modifiers.alt();

        // Match a shortcut character strictly by the active keyboard layout's logical key
        let logical_char = |k: &Key| -> Option<char> {
            let Key::Character(s) = k else {
                return None;
            };
            let mut chars = s.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            if ('\x01'..='\x1a').contains(&ch) {
                Some(((ch as u8) - 1 + b'a') as char)
            } else {
                Some(ch.to_ascii_lowercase())
            }
        };

        let is_char = |target: char| -> bool {
            let t = target.to_ascii_lowercase();
            logical_char(&key) == Some(t) || logical_char(&modified_key) == Some(t)
        };

        // Alt shortcuts (Windows menu mnemonics + Word Wrap)
        if alt && !cmd_mod {
            if is_char('z') {
                return Some(self.update(Message::ToggleWordWrap));
            }
            if is_char('f') {
                return Some(self.update(Message::ToggleMenu(MenuKind::File)));
            }
            if is_char('e') {
                return Some(self.update(Message::ToggleMenu(MenuKind::Edit)));
            }
            if is_char('v') {
                return Some(self.update(Message::ToggleMenu(MenuKind::View)));
            }
        }

        // Global Ctrl/Cmd shortcuts (work even when Find/Replace text inputs are focused)
        if cmd_mod && !alt {
            if is_char('f') {
                return Some(self.update(Message::OpenFind {
                    show_replace: false,
                }));
            }
            if is_char('h') {
                return Some(self.update(Message::OpenFind { show_replace: true }));
            }
            if is_char('g') {
                return Some(self.update(Message::OpenGoto));
            }
            if is_char('n') {
                return Some(self.update(Message::NewFile));
            }
            if is_char('o') {
                return Some(self.update(Message::OpenFile));
            }
            if is_char('q') {
                return Some(self.update(Message::ExitApp));
            }
            if is_char('s') {
                let msg = if shift {
                    Message::SaveFileAs
                } else {
                    Message::SaveFile
                };
                return Some(self.update(msg));
            }
            if is_char('+')
                || is_char('=')
                || matches!(physical_key, Physical::Code(Code::NumpadAdd))
            {
                return Some(self.update(Message::ZoomIn));
            }
            if is_char('-') || matches!(physical_key, Physical::Code(Code::NumpadSubtract)) {
                return Some(self.update(Message::ZoomOut));
            }
            if is_char('0') || matches!(physical_key, Physical::Code(Code::Numpad0)) {
                return Some(self.update(Message::ZoomReset));
            }
        }

        // Global Escape & F3
        if let Key::Named(Named::Escape) = key {
            if self.context_menu.is_some() {
                self.context_menu = None;
                return None;
            }
            if self.open_menu.is_some() {
                self.open_menu = None;
                return None;
            }
            if self.find_open {
                return Some(self.update(Message::CloseFind));
            }
            if !captured {
                self.editor.apply(Command::ClearSelection);
            }
            return None;
        }
        if let Key::Named(Named::F3) = key {
            let msg = if shift {
                Message::FindPrev
            } else {
                Message::FindNext
            };
            return Some(self.update(msg));
        }

        // If a widget (e.g. Find/Replace text_input) captured this key, don't edit the document
        if captured || self.find_focused {
            return None;
        }

        // Document-level Ctrl/Cmd shortcuts
        if cmd_mod && !alt {
            if is_char('a') {
                self.editor.apply(Command::SelectAll);
                return None;
            }
            if is_char('c') {
                return Some(self.update(Message::Copy));
            }
            if is_char('x') {
                return Some(self.update(Message::Cut));
            }
            if is_char('v') {
                return Some(self.update(Message::Paste));
            }
            if is_char('z') {
                if shift {
                    self.editor.apply(Command::Redo);
                } else {
                    self.editor.apply(Command::Undo);
                }
                return None;
            }
            if is_char('y') {
                self.editor.apply(Command::Redo);
                return None;
            }
        }

        match key {
            Key::Named(named) => match named {
                Named::Enter => self.editor.apply(Command::InsertNewline),
                Named::Backspace => {
                    if cmd_mod {
                        self.editor.apply(Command::DeleteWordBackward);
                    } else {
                        self.editor.apply(Command::DeleteBackward);
                    }
                }
                Named::Delete => {
                    if cmd_mod {
                        self.editor.apply(Command::DeleteWordForward);
                    } else {
                        self.editor.apply(Command::DeleteForward);
                    }
                }
                Named::Tab => self.editor.apply(Command::InsertChar('\t')),
                Named::Space => self.editor.apply(Command::InsertChar(' ')),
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
            Key::Character(_) => {
                // Allow normal typing (!cmd_mod && !alt) AND AltGr (cmd_mod && alt on Windows/EU layouts)
                if (!cmd_mod && !alt) || (cmd_mod && alt) {
                    let insert = text.or_else(|| match modified_key {
                        Key::Character(s) => Some(s.to_string()),
                        _ => None,
                    });
                    if let Some(s) = insert
                        && !s.is_empty()
                        && !s.chars().all(|c| c.is_control())
                    {
                        self.open_menu = None;
                        self.context_menu = None;
                        self.editor.apply(Command::InsertText(s));
                    }
                }
            }
            Key::Unidentified => {}
        }
        None
    }

    fn subscription(&self) -> Subscription<Message> {
        let events = event::listen_with(|evt, status, _id| match evt {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                physical_key,
                modifiers,
                text,
                ..
            }) => Some(Message::KeyEvent {
                key,
                modified_key,
                physical_key,
                modifiers,
                text: text.map(|s| s.to_string()),
                captured: status == event::Status::Captured,
            }),
            Event::Keyboard(keyboard::Event::ModifiersChanged(mods)) => {
                Some(Message::ModifiersChanged(mods))
            }
            Event::Window(window::Event::FileDropped(path)) => Some(Message::FileDropped(path)),
            Event::Window(window::Event::Opened { size, .. })
            | Event::Window(window::Event::Resized(size)) => Some(Message::WindowResized(size)),
            _ => None,
        });
        let close = window::close_requests().map(|_| Message::ExitApp);
        Subscription::batch([events, close])
    }

    fn menu_bar_button(&self, label: &'static str, kind: MenuKind) -> Element<'_, Message> {
        let active = self.open_menu == Some(kind);
        let btn = button(text(label).size(12))
            .padding([3, 10])
            .style(move |_theme, status| {
                let bg = if active {
                    BG_HOVER
                } else {
                    match status {
                        button::Status::Hovered | button::Status::Pressed => BG_HOVER,
                        _ => Color::TRANSPARENT,
                    }
                };
                button::Style {
                    background: Some(Background::Color(bg)),
                    text_color: FG_TEXT,
                    border: Border::default(),
                    ..button::Style::default()
                }
            })
            .on_press(Message::ToggleMenu(kind));

        mouse_area(btn).on_enter(Message::HoverMenu(kind)).into()
    }

    fn menu_dropdown(&self, kind: MenuKind) -> Element<'_, Message> {
        let (left_offset, items): (f32, Vec<Element<'_, Message>>) = match kind {
            MenuKind::File => (
                4.0,
                vec![
                    menu_item("New", "Ctrl+N", Message::NewFile),
                    menu_item("Open...", "Ctrl+O", Message::OpenFile),
                    menu_item("Save", "Ctrl+S", Message::SaveFile),
                    menu_item("Save As...", "Ctrl+Shift+S", Message::SaveFileAs),
                    menu_divider(),
                    menu_item("Exit", "Ctrl+Q", Message::ExitApp),
                ],
            ),
            MenuKind::Edit => (
                44.0,
                vec![
                    menu_item("Undo", "Ctrl+Z", Message::Undo),
                    menu_item("Redo", "Ctrl+Y", Message::Redo),
                    menu_divider(),
                    menu_item("Cut", "Ctrl+X", Message::Cut),
                    menu_item("Copy", "Ctrl+C", Message::Copy),
                    menu_item("Paste", "Ctrl+V", Message::Paste),
                    menu_item("Select All", "Ctrl+A", Message::SelectAll),
                    menu_divider(),
                    menu_item(
                        "Find...",
                        "Ctrl+F",
                        Message::OpenFind {
                            show_replace: false,
                        },
                    ),
                    menu_item(
                        "Replace...",
                        "Ctrl+H",
                        Message::OpenFind { show_replace: true },
                    ),
                    menu_item("Go To...", "Ctrl+G", Message::OpenGoto),
                ],
            ),
            MenuKind::View => (
                86.0,
                vec![
                    menu_item(
                        if self.word_wrap {
                            "✓ Word Wrap"
                        } else {
                            "   Word Wrap"
                        },
                        "Alt+Z",
                        Message::ToggleWordWrap,
                    ),
                    menu_divider(),
                    menu_item("Zoom In", "Ctrl++", Message::ZoomIn),
                    menu_item("Zoom Out", "Ctrl+-", Message::ZoomOut),
                    menu_item("Reset Zoom", "Ctrl+0", Message::ZoomReset),
                ],
            ),
        };

        let panel = container(column(items).spacing(1))
            .width(Length::Fixed(215.0))
            .padding(Padding::from([4, 4]))
            .style(|_theme| container::Style {
                background: Some(Background::Color(BG_MENU)),
                border: Border {
                    color: BORDER_MENU,
                    width: 1.0,
                    radius: 3.0.into(),
                },
                ..container::Style::default()
            });

        let backdrop = mouse_area(
            container(horizontal_space())
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .on_press(Message::CloseMenu);

        let positioned_panel = container(opaque(panel))
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                left: left_offset,
            })
            .width(Length::Fill)
            .height(Length::Fill);

        stack![backdrop, positioned_panel].into()
    }

    fn context_menu_overlay(&self, pos: Point) -> Element<'_, Message> {
        let items = vec![
            menu_item("Undo", "Ctrl+Z", Message::Undo),
            menu_item("Redo", "Ctrl+Y", Message::Redo),
            menu_divider(),
            menu_item("Cut", "Ctrl+X", Message::Cut),
            menu_item("Copy", "Ctrl+C", Message::Copy),
            menu_item("Paste", "Ctrl+V", Message::Paste),
            menu_item("Delete", "Del", Message::DeleteSelection),
            menu_divider(),
            menu_item("Select All", "Ctrl+A", Message::SelectAll),
        ];

        let panel = container(column(items).spacing(1))
            .width(Length::Fixed(195.0))
            .padding(Padding::from([4, 4]))
            .style(|_theme| container::Style {
                background: Some(Background::Color(BG_MENU)),
                border: Border {
                    color: BORDER_MENU,
                    width: 1.0,
                    radius: 3.0.into(),
                },
                ..container::Style::default()
            });

        let backdrop = mouse_area(
            container(horizontal_space())
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .on_press(Message::CloseContextMenu);

        let clamped_x = pos.x.clamp(0.0, (self.window_size.width - 190.0).max(0.0));
        let clamped_y = pos.y.clamp(0.0, (self.window_size.height - 220.0).max(0.0));
        let positioned = container(opaque(panel))
            .padding(Padding {
                top: clamped_y,
                right: 0.0,
                bottom: 0.0,
                left: clamped_x,
            })
            .width(Length::Fill)
            .height(Length::Fill);

        stack![backdrop, positioned].into()
    }

    fn view(&self) -> Element<'_, Message> {
        let menu_bar = container(
            row![
                self.menu_bar_button("File", MenuKind::File),
                self.menu_bar_button("Edit", MenuKind::Edit),
                self.menu_bar_button("View", MenuKind::View),
                horizontal_space(),
                text(&self.status_msg).size(11).color(FG_MUTED),
            ]
            .spacing(2)
            .padding([2, 6]),
        )
        .width(Length::Fill)
        .style(|_theme| container::Style {
            background: Some(Background::Color(BG_CHROME)),
            border: Border {
                color: BORDER_SUBTLE,
                width: 0.0,
                radius: 0.0.into(),
            },
            ..container::Style::default()
        });

        let mut body_col = column![].width(Length::Fill).height(Length::Fill);

        if self.find_open {
            let match_count = if self.find_query.is_empty() {
                String::new()
            } else if self.editor.len_chars() > 1_000_000 {
                "Enter to find".to_owned()
            } else if let Some((_, _, _, n, truncated)) = self.find_count_cache {
                if truncated {
                    format!("{n}+ matches")
                } else {
                    format!("{n} match(es)")
                }
            } else {
                String::new()
            };

            let find_row = row![
                text_input("Find", &self.find_query)
                    .id(self.find_input_id.clone())
                    .on_input(Message::FindQueryChanged)
                    .on_submit(Message::FindNext)
                    .padding([3, 6])
                    .width(Length::Fixed(220.0))
                    .size(12),
                flat_button("Prev", false, Message::FindPrev),
                flat_button("Next", false, Message::FindNext),
                flat_button("Aa", self.case_sensitive, Message::ToggleCaseSensitive),
                text(match_count).size(11).color(FG_MUTED),
                horizontal_space(),
                flat_button("×", false, Message::CloseFind),
            ]
            .spacing(4)
            .padding([4, 8]);

            let mut find_box = column![find_row].spacing(3);

            if self.replace_open {
                let replace_row = row![
                    text_input("Replace", &self.replace_query)
                        .on_input(Message::ReplaceQueryChanged)
                        .on_submit(Message::ReplaceCurrent)
                        .padding([3, 6])
                        .width(Length::Fixed(220.0))
                        .size(12),
                    flat_button("Replace", false, Message::ReplaceCurrent),
                    flat_button("All", false, Message::ReplaceAll),
                ]
                .spacing(4)
                .padding([0, 8]);
                find_box = find_box.push(replace_row);
            }

            let find_panel = container(find_box)
                .padding(Padding {
                    top: 2.0,
                    right: 0.0,
                    bottom: 4.0,
                    left: 0.0,
                })
                .width(Length::Fill)
                .style(|_theme| container::Style {
                    background: Some(Background::Color(BG_MENU)),
                    border: Border {
                        color: BORDER_SUBTLE,
                        width: 1.0,
                        radius: 0.0.into(),
                    },
                    ..container::Style::default()
                });

            body_col = body_col.push(find_panel);
        }

        let canvas_view = Canvas::new(EditorCanvas {
            editor: &self.editor,
            scroll_y: self.scroll_y,
            scroll_x: self.scroll_x,
            word_wrap: self.word_wrap,
            shift_held: self.modifiers.shift(),
            font_size: self.font_size,
            line_height: self.line_height(),
            char_width: self.char_width(),
            highlight_query: if self.find_open && !self.find_query.is_empty() {
                Some((&self.find_query, self.case_sensitive))
            } else {
                None
            },
        })
        .width(Length::Fill)
        .height(Length::Fill);

        body_col = body_col.push(canvas_view);

        let editor_area: Element<'_, Message> = if let Some(kind) = self.open_menu {
            stack![body_col, self.menu_dropdown(kind)].into()
        } else if let Some(pos) = self.context_menu {
            stack![body_col, self.context_menu_overlay(pos)].into()
        } else {
            body_col.into()
        };

        let (line, col) = self.editor.cursor_line_col();
        let file_label = self
            .editor
            .path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Untitled".to_owned());
        let dirty = if self.editor.is_dirty() { " •" } else { "" };
        let zoom_pct = ((self.font_size / BASE_FONT_SIZE) * 100.0).round() as u32;

        let status_bar = container(
            row![
                text(format!("{file_label}{dirty}"))
                    .size(11)
                    .color(FG_MUTED),
                horizontal_space(),
                text(format!(
                    "Ln {}, Col {}   |   {zoom_pct}%   |   {}   |   {}   |   {}",
                    line + 1,
                    col + 1,
                    if self.word_wrap { "Wrap" } else { "No Wrap" },
                    self.editor.line_ending().label(),
                    self.editor.encoding().label(),
                ))
                .size(11)
                .color(FG_MUTED),
            ]
            .padding([3, 10]),
        )
        .width(Length::Fill)
        .style(|_theme| container::Style {
            background: Some(Background::Color(BG_CHROME)),
            ..container::Style::default()
        });

        let base = column![
            menu_bar,
            horizontal_rule(1),
            editor_area,
            horizontal_rule(1),
            status_bar
        ]
        .width(Length::Fill)
        .height(Length::Fill);

        if self.pending_action.is_some() {
            stack![base, self.unsaved_changes_modal()].into()
        } else if self.goto_open {
            stack![base, self.goto_line_modal()].into()
        } else {
            base.into()
        }
    }

    fn unsaved_changes_modal(&self) -> Element<'_, Message> {
        let name = self
            .editor
            .path()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".to_owned());

        let dialog = container(
            column![
                text("Unsaved Changes").size(15).color(FG_TEXT),
                text(format!("Do you want to save changes to {name}?"))
                    .size(13)
                    .color(FG_MUTED),
                row![
                    horizontal_space(),
                    flat_button("Save", true, Message::ConfirmSave),
                    flat_button("Don't Save", false, Message::ConfirmDiscard),
                    flat_button("Cancel", false, Message::ConfirmCancel),
                ]
                .spacing(6),
            ]
            .spacing(14)
            .padding(18),
        )
        .width(Length::Fixed(380.0))
        .style(|_theme| container::Style {
            background: Some(Background::Color(BG_MENU)),
            border: Border {
                color: BORDER_MENU,
                width: 1.0,
                radius: 4.0.into(),
            },
            ..container::Style::default()
        });

        let backdrop = mouse_area(
            container(horizontal_space())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(|_theme| container::Style {
                    background: Some(Background::Color(Color {
                        a: 0.55,
                        ..Color::BLACK
                    })),
                    ..container::Style::default()
                }),
        )
        .on_press(Message::ConfirmCancel);

        opaque(stack![backdrop, center(opaque(dialog))])
    }

    fn goto_line_modal(&self) -> Element<'_, Message> {
        let max_lines = self.editor.len_lines().max(1);
        let dialog = container(
            column![
                text("Go To Line").size(15).color(FG_TEXT),
                text(format!("Line number (1–{max_lines}):"))
                    .size(12)
                    .color(FG_MUTED),
                text_input("Line number", &self.goto_input)
                    .id(self.goto_input_id.clone())
                    .on_input(Message::GotoInputChanged)
                    .on_submit(Message::SubmitGoto)
                    .padding([5, 8])
                    .size(13),
                row![
                    horizontal_space(),
                    flat_button("Go To", true, Message::SubmitGoto),
                    flat_button("Cancel", false, Message::CloseGoto),
                ]
                .spacing(6),
            ]
            .spacing(10)
            .padding(18),
        )
        .width(Length::Fixed(300.0))
        .style(|_theme| container::Style {
            background: Some(Background::Color(BG_MENU)),
            border: Border {
                color: BORDER_MENU,
                width: 1.0,
                radius: 4.0.into(),
            },
            ..container::Style::default()
        });

        let backdrop = mouse_area(
            container(horizontal_space())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(|_theme| container::Style {
                    background: Some(Background::Color(Color {
                        a: 0.55,
                        ..Color::BLACK
                    })),
                    ..container::Style::default()
                }),
        )
        .on_press(Message::CloseGoto);

        opaque(stack![backdrop, center(opaque(dialog))])
    }
}

fn spawn_save_as_dialog(after: Option<PendingAction>) -> Task<Message> {
    Task::perform(
        async {
            rfd::AsyncFileDialog::new()
                .save_file()
                .await
                .map(|h| h.path().to_path_buf())
        },
        move |path| Message::SaveAsDialogFinished {
            path,
            after: after.clone(),
        },
    )
}

fn fast_exit() -> Task<Message> {
    #[cfg(not(test))]
    {
        klar_edit_core::diag::info("clean exit");
        std::process::exit(0);
    }
    #[cfg(test)]
    iced::exit()
}

fn measure_editor_char_width(font_size: f32) -> f32 {
    use iced::advanced::text::{self, Paragraph as _};
    type P = <Renderer as iced::advanced::text::Renderer>::Paragraph;
    let sample = "MMMMMMMMMMMMMMMMMMMM";
    let p = P::with_text(text::Text {
        content: sample,
        bounds: Size::INFINITY,
        size: font_size.into(),
        line_height: text::LineHeight::Relative(1.2),
        font: EDITOR_FONT,
        horizontal_alignment: iced::alignment::Horizontal::Left,
        vertical_alignment: iced::alignment::Vertical::Top,
        shaping: text::Shaping::Basic,
        wrapping: text::Wrapping::None,
    });
    let w = p.min_width() / 20.0;
    if w > 1.0 { w } else { font_size * 0.60 }
}

fn expand_tabs(chars: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(chars.len());
    for &ch in chars {
        if ch == '\t' {
            let spaces = TAB_WIDTH - (out.len() % TAB_WIDTH);
            out.extend(std::iter::repeat_n(' ', spaces));
        } else {
            out.push(ch);
        }
    }
    out
}

fn char_col_to_visual_col(chars: &[char], char_col: usize) -> usize {
    let mut vcol = 0;
    for &ch in chars.iter().take(char_col) {
        if ch == '\t' {
            vcol += TAB_WIDTH - (vcol % TAB_WIDTH);
        } else {
            vcol += 1;
        }
    }
    vcol
}

fn visual_col_to_char_col(chars: &[char], target_vcol: usize) -> usize {
    let mut vcol = 0;
    for (i, &ch) in chars.iter().enumerate() {
        let width = if ch == '\t' {
            TAB_WIDTH - (vcol % TAB_WIDTH)
        } else {
            1
        };
        if target_vcol < vcol + width.div_ceil(2) {
            return i;
        }
        vcol += width;
    }
    chars.len()
}

fn menu_item<'a>(label: &'a str, shortcut: &'a str, msg: Message) -> Element<'a, Message> {
    button(
        row![
            text(label).size(12).color(FG_TEXT),
            horizontal_space(),
            text(shortcut).size(11).color(FG_MUTED),
        ]
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([4, 10])
    .style(|_theme, status| {
        let bg = match status {
            button::Status::Hovered | button::Status::Pressed => BG_HOVER,
            _ => Color::TRANSPARENT,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: FG_TEXT,
            border: Border {
                radius: 2.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        }
    })
    .on_press(msg)
    .into()
}

fn menu_divider<'a>() -> Element<'a, Message> {
    container(horizontal_rule(1)).padding([3, 6]).into()
}

fn flat_button<'a>(label: &'a str, toggled: bool, msg: Message) -> Element<'a, Message> {
    button(text(label).size(12))
        .padding([3, 8])
        .style(move |_theme, status| {
            let bg = if toggled {
                BG_ACTIVE
            } else {
                match status {
                    button::Status::Hovered | button::Status::Pressed => BG_HOVER,
                    _ => BG_CHROME,
                }
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: FG_TEXT,
                border: Border {
                    color: BORDER_SUBTLE,
                    width: 1.0,
                    radius: 2.0.into(),
                },
                ..button::Style::default()
            }
        })
        .on_press(msg)
        .into()
}

#[derive(Debug, Clone, Copy)]
struct VisualRow {
    line_idx: usize,
    start_vcol: usize,
    end_vcol: usize,
    is_first_segment: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragMode {
    VerticalScroll,
    HorizontalScroll,
    TextSelection,
}

#[derive(Default)]
struct CanvasState {
    dragging: Option<DragMode>,
    last_click: Option<(Instant, Point, u8)>,
}

struct EditorCanvas<'a> {
    editor: &'a Editor,
    scroll_y: usize,
    scroll_x: usize,
    word_wrap: bool,
    shift_held: bool,
    font_size: f32,
    line_height: f32,
    char_width: f32,
    highlight_query: Option<(&'a str, bool)>,
}

impl<'a> EditorCanvas<'a> {
    fn gutter_width(&self) -> f32 {
        let digits = self.editor.len_lines().max(1).to_string().len().max(3);
        digits as f32 * self.char_width + GUTTER_PADDING * 2.0
    }

    fn text_area_width(&self, bounds: Rectangle) -> f32 {
        (bounds.width - self.gutter_width() - SCROLLBAR_SIZE - 12.0).max(self.char_width * 8.0)
    }

    fn text_area_height(&self, bounds: Rectangle) -> f32 {
        let h_bar = if self.word_wrap { 0.0 } else { SCROLLBAR_SIZE };
        (bounds.height - h_bar).max(self.line_height)
    }

    fn cols_per_row(&self, bounds: Rectangle) -> usize {
        (self.text_area_width(bounds) / self.char_width)
            .floor()
            .max(8.0) as usize
    }

    fn visible_rows(&self, bounds: Rectangle) -> usize {
        ((self.text_area_height(bounds) - TEXT_PADDING_TOP) / self.line_height)
            .floor()
            .max(1.0) as usize
    }

    fn total_visual_rows(&self, bounds: Rectangle) -> usize {
        if self.word_wrap {
            self.build_visual_rows(bounds).len()
        } else {
            self.editor.len_lines()
        }
    }

    fn visible_max_visual_cols(&self, bounds: Rectangle) -> usize {
        let vis_rows = self.visible_rows(bounds);
        let total = self.editor.len_lines();
        let start = self.scroll_y.min(total.saturating_sub(vis_rows));
        let end = (start + vis_rows + 1).min(total);
        (start..end)
            .map(|i| {
                let s = self.editor.line_display(i).unwrap_or_default();
                let chars: Vec<char> = s.chars().collect();
                char_col_to_visual_col(&chars, chars.len())
            })
            .max()
            .unwrap_or(0)
    }

    fn build_visual_rows(&self, bounds: Rectangle) -> Vec<VisualRow> {
        let mut rows = Vec::with_capacity(self.editor.len_lines());
        let max_cols = self.cols_per_row(bounds);

        for line_idx in 0..self.editor.len_lines() {
            let content = self.editor.line_display(line_idx).unwrap_or_default();
            let raw_chars: Vec<char> = content.chars().collect();
            let expanded = expand_tabs(&raw_chars);
            if !self.word_wrap || expanded.len() <= max_cols {
                rows.push(VisualRow {
                    line_idx,
                    start_vcol: 0,
                    end_vcol: expanded.len(),
                    is_first_segment: true,
                });
            } else {
                let mut start = 0;
                let mut first = true;
                while start < expanded.len() {
                    let limit = (start + max_cols).min(expanded.len());
                    let mut end = limit;
                    if limit < expanded.len()
                        && let Some(rel) = expanded[start..limit]
                            .iter()
                            .rposition(|c| c.is_whitespace())
                        && rel > 0
                    {
                        end = start + rel + 1;
                    }
                    rows.push(VisualRow {
                        line_idx,
                        start_vcol: start,
                        end_vcol: end,
                        is_first_segment: first,
                    });
                    start = end;
                    first = false;
                }
            }
        }
        rows
    }

    fn pos_to_line_col(&self, pos: Point, bounds: Rectangle) -> Option<(usize, usize)> {
        let vis_rows = self.visible_rows(bounds);
        let rel_row = ((pos.y - TEXT_PADDING_TOP).max(0.0) / self.line_height) as usize;
        let text_x = (pos.x - self.gutter_width() - 8.0).max(0.0);
        let col_in_view = (text_x / self.char_width).round() as usize;

        if !self.word_wrap {
            let total = self.editor.len_lines();
            if total == 0 {
                return None;
            }
            let max_scroll = total.saturating_sub(vis_rows);
            let eff_scroll_y = self.scroll_y.min(max_scroll);
            let line_idx = (eff_scroll_y + rel_row).min(total - 1);
            let target_vcol = self.scroll_x + col_in_view;
            let content = self.editor.line_display(line_idx).unwrap_or_default();
            let raw_chars: Vec<char> = content.chars().collect();
            let char_col = visual_col_to_char_col(&raw_chars, target_vcol);
            return Some((line_idx, char_col));
        }

        let rows = self.build_visual_rows(bounds);
        let max_scroll = rows.len().saturating_sub(vis_rows);
        let eff_scroll_y = self.scroll_y.min(max_scroll);
        let vrow_idx = (eff_scroll_y + rel_row).min(rows.len().saturating_sub(1));
        let vrow = rows.get(vrow_idx)?;

        let target_vcol = (vrow.start_vcol + col_in_view).min(vrow.end_vcol);
        let content = self.editor.line_display(vrow.line_idx).unwrap_or_default();
        let raw_chars: Vec<char> = content.chars().collect();
        let char_col = visual_col_to_char_col(&raw_chars, target_vcol);
        Some((vrow.line_idx, char_col))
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
        let max_cols = self.visible_max_visual_cols(bounds);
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
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => {
                if let Some(pos) = cursor.position_in(bounds) {
                    return (
                        canvas::event::Status::Captured,
                        Some(Message::OpenContextMenu(pos)),
                    );
                }
            }
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_in(bounds) {
                    let vbar = self.vbar_rect(bounds);
                    if pos.x >= vbar.x && pos.y <= vbar.height {
                        state.dragging = Some(DragMode::VerticalScroll);
                        let total_rows = self.total_visual_rows(bounds);
                        let y = self.scroll_y_from_pointer(pos.y, bounds, total_rows);
                        return (
                            canvas::event::Status::Captured,
                            Some(Message::SetScrollY(y)),
                        );
                    }

                    if !self.word_wrap {
                        let hbar = self.hbar_rect(bounds);
                        if pos.y >= hbar.y && pos.x >= hbar.x && pos.x <= hbar.x + hbar.width {
                            state.dragging = Some(DragMode::HorizontalScroll);
                            let x = self.scroll_x_from_pointer(pos.x, bounds);
                            return (
                                canvas::event::Status::Captured,
                                Some(Message::SetScrollX(x)),
                            );
                        }
                    }

                    if let Some((line, col)) = self.pos_to_line_col(pos, bounds) {
                        if self.shift_held {
                            state.dragging = Some(DragMode::TextSelection);
                            return (
                                canvas::event::Status::Captured,
                                Some(Message::DragTo { line, col }),
                            );
                        }

                        let now = Instant::now();
                        let click_count = if let Some((prev_time, prev_pos, prev_count)) =
                            state.last_click
                            && now.duration_since(prev_time)
                                <= Duration::from_millis(MULTI_CLICK_MS)
                            && (pos.x - prev_pos.x).abs() <= 6.0
                            && (pos.y - prev_pos.y).abs() <= 6.0
                        {
                            (prev_count % 3) + 1
                        } else {
                            1
                        };
                        state.last_click = Some((now, pos, click_count));

                        return match click_count {
                            2 => (
                                canvas::event::Status::Captured,
                                Some(Message::DoubleClickAt { line, col }),
                            ),
                            3 => (
                                canvas::event::Status::Captured,
                                Some(Message::TripleClickAt { line }),
                            ),
                            _ => {
                                state.dragging = Some(DragMode::TextSelection);
                                (
                                    canvas::event::Status::Captured,
                                    Some(Message::ClickAt { line, col }),
                                )
                            }
                        };
                    }
                }
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some(mode) = state.dragging
                    && let Some(abs_pos) = cursor.position()
                {
                    let pos = Point::new(
                        (abs_pos.x - bounds.x).clamp(0.0, bounds.width),
                        (abs_pos.y - bounds.y).clamp(0.0, bounds.height),
                    );
                    return match mode {
                        DragMode::VerticalScroll => {
                            let total_rows = self.total_visual_rows(bounds);
                            let y = self.scroll_y_from_pointer(pos.y, bounds, total_rows);
                            (
                                canvas::event::Status::Captured,
                                Some(Message::SetScrollY(y)),
                            )
                        }
                        DragMode::HorizontalScroll => {
                            let x = self.scroll_x_from_pointer(pos.x, bounds);
                            (
                                canvas::event::Status::Captured,
                                Some(Message::SetScrollX(x)),
                            )
                        }
                        DragMode::TextSelection => {
                            if let Some((line, col)) = self.pos_to_line_col(pos, bounds) {
                                (
                                    canvas::event::Status::Captured,
                                    Some(Message::DragTo { line, col }),
                                )
                            } else {
                                (canvas::event::Status::Captured, None)
                            }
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
                        -(x / self.char_width).round() as isize,
                        -(y / self.line_height).round() as isize,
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

        let gutter_fg = Color::from_rgb8(0x6E, 0x73, 0x7D);
        let sel_bg = Color::from_rgb8(0x2E, 0x5B, 0x99);
        let match_bg = Color::from_rgb8(0x6E, 0x52, 0x1E);
        let caret_color = Color::from_rgb8(0xFF, 0xFF, 0xFF);
        let track_color = Color::from_rgb8(0x24, 0x26, 0x2A);
        let thumb_color = Color::from_rgb8(0x52, 0x56, 0x60);

        let gutter_w = self.gutter_width();
        let text_h = self.text_area_height(bounds);
        let text_x = gutter_w + 8.0;
        let vis_cols = self.cols_per_row(bounds);

        frame.fill_rectangle(Point::ORIGIN, bounds.size(), BG_EDITOR);
        frame.fill_rectangle(Point::ORIGIN, Size::new(gutter_w, text_h), BG_GUTTER);

        let vis_rows = self.visible_rows(bounds);
        let wrapped_rows = if self.word_wrap {
            Some(self.build_visual_rows(bounds))
        } else {
            None
        };
        let total_rows = wrapped_rows
            .as_ref()
            .map_or_else(|| self.editor.len_lines(), Vec::len);
        let max_scroll_y = total_rows.saturating_sub(vis_rows);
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

        let (cur_line, cur_col) = self.editor.cursor_line_col();
        let mut vis_max_cols = 0usize;

        for screen_row in 0..=vis_rows {
            let vrow_idx = eff_scroll_y + screen_row;
            let vrow = if let Some(ref rows) = wrapped_rows {
                let Some(r) = rows.get(vrow_idx) else {
                    break;
                };
                *r
            } else {
                if vrow_idx >= total_rows {
                    break;
                }
                VisualRow {
                    line_idx: vrow_idx,
                    start_vcol: 0,
                    end_vcol: usize::MAX,
                    is_first_segment: true,
                }
            };
            let y = TEXT_PADDING_TOP + screen_row as f32 * self.line_height;
            if y >= text_h {
                break;
            }

            let full_content = self.editor.line_display(vrow.line_idx).unwrap_or_default();
            let raw_chars: Vec<char> = full_content.chars().collect();
            let expanded = expand_tabs(&raw_chars);
            vis_max_cols = vis_max_cols.max(expanded.len());

            // Keep `seg_start` unclamped to `expanded.len()` so off-screen carets/selections
            // on short lines do not project onto viewport column 0.
            let (seg_start, seg_end) = if self.word_wrap {
                (vrow.start_vcol, vrow.end_vcol.min(expanded.len()))
            } else {
                (self.scroll_x, self.scroll_x + vis_cols + 2)
            };

            if let Some((q, cs)) = self.highlight_query {
                for (mc_start, mc_end) in self.editor.find_in_line(vrow.line_idx, q, cs) {
                    let m_from = char_col_to_visual_col(&raw_chars, mc_start);
                    let m_to = char_col_to_visual_col(&raw_chars, mc_end);
                    let vis_from = m_from.max(seg_start);
                    let vis_to = m_to.min(seg_end.min(expanded.len()));
                    if vis_to > vis_from {
                        frame.fill_rectangle(
                            Point::new(text_x + (vis_from - seg_start) as f32 * self.char_width, y),
                            Size::new(
                                (vis_to - vis_from) as f32 * self.char_width,
                                self.line_height,
                            ),
                            match_bg,
                        );
                    }
                }
            }

            if let Some(((sl, sc), (el, ec))) = sel_bounds
                && vrow.line_idx >= sl
                && vrow.line_idx <= el
            {
                let s_from = if vrow.line_idx == sl {
                    char_col_to_visual_col(&raw_chars, sc)
                } else {
                    0
                };
                let s_to = if vrow.line_idx == el {
                    char_col_to_visual_col(&raw_chars, ec)
                } else {
                    expanded.len() + 1
                };
                let vis_from = s_from.max(seg_start);
                let vis_to = s_to.min(seg_end.max(seg_start + vis_cols));
                if vis_to > vis_from {
                    frame.fill_rectangle(
                        Point::new(text_x + (vis_from - seg_start) as f32 * self.char_width, y),
                        Size::new(
                            (vis_to - vis_from) as f32 * self.char_width,
                            self.line_height,
                        ),
                        sel_bg,
                    );
                }
            }

            if vrow.is_first_segment {
                frame.fill_text(Text {
                    content: format!("{}", vrow.line_idx + 1),
                    position: Point::new(GUTTER_PADDING * 0.6, y + 2.0),
                    color: gutter_fg,
                    size: self.font_size.into(),
                    font: EDITOR_FONT,
                    ..Text::default()
                });
            }

            let slice_start = seg_start.min(expanded.len());
            let slice_end = seg_end.min(expanded.len()).max(slice_start);
            let visible_text: String = expanded[slice_start..slice_end].iter().collect();
            frame.fill_text(Text {
                content: visible_text,
                position: Point::new(text_x, y + 2.0),
                color: FG_TEXT,
                size: self.font_size.into(),
                font: EDITOR_FONT,
                ..Text::default()
            });

            if cur_line == vrow.line_idx {
                let cur_vcol = char_col_to_visual_col(&raw_chars, cur_col);
                let caret_in_row = if self.word_wrap {
                    cur_vcol >= vrow.start_vcol
                        && (cur_vcol < vrow.end_vcol
                            || (cur_vcol == vrow.end_vcol && vrow.end_vcol == expanded.len()))
                } else {
                    cur_vcol >= seg_start && cur_vcol <= seg_start + vis_cols
                };
                if caret_in_row {
                    let cx = text_x + (cur_vcol - seg_start) as f32 * self.char_width;
                    let caret = Path::rectangle(
                        Point::new(cx, y + 1.0),
                        Size::new(2.0, self.line_height - 2.0),
                    );
                    frame.fill(&caret, caret_color);
                }
            }
        }

        // Vertical scrollbar
        let vbar = self.vbar_rect(bounds);
        frame.fill_rectangle(Point::new(vbar.x, vbar.y), vbar.size(), track_color);
        if total_rows > vis_rows {
            let thumb_h = ((vis_rows as f32 / total_rows as f32) * vbar.height)
                .clamp(MIN_THUMB_LEN, vbar.height);
            let ratio = eff_scroll_y as f32 / max_scroll_y.max(1) as f32;
            let thumb_y = vbar.y + ratio * (vbar.height - thumb_h);
            frame.fill_rectangle(
                Point::new(vbar.x + 2.0, thumb_y),
                Size::new(SCROLLBAR_SIZE - 4.0, thumb_h),
                thumb_color,
            );
        }

        // Horizontal scrollbar
        if !self.word_wrap {
            let hbar = self.hbar_rect(bounds);
            frame.fill_rectangle(
                Point::new(0.0, hbar.y),
                Size::new(gutter_w, SCROLLBAR_SIZE),
                BG_GUTTER,
            );
            frame.fill_rectangle(Point::new(hbar.x, hbar.y), hbar.size(), track_color);
            frame.fill_rectangle(
                Point::new(vbar.x, hbar.y),
                Size::new(SCROLLBAR_SIZE, SCROLLBAR_SIZE),
                track_color,
            );

            let max_cols = vis_max_cols;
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
    run_with_status(editor, None)
}

pub fn run_with_status(editor: Editor, initial_status: Option<String>) -> iced::Result {
    let mut initial = GuiApp::new(editor);
    if let Some(msg) = initial_status {
        initial.status_msg = msg;
    }
    let icon = window::icon::from_rgba(ICON_RGBA_64.to_vec(), 64, 64).ok();
    iced::application(GuiApp::title, GuiApp::update, GuiApp::view)
        .subscription(GuiApp::subscription)
        .theme(|_| Theme::Dark)
        .window(window::Settings {
            icon,
            exit_on_close_request: false,
            ..window::Settings::default()
        })
        .run_with(move || {
            (
                initial,
                iced::font::load(HACK_REGULAR_BYTES).map(|_| Message::FontLoaded),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_gui(text: &str) -> GuiApp {
        let mut app = GuiApp::new(Editor::from_text(text));
        app.clipboard = LazyClipboard::Disabled;
        app.char_width = 8.0;
        app
    }

    fn key_msg(
        key: Key,
        physical_key: Physical,
        modifiers: Modifiers,
        text: Option<&str>,
        captured: bool,
    ) -> Message {
        Message::KeyEvent {
            modified_key: key.clone(),
            key,
            physical_key,
            modifiers,
            text: text.map(str::to_owned),
            captured,
        }
    }

    #[test]
    fn tab_expansion_aligns_to_tab_stops() {
        let chars: Vec<char> = "\ta\tbc\tdef\t".chars().collect();
        let expanded: String = expand_tabs(&chars).into_iter().collect();
        // \t -> 4, 'a' -> 5, \t -> 8, "bc" -> 10, \t -> 12, "def" -> 15, \t -> 16
        assert_eq!(expanded, "    a   bc  def ");
        assert_eq!(expanded.len(), 16);
    }

    #[test]
    fn visual_and_char_col_round_trip_with_tabs_and_unicode() {
        let chars: Vec<char> = "\tfoo\t😀bar".chars().collect();
        for char_col in 0..=chars.len() {
            let vcol = char_col_to_visual_col(&chars, char_col);
            assert_eq!(visual_col_to_char_col(&chars, vcol), char_col);
        }
    }

    #[test]
    fn gui_unsaved_changes_modal_blocks_exit_and_typing() {
        let mut app = test_gui("hello");
        // Type '!' -> marks document dirty
        let _ = app.update(key_msg(
            Key::Character("!".into()),
            Physical::Code(Code::Digit1),
            Modifiers::SHIFT,
            Some("!"),
            false,
        ));
        assert_eq!(app.editor.text(), "!hello");
        assert!(app.editor.is_dirty());

        // Attempting to exit opens Unsaved Changes modal instead of exiting immediately
        let _ = app.update(Message::ExitApp);
        assert_eq!(app.pending_action, Some(PendingAction::Exit));

        // Typing while modal is open must not edit the document
        let _ = app.update(key_msg(
            Key::Character("x".into()),
            Physical::Code(Code::KeyX),
            Modifiers::empty(),
            Some("x"),
            false,
        ));
        assert_eq!(app.editor.text(), "!hello");

        // Escape cancels modal
        let _ = app.update(key_msg(
            Key::Named(Named::Escape),
            Physical::Code(Code::Escape),
            Modifiers::empty(),
            None,
            false,
        ));
        assert_eq!(app.pending_action, None);
    }

    #[test]
    fn gui_shortcuts_follow_logical_layout_and_handle_goto_and_wrap() {
        let mut app = test_gui("line1\nline2\nline3");

        // Dvorak Ctrl+F: physical key is QWERTY Y, logical key is control code \x06
        let _ = app.update(key_msg(
            Key::Character("\x06".into()),
            Physical::Code(Code::KeyY),
            Modifiers::CTRL,
            None,
            false,
        ));
        assert!(app.find_open);
        assert!(!app.replace_open);

        // Escape closes Find even when text_input captured the key event
        let _ = app.update(key_msg(
            Key::Named(Named::Escape),
            Physical::Code(Code::Escape),
            Modifiers::empty(),
            None,
            true,
        ));
        assert!(!app.find_open);

        // Alt+Z toggles word wrap
        let _ = app.update(key_msg(
            Key::Character("z".into()),
            Physical::Code(Code::Slash),
            Modifiers::ALT,
            None,
            false,
        ));
        assert!(app.word_wrap);

        // Ctrl+G opens Go To Line, entering "3" and submitting jumps to line 3 (0-based 2)
        let _ = app.update(key_msg(
            Key::Character("g".into()),
            Physical::Code(Code::KeyU),
            Modifiers::CTRL,
            None,
            false,
        ));
        assert!(app.goto_open);
        let _ = app.update(Message::GotoInputChanged("3".to_owned()));
        let _ = app.update(Message::SubmitGoto);
        assert!(!app.goto_open);
        assert_eq!(app.editor.cursor_line_col(), (2, 0));
    }

    #[test]
    fn gui_canvas_wrap_and_click_hit_testing_with_tabs() {
        let editor = Editor::from_text("\thello world foo bar");
        let canvas = EditorCanvas {
            editor: &editor,
            scroll_y: 0,
            scroll_x: 0,
            word_wrap: true,
            shift_held: false,
            font_size: 14.0,
            line_height: 20.0,
            char_width: 8.0,
            highlight_query: None,
        };
        // Gutter = 3*8 + 20 = 44px; text area = 160 - 44 - 12 - 12 = 92px -> 11 cols/row
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(160.0, 200.0));
        let rows = canvas.build_visual_rows(bounds);
        assert!(
            rows.len() >= 2,
            "long line should wrap into multiple visual rows"
        );
        assert!(rows[0].is_first_segment);
        assert!(!rows[1].is_first_segment);

        // Clicking at visual column 4 (after the 4-space tab) maps to char_col 1 ('h')
        let text_x = canvas.gutter_width() + 8.0;
        let hit = canvas
            .pos_to_line_col(
                Point::new(text_x + 4.0 * 8.0, TEXT_PADDING_TOP + 2.0),
                bounds,
            )
            .unwrap();
        assert_eq!(hit, (0, 1));
    }

    #[test]
    fn gui_altgr_menu_escape_and_scroll_clamp_regressions() {
        let mut app = test_gui("hello");

        // AltGr (Ctrl+Alt) inserts '@' cleanly
        let _ = app.update(key_msg(
            Key::Character("@".into()),
            Physical::Code(Code::KeyQ),
            Modifiers::CTRL | Modifiers::ALT,
            Some("@"),
            false,
        ));
        assert_eq!(app.editor.text(), "@hello");

        // Alt+F opens File menu, pressing Alt+F again toggles it closed
        let _ = app.update(key_msg(
            Key::Character("f".into()),
            Physical::Code(Code::KeyF),
            Modifiers::ALT,
            None,
            false,
        ));
        assert_eq!(app.open_menu, Some(MenuKind::File));
        let _ = app.update(key_msg(
            Key::Character("f".into()),
            Physical::Code(Code::KeyF),
            Modifiers::ALT,
            None,
            false,
        ));
        assert_eq!(app.open_menu, None);

        // Esc with menu open closes ONLY the menu (keeps Find bar open)
        app.find_open = true;
        app.open_menu = Some(MenuKind::Edit);
        let _ = app.update(key_msg(
            Key::Named(Named::Escape),
            Physical::Code(Code::Escape),
            Modifiers::empty(),
            None,
            false,
        ));
        assert_eq!(app.open_menu, None);
        assert!(app.find_open);

        // Scrolling down past EOF clamps to 0 on a 1-line document
        let _ = app.update(Message::ScrollYDelta(50));
        assert_eq!(app.scroll_y, 0);

        // Scrolling right past EOL on a short document clamps to 0 (cannot scroll infinitely)
        let _ = app.update(Message::ScrollXDelta(50));
        assert_eq!(app.scroll_x, 0);
    }
}
