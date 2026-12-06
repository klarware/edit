# Klar Edit

A clean, fast, zero-telemetry cross-platform text editor built in Rust under [klarware](https://github.com/klarware).

## Architecture

- **`crates/klar-edit-core`** — Pure Rust editing engine (zero GUI/TUI dependencies):
  - `ropey` text buffer, cursor/selection, exact undo/redo & dirty tracking
  - Strict, lossless encoding support: `UTF-8`, `UTF-8 BOM`, `UTF-16 LE BOM`, `UTF-16 BE BOM` (refuses binary/invalid files to prevent silent corruption)
  - Verbatim line-ending preservation (`LF` / `CRLF`)
  - Atomic saves (temp file in same directory → `fsync` → atomic replace)
- **`crates/klar-edit-gui`** — Cross-platform `iced` GUI frontend reading directly from `klar-edit-core`
- **`crates/klar-edit-tui`** — Vim-style modal terminal UI (`ratatui` + `crossterm`)
- **`crates/klar-edit`** — CLI entrypoint (`--tui` for terminal mode, GUI by default)
- **`fuzz/`** — `cargo-fuzz` targets using a differential `ReferenceEditor` oracle

## Usage

```bash
# Launch GUI
cargo run -p klar-edit -- [file]

# Launch Vim-style TUI
cargo run -p klar-edit -- --tui [file]
```

## Testing & Fuzzing

```bash
# Run unit & proptest differential tests (500 random command sequences per run)
cargo test --workspace

# Deep libFuzzer fuzzing (requires nightly + cargo-fuzz)
cargo +nightly fuzz run editor_commands
cargo +nightly fuzz run encoding_roundtrip
```
