//! `agents`.

use super::*;
use crate::sys::by_os;

// ── agents ──────────────────────────────────────────────────────────────────

fn state(agent: &Agent) -> &'static str {
    if agent.loaded {
        by_os("loaded", "enabled", "on")
    } else {
        by_os("not loaded", "not enabled", "off")
    }
}

pub(super) fn list_agents(ctx: &Ctx, third_party_only: bool, scope: Option<Scope>) -> bool {
    let all = agents::collect();
    let selected: Vec<&Agent> = all
        .iter()
        .filter(|agent| !third_party_only || !agent.apple)
        .filter(|agent| scope.is_none_or(|wanted| agent.scope == wanted))
        .collect();

    if ctx.json {
        emit(json!({ "count": selected.len(), "agents": selected }));
        return true;
    }

    let p = &ctx.printer;
    #[cfg(target_os = "linux")]
    if !crate::task::systemd::booted() {
        p.warn(format!(
            "{}: units are listed, nothing starts them",
            crate::task::systemd::ABSENT
        ));
    }
    for scope in Scope::ALL {
        let group: Vec<&&Agent> = selected
            .iter()
            .filter(|agent| agent.scope == scope)
            .collect();
        if group.is_empty() {
            continue;
        }
        p.heading(scope.label());
        for agent in group {
            let origin = if agent.apple {
                crate::sys::OWN
            } else {
                "third-party"
            };
            let state = state(agent);
            p.info(format!(
                "  {:<52} {}",
                agent.label,
                p.dim(&format!("{origin} · {state}"))
            ));
        }
    }

    // On Windows they are the very entries listed above.
    let logins = if cfg!(windows) {
        Vec::new()
    } else {
        login::list()
    };
    if !logins.is_empty() {
        p.heading("Login items (open with your session)");
        for item in &logins {
            p.info(format!("  {:<52} {}", item.name, p.dim(&item.path)));
        }
    }

    let (apple, third_party) = agents::summary(&all);
    p.info("");
    // Apple's own live under /System, which is not read: saying "0 Apple"
    // would suggest there are none.
    p.info(if cfg!(windows) {
        format!("  {third_party} third-party, {apple} of Windows itself")
    } else if apple > 0 {
        format!(
            "  {third_party} third-party agent(s), {apple} {}",
            crate::sys::OWN
        )
    } else if cfg!(target_os = "linux") {
        format!("  {third_party} third-party agent(s)")
    } else {
        format!("  {third_party} third-party agent(s) — Apple's own, under /System, are not listed")
    });
    if cfg!(windows) {
        p.info(p.dim("  Store apps and scheduled tasks can start too: Settings › Apps › Startup, taskschd.msc"));
    }
    if !third_party_only && apple > 0 {
        p.info(p.dim(&format!(
            "  detox agents list --third-party   hide {}",
            by_os("Apple's own", "those of packages", "those of Windows")
        )));
    }
    if third_party > 0 {
        p.info(p.dim("  detox agents disable <LABEL>      stops one from starting (undo: enable)"));
    }
    if !logins.is_empty() {
        p.info(p.dim("  detox agents login                stop apps from opening at login"));
    }
    true
}

/// Stops login items from opening with the session.
pub(super) fn login_items(ctx: &Ctx, names: &[String]) -> bool {
    let mut items = login::list();
    if items.is_empty() {
        ctx.printer.skipped(by_os(
            "No login items (or System Events could not be asked).",
            "No application is set to open with the session.",
            "No third-party program opens with your session.",
        ));
        return true;
    }
    if names.is_empty() {
        if !ctx.interactive() {
            ctx.printer.error("name the login items to remove.");
            return false;
        }
        if !pick(ctx, "Stop opening at login", &mut items, false, |item| {
            Row::new(&item.name, &item.path)
        }) {
            ctx.printer.cancelled();
            return false;
        }
    } else {
        items.retain(|item| names.iter().any(|n| n.eq_ignore_ascii_case(&item.name)));
    }
    if items.is_empty() {
        ctx.printer.info("Nothing selected.");
        return true;
    }
    if !ctx.confirm(&format!(
        "Stop {} app(s) from opening at login?",
        items.len()
    )) {
        ctx.printer.cancelled();
        return false;
    }
    let outcomes: Vec<Outcome> = items
        .iter()
        .map(|item| login::remove(item, ctx.dry_run))
        .collect();
    render_outcomes(ctx, &outcomes)
}

pub(super) fn act_on_agents(ctx: &Ctx, action: Action, selection: Selection) -> bool {
    let all = agents::collect();

    let mut unknown = Vec::new();
    let selected: Vec<&Agent> = if selection.all_third_party {
        all.iter()
            .filter(|agent| !agent.apple)
            .filter(|agent| selection.scope.is_none_or(|wanted| agent.scope == wanted))
            .collect()
    } else if selection.labels.is_empty() {
        let candidates: Vec<&Agent> = all
            .iter()
            .filter(|agent| !agent.apple)
            .filter(|agent| selection.scope.is_none_or(|wanted| agent.scope == wanted))
            .collect();
        if !ctx.interactive() {
            ctx.printer
                .error("name the agents (LABEL…) or pass --all-third-party.");
            return false;
        }
        let mut picked = candidates;
        let title = match action {
            Action::Disable => "Agents to disable",
            Action::Enable => "Agents to enable",
            Action::Remove => "Agents to remove for good",
        };
        if !pick(ctx, title, &mut picked, false, |agent| {
            let state = state(agent);
            Row::new(
                &agent.label,
                format!("{:?} · {state}", agent.scope).to_lowercase(),
            )
        }) {
            ctx.printer.cancelled();
            return false;
        }
        picked
    } else {
        let mut found = Vec::new();
        for label in &selection.labels {
            match all.iter().find(|agent| &agent.label == label) {
                Some(agent) => found.push(agent),
                None => unknown.push(label.clone()),
            }
        }
        found
    };

    for label in &unknown {
        ctx.printer.warn(format!("unknown agent: {label}"));
    }

    if selected.is_empty() {
        ctx.printer.error("no matching agent.");
        return false;
    }

    let apple_count = selected.iter().filter(|agent| agent.apple).count();
    if apple_count > 0 {
        ctx.printer.warn(if cfg!(target_os = "linux") {
            format!("{apple_count} unit(s) of packages skipped: systemctl is the one to ask.")
        } else {
            format!(
                "{apple_count} {} agent(s) skipped: detox never touches system components.",
                crate::sys::MAKER
            )
        });
    }

    let verb = match action {
        Action::Disable => "Disable",
        Action::Enable => "Enable",
        Action::Remove => "Permanently remove",
    };
    if !ctx.confirm(&format!("{verb} {} agent(s)?", selected.len())) {
        if !ctx.json {
            ctx.printer.cancelled();
        }
        return false;
    }

    let mut progress = ctx.printer.bar("Applying", selected.len());
    let outcomes: Vec<Outcome> = selected
        .iter()
        .map(|agent| {
            progress.tick(&agent.label);
            let outcome = agents::apply(agent, action, ctx);
            progress.advance(&agent.label);
            outcome
        })
        .collect();
    progress.finish();

    render_outcomes(ctx, &outcomes)
}
