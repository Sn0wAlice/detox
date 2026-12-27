//! `apps` and `files`: inventory, downloads, build residue.

use super::*;

// ── applications and large files ────────────────────────────────────────────

#[cfg(not(windows))]
pub(super) fn apps(ctx: &Ctx, top: usize, unused: Option<u64>) -> bool {
    let bundles = scan::application_bundles();
    let opened = match unused {
        Some(_) => scan::days_since_used(&bundles),
        None => vec![None; bundles.len()],
    };
    let bundles: Vec<(PathBuf, Option<u64>)> = bundles.into_iter().zip(opened).collect();
    let progress = std::sync::Mutex::new(ctx.printer.bar("Measuring", bundles.len()));

    let mut apps: Vec<scan::Entry> = par::map(
        &bundles,
        |(bundle, opened)| {
            let mut entry = scan::measure_application(bundle);
            // Size alone says which application is big. Size next to the last
            // time it was opened says which one to actually remove.
            if unused.is_some() {
                let (days, evidence) = scan::application_last_use(bundle, *opened);
                entry.unused_days = Some(days);
                entry.evidence = Some(evidence);
            }
            entry
        },
        |_, (bundle, _)| {
            if let Ok(mut bar) = progress.lock() {
                bar.advance(&scan::app_name(bundle));
            }
        },
    );
    if let Ok(mut bar) = progress.lock() {
        bar.finish();
    }

    if let Some(days) = unused {
        // Only what is known to be idle. An application nothing can date is
        // not thereby unused, and listing it as such is how this filter
        // proposed deleting things its owner opens every month.
        apps.retain(|app| app.unused_days.is_some_and(|used| used >= days));
    }
    apps.sort_by_key(|app| std::cmp::Reverse(app.bytes));
    let shown = take(&apps, top);

    if ctx.json {
        emit(json!({ "total": scan::total(&apps), "count": apps.len(), "apps": shown }));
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
        format::size(scan::total(&apps))
    ));
    for app in shown {
        // The wording carries the evidence: "opened" is Spotlight's own
        // record, "active" is the application's files having been written,
        // and the last one is an absence rather than a finding.
        let note = match (app.unused_days, app.evidence) {
            (Some(days), Some(scan::Evidence::Launch)) => {
                p.dim(&format!("last opened {days}d ago"))
            }
            (Some(days), Some(scan::Evidence::Traces)) => {
                p.dim(&format!("last active {days}d ago"))
            }
            (Some(days), Some(scan::Evidence::Install)) => {
                p.dim(&format!("no trace of use, installed {days}d ago"))
            }
            _ => String::new(),
        };
        p.info(
            format!(
                "  {:>10}  {:<34} {}",
                format::size(app.bytes),
                app.name,
                note
            )
            .trim_end(),
        );
    }
    if shown.len() < apps.len() {
        p.info(p.dim(&format!("  … and {} more", apps.len() - shown.len())));
    }
    if unused.is_some() && apps.is_empty() {
        p.item(p.dim("everything installed shows use more recently than that"));
    }
    if unused.is_none() {
        p.info("");
        p.info(p.dim("  detox apps --unused 90   only those you have not opened in 90 days"));
        p.info(p.dim("  detox uninstall <name>   removes one, leftovers included"));
    } else if !apps.is_empty() {
        p.info("");
        p.info(p.dim("  detox uninstall <name>   removes one, leftovers included"));
    }
    true
}

// ── dormant downloads ───────────────────────────────────────────────────────

fn downloads_dir() -> PathBuf {
    #[cfg(target_os = "linux")]
    return crate::task::linux::user_dir("DOWNLOAD", "Downloads");
    // Windows lets it be moved anywhere.
    #[cfg(windows)]
    return crate::sys::win::known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_Downloads)
        .unwrap_or_else(|| fsx::home_join("Downloads"));
    #[cfg(target_os = "macos")]
    fsx::home_join("Downloads")
}

