//! `ram`, `inspect`, `kill`.

use super::*;
use crate::sys::by_os;

// ── memory ──────────────────────────────────────────────────────────────────

/// Takes a snapshot while showing a spinner, since it takes about a second.
pub(super) fn memory_snapshot(ctx: &Ctx, include_system: bool) -> ram::Snapshot {
    let mut progress = ctx.printer.spinner("Reading processes");
    progress.tick(by_os("ps, top, launchd", "/proc", "processes, startup"));
    let snapshot = ram::snapshot(include_system);
    progress.finish();
    snapshot
}

pub(super) fn memory(ctx: &Ctx, top: usize, all: bool, detail: bool, min: u64) -> bool {
    let snapshot = memory_snapshot(ctx, all);
    let groups: Vec<&ram::Group> = snapshot
        .groups
        .iter()
        .filter(|group| group.bytes >= min)
        .collect();
    let shown = take(&groups, top);

    if ctx.json {
        emit(json!({
            "memory": snapshot.memory,
            "swap": snapshot.swap,
            "free_percent": snapshot.free_percent,
            "listed_bytes": snapshot.listed_bytes(),
            "hidden_groups": snapshot.hidden_groups,
            "hidden_bytes": snapshot.hidden_bytes,
            "groups": shown,
        }));
        return true;
    }

    let p = &ctx.printer;
    let memory = &snapshot.memory;

    p.heading("Memory");
    p.field(
        "Physical",
        format!(
            "{} — {} used, {} free{}",
            format::size(memory.total),
            format::size(memory.used),
            format::size(memory.free),
            match memory.inactive {
                0 if cfg!(windows) => String::new(),
                bytes => format!(", {} inactive", format::size(bytes)),
            }
        ),
    );
    if snapshot.swap.total > 0 {
        p.field(
            "Swap",
            format!(
                "{} used of {}",
                format::size(snapshot.swap.used),
                format::size(snapshot.swap.total)
            ),
        );
    }
    if let Some(free) = snapshot.free_percent {
        p.field("Pressure", format!("{free}% of memory free"));
    }

    p.heading(&format!(
        "{} ({} group(s) — {})",
        if all {
            "All processes".to_string()
        } else {
            by_os(
                "Processes outside macOS",
                "Applications",
                "Processes outside Windows",
            )
            .to_string()
        },
        groups.len(),
        format::size(groups.iter().map(|group| group.bytes).sum::<u64>())
    ));

    for (index, group) in shown.iter().enumerate() {
        let mut tags = Vec::new();
        if group.autostart {
            tags.push("starts at login".to_string());
        }
        if group.system {
            tags.push("system".to_string());
        }
        tags.push(format!("{} proc.", group.processes.len()));

        p.info(format!(
            "  {:>3}. {:>10}  {:<34} {}",
            index + 1,
            format::size(group.bytes),
            format::truncate(&group.name, 34),
            p.dim(&tags.join(" · "))
        ));

        if detail {
            const DETAIL_LIMIT: usize = 8;
            for process in group.processes.iter().take(DETAIL_LIMIT) {
                p.info(format!(
                    "                   {:>10}  {}",
                    format::size(process.bytes),
                    p.dim(&format!("{} [{}]", process.name, process.pid))
                ));
            }
            if group.processes.len() > DETAIL_LIMIT {
                p.info(p.dim(&format!(
                    "                   … and {} smaller processes",
                    group.processes.len() - DETAIL_LIMIT
                )));
            }
        }
    }

    if shown.len() < groups.len() {
        p.info(p.dim(&format!(
            "  … and {} group(s) below {}",
            groups.len() - shown.len(),
            format::size(shown.last().map_or(0, |group| group.bytes))
        )));
    }

    if snapshot.hidden_groups > 0 {
        p.info("");
        p.info(p.dim(&format!(
            "  {} {} component(s) hidden ({}) — see --all",
            snapshot.hidden_groups,
            by_os("macOS/Apple", "system and session", "Windows"),
            format::size(snapshot.hidden_bytes)
        )));
    }

    p.info("");
    p.info(p.dim("  detox inspect <number|name>   detail the processes of one application"));
    p.info(p.dim("  detox kill <number|name>      stop every process of one application"));
    if shown.iter().any(|group| group.autostart) {
        p.info(p.dim(by_os(
            "  \"starts at login\" = launched by a launchd agent; detox agents disable <label>",
            "  \"starts at login\" = started by a systemd unit; detox agents disable <unit>",
            "  \"starts at login\" = launched with your session; detox agents disable <label>",
        )));
    }

    ram::remember(shown);
    true
}

