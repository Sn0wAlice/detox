//! One-time move from the old name, `detox-mac`, to `detox`.
//!
//! The configuration holds the exclusions and the journal is what `undo`
//! reads: neither may be lost to a rename. An agent left under the old label
//! would keep cleaning while `detox schedule off` reports nothing to remove.

use std::path::{Path, PathBuf};

#[cfg(not(windows))]
use crate::sys::cmd;
use crate::sys::fsx;
#[cfg(not(windows))]
use crate::task::{schedule, watch};

/// Carries over what the old name left behind. An error means the exclusions
/// or the journal are out of reach: nothing should be deleted in that state.
pub fn run() -> Result<(), String> {
    for (variable, fallback) in [
        ("XDG_CONFIG_HOME", ".config"),
        ("XDG_STATE_HOME", ".local/state"),
    ] {
        let base = match std::env::var_os(variable) {
            Some(base) if !base.is_empty() => PathBuf::from(base),
            _ => fsx::home_join(fallback),
        };
        move_dir(&base)?;
    }

    #[cfg(not(windows))]
    {
        agent("com.detox-mac.cleanup", &schedule::plist_path());
        agent("com.detox-mac.watch", &watch::plist_path());
    }
    Ok(())
}

/// Renames `detox-mac` to `detox`, unless `detox` is already there.
fn move_dir(base: &Path) -> Result<(), String> {
    let (old, new) = (base.join("detox-mac"), base.join("detox"));
    if !old.exists() || new.exists() {
        return Ok(());
    }
    std::fs::rename(&old, &new)
        .map_err(|err| format!("cannot move {} to {}: {err}", old.display(), new.display()))
}

#[cfg(not(windows))]
/// Reinstalls a loaded agent under its new label. One that is not loaded was
/// turned off on purpose, and stays as it is.
fn agent(old_label: &str, new: &Path) {
    let old = fsx::home_join(&format!("Library/LaunchAgents/{old_label}.plist"));
    if new.exists() || !old.exists() || cmd::run("launchctl", &["list", old_label]).is_err() {
        return;
    }
    let Ok(body) = std::fs::read_to_string(&old) else {
        return;
    };
    if std::fs::write(new, relabel(&body)).is_err() {
        return;
    }
    if cmd::run("launchctl", &["load", "-w", &new.to_string_lossy()]).is_err() {
        let _ = std::fs::remove_file(new);
        return;
    }
    let _ = std::fs::remove_file(&old);
    // Last: when this very process was started by the old agent, it dies here.
    let _ = cmd::run("launchctl", &["remove", old_label]);
}

#[cfg(not(windows))]
/// Only the label and the log change: the program may well live in a folder
/// that is still called `detox-mac`.
fn relabel(body: &str) -> String {
    body.replace("<string>com.detox-mac.", "<string>com.detox.")
        .replace("/detox-mac/schedule.log<", "/detox/schedule.log<")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_old_directory_moves_once_and_never_overwrites() {
        let base = std::env::temp_dir().join("detox-test-migrate");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("detox-mac")).unwrap();
        std::fs::write(base.join("detox-mac/config.toml"), "old").unwrap();

        move_dir(&base).unwrap();
        let moved = base.join("detox/config.toml");
        assert_eq!(std::fs::read_to_string(&moved).unwrap(), "old");
        assert!(!base.join("detox-mac").exists());

        std::fs::create_dir_all(base.join("detox-mac")).unwrap();
        move_dir(&base).unwrap();
        assert_eq!(std::fs::read_to_string(&moved).unwrap(), "old");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(not(windows))]
    #[test]
    fn relabelling_leaves_the_program_path_alone() {
        let body = "<string>com.detox-mac.cleanup</string><string>/src/detox-mac/detox</string><string>/s/detox-mac/schedule.log</string>";
        assert_eq!(
            relabel(body),
            "<string>com.detox.cleanup</string><string>/src/detox-mac/detox</string><string>/s/detox/schedule.log</string>"
        );
    }
}