pub(super) fn downloads(
    ctx: &Ctx,
    older_than: u64,
    path: Option<PathBuf>,
    all_types: bool,
    clean: bool,
    top: usize,
) -> bool {
    let p = &ctx.printer;
    let root = path.unwrap_or_else(downloads_dir);

    if !root.is_dir() {
        p.error(format!("{} is not a directory", root.display()));
        return false;
    }

    let progress = std::sync::Mutex::new(p.spinner(if cfg!(target_os = "macos") {
        "Asking Spotlight"
    } else {
        "Reading dates"
    }));
    let mut found = scan::dormant(&root, older_than, !all_types, &|seen, path| {
        if let Ok(mut bar) = progress.lock() {
            bar.done_count(seen);
            bar.tick(&format::tilde(path));
        }
    });
    if let Ok(mut bar) = progress.lock() {
        bar.finish();
    }

    found.retain(|entry| !ctx.config.exclude.blocks(&entry.path));
    let total = scan::total(&found);

    if !clean {
        let shown = take(&found, top);
        if ctx.json {
            emit(json!({
                "root": root,
                "older_than_days": older_than,
                "count": found.len(),
                "total": total,
                "files": shown,
            }));
            return true;
        }

        p.heading(&format!(
            "In {}, untouched for {} day(s) ({} — {})",
            format::tilde(&root),
            older_than,
            found.len(),
            format::size(total)
        ));
        if found.is_empty() {
            p.item(p.dim("nothing has been sitting there that long"));
            return true;
        }
        for (index, entry) in shown.iter().enumerate() {
            render_dormant(p, index + 1, entry);
        }
        if shown.len() < found.len() {
            p.info(p.dim(&format!("  … and {} more", found.len() - shown.len())));
        }
        p.info("");
        let mut command = "detox files downloads".to_string();
        if older_than != 180 {
            command.push_str(&format!(" -o {older_than}"));
        }
        if root != downloads_dir() {
            command.push_str(&format!(" -p '{}'", root.display()));
        }
        if all_types {
            command.push_str(" --all");
        }
        p.info(p.dim(&format!("  {command} --clean -n   preview the removal")));
        p.info(p.dim(&format!("  {command} --clean      removes them")));
        return true;
    }

    if found.is_empty() {
        if ctx.json {
            emit(json!({ "removed": [], "freed": 0 }));
        } else {
            p.skipped("Nothing dormant to remove.");
        }
        return true;
    }

    if !ctx.json && !ctx.interactive() {
        p.heading(&format!(
            "{} file(s), {} — untouched for {} day(s)",
            found.len(),
            format::size(total),
            older_than
        ));
        for (index, entry) in found.iter().take(LISTED).enumerate() {
            render_dormant(p, index + 1, entry);
        }
    }

    let title = format!(
        "Downloads to remove — {} file(s), {}, untouched for {} day(s)",
        found.len(),
        format::size(total),
        older_than
    );
    if !pick(ctx, &title, &mut found, true, |entry| {
        let age = entry
            .unused_days
            .map_or("never opened".into(), |d| format!("{d}d"));
        Row::new(
            &entry.name,
            format!("{:>9}  {age}", format::size(entry.bytes)),
        )
        .sized(entry.bytes)
    }) {
        p.cancelled();
        return false;
    }
    if found.is_empty() {
        p.info("Nothing selected.");
        return true;
    }
    let total = scan::total(&found);

    let disposal = ctx.disposal();
    if !ctx.confirm(&format!(
        "Remove {} file(s) ({})?",
        found.len(),
        format::size(total)
    )) {
        if !ctx.json {
            p.cancelled();
        }
        return false;
    }
    if disposal == Disposal::Purge
        && !ctx.confirm_final(
            "These are your downloads, and this cannot be undone.",
            "delete forever",
        )
    {
        if !ctx.json {
            p.cancelled();
        }
        return false;
    }

    let paths: Vec<PathBuf> = found.iter().map(|entry| entry.path.clone()).collect();
    let removal = fsx::remove_entries(&paths, &ctx.policy());
    record_run(ctx, "files downloads --clean", disposal, &removal);

    if ctx.json {
        emit(json!({
            "dry_run": ctx.dry_run,
            "disposal": disposal,
            "freed": removal.freed,
            "trashed": removal.trashed,
            "removed": removal.removed,
        }));
        return removal.errors.is_empty();
    }

    p.info("");
    p.success(format!("{} file(s) removed", removal.removed));
    for error in removal.errors.iter().take(5) {
        p.error(error);
    }
    render_disposal(ctx, removal.freed, removal.trashed);
    removal.errors.is_empty()
}

