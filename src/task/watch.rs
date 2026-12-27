//! The watchdog: a `launchd` agent that checks the machine every 15 minutes
//! and raises a macOS notification when it is about to suffer — disk nearly
//! full, memory pressure high, swap full.

#![cfg_attr(target_os = "linux", allow(dead_code, unused_imports))]

use std::path::PathBuf;

use super::health::{self, Level};
#[cfg(windows)]
use super::windows::tasks;
use super::{Outcome, ram};
use crate::format;
#[cfg(not(windows))]
use crate::sys::cmd;
use crate::sys::{fsx, machine::Machine};

#[cfg(not(windows))]
pub const LABEL: &str = "com.detox.watch";
/// Seconds between two checks.
const EVERY: u32 = 900;
/// The same alert is not repeated within this many seconds.
const QUIET_FOR: u64 = 2 * 3600;

#[cfg(target_os = "linux")]
pub use super::systemd::watch_path as plist_path;

#[cfg(target_os = "macos")]
pub fn plist_path() -> PathBuf {
    fsx::home_join(&format!("Library/LaunchAgents/{LABEL}.plist"))
}

fn state_path() -> PathBuf {
    super::journal::dir()
        .parent()
        .unwrap_or(&fsx::home())
        .join("watch.last")
}

#[cfg(windows)]
pub fn installed() -> bool {
    tasks::query(tasks::WATCH).is_some()
}

#[cfg(not(windows))]
pub fn installed() -> bool {
    plist_path().exists()
}

#[cfg(target_os = "linux")]
pub fn set(on: bool, dry_run: bool) -> Outcome {
    super::systemd::watch(on, EVERY / 60, dry_run)
}

/// Installs (`on`) or removes the task.
#[cfg(windows)]
pub fn set(on: bool, dry_run: bool) -> Outcome {
    if !on {
        return tasks::uninstall(tasks::WATCH, "Watchdog removed", dry_run);
    }
    let minutes = EVERY / 60;
    if !dry_run
        && let Err(err) = tasks::install(tasks::WATCH, "watch check", &tasks::every(minutes))
    {
        return Outcome::failed("Watchdog", err);
    }
    Outcome::ok("Watchdog on", dry_run)
        .with(format!(
            "checks every {minutes} min, notifies when it matters"
        ))
        .with(tasks::shown(tasks::WATCH).to_string_lossy())
}

/// Installs (`on`) or removes the agent.
#[cfg(target_os = "macos")]
pub fn set(on: bool, dry_run: bool) -> Outcome {
    let path = plist_path();
    let shown = format::tilde(&path);
    if !on {
        if !path.exists() {
            return Outcome::skipped("Watchdog", "was not on");
        }
        if dry_run {
            return Outcome::ok("Watchdog removed", true).with(shown);
        }
        let _ = cmd::run("launchctl", &["unload", "-w", &path.to_string_lossy()]);
        return match std::fs::remove_file(&path) {
            Ok(()) => Outcome::ok("Watchdog removed", false).with(shown),
            Err(err) => Outcome::failed("Watchdog", format!("{shown}: {err}")),
        };
    }

    let Ok(program) = std::env::current_exe() else {
        return Outcome::failed("Watchdog", "cannot find where this binary lives");
    };
    let program = super::schedule::escape(&program.to_string_lossy());
    let body = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{program}</string>
    <string>watch</string>
    <string>check</string>
  </array>
  <key>StartInterval</key>
  <integer>{EVERY}</integer>
  <key>RunAtLoad</key>
  <true/>
  <key>ProcessType</key>
  <string>Background</string>
</dict>
</plist>
"#
    );
    if dry_run {
        return Outcome::ok("Watchdog", true).with(format!("every {} min — {shown}", EVERY / 60));
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = cmd::run("launchctl", &["unload", "-w", &path.to_string_lossy()]);
    if let Err(err) = std::fs::write(&path, body) {
        return Outcome::failed("Watchdog", format!("{shown}: {err}"));
    }
    match cmd::run("launchctl", &["load", "-w", &path.to_string_lossy()]) {
        Ok(_) => Outcome::ok("Watchdog on", false)
            .with(format!(
                "checks every {} min, notifies when it matters",
                EVERY / 60
            ))
            .with(shown),
        Err(err) => Outcome::failed("Watchdog", format!("launchctl refused it: {err}")),
    }
}

/// One check: notifies about the worst finding, unless it was just said.
pub fn check() {
    let machine = Machine::collect();
    let snapshot = ram::snapshot(false);
    let findings = health::check(&machine, &snapshot, &[]);
    let Some(worst) = findings.iter().find(|f| {
        f.level == Level::Bad || f.text.contains("pressure") || f.text.contains("swap nearly")
    }) else {
        return;
    };

    let now = format::epoch_now();
    let last = std::fs::read_to_string(state_path()).unwrap_or_default();
    if let Some((epoch, text)) = last.split_once('\n') {
        let recent = now.saturating_sub(epoch.parse().unwrap_or(0)) < QUIET_FOR;
        if recent && text == worst.text {
            return;
        }
    }
    let _ = std::fs::create_dir_all(state_path().parent().unwrap_or(&fsx::home()));
    let _ = std::fs::write(state_path(), format!("{now}\n{}", worst.text));

    let body = match &worst.fix {
        Some(fix) => format!("{} — {fix}", worst.text),
        None => worst.text.clone(),
    };
    #[cfg(target_os = "linux")]
    if let Err(err) = cmd::run("notify-send", &["--app-name=detox", "detox", &body]) {
        eprintln!("notify-send: {err}");
    }
    #[cfg(windows)]
    if let Err(err) = tasks::notify(&body) {
        eprintln!("detox: {body}\ndetox: no notification: {err}");
    }
    #[cfg(target_os = "macos")]
    let script = format!(
        "display notification \"{}\" with title \"detox\"",
        body.replace(['"', '\\'], "")
    );
    #[cfg(target_os = "macos")]
    let _ = cmd::run("osascript", &["-e", &script]);
}
