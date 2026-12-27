//! `sys`.

use super::*;

// ── system ──────────────────────────────────────────────────────────────────

pub(super) fn sys(ctx: &Ctx, command: SysCommand) -> bool {
    let needs_confirmation = !matches!(command, SysCommand::Updates);
    let question = match command {
        SysCommand::Dns => "Flush the DNS cache?",
        SysCommand::Spotlight => "Rebuild the Spotlight index?",
        SysCommand::Memory if cfg!(target_os = "linux") => "Drop the files kept in memory?",
        SysCommand::Memory => "Free inactive memory?",
        SysCommand::Snapshots => "Purge local Time Machine snapshots?",
        SysCommand::Simulators => "Delete every simulator whose runtime is gone?",
        SysCommand::ExcludeBuilds => "Exclude every project build directory from Time Machine?",
        SysCommand::Updates => "",
    };
    // On Windows the others only say why they do not apply.
    let needs_confirmation =
        needs_confirmation && (!cfg!(windows) || matches!(command, SysCommand::Dns));

    // Asking for sudo here beats telling the user to retype the command.
    let needs_root = matches!(
        command,
        SysCommand::Dns | SysCommand::Spotlight | SysCommand::Memory
    );
    if !cfg!(windows)
        && needs_root
        && !crate::sys::cmd::is_root()
        && !ctx.dry_run
        && ctx.interactive()
    {
        if !ctx.confirm(&format!(
            "{} This needs admin rights — run it with sudo?",
            question
        )) {
            ctx.printer.cancelled();
            return false;
        }
        let slug = match command {
            SysCommand::Dns => "dns",
            SysCommand::Spotlight => "spotlight",
            _ => "memory",
        };
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let mut sudo = std::process::Command::new("sudo");
        sudo.arg(exe).args(["sys", slug, "--yes"]);
        if !page::is_open() {
            return sudo.status().is_ok_and(|status| status.success());
        }
        // The password is typed in the plain terminal, the outcome is read
        // on the page.
        let result = tui::outside(|| {
            eprintln!(
                "detox needs admin rights: {}",
                question.trim_end_matches('?')
            );
            sudo.output()
        });
        return match result {
            Ok(out) => {
                for text in [&out.stdout, &out.stderr] {
                    for line in String::from_utf8_lossy(text).lines() {
                        ctx.printer.info(line);
                    }
                }
                out.status.success()
            }
            Err(err) => {
                ctx.printer.error(format!("sudo: {err}"));
                false
            }
        };
    }

    if needs_confirmation && !ctx.confirm(question) {
        if !ctx.json {
            ctx.printer.cancelled();
        }
        return false;
    }

    let mut progress = ctx.printer.spinner("Working");
    progress.tick(question.trim_end_matches('?'));
    let outcome = match command {
        SysCommand::Dns => maintenance::flush_dns(ctx),
        SysCommand::Spotlight => maintenance::reindex_spotlight(ctx),
        SysCommand::Memory => maintenance::purge_memory(ctx),
        SysCommand::Snapshots => maintenance::thin_snapshots(ctx),
        SysCommand::Simulators => maintenance::prune_simulators(ctx),
        SysCommand::ExcludeBuilds => maintenance::exclude_builds(ctx),
        SysCommand::Updates => maintenance::check_updates(),
    };
    progress.finish();

    render_outcomes(ctx, std::slice::from_ref(&outcome))
}

pub(super) fn render_outcomes(ctx: &Ctx, outcomes: &[Outcome]) -> bool {
    let failed = outcomes.iter().any(|outcome| outcome.status.is_failure());

    if ctx.json {
        emit(json!({ "dry_run": ctx.dry_run, "results": outcomes }));
        return !failed;
    }

    ctx.printer.info("");
    for outcome in outcomes {
        outcome.render(&ctx.printer);
    }
    !failed
}
