//! `doctor`, `top`, `watch`, `ram --quit`, `ram --dev`: keeping the machine alive.

use super::*;
use crate::task::health::Level;
use crate::task::watch;

pub(super) fn doctor(ctx: &Ctx, fix: bool) -> bool {
    let p = &ctx.printer;
    let mut progress = p.spinner("Examining");
    progress.tick("disk, memory, processes, battery");
    let machine = Machine::collect();
    let snapshot = ram::snapshot(false);
    let dev = ram::dev_processes();
    let findings = health::check(&machine, &snapshot, &dev);
    progress.finish();

    if ctx.json {
        emit(json!({ "machine": machine, "findings": findings }));
        return true;
    }

    render_vitals(p, &machine);
    p.heading("Findings");
    if findings.is_empty() {
        p.success("Nothing to worry about.");
    }
    for finding in &findings {
        let text = match &finding.fix {
            Some(fix) => format!("{}  {}", finding.text, p.dim(&format!("→ {fix}"))),
            None => finding.text.clone(),
        };
        match finding.level {
            Level::Bad => p.error(text),
            Level::Warn => p.warn(text),
            Level::Info => p.item(format!("· {text}")),
        }
    }
    if !watch::installed() {
        p.info("");
        p.info(p.dim("  detox watch on   be told before it gets bad"));
    }

    if fix && !fsx::has_full_disk_access() {
        match health::open_full_disk_access() {
            Ok(()) => p.info(
                "Opened System Settings › Full Disk Access: tick your terminal, then restart it.",
            ),
            Err(err) => p.error(err),
        }
    }
    true
}

/// The vital signs, shared by `doctor` and `info`.
pub(super) fn render_vitals(p: &Printer, machine: &Machine) {
    p.heading("Vitals");
    let memory = &machine.memory;
    p.field(
        "Memory",
        format!(
            "pressure {} — {} used of {}, {} compressed",
            memory.pressure.label(),
            format::size(memory.used),
            format::size(memory.total),
            format::size(memory.compressed)
        ),
    );
    if machine.swap.total > 0 {
        p.field(
            "Swap",
            format!(
                "{} of {}",
                format::size(machine.swap.used),
                format::size(machine.swap.total)
            ),
        );
    }
    if let Some(disk) = &machine.disk {
        p.field(
            "Disk",
            format!(
                "{} free of {} ({}% used)",
                format::size(disk.free),
                format::size(disk.total),
                disk.used_percent
            ),
        );
    }
    p.field("Up for", format!("{} day(s)", machine.uptime_days));
    if let Some(battery) = &machine.battery {
        p.field(
            "Battery",
            format!(
                "{}% charged{} — health {}%, {} of {} cycles",
                battery.charge_percent,
                if battery.plugged { ", plugged in" } else { "" },
                battery.health_percent,
                battery.cycles,
                battery.design_cycles
            ),
        );
    }
}

pub(super) fn top(ctx: &Ctx) -> bool {
    if !ctx.printer.interactive() {
        return memory(ctx, 15, false, false, 0);
    }
    let color = ctx.printer.colored();
    let mut groups: Vec<ram::Group> = Vec::new();
    loop {
        let choice = tui::live(
            "detox top",
            || {
                let snapshot = ram::snapshot(false);
                let memory = &snapshot.memory;
                let header = vec![format!(
                    "pressure {} · {} used of {} · swap {} · load {}",
                    memory.pressure.label(),
                    format::size(memory.used),
                    format::size(memory.total),
                    format::size(snapshot.swap.used),
                    cmd_load()
                )];
                groups = snapshot.groups.into_iter().take(30).collect();
                let rows = groups
                    .iter()
                    .map(|g| {
                        let cpu: f64 = g.processes.iter().map(|p| p.cpu).sum();
                        Row::new(
                            &g.name,
                            format!(
                                "{:>9}  {:>5.1}% CPU  {} process(es)",
                                format::size(g.bytes),
                                cpu,
                                g.processes.len()
                            ),
                        )
                    })
                    .collect();
                (header, rows)
            },
            color,
        );
        let Some(index) = choice else {
            return true;
        };
        let Some(group) = groups.get(index) else {
            continue;
        };
        if ctx.confirm(&format!(
            "Quit {} ({})?",
            group.name,
            format::size(group.bytes)
        )) {
            let report = ram::quit(group, ctx.dry_run);
            ctx.printer.success(format!(
                "{} — {} process(es) stopped",
                report.group,
                report.terminated.len()
            ));
        }
    }
}

fn cmd_load() -> String {
    crate::sys::cmd::sysctl("vm.loadavg")
        .and_then(|raw| {
            raw.trim_matches(['{', '}', ' '])
                .split_whitespace()
                .next()
                .map(str::to_string)
        })
        .unwrap_or_default()
}

