//! `scan` and `clean`.

use super::*;

// ── scan ────────────────────────────────────────────────────────────────────

pub(super) fn render_measure(p: &Printer, measure: &clean::Measure) {
    if let Some(reason) = &measure.unavailable {
        p.info(format!(
            "  {:<28} {}",
            measure.label,
            p.dim(&format!("— {reason}"))
        ));
        return;
    }

    // What it costs to lose it matters as much as how big it is.
    let mut detail = format!("{} item(s) · {}", measure.items, measure.risk.label());
    if measure.denied > 0 {
        detail.push_str(&format!(" · {} unreadable", measure.denied));
    }

    p.info(format!(
        "  {:<28} {:>10}  {}",
        measure.label,
        format::size(measure.bytes),
        p.dim(&detail)
    ));
}

/// Names the applications whose cache is about to be pulled from under them.
pub(super) fn warn_running_apps(ctx: &Ctx, targets: &[Target]) {
    if ctx.json || ctx.yes || ctx.dry_run {
        return;
    }

    let mut progress = ctx.printer.spinner("Checking what is running");
    progress.tick("ps, top");
    let running = clean::running_conflicts(targets);
    progress.finish();

    if running.is_empty() {
        return;
    }
    ctx.printer.warn(format!(
        "{} running application(s) will lose their cache: {}",
        running.len(),
        format::truncate(&running.join(", "), 60)
    ));
    ctx.printer
        .warn("quit them first if you would rather not find out what that does.");
}

/// Says so, once, when macOS is hiding part of what was asked for.
pub(super) fn warn_missing_access(ctx: &Ctx, targets: &[Target]) {
    if ctx.json || !targets.iter().any(|t| t.needs_full_disk_access()) {
        return;
    }
    if fsx::has_full_disk_access() {
        return;
    }
    ctx.printer.warn(format!(
        "some of these targets are unreadable without {} — {}",
        if cfg!(windows) {
            "administrator rights"
        } else {
            "Full Disk Access"
        },
        fsx::full_disk_access_hint()
    ));
}

/// Sorts a scan so the safest and biggest wins come first.
pub(super) fn by_value(measures: &mut [clean::Measure]) {
    measures.sort_by(|a, b| a.risk.cmp(&b.risk).then_with(|| b.bytes.cmp(&a.bytes)));
}

pub(super) fn scan_targets(ctx: &Ctx, targets: Vec<Target>) -> bool {
    warn_missing_access(ctx, &targets);

    let mut measures = measure_targets(ctx, &targets);
    let total: u64 = measures.iter().map(|measure| measure.bytes).sum();
    let denied: usize = measures.iter().map(|measure| measure.denied).sum();
    by_value(&mut measures);

    if ctx.json {
        emit(json!({
            "total": total,
            "unreadable": denied,
            "targets": measures,
        }));
        return true;
    }

    let p = &ctx.printer;
    p.heading("Reclaimable space");
    for measure in &measures {
        render_measure(p, measure);
    }
    p.info(p.bold(&format!("  {:<28} {:>10}", "Total", format::size(total))));

    if denied > 0 {
        p.warn(format!(
            "{denied} director{} could not be read — {}",
            if denied == 1 { "y" } else { "ies" },
            fsx::full_disk_access_hint()
        ));
    }
    render_next_clean(p, &measures);
    true
}

