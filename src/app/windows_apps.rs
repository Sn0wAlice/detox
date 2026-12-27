//! `apps` and `uninstall` on Windows, where an application is what its
//! installer declared, and only that installer knows how to take it away.

use super::*;
use crate::task::windows::apps::{self as programs, App};

pub(super) fn apps(ctx: &Ctx, top: usize, unused: Option<u64>) -> bool {
    let found = programs::list();
    let launches = unused.map(|_| programs::launches());
    let progress = std::sync::Mutex::new(ctx.printer.bar("Measuring", found.len()));
    let mut apps: Vec<App> = par::map(
        &found,
        |app| {
            let mut app = app.clone();
            programs::measure(&mut app);
            if let Some(launches) = &launches {
                programs::date(&mut app, launches);
            }
            app
        },
        |_, app| {
            if let Ok(mut bar) = progress.lock() {
                bar.advance(&app.name);
            }
        },
    );
    if let Ok(mut bar) = progress.lock() {
        bar.finish();
    }
    let undated = apps.iter().filter(|app| app.unused_days.is_none()).count();
    if let Some(days) = unused {
        apps.retain(|app| app.unused_days.is_some_and(|used| used >= days));
    }
    apps.sort_by_key(|app| std::cmp::Reverse(app.bytes));
    let total: u64 = apps.iter().filter_map(|app| app.bytes).sum();
    let unknown = apps.iter().filter(|app| app.bytes.is_none()).count();
    let shown = take(&apps, top);

    if ctx.json {
        emit(json!({
            "total": total,
            "count": apps.len(),
            "unknown_size": unknown,
            "apps": shown,
        }));
        return true;
    }

    let p = &ctx.printer;
    p.heading(&format!(
        "{} ({} — {})",
        match unused {
            Some(days) => format!("Applications untouched for {days} day(s)"),
            None => "Applications".to_string(),
        },
        apps.len(),
        format::size(total)
    ));
    for app in shown {
        let mut notes = Vec::new();
        match (app.unused_days, app.evidence) {
            (Some(days), Some(scan::Evidence::Launch)) => {
                notes.push(format!("last opened {days}d ago"));
            }
            (Some(days), Some(scan::Evidence::Traces)) => {
                notes.push(format!("last active {days}d ago"));
            }
            (Some(days), _) => notes.push(format!("no trace of use, installed {days}d ago")),
            _ => {}
        }
        if app.bytes.is_some() && !app.measured {
            notes.push("size declared by its installer".to_string());
        }
        if app.store {
            notes.push("Store".to_string());
        }
        p.info(
            format!(
                "  {:>10}  {:<44} {}",
                app.bytes
                    .map_or_else(|| "unknown".to_string(), format::size),
                format::truncate(&app.name, 44),
                p.dim(&notes.join(" · "))
            )
            .trim_end(),
        );
    }
    if shown.len() < apps.len() {
        p.info(p.dim(&format!("  … and {} more", apps.len() - shown.len())));
    }
    if unknown > 0 {
        p.info(p.dim(&format!(
            "  {unknown} say neither where they are nor how big: not in the total"
        )));
    }
    if unused.is_some() {
        if apps.is_empty() {
            p.item(p.dim("everything that can be dated shows use more recently than that"));
        }
        if undated > 0 {
            p.info(p.dim(&format!("  {undated} could not be dated, and are left out")));
        }
    }
    p.info("");
    if unused.is_none() {
        p.info(p.dim("  detox apps --unused 90   only those with no sign of use for 90 days"));
    }
    p.info(p.dim("  detox uninstall <name>   runs its own uninstaller"));
    true
}

/// The application a name refers to, or why it cannot be decided.
fn find(query: &str) -> Result<App, String> {
    let apps = programs::list();
    let query = query.to_lowercase();
    let exact: Vec<&App> = apps
        .iter()
        .filter(|app| app.name.to_lowercase() == query)
        .collect();
    let close: Vec<&App> = apps
        .iter()
        .filter(|app| app.name.to_lowercase().contains(&query))
        .collect();
    match (exact.as_slice(), close.as_slice()) {
        ([only], _) | ([], [only]) => Ok((*only).clone()),
        ([], []) => Err(format!("no application called `{query}`")),
        ([], several) | (several, _) => Err(format!(
            "`{query}` matches {}: {}",
            several.len(),
            several
                .iter()
                .map(|app| format!("{} {}", app.name, app.version).trim().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

pub(super) fn uninstall(ctx: &Ctx, query: &str) -> bool {
    let p = &ctx.printer;
    let mut app = match find(query) {
        Ok(app) => app,
        Err(err) => {
            p.error(err);
            return false;
        }
    };
    let name = app.name.clone();
    let Some(command) = programs::command(&app) else {
        p.error(format!(
            "{name} never told Windows how to uninstall it — see Settings › Apps"
        ));
        return false;
    };
    if let Some(path) = &app.path
        && ctx.config.exclude.blocks(path)
    {
        p.error(format!("{name} is protected by your exclusions"));
        return false;
    }
    let running = programs::running(&app);
    if running > 0 {
        p.error(format!(
            "{name} is running ({running} process(es)) — quit it first"
        ));
        return false;
    }
    programs::measure(&mut app);

    if !ctx.json {
        p.heading(&format!("{name} {}", app.version));
        if !app.publisher.is_empty() {
            p.field("Publisher", &app.publisher);
        }
        p.field(
            "Size",
            match app.bytes {
                Some(bytes) if app.measured => format::size(bytes),
                Some(bytes) => format!("{}, says its installer", format::size(bytes)),
                None => "unknown".to_string(),
            },
        );
        if let Some(path) = &app.path {
            p.field("Folder", format::tilde(path));
        }
        p.field("Runs", &command);
        p.info("");
        p.warn("its own uninstaller decides what goes: detox undo cannot bring it back.");
        if programs::needs_admin(&app) {
            p.info(p.dim("  Windows will ask for administrator rights."));
        }
    }
    if ctx.dry_run {
        if ctx.json {
            emit(json!({ "dry_run": true, "application": app, "command": command }));
        } else {
            p.success(format!("{name} — its uninstaller would run [dry run]"));
        }
        return true;
    }
    if !ctx.confirm(&format!("Uninstall {name}?"))
        || !ctx.confirm_final(&format!("{name} goes for good."), "delete")
    {
        if !ctx.json {
            p.cancelled();
        }
        return false;
    }

    let mut progress = p.spinner("Waiting for its uninstaller");
    progress.tick(&name);
    let result = programs::uninstall(&app);
    // Many copy themselves elsewhere and finish on their own.
    for _ in 0..20 {
        if result.is_err() || !programs::is_installed(&app) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    progress.finish();
    let gone = !programs::is_installed(&app);

    if ctx.json {
        emit(json!({
            "dry_run": false,
            "application": app,
            "removed": gone,
            "error": result.as_ref().err(),
        }));
        return gone;
    }
    match result {
        _ if gone => p.success(format!("{name} uninstalled")),
        Ok(()) => p.warn(format!(
            "{name} is still installed: its uninstaller was cancelled, or is not done yet"
        )),
        Err(err) => p.error(format!("{name}: {err}")),
    }
    gone
}
