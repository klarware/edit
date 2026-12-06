#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::io::ErrorKind;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use klar_edit_core::{CoreError, Editor};

#[cfg(target_os = "windows")]
fn attach_parent_console_if_needed() {
    let needs_console = std::env::args_os().skip(1).any(|arg| {
        matches!(
            arg.to_str(),
            Some("--tui" | "--help" | "-h" | "--version" | "-V")
        )
    });
    if needs_console {
        const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
        unsafe extern "system" {
            fn AttachConsole(dw_process_id: u32) -> i32;
        }
        // SAFETY: Standard Win32 kernel32 call; returns 0 if no parent console exists.
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "klar-edit",
    version,
    about = "Klar Edit — clean, cross-platform text editor"
)]
struct Cli {
    /// Launch in Vim-style terminal UI mode instead of the graphical window
    #[arg(long)]
    tui: bool,

    /// Optional file to open (or create on save)
    file: Option<PathBuf>,
}

fn main() -> ExitCode {
    #[cfg(target_os = "windows")]
    attach_parent_console_if_needed();

    let cli = Cli::parse();

    let editor = match cli.file {
        Some(path) => match Editor::open(&path) {
            Ok(ed) => ed,
            Err(CoreError::Io(e)) if e.kind() == ErrorKind::NotFound => Editor::with_path(path),
            Err(e) => {
                eprintln!("klar-edit: failed to open '{}': {e}", path.display());
                return ExitCode::FAILURE;
            }
        },
        None => Editor::new(),
    };

    if cli.tui {
        if let Err(e) = klar_edit_tui::run(editor) {
            eprintln!("klar-edit (tui): {e}");
            return ExitCode::FAILURE;
        }
    } else if let Err(e) = klar_edit_gui::run(editor) {
        eprintln!("klar-edit (gui): {e}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