pub(super) fn render_dormant(p: &Printer, number: usize, entry: &scan::Entry) {
    let age = match entry.unused_days {
        Some(days) => format!("{days}d"),
        None => "never".to_string(),
    };
    p.info(format!(
        "  {:>3}. {:>10}  {:<48} {}",
        number,
        format::size(entry.bytes),
        format::truncate_start(&entry.name, 48),
        p.dim(&age)
    ));
}

pub(super) fn large_files(
    ctx: &Ctx,
    min: u64,
    top: usize,
    path: Option<PathBuf>,
    depth: usize,
) -> bool {
    let root = path.unwrap_or_else(fsx::home);
    if !root.is_dir() {
        ctx.printer
            .error(format!("{} is not a directory", root.display()));
        return false;
    }

    // The walk is threaded now, so the one-line progress needs a lock.
    let progress = std::sync::Mutex::new(ctx.printer.spinner("Scanning"));
    let files = scan::large_files(&root, min, depth, &|seen, path| {
        if let Ok(mut bar) = progress.lock() {
            bar.done_count(seen);
            bar.tick(&format::tilde(path));
        }
    });
    if let Ok(mut bar) = progress.lock() {
        bar.finish();
    }

    let shown = take(&files, top);

    if ctx.json {
        emit(json!({
            "root": root,
            "min_size": min,
            "count": files.len(),
            "total": scan::total(&files),
            "files": shown,
        }));
        return true;
    }

    let p = &ctx.printer;
    p.heading(&format!(
        "Files ≥ {} in {} ({} — {})",
        format::size(min),
        format::tilde(&root),
        files.len(),
        format::size(scan::total(&files))
    ));
    if files.is_empty() {
        p.item(p.dim("no file is that big — try --min 100M or a deeper --depth"));
        return true;
    }
    for file in shown {
        p.info(format!("  {:>10}  {}", format::size(file.bytes), file.name));
    }
    if shown.len() < files.len() {
        p.info(p.dim(&format!("  … and {} more", files.len() - shown.len())));
    }
    p.info("");
    p.info(p.dim("  --min 100M / --path <dir>   widen or narrow the search"));
    p.info(p.dim("  detox files downloads       old installers and archives"));
    p.info(p.dim("  detox files dev             build residue of your projects"));
    true
}

// ── build residue ───────────────────────────────────────────────────────────