// ── naming an application ───────────────────────────────────────────────────

/// Turns a number printed by `ram` back into an application name.
pub(super) fn target_query(p: &Printer, raw: &str) -> Option<String> {
    match raw.trim().parse::<usize>() {
        Ok(index) => match ram::recall(index) {
            Some(name) => Some(name),
            None => {
                p.error(format!("no group #{index} in memory — run detox ram first"));
                None
            }
        },
        Err(_) => Some(raw.trim().to_string()),
    }
}

/// Finds the targeted group, explaining any failure.
pub(super) fn locate<'a>(
    p: &Printer,
    snapshot: &'a ram::Snapshot,
    query: &str,
) -> Option<&'a ram::Group> {
    match ram::find(&snapshot.groups, query) {
        ram::Lookup::One(group) => Some(group),
        ram::Lookup::Ambiguous(names) => {
            p.error(format!("`{query}` matches several applications:"));
            for name in names {
                p.item(name);
            }
            p.item(p.dim("narrow the name, or use the number shown by detox ram"));
            None
        }
        ram::Lookup::None => {
            p.error(format!("no running application named `{query}`."));
            None
        }
    }
}

// ── detail of one application ───────────────────────────────────────────────

pub(super) fn inspect(ctx: &Ctx, raw_query: &str, short: bool) -> bool {
    let p = &ctx.printer;
    let Some(query) = target_query(p, raw_query) else {
        return false;
    };

    let snapshot = memory_snapshot(ctx, true);
    let Some(group) = locate(p, &snapshot, &query) else {
        return false;
    };

    let mut group = group.clone();
    ram::with_command_lines(&mut group);

    if ctx.json {
        emit(json!({ "group": group }));
        return true;
    }

    let cpu: f64 = group.processes.iter().map(|process| process.cpu).sum();

    p.heading(&group.name);
    if let Some(bundle) = &group.bundle {
        p.field("Bundle", format::tilde(bundle));
    }
    p.field(
        "Memory",
        format!(
            "{} — {} processes",
            format::size(group.bytes),
            group.processes.len()
        ),
    );
    p.field("CPU", format!("{cpu:.1}% (average since launch)"));
    if let Some(process) = group.processes.first() {
        p.field("User", &process.user);
    }
    if !group.agents.is_empty() {
        p.field("Starts at login", group.agents.join(", "));
    }
    if group.system {
        p.field(
            "Origin",
            by_os(
                "macOS / Apple component",
                "system or session component",
                "part of Windows",
            ),
        );
    }

    p.info("");
    let (roots, children) = ram::tree(&group);
    for root in roots {
        render_process(p, root, &children, "  ", "", short);
    }

    if !group.agents.is_empty() {
        p.info("");
        p.info(p.dim(&format!(
            "  detox agents disable {}   stops it from starting on its own",
            group.agents[0]
        )));
    }
    true
}

