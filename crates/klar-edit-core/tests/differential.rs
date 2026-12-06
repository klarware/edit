use klar_edit_core::reference::ReferenceEditor;
use klar_edit_core::{
    Command, CoreError, Editor, Encoding, LineEnding, Motion, decode_bytes, encode_text,
};
use proptest::prelude::*;
use tempfile::TempDir;

fn arb_motion() -> impl Strategy<Value = Motion> {
    prop_oneof![
        Just(Motion::Left),
        Just(Motion::Right),
        Just(Motion::Up),
        Just(Motion::Down),
        Just(Motion::LineStart),
        Just(Motion::LineEnd),
        Just(Motion::WordLeft),
        Just(Motion::WordRight),
        Just(Motion::DocStart),
        Just(Motion::DocEnd),
        (0u16..10).prop_map(Motion::PageUp),
        (0u16..10).prop_map(Motion::PageDown),
        (0usize..20, 0usize..40).prop_map(|(line, col)| Motion::LineCol { line, col }),
    ]
}

fn arb_command() -> impl Strategy<Value = Command> {
    prop_oneof![
        any::<char>().prop_map(Command::InsertChar),
        "([a-zA-Z0-9 _.,!?\r\n😀é中]){0,12}".prop_map(Command::InsertText),
        Just(Command::InsertNewline),
        Just(Command::DeleteBackward),
        Just(Command::DeleteForward),
        Just(Command::DeleteWordBackward),
        Just(Command::DeleteWordForward),
        Just(Command::DeleteLine),
        (arb_motion(), any::<bool>()).prop_map(|(motion, extend_selection)| Command::Move {
            motion,
            extend_selection,
        }),
        (0usize..20, 0usize..40).prop_map(|(line, col)| Command::SelectWordAt { line, col }),
        (0usize..20).prop_map(|line| Command::SelectLineAt { line }),
        Just(Command::SelectAll),
        Just(Command::ClearSelection),
        (
            "([a-zA-Z0-9 _]){0,4}",
            "([a-zA-Z0-9 _😀]){0,4}",
            any::<bool>(),
        )
            .prop_map(
                |(needle, replacement, case_sensitive)| Command::ReplaceAll {
                    needle,
                    replacement,
                    case_sensitive,
                }
            ),
        Just(Command::Undo),
        Just(Command::Redo),
    ]
}

fn arb_encoding() -> impl Strategy<Value = Encoding> {
    prop_oneof![
        Just(Encoding::Utf8),
        Just(Encoding::Utf8Bom),
        Just(Encoding::Utf16LeBom),
        Just(Encoding::Utf16BeBom),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(500))]

    /// Differential oracle: run arbitrary command sequences on both `Editor`
    /// and `ReferenceEditor`, asserting exact equivalence after every step.
    #[test]
    fn differential_commands_match_reference(
        initial in "([a-zA-Z0-9 \t\r\n😀é中]){0,64}",
        commands in prop::collection::vec(arb_command(), 1..80),
    ) {
        let mut editor = Editor::from_text(&initial);
        let mut model = ReferenceEditor::from_text(&initial);

        for (step, cmd) in commands.iter().enumerate() {
            editor.apply(cmd.clone());
            model.apply(cmd.clone());

            prop_assert_eq!(editor.text(), model.text(), "text mismatch at step {} ({:?})", step, cmd);
            prop_assert_eq!(editor.selection(), model.selection(), "selection mismatch at step {} ({:?})", step, cmd);
            prop_assert_eq!(editor.len_lines(), model.len_lines(), "len_lines mismatch at step {} ({:?})", step, cmd);
            prop_assert_eq!(editor.cursor_line_col(), model.cursor_line_col(), "line_col mismatch at step {} ({:?})", step, cmd);
            prop_assert_eq!(editor.is_dirty(), model.is_dirty(), "dirty mismatch at step {} ({:?})", step, cmd);
        }

        // Undo everything back to start and verify clean state + original text
        let original = Editor::from_text(&initial).text();
        for _ in 0..commands.len() {
            editor.apply(Command::Undo);
            model.apply(Command::Undo);
            prop_assert_eq!(editor.text(), model.text());
            prop_assert_eq!(editor.is_dirty(), model.is_dirty());
        }
        prop_assert_eq!(editor.text(), original);
        prop_assert!(!editor.is_dirty());
    }

    /// Encoding round-trip: every valid non-NUL string encodes and decodes losslessly
    /// for all supported encodings.
    #[test]
    fn encoding_round_trip_is_lossless(
        text in "[^\0]{0,128}",
        encoding in arb_encoding(),
    ) {
        let bytes = encode_text(&text, encoding);
        let (decoded, detected) = decode_bytes(&bytes).expect("must decode valid encoded bytes");
        // Byte-for-byte round-trip must always hold
        prop_assert_eq!(encode_text(&decoded, detected), bytes);
        // Unless raw UTF-8 text literally starts with U+FEFF (which IS the UTF-8 BOM),
        // the detected encoding and decoded text must match exactly.
        if !(encoding == Encoding::Utf8 && text.starts_with('\u{feff}')) {
            prop_assert_eq!(detected, encoding);
            prop_assert_eq!(decoded, text);
        }
    }

    /// Arbitrary raw bytes never panic `decode_bytes`; if accepted, re-encoding
    /// produces byte-for-byte identical output.
    #[test]
    fn arbitrary_bytes_never_corrupt_on_round_trip(bytes in prop::collection::vec(any::<u8>(), 0..256)) {
        if let Ok((text, encoding)) = decode_bytes(&bytes) {
            let reencoded = encode_text(&text, encoding);
            prop_assert_eq!(reencoded, bytes);
        }
    }
}

