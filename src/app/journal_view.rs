//! `history` and `undo`.

use super::*;

// ── journal ─────────────────────────────────────────────────────────────────

pub(super) fn history(ctx: &Ctx, top: usize) -> bool {
    let runs = journal::list();
    let shown = take(&runs, top);

    if ctx.json {
        emit(json!({ "count": runs.len(), "runs": shown }));
        return true;
    }

    let p = &ctx.printer;
    p.heading(&format!("Journal ({} run(s))", runs.len()));
    if runs.is_empty() {
        p.item(p.dim("nothing has been removed yet"));
        return true;
    }

    for run in shown {
        let size = if run.trashed > 0 {
            format!("{} to trash", format::size(run.trashed))
        } else {
            format!("{} freed", format::size(run.freed))
        };
        p.info(format!(
            "  {}  {:<16} {:<22} {:>16}  {}",
            run.id,
            format::datetime(run.epoch),
            format::truncate(&run.command, 22),
            size,
            p.dim(&undo_state(run))
        ));
    }

    p.info("");
    p.info(p.dim(&format!("  {}", format::tilde(&journal::dir()))));
    if runs
        .iter()
        .any(|run| run.reversible() && run.left_in_trash() > 0)
    {
        p.info(p.dim("  detox undo <ID>   puts a run back"));
    }
    true
}

/// What `undo` could still do for a run, checked against the trash as it is now.
pub(super) fn undo_state(run: &journal::Run) -> String {
    if !run.reversible() {
        return "permanent".to_string();
    }
    match run.left_in_trash() {
        0 => "trash emptied".to_string(),
        left if left == run.moves.len() => "undoable".to_string(),
        left => format!("partly {left}/{}", run.moves.len()),
    }
}

pub(super) fn undo_run(ctx: &Ctx, id: Option<&str>) -> bool {
    let p = &ctx.printer;

    let Some(run) = journal::find(id) else {
        p.error(match id {
            Some(wanted) => format!("no run called `{wanted}` — see detox history"),
            None => "nothing in the journal to undo".to_string(),
        });
        return false;
    };

    if run.reversible() && run.left_in_trash() == 0 {
        p.error(format!(
            "{}: the trash has been emptied since — nothing left to put back",
            run.id
        ));
        return false;
    }
    if !run.reversible() {
        p.error(format!(
            "{} removed {} for good — there is nothing to put back",
            run.id,
            format::size(run.freed)
        ));
        return false;
    }

    if !ctx.json {
        p.heading(&format!(
            "{} — {} · {}",
            run.id,
            format::datetime(run.epoch),
            format::since(run.epoch)
        ));
        p.field("Command", &run.command);
        p.field("Entries", format!("{} item(s)", run.moves.len()));
        p.field("Size", format::size(run.trashed));
    }

    if !ctx.confirm(&format!("Put back {} item(s)?", run.moves.len())) {
        if !ctx.json {
            p.cancelled();
        }
        return false;
    }

    let result = journal::undo(&run, ctx.dry_run);

    if ctx.json {
        emit(json!({ "dry_run": ctx.dry_run, "run": run.id, "result": result }));
        return result.errors.is_empty();
    }

    p.info("");
    p.success(format!(
        "{} item(s) put back, {}{}",
        result.restored,
        format::size(result.bytes),
        if ctx.dry_run { " [dry run]" } else { "" }
    ));
    if result.gone > 0 {
        p.item(p.dim(&format!(
            "{} no longer in the trash — it was emptied",
            result.gone
        )));
    }
    if result.occupied > 0 {
        p.item(p.dim(&format!(
            "{} left alone: something is at their original path again",
            result.occupied
        )));
    }
    for error in &result.errors {
        p.error(error);
    }
    p.info(p.dim("  detox history   every run, and which can still be undone"));
    // Nothing put back is not a success, and must not earn a "run it for real".
    result.errors.is_empty() && result.restored > 0
}
