//! `uninstall`, `schedule`, `orphans`.

use super::*;

// ── uninstalling ────────────────────────────────────────────────────────────

/// The application bundle a name refers to, or why it cannot be decided.
#[cfg(not(windows))]
pub(super) fn find_bundle(query: &str) -> Result<PathBuf, String> {
    let bundles = scan::application_bundles();
    let name_of = |path: &PathBuf| scan::app_name(path);

    // An exact name wins outright, so `Notes` never drags in `Notes Helper`.
    if let Some(exact) = bundles
        .iter()
        .find(|path| name_of(path).eq_ignore_ascii_case(query))
    {
        return Ok(exact.clone());
    }

    let matches: Vec<&PathBuf> = bundles
        .iter()
        .filter(|path| name_of(path).to_lowercase().contains(&query.to_lowercase()))
        .collect();

    match matches.as_slice() {
        [] => Err(format!("no application called `{query}`")),
        [only] => Ok((*only).clone()),
        several => Err(format!(
            "`{query}` matches {}: {}",
            several.len(),
            several
                .iter()
                .map(|path| name_of(path))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

#[cfg(not(windows))]
pub(super) fn uninstall(ctx: &Ctx, query: &str) -> bool {
    let p = &ctx.printer;

    let bundle = match find_bundle(query) {
        Ok(bundle) => bundle,
        Err(err) => {
            p.error(err);
            return false;
        }
    };
    let name = scan::app_name(&bundle);
    #[cfg(target_os = "linux")]
    if let Some(command) = crate::task::linux_apps::uninstall_command(&bundle) {
        if ctx.json {
            emit(json!({ "application": name, "command": command }));
        }
        p.error(format!(
            "{name} belongs to a package manager, which knows all that goes with it: {command}"
        ));
        return false;
    }

    let Some(bundle_id) = orphans::bundle_id(&bundle) else {
        p.error(format!(
            "{} has no bundle identifier — refusing to guess what belongs to it",
            format::tilde(&bundle)
        ));
        return false;
    };
    // Its settings are the user's, and the bundle itself is sealed by SIP:
    // all an attempt could do is wipe the first and fail on the second.
    if orphans::is_apple(&bundle_id) {
        p.error(format!(
            "{name} is part of macOS — detox never uninstalls Apple applications"
        ));
        return false;
    }

    // Removing an application out from under itself leaves half a process
    // running against files that no longer exist.
    let mut progress = p.spinner("Checking what is running");
    progress.tick(&name);
    let snapshot = ram::snapshot(true);
    progress.finish();

    if let Some(group) = snapshot.groups.iter().find(|group| {
        group.bundle.as_deref() == Some(bundle.as_path())
                // An AppImage runs from its own file.
                || cfg!(target_os = "linux")
                    && (group.processes.iter()).any(|p| std::path::Path::new(&p.path).starts_with(&bundle))
    }) {
        p.error(format!(
            "{} is running ({} process(es)) — quit it first, or: detox kill {}",
            name,
            group.processes.len(),
            name.to_lowercase()
        ));
        return false;
    }

    let mut progress = p.spinner("Looking for what it left around");
    progress.tick(&bundle_id);
    let leftover = orphans::leftovers_of(&bundle_id, &bundle);
    progress.finish();

    let agents: Vec<agents::Agent> = agents::collect()
        .into_iter()
        .filter(|agent| {
            !agent.apple
                && (agent.label == bundle_id || agent.label.starts_with(&format!("{bundle_id}.")))
        })
        .collect();

    let bundle_bytes = fsx::size_of(&bundle);
    let total = bundle_bytes + leftover.bytes;

    if !ctx.json {
        p.heading(&format!("{name} — {}", format::size(total)));
        p.field("Identifier", &bundle_id);
        p.info("");
        p.info(format!(
            "  {:>10}  {:<14} {}",
            format::size(bundle_bytes),
            "application",
            format::tilde(&bundle)
        ));
        for item in &leftover.items {
            p.info(format!(
                "  {:>10}  {:<14} {}",
                format::size(item.bytes),
                item.kind,
                orphans::short(item)
            ));
        }
        for agent in &agents {
            p.info(format!(
                "  {:>10}  {:<14} {}",
                "", "startup agent", agent.label
            ));
        }
    }

    let disposal = ctx.disposal();
    if !ctx.confirm(&format!(
        "Remove {name} and {} other item(s) ({})?",
        leftover.items.len() + agents.len(),
        format::size(total)
    )) {
        if !ctx.json {
            p.cancelled();
        }
        return false;
    }
    if !ctx.confirm_final(
        &format!(
            "{name} and its settings go{}.",
            if disposal == Disposal::Purge {
                " for good"
            } else {
                " to the trash"
            }
        ),
        "delete",
    ) {
        if !ctx.json {
            p.cancelled();
        }
        return false;
    }

    // Unload the agents before their definitions disappear.
    for agent in &agents {
        let _ = agents::apply(agent, Action::Remove, ctx);
    }

    let mut paths = vec![bundle.clone()];
    paths.extend(leftover.items.iter().map(|item| item.path.clone()));
    let removal = fsx::remove_entries(&paths, &ctx.policy());
    record_run(ctx, &format!("uninstall {name}"), disposal, &removal);

    if ctx.json {
        emit(json!({
            "dry_run": ctx.dry_run,
            "application": name,
            "bundle_id": bundle_id,
            "disposal": disposal,
            "freed": removal.freed,
            "trashed": removal.trashed,
            "removed": removal.removed,
            "agents": agents.len(),
        }));
        return removal.errors.is_empty();
    }

    p.info("");
    if ctx.dry_run {
        p.success(format!(
            "{name} — {} item(s) would go [dry run]",
            removal.removed
        ));
        // Nothing was attempted: these are sizes that could not be read.
        if !removal.errors.is_empty() {
            p.warn(format!(
                "{} item(s) could not be measured — {}",
                removal.errors.len(),
                fsx::full_disk_access_hint()
            ));
        }
    } else {
        // `/opt` is root's: a refusal must not read as a success.
        if !cfg!(target_os = "linux") || removal.removed > 0 {
            p.success(format!("{name} removed — {} item(s)", removal.removed));
        }
        for error in removal.errors.iter().take(5) {
            p.error(error);
        }
    }
    render_disposal(ctx, removal.freed, removal.trashed);
    ctx.dry_run || removal.errors.is_empty()
}

// ── scheduling ──────────────────────────────────────────────────────────────

pub(super) fn schedule(
    ctx: &Ctx,
    when: Option<schedule::Cadence>,
    targets: &[TargetArg],
    at: u32,
) -> bool {
    let p = &ctx.printer;

    let Some(cadence) = when else {
        // No verb: just say what is set up.
        let current = schedule::current();
        if ctx.json {
            emit(json!({ "scheduled": current }));
            return true;
        }
        p.heading("Scheduled cleanup");
        match current {
            Some(summary) => {
                p.item(summary);
                p.info("");
                p.info(p.dim(&format!("  {}", format::tilde(&schedule::plist_path()))));
                p.info(p.dim("  detox schedule off   removes it"));
            }
            None => {
                p.item(p.dim("nothing is scheduled"));
                p.info("");
                p.info(p.dim(&format!(
                    "  detox schedule weekly -t {}",
                    if cfg!(windows) {
                        "temp crash-dumps"
                    } else {
                        "cache logs pkg-cache"
                    }
                )));
            }
        }
        return true;
    };

    let chosen = if targets.is_empty() {
        #[cfg(windows)]
        let usual = vec![Target::Temp, Target::CrashDumps];
        #[cfg(not(windows))]
        let usual = vec![Target::Cache, Target::Logs];
        usual
    } else {
        TargetArg::expand(targets)
    };

    if at > 23 {
        p.error("the hour must be between 0 and 23");
        return false;
    }

    let outcome = schedule::apply(cadence, &chosen, at, ctx);
    render_outcomes(ctx, std::slice::from_ref(&outcome))
}

// ── leftovers of uninstalled applications ───────────────────────────────────

pub(super) fn leftovers(ctx: &Ctx, remove: bool, only: &[String], top: usize) -> bool {
    let p = &ctx.printer;

    let mut progress = p.spinner("Reading installed applications");
    let mut seen = 0usize;
    let installed = orphans::installed(&mut |name| {
        seen += 1;
        progress.done_count(seen);
        progress.tick(name);
    });
    progress.finish();

    if installed.is_empty() {
        p.error(if cfg!(target_os = "linux") {
            "neither Flatpak nor Snap lists an application here: there is nothing to compare with, so nothing can be called a leftover"
        } else {
            "not one installed application could be read — refusing to guess what is an orphan"
        });
        return false;
    }

    let mut progress = p.spinner("Looking for leftovers");
    let mut found = 0usize;
    let mut leftovers = orphans::find(&installed, &mut |id| {
        found += 1;
        progress.done_count(found);
        progress.tick(id);
    });
    progress.finish();

    if !only.is_empty() {
        leftovers.retain(|leftover| {
            only.iter()
                .any(|wanted| wanted.eq_ignore_ascii_case(&leftover.bundle_id))
        });
    }

    // Protected paths leave the list entirely, item by item.
    for leftover in &mut leftovers {
        leftover
            .items
            .retain(|item| !ctx.config.exclude.blocks(&item.path));
        leftover.bytes = leftover.items.iter().map(|item| item.bytes).sum();
    }
    leftovers.retain(|leftover| !leftover.items.is_empty());

    let total = orphans::total(&leftovers);

    if !remove {
        let shown = take(&leftovers, top);

        if ctx.json {
            emit(json!({
                "count": leftovers.len(),
                "total": total,
                "installed": installed.len(),
                "leftovers": shown,
            }));
            return true;
        }

        p.heading(&format!(
            "Leftovers of uninstalled applications ({} — {})",
            leftovers.len(),
            format::size(total)
        ));
        if leftovers.is_empty() {
            p.item(p.dim("nothing left behind"));
            return true;
        }
        for (index, leftover) in shown.iter().enumerate() {
            render_leftover(p, index + 1, leftover);
        }
        if shown.len() < leftovers.len() {
            p.info(p.dim(&format!("  … and {} more", leftovers.len() - shown.len())));
        }
        p.info("");
        let [first, second] = if cfg!(target_os = "linux") {
            [
                "  Flatpak and Snap data only: what a distribution package leaves in",
                "  ~/.config says nothing sure about where it came from.",
            ]
        } else {
            [
                if cfg!(windows) {
                    "  Only the data of Store applications says whom it belongs to, so this"
                } else {
                    "  Only directories named after a bundle identifier are matched, so this"
                },
                "  list is short of what is really there — and never guesses.",
            ]
        };
        p.info(p.dim(first));
        p.info(p.dim(second));
        p.info(p.dim(&format!(
            "  detox orphans --clean{}   removes them",
            only.iter().map(|id| format!(" {id}")).collect::<String>()
        )));
        return true;
    }

    if leftovers.is_empty() {
        if ctx.json {
            emit(json!({ "removed": [], "freed": 0 }));
        } else {
            p.skipped("No leftovers to remove.");
        }
        return true;
    }

    if !ctx.json && !ctx.interactive() {
        p.heading(&format!(
            "{} application(s) left {} behind",
            leftovers.len(),
            format::size(total)
        ));
        for (index, leftover) in leftovers.iter().take(LISTED).enumerate() {
            render_leftover(p, index + 1, leftover);
            for item in &leftover.items {
                p.item(p.dim(&format!("    {} — {}", item.kind, orphans::short(item))));
            }
        }
    }

    let title = format!(
        "Leftovers to remove — {} application(s), {}",
        leftovers.len(),
        format::size(total)
    );
    if !pick(ctx, &title, &mut leftovers, true, |leftover| {
        let kinds: Vec<&str> = leftover.items.iter().map(|item| item.kind).collect();
        Row::new(
            &leftover.bundle_id,
            format!("{:>9}  {}", format::size(leftover.bytes), kinds.join(", ")),
        )
        .sized(leftover.bytes)
    }) {
        p.cancelled();
        return false;
    }
    if leftovers.is_empty() {
        p.info("Nothing selected.");
        return true;
    }
    let total = orphans::total(&leftovers);

    let disposal = ctx.disposal();
    if !ctx.confirm(&format!(
        "Remove the leftovers of {} application(s) ({})?",
        leftovers.len(),
        format::size(total)
    )) {
        if !ctx.json {
            p.cancelled();
        }
        return false;
    }

    // Attribution by name is a heuristic, so this gate is asked whichever way
    // the entries are going.
    let warning = if disposal == Disposal::Purge {
        "These are matched by name, and this cannot be undone."
    } else {
        "These are matched by name — check the list above before answering."
    };
    if !ctx.confirm_final(warning, "delete") {
        if !ctx.json {
            p.cancelled();
        }
        return false;
    }

    let policy = ctx.policy();
    let mut progress = p.bar("Removing", leftovers.len());
    let removed: Vec<orphans::Removed> = leftovers
        .iter()
        .map(|leftover| {
            progress.tick(&leftover.bundle_id);
            let outcome = orphans::remove(leftover, &policy);
            progress.advance(&leftover.bundle_id);
            outcome
        })
        .collect();
    progress.finish();

    let freed: u64 = removed.iter().map(|entry| entry.freed).sum();
    let trashed: u64 = removed.iter().map(|entry| entry.trashed).sum();
    let failed = removed.iter().any(|entry| !entry.errors.is_empty());

    let mut removal = fsx::Removal {
        freed,
        trashed,
        removed: removed.iter().map(|entry| entry.items).sum(),
        ..Default::default()
    };
    for entry in &removed {
        removal.moves.extend(entry.moves.iter().cloned());
    }
    record_run(ctx, "orphans --clean", disposal, &removal);

    if ctx.json {
        emit(json!({
            "dry_run": ctx.dry_run,
            "disposal": disposal,
            "freed": freed,
            "trashed": trashed,
            "removed": removed,
        }));
        return !failed;
    }

    for entry in &removed {
        for error in &entry.errors {
            p.error(format!("{}: {error}", entry.bundle_id));
        }
    }
    render_disposal(ctx, freed, trashed);
    !failed
}

pub(super) fn render_leftover(p: &Printer, number: usize, leftover: &orphans::Leftover) {
    p.info(format!(
        "  {:>3}. {:>10}  {:<36} {}",
        number,
        format::size(leftover.bytes),
        format::truncate(&leftover.bundle_id, 36),
        p.dim(&orphans::kinds(leftover))
    ));
}