#[test]
fn binary_files_are_refused() {
    let err = decode_bytes(b"hello\x00world").unwrap_err();
    assert!(matches!(err, CoreError::BinaryFile));

    let err = decode_bytes(b"\xEF\xBB\xBFhello\x00").unwrap_err();
    assert!(matches!(err, CoreError::BinaryFile));
}

#[test]
fn invalid_utf8_is_refused() {
    let err = decode_bytes(&[0xFF, 0xFE, 0x00]).unwrap_err(); // odd UTF-16 length
    assert!(matches!(err, CoreError::UnsupportedEncoding));

    let err = decode_bytes(&[0x80, 0x81, 0x82]).unwrap_err();
    assert!(matches!(err, CoreError::UnsupportedEncoding));
}

#[test]
fn open_and_save_preserves_mixed_line_endings_and_utf16_verbatim() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("sample.reg");
    let original_text = "Windows Registry Editor\r\nLine2\nLine3\r\n";
    let original_bytes = encode_text(original_text, Encoding::Utf16LeBom);
    std::fs::write(&path, &original_bytes).unwrap();

    let mut editor = Editor::open(&path).unwrap();
    assert_eq!(editor.encoding(), Encoding::Utf16LeBom);
    assert_eq!(editor.line_ending(), LineEnding::CrLf);
    assert!(!editor.is_dirty());

    // Save without edits -> byte-for-byte identical
    editor.save().unwrap();
    let saved_bytes = std::fs::read(&path).unwrap();
    assert_eq!(saved_bytes, original_bytes);

    // Edit, save, undo, save -> back to exact original bytes
    editor.apply(Command::InsertChar('X'));
    assert!(editor.is_dirty());
    editor.save().unwrap();
    assert!(!editor.is_dirty());

    editor.apply(Command::Undo);
    assert!(editor.is_dirty());
    editor.save().unwrap();
    assert!(!editor.is_dirty());
    assert_eq!(std::fs::read(&path).unwrap(), original_bytes);
}

#[test]
fn find_and_replace_flow_works_and_undoes_cleanly() {
    let mut editor = Editor::from_text("Hello world, hello Rust, HELLO klar!");
    assert_eq!(editor.find_all("hello", false).len(), 3);
    assert_eq!(editor.find_all("hello", true).len(), 1);

    assert!(editor.find_next("hello", false));
    assert_eq!(editor.selected_text().as_deref(), Some("Hello"));

    assert!(editor.replace_current_and_find_next("hello", "Hi", false));
    assert_eq!(editor.text(), "Hi world, hello Rust, HELLO klar!");
    assert_eq!(editor.selected_text().as_deref(), Some("hello"));

    assert!(editor.find_prev("Hi", true));
    assert_eq!(editor.selected_text().as_deref(), Some("Hi"));

    editor.apply(Command::ReplaceAll {
        needle: "hello".to_owned(),
        replacement: "hey".to_owned(),
        case_sensitive: false,
    });
    assert_eq!(editor.text(), "Hi world, hey Rust, hey klar!");

    // Single undo reverts entire ReplaceAll
    editor.apply(Command::Undo);
    assert_eq!(editor.text(), "Hi world, hello Rust, HELLO klar!");
}