pub(super) fn dev_residue(
    ctx: &Ctx,
    filter: &DevFilter,
    top: usize,
    remove: Option<bool>,
    take_all: bool,
) -> bool {
    let p = &ctx.printer;
    let root = filter.path.clone().unwrap_or_else(fsx::home);

    if !root.is_dir() {
        p.error(format!("{} is not a directory", root.display()));
        return false;
    }

    let unknown: Vec<&str> = filter
        .lang
        .iter()
        .map(String::as_str)
        .filter(|wanted| {
            !dev::languages()
                .iter()
                .any(|known| known.eq_ignore_ascii_case(wanted))
        })
        .collect();
    if !unknown.is_empty() {
        p.error(format!(
            "unknown language: {} — known: {}",
            unknown.join(", "),
            dev::languages().join(", ")
        ));
        return false;
    }

    let criteria = dev::Filter {
        root: root.clone(),
        max_depth: filter.depth,
        min_age_days: filter.older_than,
        languages: filter.lang.clone(),
    };

    let walk = std::sync::Mutex::new((p.spinner("Looking for projects"), 0usize));
    let mut residue = dev::candidates(&criteria, &|dir| {
        if let Ok(mut walk) = walk.lock() {
            walk.1 += 1;
            let seen = walk.1;
            walk.0.done_count(seen);
            walk.0.tick(&format::tilde(dir));
        }
    });
    if let Ok(mut walk) = walk.lock() {
        walk.0.finish();
    }

    let mut sizing = p.bar("Measuring", residue.len());
    for entry in &mut residue {
        sizing.tick(&format::tilde(&entry.project));
        dev::measure(entry);
        sizing.advance(&format::tilde(&entry.project));
    }
    sizing.finish();
    residue.sort_by_key(|entry| std::cmp::Reverse(entry.bytes));

    // Protected paths never reach the list, so they can never be picked by a
    // careless `--yes` either.
    let before = residue.len();
    residue.retain(|entry| !ctx.config.exclude.blocks(&entry.path));
    let protected = before - residue.len();
    if protected > 0 && !ctx.json {
        p.info(p.dim(&format!(
            "  {protected} director{} protected by your exclusions",
            if protected == 1 { "y" } else { "ies" }
        )));
    }

    let total = dev::total(&residue);

    let Some(native) = remove else {
        let shown = take(&residue, top);

        if ctx.json {
            emit(json!({
                "root": root,
                "older_than_days": filter.older_than,
                "count": residue.len(),
                "total": total,
                "residue": shown,
            }));
            return true;
        }

        p.heading(&format!(
            "Build residue in {} — untouched for {} day(s) ({} director{}, {})",
            format::tilde(&root),
            filter.older_than,
            residue.len(),
            if residue.len() == 1 { "y" } else { "ies" },
            format::size(total)
        ));
        if residue.is_empty() {
            p.item(p.dim("nothing to reclaim"));
            return true;
        }
        for entry in shown {
            render_residue(p, entry);
        }
        if shown.len() < residue.len() {
            p.info(p.dim(&format!(
                "  … and {} smaller director{}",
                residue.len() - shown.len(),
                if residue.len() - shown.len() == 1 {
                    "y"
                } else {
                    "ies"
                }
            )));
        }
        p.info("");
        p.info(p.dim(&format!(
            "  detox files clean{}   removes them (your next build rebuilds them)",
            filter.args()
        )));
        return true;
    };

    if residue.is_empty() {
        if ctx.json {
            emit(json!({ "removed": [], "freed": 0 }));
        } else {
            p.info("");
            p.skipped("No build residue to remove.");
        }
        return true;
    }

    if !ctx.json && !ctx.interactive() {
        p.heading(&format!(
            "{} regenerable director{}, {} — untouched for {} day(s)",
            residue.len(),
            if residue.len() == 1 { "y" } else { "ies" },
            format::size(total),
            filter.older_than
        ));
        for (index, entry) in residue.iter().take(LISTED).enumerate() {
            render_numbered_residue(p, index + 1, entry);
            if native && let Some(command) = dev::planned_command(entry) {
                p.item(p.dim(&format!("via {command}")));
            }
        }
        if residue.len() > LISTED {
            p.info(p.dim(&format!("  … and {} more", residue.len() - LISTED)));
        }
    }

    // One project out of the fifty is the one you go back to tomorrow.
    // Removing all or nothing was the only option before this.
    let title = format!(
        "Untick what to keep — {} director{}, {}",
        residue.len(),
        if residue.len() == 1 { "y" } else { "ies" },
        format::size(total)
    );
    if !take_all && !pick(ctx, &title, &mut residue, true, residue_row) {
        if !ctx.json {
            p.cancelled();
        }
        return false;
    }
    if residue.is_empty() {
        if !ctx.json {
            p.info("Nothing left to remove.");
        }
        return true;
    }
    let total = dev::total(&residue);

    let disposal = ctx.disposal();
    if !ctx.confirm(&format!(
        "Remove {} director{} ({})?",
        residue.len(),
        if residue.len() == 1 { "y" } else { "ies" },
        format::size(total)
    )) {
        if !ctx.json {
            p.cancelled();
        }
        return false;
    }

    if disposal == Disposal::Purge
        && !ctx.confirm_final(
            "This cannot be undone — nothing goes to the trash.",
            "delete forever",
        )
    {
        if !ctx.json {
            p.cancelled();
        }
        return false;
    }

    let mut progress = p.bar("Removing", residue.len());
    let removed: Vec<dev::Removed> = residue
        .iter()
        .map(|entry| {
            progress.tick(&format::tilde(&entry.project));
            let outcome = dev::remove_one(entry, native, ctx);
            progress.advance(&format::tilde(&entry.project));
            outcome
        })
        .collect();
    progress.finish();

    let accounted: u64 = removed.iter().map(|entry| entry.bytes).sum();
    let trashed: u64 = removed.iter().map(|entry| entry.trashed).sum();
    let freed = accounted.saturating_sub(trashed);
    let failed = removed.iter().filter(|entry| entry.error.is_some()).count();

    let mut removal = fsx::Removal {
        freed,
        trashed,
        removed: removed.len() - failed,
        ..Default::default()
    };
    for entry in &removed {
        removal.moves.extend(entry.moves.iter().cloned());
    }
    record_run(ctx, "files clean", disposal, &removal);

    if ctx.json {
        emit(json!({
            "dry_run": ctx.dry_run,
            "disposal": disposal,
            "freed": freed,
            "trashed": trashed,
            "removed": removed,
        }));
        return failed == 0;
    }

    p.info("");
    let summary = format!(
        "{} director{} removed",
        removed.len() - failed,
        if removed.len() - failed == 1 {
            "y"
        } else {
            "ies"
        }
    );
    if ctx.dry_run {
        p.success(format!("{summary} [dry run]"));
    } else {
        p.success(summary);
    }

    for entry in &removed {
        let detail = match (&entry.command, entry.method) {
            (Some(command), dev::Method::Toolchain) => command.clone(),
            (Some(command), dev::Method::ToolchainThenRemoved) => {
                format!("{command}, then removed the leftovers")
            }
            _ => continue,
        };
        p.item(p.dim(&format!("{} — {detail}", format::tilde(&entry.path))));
    }
    for entry in removed.iter().filter(|entry| entry.error.is_some()) {
        p.error(format!(
            "{}: {}",
            format::tilde(&entry.path),
            entry.error.clone().unwrap_or_default()
        ));
    }

    // Where those bytes actually went, and how to change your mind.
    render_disposal(ctx, freed, trashed);
    failed == 0
}