pub(super) fn quit_apps(ctx: &Ctx) -> bool {
    let snapshot = memory_snapshot(ctx, false);
    let ancestors = ram::own_ancestors(&snapshot.groups);
    let mut groups: Vec<ram::Group> = snapshot
        .groups
        .into_iter()
        .filter(|g| !g.processes.iter().any(|p| ancestors.contains(&p.pid)))
        // Root daemons and network extensions are not apps one "quits".
        .filter(|g| {
            let me = std::env::var("USER").unwrap_or_default();
            g.processes.iter().all(|p| p.user == me)
        })
        .collect();
    if groups.is_empty() {
        ctx.printer.skipped("No application to quit.");
        return true;
    }
    if !ctx.interactive() {
        ctx.printer
            .error("pick from a terminal, or use detox kill <APP>.");
        return false;
    }
    let total = format::size(groups.iter().map(|g| g.bytes).sum::<u64>());
    if !pick(
        ctx,
        &format!("Applications to quit — {total} in use"),
        &mut groups,
        false,
        |g| {
            let cpu: f64 = g.processes.iter().map(|p| p.cpu).sum();
            Row::new(
                &g.name,
                format!("{:>9}  {:.0}% CPU", format::size(g.bytes), cpu),
            )
        },
    ) {
        ctx.printer.cancelled();
        return false;
    }
    if groups.is_empty() {
        ctx.printer.info("Nothing selected.");
        return true;
    }
    let bytes: u64 = groups.iter().map(|g| g.bytes).sum();
    if !ctx.confirm(&format!(
        "Quit {} app(s), {}?",
        groups.len(),
        format::size(bytes)
    )) {
        ctx.printer.cancelled();
        return false;
    }
    let mut ok = true;
    for group in &groups {
        ctx.printer.log(format!("quitting {}", group.name));
        let report = ram::quit(group, ctx.dry_run);
        if report.survived.is_empty() && report.errors.is_empty() {
            ctx.printer
                .success(format!("{} ({})", group.name, format::size(group.bytes)));
        } else {
            ok = false;
            ctx.printer.warn(format!(
                "{} still running — detox kill {} --force",
                group.name, group.name
            ));
        }
    }
    ok
}

pub(super) fn dev_tools(ctx: &Ctx) -> bool {
    let p = &ctx.printer;
    let mut progress = p.spinner("Looking for developer tools");
    progress.tick("ps");
    let mut found = ram::dev_processes();
    progress.finish();

    if ctx.json {
        emit(json!({ "processes": found }));
        return true;
    }
    if found.is_empty() {
        p.skipped("No developer tool running.");
        return true;
    }
    let total: u64 = found.iter().map(|d| d.process.bytes).sum();
    let describe = |d: &ram::DevProcess| {
        let state = if d.daemon {
            "daemon"
        } else if d.orphaned {
            "orphaned — its editor is gone"
        } else {
            "in use"
        };
        format!(
            "{:>9}  {} · up {} · pid {}",
            format::size(d.process.bytes),
            state,
            format::elapsed(&d.process.elapsed),
            d.process.pid
        )
    };

    if !ctx.interactive() {
        p.heading(&format!("Developer tools ({})", format::size(total)));
        for d in &found {
            p.info(format!("  {:<28} {}", d.what, p.dim(&describe(d))));
        }
        return true;
    }

    // Orphans are ticked: nothing is talking to them any more.
    let rows: Vec<Row> = found
        .iter()
        .map(|d| Row::new(d.what, describe(d)))
        .collect();
    let ticked = found.iter().map(|d| d.orphaned && !d.daemon).collect();
    let Some(state) = tui::checklist(
        &format!("Developer tools to stop — {}", format::size(total)),
        &rows,
        ticked,
        p.colored(),
    ) else {
        p.cancelled();
        return false;
    };
    let mut state = state.into_iter();
    found.retain(|_| state.next().unwrap_or(false));
    if found.is_empty() {
        p.info("Nothing selected.");
        return true;
    }
    let bytes: u64 = found.iter().map(|d| d.process.bytes).sum();
    if !ctx.confirm(&format!(
        "Stop {} process(es), {}?",
        found.len(),
        format::size(bytes)
    )) {
        p.cancelled();
        return false;
    }
    let mut ok = true;
    for d in &found {
        match ram::stop(d.process.pid, ctx.dry_run) {
            Ok(()) => p.success(format!(
                "{} [{}] — {}",
                d.what,
                d.process.pid,
                format::size(d.process.bytes)
            )),
            Err(err) => {
                ok = false;
                p.error(format!("{} [{}]: {err}", d.what, d.process.pid));
            }
        }
    }
    ok
}

pub(super) fn watch(ctx: &Ctx, state: Option<WatchState>) -> bool {
    match state {
        Some(WatchState::Check) => {
            watch::check();
            true
        }
        Some(state) => {
            let on = state == WatchState::On;
            if !ctx.confirm(if on {
                "Turn the watchdog on?"
            } else {
                "Turn the watchdog off?"
            }) {
                ctx.printer.cancelled();
                return false;
            }
            render_outcomes(ctx, &[watch::set(on, ctx.dry_run)])
        }
        None => {
            if watch::installed() {
                ctx.printer.success("Watchdog on — checks every 15 min.");
                ctx.printer
                    .info(ctx.printer.dim("  detox watch off   turn it off"));
            } else {
                ctx.printer.skipped("Watchdog off.");
                ctx.printer.info(
                    ctx.printer
                        .dim("  detox watch on    notify when the disk fills or memory runs out"),
                );
            }
            true
        }
    }
}
