//! System operations: DNS, Spotlight, memory, snapshots, updates.

#![cfg_attr(target_os = "linux", allow(dead_code, unused_imports))]

use super::{Ctx, Outcome, Status};
use crate::sys::cmd;

#[cfg(target_os = "linux")]
pub use super::linux::{check_updates, drop_caches as purge_memory, flush_dns};

/// Flushes the system DNS cache (requires root).
#[cfg(not(target_os = "linux"))]
pub fn flush_dns(ctx: &Ctx) -> Outcome {
    let action = "DNS cache";

    if !cmd::is_root() {
        return Outcome::skipped(action, "requires sudo — run the command again with sudo");
    }
    if ctx.dry_run {
        return Outcome::new(action, Status::Simulated)
            .with("dscacheutil -flushcache")
            .with("killall -HUP mDNSResponder");
    }

    let mut outcome = Outcome::ok(action, false);
    for (program, args) in [
        ("dscacheutil", vec!["-flushcache"]),
        ("killall", vec!["-HUP", "mDNSResponder"]),
    ] {
        if let Err(err) = cmd::run(program, &args) {
            return Outcome::failed(action, format!("{program}: {err}"));
        }
        outcome.push(format!("{program}: ok"));
    }
    outcome
}

/// Rebuilds the Spotlight index of the boot volume (requires root).
pub fn reindex_spotlight(ctx: &Ctx) -> Outcome {
    let action = "Spotlight index";
    if cfg!(target_os = "linux") {
        return Outcome::skipped(action, "this only exists on macOS");
    }

    if !cmd::is_root() {
        return Outcome::skipped(action, "requires sudo — run the command again with sudo");
    }
    if ctx.dry_run {
        return Outcome::new(action, Status::Simulated).with("mdutil -E /");
    }

    match cmd::run("mdutil", &["-E", "/"]) {
        Ok(output) => Outcome::ok(action, false).with(output.text().to_string()),
        Err(err) => Outcome::failed(action, err),
    }
}

/// Frees inactive memory (requires root).
#[cfg(not(target_os = "linux"))]
pub fn purge_memory(ctx: &Ctx) -> Outcome {
    let action = "Inactive memory";

    if !cmd::is_root() {
        return Outcome::skipped(action, "requires sudo — run the command again with sudo");
    }
    if ctx.dry_run {
        return Outcome::new(action, Status::Simulated).with("purge");
    }

    match cmd::run("purge", &[] as &[&str]) {
        Ok(_) => Outcome::ok(action, false),
        Err(err) => Outcome::failed(action, err),
    }
}

/// Removes local Time Machine snapshots to free purgeable space.
pub fn thin_snapshots(ctx: &Ctx) -> Outcome {
    let action = "Local Time Machine snapshots";
    if cfg!(target_os = "linux") {
        return Outcome::skipped(action, "this only exists on macOS");
    }

    if ctx.dry_run {
        return Outcome::new(action, Status::Simulated)
            .with("tmutil thinlocalsnapshots / 999999999999 4");
    }

    match cmd::run("tmutil", &["thinlocalsnapshots", "/", "999999999999", "4"]) {
        Ok(output) => {
            let mut outcome = Outcome::ok(action, false);
            if !output.text().is_empty() {
                outcome.push(output.text().to_string());
            }
            outcome
        }
        Err(err) => Outcome::failed(action, err),
    }
}

/// Deletes the simulator devices whose runtime is gone.
///
/// The safe half of the `simulators` target: `simctl delete unavailable` only
/// removes devices whose runtime Xcode no longer ships, so nothing you could
/// still boot is touched.
pub fn prune_simulators(ctx: &Ctx) -> Outcome {
    let action = "Unavailable simulators";
    if cfg!(target_os = "linux") {
        return Outcome::skipped(action, "this only exists on macOS");
    }

    if !cmd::exists("xcrun") {
        return Outcome::skipped(action, "Xcode command line tools are not installed");
    }
    if ctx.dry_run {
        return Outcome::new(action, Status::Simulated).with("xcrun simctl delete unavailable");
    }

    match cmd::run("xcrun", &["simctl", "delete", "unavailable"]) {
        Ok(output) => {
            let mut outcome = Outcome::ok(action, false);
            if output.text().is_empty() {
                outcome.push("nothing to delete");
            } else {
                outcome.push(output.text().to_string());
            }
            outcome
        }
        Err(err) => Outcome::failed(action, err),
    }
}

/// Keeps every project build directory out of Time Machine.
///
/// A sticky exclusion (`tmutil addexclusion`, no `-p`): an attribute on the
/// directory itself, so it needs no sudo and follows the directory around.
/// Backing up `target` and `node_modules` costs hours and gigabytes for
/// nothing a build cannot remake.
pub fn exclude_builds(ctx: &Ctx) -> Outcome {
    let action = "Build dirs out of Time Machine";
    if cfg!(target_os = "linux") {
        return Outcome::skipped(action, "this only exists on macOS");
    }
    if !cmd::exists("tmutil") {
        return Outcome::skipped(action, "tmutil is not available");
    }
    let filter = super::dev::Filter {
        root: crate::sys::fsx::home(),
        max_depth: 8,
        min_age_days: 0,
        languages: Vec::new(),
    };
    let dirs: Vec<String> = super::dev::candidates(&filter, &|_| {})
        .into_iter()
        .map(|residue| residue.path.to_string_lossy().into_owned())
        .collect();
    if dirs.is_empty() {
        return Outcome::skipped(action, "no build directory found");
    }

    // `[Excluded]  /path` or `[Included]  /path`, one line per argument.
    let todo: Vec<String> = cmd::run("tmutil", &[&["isexcluded".to_string()][..], &dirs].concat())
        .map(|out| {
            out.stdout
                .lines()
                .filter_map(|line| line.strip_prefix("[Included]"))
                .map(|path| path.trim().to_string())
                .collect()
        })
        .unwrap_or(dirs.clone());
    let already = dirs.len() - todo.len();
    if todo.is_empty() {
        return Outcome::skipped(action, format!("all {already} already excluded"));
    }
    let summary = format!("{} newly excluded, {already} already were", todo.len());
    if ctx.dry_run {
        return Outcome::new(action, Status::Simulated).with(summary);
    }
    match cmd::run(
        "tmutil",
        &[&["addexclusion".to_string()][..], &todo].concat(),
    ) {
        Ok(_) => Outcome::ok(action, false)
            .with(summary)
            .with("undo one: tmutil removeexclusion <DIR>"),
        Err(err) => Outcome::failed(action, err),
    }
}

/// Lists available macOS updates (read only).
#[cfg(not(target_os = "linux"))]
pub fn check_updates() -> Outcome {
    let action = "macOS updates";

    // `softwareupdate -l` writes its report on stderr and sometimes exits non-zero.
    let Ok(output) = cmd::run_raw("softwareupdate", &["-l"]) else {
        return Outcome::failed(action, "softwareupdate was not found");
    };

    let report = format!("{}\n{}", output.stdout, output.stderr);
    if report.contains("No new software available") {
        return Outcome::ok(action, false).with("system is up to date");
    }

    let mut outcome = Outcome::ok(action, false);
    for line in report.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with("Software Update Tool")
            || line.starts_with("Finding available software")
        {
            continue;
        }
        outcome.push(line.to_string());
    }

    if outcome.messages.is_empty() {
        outcome.push("softwareupdate returned nothing");
    }
    outcome
}
