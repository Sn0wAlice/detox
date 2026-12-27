//! `detox info`.

use super::*;

// ── info ────────────────────────────────────────────────────────────────────

pub(super) fn info(ctx: &Ctx) -> bool {
    let machine = Machine::collect();
    let measures = measure_targets(ctx, Target::QUICK);
    let reclaimable: u64 = measures.iter().map(|measure| measure.bytes).sum();
    let all_agents = agents::collect();
    let (apple, third_party) = agents::summary(&all_agents);

    if ctx.json {
        emit(json!({
            "machine": machine,
            "reclaimable": { "total": reclaimable, "targets": measures },
            "agents": { "apple": apple, "third_party": third_party },
        }));
        return true;
    }

    let p = &ctx.printer;
    p.heading("Machine");
    if !machine.host.is_empty() {
        p.field("Name", &machine.host);
    }
    p.field(
        crate::sys::OS,
        format!("{} ({})", machine.os, machine.build),
    );
    p.field("CPU", format!("{} — {} cores", machine.cpu, machine.cores));
    p.field(
        "Memory",
        format!(
            "{} total — {} used, {} compressed",
            format::size(machine.memory.total),
            format::size(machine.memory.used),
            format::size(machine.memory.compressed),
        ),
    );
    p.field("Pressure", machine.memory.pressure.label());
    if machine.swap.total > 0 {
        p.field(
            "Swap",
            format!(
                "{} used of {}",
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
    if !machine.uptime.is_empty() {
        p.field("Uptime", &machine.uptime);
    }
    if let Some(battery) = &machine.battery {
        p.field(
            "Battery",
            format!(
                "health {}%, {}",
                battery.health_percent,
                battery.cycles_label()
            ),
        );
    }

    p.heading("Reclaimable space");
    for measure in &measures {
        render_measure(p, measure);
    }
    p.info(p.bold(&format!(
        "  {:<28} {:>10}",
        "Total",
        format::size(reclaimable)
    )));

    p.heading("Startup");
    p.field(
        "Agents",
        format!("{third_party} third-party, {apple} {}", agents::VENDOR),
    );
    let logins = login::list();
    if !logins.is_empty() {
        let names: Vec<&str> = logins.iter().map(|item| item.name.as_str()).collect();
        p.field("Login items", names.join(", "));
    }

    p.heading("Safety");
    p.field(
        "Deletions",
        match ctx.disposal() {
            Disposal::Trash => "moved to the trash, undoable",
            Disposal::Purge => "permanent (--purge)",
        },
    );
    if ctx.config.exclude.is_empty() {
        p.field(
            "Protected",
            ctx.printer.dim("nothing — see the config file"),
        );
    } else {
        p.field(
            "Protected",
            format!(
                "{} pattern(s): {}",
                ctx.config.exclude.patterns().len(),
                format::truncate(&ctx.config.exclude.patterns().join(", "), 48)
            ),
        );
    }
    p.field(
        "Config",
        match &ctx.config.source {
            Some(path) => format::tilde(path),
            None => format!("{} (absent)", format::tilde(&Config::path())),
        },
    );

    p.info("");
    p.info(p.dim("  detox doctor      what is wrong right now, and the fix"));
    p.info(p.dim("  detox ram         see what is eating memory"));
    p.info(p.dim("  detox files dev   find build residue in your projects"));
    p.info(p.dim("  detox scan all    measure every target"));
    render_next_clean(p, &measures);
    true
}
