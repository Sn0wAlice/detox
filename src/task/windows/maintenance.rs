//! System operations: what Windows has of them.

use super::{Ctx, Outcome, Status};
use crate::sys::{cmd, win};

pub fn flush_dns(ctx: &Ctx) -> Outcome {
    let action = "DNS cache";
    if ctx.dry_run {
        return Outcome::new(action, Status::Simulated).with("ipconfig /flushdns");
    }
    match cmd::run("ipconfig", &["/flushdns"]) {
        Ok(_) => Outcome::ok(action, false),
        Err(err) => Outcome::failed(action, err),
    }
}

pub fn reindex_spotlight(_: &Ctx) -> Outcome {
    Outcome::skipped(
        "Search index",
        "Spotlight is macOS only — Windows rebuilds its own in Settings › Searching Windows",
    )
}

pub fn purge_memory(_: &Ctx) -> Outcome {
    Outcome::skipped(
        "Standby memory",
        "Windows hands it over the moment a program asks: emptying it only slows things down",
    )
}

pub fn thin_snapshots(_: &Ctx) -> Outcome {
    Outcome::skipped(
        "Time Machine snapshots",
        "macOS only — restore points are your way back, detox never deletes them",
    )
}

pub fn prune_simulators(_: &Ctx) -> Outcome {
    Outcome::skipped("Simulators", "Xcode only exists on macOS")
}

pub fn exclude_builds(_: &Ctx) -> Outcome {
    Outcome::skipped(
        "Build dirs out of Time Machine",
        "macOS only — File History saves your libraries, not every project",
    )
}

/// Lists what Windows Update has to offer (read only). It asks Microsoft, so
/// it takes a while.
pub fn check_updates() -> Outcome {
    let action = "Windows updates";
    const SEARCH: &str = "$ErrorActionPreference='Stop'; \
        $s=(New-Object -ComObject Microsoft.Update.Session).CreateUpdateSearcher(); \
        $s.Search('IsInstalled=0 and IsHidden=0').Updates | ForEach-Object { $_.Title }";
    match win::powershell(SEARCH, &[]) {
        Ok(out) if out.stdout.is_empty() => Outcome::ok(action, false).with("system is up to date"),
        Ok(out) => out
            .stdout
            .lines()
            .fold(Outcome::ok(action, false), |outcome, line| {
                outcome.with(line.trim())
            }),
        Err(err) => Outcome::failed(action, err.lines().next().unwrap_or_default()),
    }
}
