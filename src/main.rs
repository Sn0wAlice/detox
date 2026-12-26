//! `detox` — macOS maintenance from the command line.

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
    if cfg!(not(target_os = "macos")) {
        eprintln!("detox only runs on macOS.");
        return ExitCode::FAILURE;
    }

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