/// How many directories are listed before the tail is summarised.
pub(super) const LISTED: usize = 50;

pub(super) fn render_numbered_residue(p: &Printer, number: usize, residue: &dev::Residue) {
    p.info(format!(
        "  {:>3}. {:>10}  {:<16} {:<40} {}",
        number,
        format::size(residue.bytes),
        residue.kind,
        format::truncate_start(&format::tilde(&residue.project), 40),
        p.dim(&format!("{} · {}d", residue.language, residue.age_days))
    ));
}

/// Lets the user untick entries before anything is removed.
///
/// Every entry starts ticked when `ticked`. Returns `false` when cancelled.
/// Scripted runs (`--yes`, `--json`, no terminal) keep the list as it is.
pub(super) fn pick<T>(
    ctx: &Ctx,
    title: &str,
    items: &mut Vec<T>,
    ticked: bool,
    row: impl Fn(&T) -> Row,
) -> bool {
    if !ctx.interactive() || items.is_empty() {
        return true;
    }
    let rows: Vec<Row> = items.iter().map(row).collect();
    let Some(state) = tui::checklist(
        title,
        &rows,
        vec![ticked; rows.len()],
        ctx.printer.colored(),
    ) else {
        return false;
    };
    let mut state = state.into_iter();
    items.retain(|_| state.next().unwrap_or(false));
    true
}

pub(super) fn residue_row(residue: &dev::Residue) -> Row {
    Row::new(
        format::truncate_start(&format::tilde(&residue.project), 48),
        format!(
            "{:>9}  {} · {} · {}d",
            format::size(residue.bytes),
            residue.kind,
            residue.language,
            residue.age_days
        ),
    )
    .sized(residue.bytes)
}

pub(super) fn render_residue(p: &Printer, residue: &dev::Residue) {
    p.info(format!(
        "  {:>10}  {:<16} {:<40} {}",
        format::size(residue.bytes),
        residue.kind,
        format::truncate_start(&format::tilde(&residue.project), 40),
        p.dim(&format!("{} · {}d", residue.language, residue.age_days))
    ));
}