/// Renders a process and its descendants inside the group.
pub(super) fn render_process(
    p: &Printer,
    process: &ram::Process,
    children: &std::collections::HashMap<u32, Vec<&ram::Process>>,
    prefix: &str,
    connector: &str,
    short: bool,
) {
    let head = format!(
        "{prefix}{connector}{:>10}  {} [{}]",
        format::size(process.bytes),
        format::truncate(&process.name, 30),
        process.pid
    );
    let padding = 64usize.saturating_sub(head.chars().count());
    p.info(format!(
        "{head}{}{}",
        " ".repeat(padding),
        p.dim(&format!(
            "{:>5.1}% · {}",
            process.cpu,
            format::elapsed(&process.elapsed)
        ))
    ));

    // The branch keeps going under every child but the last one.
    let continuation = match connector.chars().next() {
        None => "  ",
        Some('└') => "   ",
        Some(_) => "│  ",
    };
    let child_prefix = format!("{prefix}{continuation}");

    if !short && let Some(arguments) = process_arguments(process) {
        p.info(format!(
            "{child_prefix}{:>12}{}",
            "",
            p.dim(&format::truncate(&arguments, 88))
        ));
    }

    let kids = children.get(&process.pid).map(Vec::as_slice).unwrap_or(&[]);
    for (index, child) in kids.iter().enumerate() {
        let last = index + 1 == kids.len();
        render_process(
            p,
            child,
            children,
            &child_prefix,
            if last { "└─ " } else { "├─ " },
            short,
        );
    }
}

/// Arguments of a process, without the executable itself.
pub(super) fn process_arguments(process: &ram::Process) -> Option<String> {
    let full = process.args.as_deref()?;
    let rest = full
        .strip_prefix(&process.path)
        .or_else(|| full.split_once(' ').map(|(_, rest)| rest))
        .unwrap_or_default()
        .trim();

    (!rest.is_empty()).then(|| rest.to_string())
}

// ── stopping an application ─────────────────────────────────────────────────

pub(super) fn kill(ctx: &Ctx, query: &str, force: bool, allow_system: bool) -> bool {
    let p = &ctx.printer;

    // A number refers to the name shown by the last `detox ram`.
    let Some(query) = target_query(p, query) else {
        return false;
    };

    let snapshot = memory_snapshot(ctx, true);
    let Some(group) = locate(p, &snapshot, &query) else {
        return false;
    };

    if group.system && !allow_system {
        p.error(format!(
            "{} is a {} component — pass --system to stop it anyway.",
            group.name,
            crate::sys::OS
        ));
        return false;
    }

    let ancestors = ram::own_ancestors(&snapshot.groups);
    let suicidal = group
        .processes
        .iter()
        .any(|process| ancestors.contains(&process.pid));

    if !ctx.json {
        p.heading(&format!(
            "{} — {} processes, {}",
            group.name,
            group.processes.len(),
            format::size(group.bytes)
        ));
        for process in group.processes.iter().take(8) {
            p.info(format!(
                "  {:>10}  {}",
                format::size(process.bytes),
                p.dim(&format!("{} [{}]", process.name, process.pid))
            ));
        }
        if group.processes.len() > 8 {
            p.info(p.dim(&format!(
                "  … and {} smaller processes",
                group.processes.len() - 8
            )));
        }
    }

    if suicidal {
        p.warn("this group holds the terminal running detox: the command will be cut short too.");
    }
    if force {
        p.warn(if cfg!(windows) {
            "--force ends it at once: applications get no chance to save."
        } else {
            "SIGKILL: applications get no chance to save."
        });
    }

    if !ctx.confirm(&format!(
        "Stop {} ({} processes)?",
        group.name,
        group.processes.len()
    )) {
        if !ctx.json {
            p.cancelled();
        }
        return false;
    }

    let report = ram::kill(group, force, ctx.dry_run);

    if ctx.json {
        emit(json!({ "dry_run": ctx.dry_run, "result": report }));
        return report.survived.is_empty() && report.errors.is_empty();
    }

    p.info("");
    if report.terminated.is_empty() {
        p.error(format!("{} — no process stopped", report.group));
    } else {
        let summary = format!(
            "{} — {} process(es) stopped, {} freed",
            report.group,
            report.terminated.len(),
            format::size(report.bytes)
        );
        if ctx.dry_run {
            p.success(format!("{summary} [dry run]"));
        } else {
            p.success(summary);
        }
    }

    for error in &report.errors {
        p.item(p.dim(error));
    }
    if !report.survived.is_empty() {
        p.warn(format!(
            "{} process(es) still alive: {} — try again with --force",
            report.survived.len(),
            report
                .survived
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    report.errors.is_empty() && report.survived.is_empty() && !report.terminated.is_empty()
}