/// Turns a scan into the command that acts on it, so nobody has to retype
/// target names. Your own data is left out: that one has to be asked for.
pub(super) fn render_next_clean(p: &Printer, measures: &[clean::Measure]) {
    let worth: Vec<&str> = measures
        .iter()
        .filter(|m| m.bytes > 0 && m.unavailable.is_none() && m.risk != clean::Risk::Data)
        .map(|m| m.target.slug())
        .collect();
    let data: Vec<&str> = measures
        .iter()
        .filter(|m| m.bytes > 0 && m.risk == clean::Risk::Data)
        .map(|m| m.target.slug())
        .collect();

    p.info("");
    if worth.is_empty() && data.is_empty() {
        // "Nothing" would be a guess when part of it could not be read.
        if measures.iter().all(|m| m.unavailable.is_none()) {
            p.info(p.dim("  Nothing worth cleaning here."));
        }
        return;
    }
    if !worth.is_empty() {
        let command = format!("detox clean {}", worth.join(" "));
        p.info(p.dim("  Next:"));
        p.info(format!(
            "  {}  {}",
            p.accent(&format!("{command} -n")),
            p.dim("preview, touches nothing")
        ));
        p.info(format!(
            "  {}     {}",
            p.accent(&command),
            p.dim(
                if worth
                    .iter()
                    .any(|t| ["sys-packages", "journal"].contains(t))
                {
                    "to the trash; sys-packages and journal for good, as root"
                } else {
                    "to the trash, undoable with detox undo"
                }
            )
        ));
    }
    if !data.is_empty() {
        p.info(p.dim(&format!(
            "  {} hold your own data — name them explicitly if you mean it",
            data.join(", ")
        )));
    }
}

// ── clean ───────────────────────────────────────────────────────────────────

/// Second gate, for what the first `y` should not be enough to authorise.
///
/// Moving a cache to the trash is reversible and stops at one question.
/// Emptying the trash, or running with `--purge`, does not.
pub(super) fn second_gate(ctx: &Ctx, targets: &[Target], disposal: Disposal) -> bool {
    let irreversible: Vec<&str> = targets
        .iter()
        .filter(|target| target.is_irreversible(disposal))
        .map(|target| target.slug())
        .collect();

    if !irreversible.is_empty() {
        return ctx.confirm_final(
            &format!(
                "This cannot be undone — nothing goes to the trash: {}.",
                irreversible.join(", ")
            ),
            "delete forever",
        );
    }

    let data: Vec<&str> = targets
        .iter()
        .filter(|target| target.risk() == clean::Risk::Data)
        .map(|target| target.slug())
        .collect();

    if !data.is_empty() {
        return ctx.confirm_final(
            &format!("These hold your own data, not cache: {}.", data.join(", ")),
            "delete",
        );
    }

    true
}

/// Writes what just happened to the journal, so it can be read back — and,
/// when it went to the trash, undone.
pub(super) fn record_run(ctx: &Ctx, command: &str, disposal: Disposal, removal: &fsx::Removal) {
    if ctx.dry_run {
        return;
    }
    match journal::record(command, disposal, removal) {
        Ok(Some(path)) => {
            if !ctx.json {
                ctx.printer.info(
                    ctx.printer
                        .dim(&format!("  journal: {}", format::tilde(&path))),
                );
            }
        }
        Ok(None) => {}
        Err(err) => ctx
            .printer
            .warn(format!("the journal could not be written: {err}")),
    }
}

/// The closing lines of any command that removed something.
pub(super) fn render_disposal(ctx: &Ctx, freed: u64, trashed: u64) {
    let p = &ctx.printer;
    p.info("");

    if freed > 0 || trashed == 0 {
        p.info(format!(
            "  {} {}",
            if ctx.dry_run {
                "Reclaimable:"
            } else {
                "Freed:"
            },
            p.accent(&format::size(freed))
        ));
    }

    if trashed > 0 {
        p.info(format!(
            "  {} {}",
            if ctx.dry_run {
                "To the trash:"
            } else {
                "Moved to trash:"
            },
            p.accent(&format::size(trashed))
        ));
        // Saying "freed" here would be a lie: the blocks are still allocated.
        p.info(p.dim("  Still on disk until the trash is emptied — detox clean trash"));
        if !ctx.dry_run {
            p.info(p.dim("  Changed your mind? detox undo"));
        }
    }
}

