#![no_main]

use arbitrary::Arbitrary;
use klar_edit_core::reference::ReferenceEditor;
use klar_edit_core::{Command, Editor};
use libfuzzer_sys::fuzz_target;

#[derive(Debug, Arbitrary)]
struct FuzzInput {
    initial_text: String,
    commands: Vec<Command>,
}

fuzz_target!(|input: FuzzInput| {
    let mut editor = Editor::from_text(&input.initial_text);
    let mut model = ReferenceEditor::from_text(&input.initial_text);

    for cmd in &input.commands {
        editor.apply(cmd.clone());
        model.apply(cmd.clone());

        assert_eq!(editor.text(), model.text());
        assert_eq!(editor.selection(), model.selection());
        assert_eq!(editor.len_lines(), model.len_lines());
        assert_eq!(editor.cursor_line_col(), model.cursor_line_col());
        assert_eq!(editor.is_dirty(), model.is_dirty());
    }
});
