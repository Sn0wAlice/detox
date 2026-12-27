//! `detox` — machine maintenance from the command line.

mod app;
mod cli;
mod config;
mod format;
mod migrate;
mod page;
mod sys;
mod task;
mod theme;
mod tui;
mod ui;

use std::process::ExitCode;

use clap::Parser;

fn main() -> ExitCode {
    if cfg!(not(any(target_os = "macos", target_os = "linux", windows))) {
        eprintln!("detox only runs on macOS, Linux and Windows.");
        return ExitCode::FAILURE;
    }
    // Every folder it cleans is found from there: without it they would be
    // looked for in the current one.
    if cfg!(target_os = "linux") && !sys::fsx::home().is_absolute() {
        eprintln!("detox: HOME is not set to a full path.");
        return ExitCode::FAILURE;
    }
    // Asking is what turns colours on in the older Windows console.
    #[cfg(windows)]
    ratatui::crossterm::ansi_support::supports_ansi();

    // `panic = "abort"` skips destructors, so the terminal is restored here.
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tui::restore();
        default(info);
    }));

    let cli = cli::Cli::parse();
    if let Err(err) = migrate::run() {
        eprintln!("detox: {err}");
        return ExitCode::FAILURE;
    }

    if app::run(cli) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