pub(super) fn clean_targets(ctx: &Ctx, targets: Vec<Target>) -> bool {
    warn_missing_access(ctx, &targets);
    warn_running_apps(ctx, &targets);

    let labels: Vec<&str> = targets.iter().map(|target| target.slug()).collect();
    let disposal = ctx.disposal();

    if !ctx.confirm(&format!("Clean: {}?", labels.join(", ")))
        || !second_gate(ctx, &targets, disposal)
    {
        if !ctx.json {
            ctx.printer.cancelled();
        }
        return false;
    }

    let before = (!ctx.dry_run).then(|| machine::free_space("/")).flatten();

    // Sizes a scan measured moments ago, when they are still true.
    let known = sizes::load();
    if !known.is_empty() && !ctx.json {
        ctx.printer
            .info(ctx.printer.dim("  reusing the sizes from your last scan"));
    }

    let mut progress = ctx.printer.bar("Cleaning", targets.len());
    let results: Vec<clean::Cleaned> = targets
        .iter()
        .map(|&target| {
            progress.tick(target.label());
            let cleaned = clean::clean(target, ctx, &known);
            progress.advance(target.label());
            cleaned
        })
        .collect();
    progress.finish();

    let freed: u64 = results.iter().map(|result| result.freed).sum();
    let trashed: u64 = results.iter().map(|result| result.trashed).sum();
    let excluded: usize = results.iter().map(|result| result.excluded).sum();
    let failed = results.iter().any(|result| result.status.is_failure());

    let mut removal = fsx::Removal {
        freed,
        trashed,
        removed: results.iter().map(|result| result.removed).sum(),
        ..Default::default()
    };
    for result in &results {
        removal.moves.extend(result.moves.iter().cloned());
    }
    record_run(
        ctx,
        &format!("clean {}", labels.join(" ")),
        disposal,
        &removal,
    );

    if ctx.json {
        emit(json!({
            "dry_run": ctx.dry_run,
            "disposal": disposal,
            "freed": freed,
            "trashed": trashed,
            "excluded": excluded,
            "results": results,
        }));
        return !failed;
    }

    let p = &ctx.printer;
    p.heading(if ctx.dry_run {
        "Cleanup (dry run)"
    } else {
        "Cleanup"
    });

    for result in &results {
        if result.status == Status::Skipped {
            let reason = result.messages.first().cloned().unwrap_or_default();
            p.skipped(format!(
                "{} {}",
                result.label,
                p.dim(&format!("— {reason}"))
            ));
            continue;
        }

        let details = if result.removed > 0 {
            p.dim(&format!("{} item(s)", result.removed))
        } else {
            String::new()
        };
        let headline = format!(
            "{:<28} {:>10}  {}",
            result.label,
            format::size(result.total()),
            details
        );
        let headline = headline.trim_end().to_string();

        match result.status {
            Status::Failed => p.error(headline),
            _ => p.success(headline),
        }
        for message in &result.messages {
            p.item(p.dim(message));
        }
    }

    render_disposal(ctx, freed, trashed);
    if excluded > 0 {
        p.info(p.dim(&format!(
            "  {excluded} item(s) protected by your exclusions"
        )));
    }
    render_disk_delta(ctx, before, removal.total());
    !failed
}

/// What the disk actually gave back, next to what was announced.
///
/// This is the line that keeps the rest of the tool honest: a measurement bug,
/// an APFS clone or purgeable space all show up here as a gap, instead of
/// hiding behind a confident total.
pub(super) fn render_disk_delta(ctx: &Ctx, before: Option<u64>, announced: u64) {
    let Some(before) = before else {
        return;
    };
    if announced == 0 {
        return;
    }
    let Some(after) = machine::free_space("/") else {
        return;
    };

    let gained = after.saturating_sub(before);
    let lost = before.saturating_sub(after);
    let delta = if lost > gained {
        format!("-{}", format::size(lost))
    } else {
        format!("+{}", format::size(gained))
    };

    ctx.printer.info(ctx.printer.dim(&format!(
        "  Disk free: {delta} — measured on a live machine, so it is indicative"
    )));
}
