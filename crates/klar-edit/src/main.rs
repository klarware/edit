#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::io::ErrorKind;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use klar_edit_core::{CoreError, Editor, diag};

#[cfg(target_os = "windows")]
fn attach_parent_console_if_needed() {
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    unsafe extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
    }
    // SAFETY: Standard Win32 kernel32 call; returns 0 (no-op) if no parent console exists.
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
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

    /// Disable diagnostic file logging
    #[arg(long)]
    no_log: bool,

    /// Write diagnostic logs to a custom path
    #[arg(long, value_name = "PATH")]
    log: Option<PathBuf>,

    /// Optional file to open (or create on save)
    file: Option<PathBuf>,
}

fn main() -> ExitCode {
    #[cfg(target_os = "windows")]
    attach_parent_console_if_needed();

    let cli = Cli::parse();

    if !cli.no_log
        && let Some(log_path) = cli.log.or_else(diag::default_log_path)
    {
        let _ = diag::init(&log_path);
        diag::info(&format!(
            "startup version={} mode={} os={}",
            env!("CARGO_PKG_VERSION"),
            if cli.tui { "tui" } else { "gui" },
            std::env::consts::OS
        ));
    }

    let mut initial_error: Option<String> = None;
    let editor = match cli.file {
        Some(path) => match Editor::open(&path) {
            Ok(ed) => ed,
            Err(CoreError::Io(e)) if e.kind() == ErrorKind::NotFound => {
                diag::info(&format!("new file target '{}'", path.display()));
                Editor::with_path(path)
            }
            Err(e) => {
                diag::error(&format!("startup open failed '{}': {e}", path.display()));
                if cli.tui {
                    eprintln!("klar-edit: failed to open '{}': {e}", path.display());
                    return ExitCode::FAILURE;
                }
                initial_error = Some(format!("Cannot open '{}': {e}", path.display()));
                Editor::new()
            }
        },
        None => Editor::new(),
    };

    if cli.tui {
        if let Err(e) = klar_edit_tui::run(editor) {
            diag::error(&format!("tui exited with error: {e}"));
            eprintln!("klar-edit (tui): {e}");
            return ExitCode::FAILURE;
        }
    } else if let Err(e) = klar_edit_gui::run_with_status(editor, initial_error) {
        diag::error(&format!("gui exited with error: {e}"));
        eprintln!("klar-edit (gui): {e}");
        return ExitCode::FAILURE;
    }

    diag::info("clean exit");
    ExitCode::SUCCESS
}
