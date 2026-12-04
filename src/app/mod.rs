//! Application layer: runs commands and formats their results.

use std::path::PathBuf;

use clap::CommandFactory;
use serde_json::{Value, json};

use crate::cli::{
    AgentCommand, Cli, Command, DevFilter, FileCommand, Selection, SysCommand, TargetArg,
    WatchState,
};
use crate::config::Config;
use crate::format;
use crate::sys::fsx::{self, Disposal};
use crate::sys::machine::{self, Machine};
use crate::sys::par;
use crate::task::agents::{self, Action, Agent, Scope};
use crate::task::clean::{self, Target};
use crate::task::{
    Ctx, Outcome, Status, dev, health, journal, login, maintenance, orphans, ram, scan, schedule,
    sizes,
};
use crate::tui::{self, Row};
use crate::ui::Printer;

mod agents_view;
mod clean_view;
mod files;
mod health_view;
mod info;
mod journal_view;
mod memory;
mod storage_view;
mod sys;
mod uninstall;
use agents_view::*;
use clean_view::*;
use files::*;
use health_view::*;
use info::*;
use journal_view::*;
use memory::*;
use storage_view::*;
use sys::*;
use uninstall::*;

/// Runs the requested command. Returns `false` when something failed.
pub fn run(cli: Cli) -> bool {
    let options = cli.options;
    let printer = Printer::new(options.color, options.quiet || options.json);

    let mut config = if options.no_config {
        Config::default()
    } else {
        Config::load()
    };
    // Exclusions given on the command line add to the configured ones; one
    // never replaces the other, so a `-x` can only ever protect more.
    config.exclude.extend(&options.exclude);

    // A setting that could not be read is announced, never quietly ignored.
    for problem in &config.problems {
        printer.warn(format!("{}: {problem}", format::tilde(&Config::path())));
    }

    let ctx = Ctx {
        dry_run: options.dry_run,
        yes: options.yes,
        json: options.json,
        purge: options.purge,
        min_age_days: config.min_age_days,
        config,
        printer,
    };

    if ctx.dry_run && !ctx.json {
        printer.dry_run_banner();
    }

    match cli.command {
        Some(command) => dispatch(&ctx, command),
        None if ctx.interactive() => main_menu(&ctx),
        None => {
            let _ = Cli::command().print_help();
            false
        }
    }
}

fn dispatch(ctx: &Ctx, command: Command) -> bool {
    let printer = ctx.printer;
    let mutating = changes_something(&command);
    let ok = match command {
        Command::Info => info(ctx),
        Command::Scan {
            targets,
            older_than,
        } => {
            let ctx = with_age(ctx, older_than);
            scan_targets(&ctx, resolve(&ctx, &targets, &Target::QUICK))
        }
        Command::Clean {
            targets,
            older_than,
        } => {
            let ctx = with_age(ctx, older_than);
            let chosen = resolve(&ctx, &targets, &Target::DEFAULT);
            let chosen = if targets.is_empty() {
                choose_targets(&ctx, chosen)
            } else {
                Some(chosen)
            };
            match chosen {
                Some(chosen) if !chosen.is_empty() => clean_targets(&ctx, chosen),
                Some(_) => {
                    printer.info("Nothing selected.");
                    true
                }
                None => {
                    printer.cancelled();
                    false
                }
            }
        }
        Command::Apps { top, unused } => apps(ctx, top, unused),
        Command::Files { command } => match command {
            FileCommand::Large {
                min,
                top,
                path,
                depth,
            } => large_files(ctx, min, top, path, depth),
            FileCommand::Downloads {
                older_than,
                path,
                all,
                clean,
                top,
            } => downloads(ctx, older_than, path, all, clean, top),
            FileCommand::Dev { filter, top } => dev_residue(ctx, &filter, top, None, false),
            FileCommand::Clean { filter, raw, all } => {
                dev_residue(ctx, &filter, 0, Some(!raw), all)
            }
        },
        Command::Ram { quit: true, .. } => quit_apps(ctx),
        Command::Ram { dev: true, .. } => dev_tools(ctx),
        Command::Ram {
            top,
            all,
            detail,
            min,
            ..
        } => memory(ctx, top, all, detail, min),
        Command::Doctor { fix } => doctor(ctx, fix),
        Command::Top => top(ctx),
        Command::Storage => storage(ctx),
        Command::Watch { state } => watch(ctx, state),
        Command::Inspect { target, short } => inspect(ctx, &target.join(" "), short),
        Command::Kill {
            target,
            force,
            system,
        } => kill(ctx, &target.join(" "), force, system),
        Command::Uninstall { target } => uninstall(ctx, &target.join(" ")),
        Command::Schedule { when, targets, at } => schedule(ctx, when, &targets, at),
        Command::Orphans { clean, only, top } => leftovers(ctx, clean, &only, top),
        Command::History { top } => history(ctx, top),
        Command::Undo { id } => undo_run(ctx, id.as_deref()),
        Command::Agents { command } => match command {
            AgentCommand::List { third_party, scope } => list_agents(ctx, third_party, scope),
            AgentCommand::Disable { selection } => act_on_agents(ctx, Action::Disable, selection),
            AgentCommand::Enable { selection } => act_on_agents(ctx, Action::Enable, selection),
            AgentCommand::Remove { selection } => act_on_agents(ctx, Action::Remove, selection),
            AgentCommand::Login { names } => login_items(ctx, &names),
        },
        Command::Sys { command } => sys(ctx, command),
        Command::Completions { shell } => {
            let mut command = Cli::command();
            let name = command.get_name().to_string();
            clap_complete::generate(shell, &mut command, name, &mut std::io::stdout());
            true
        }
    };

    if ok && mutating && ctx.dry_run && !ctx.json {
        printer.info("");
        printer.info(printer.dim(&format!("  Looks right? Run it for real: {}", real_run())));
    }
    ok
}

/// What `detox` alone opens: every task, one keypress away.
fn main_menu(ctx: &Ctx) -> bool {
    const ENTRIES: [(&str, &str, &[&str]); 22] = [
        (
            "Doctor",
            "what is wrong right now, and the fix for each",
            &["doctor"],
        ),
        (
            "Live view",
            "memory and CPU by app, refreshed every 2 s",
            &["top"],
        ),
        (
            "Quit apps",
            "tick the memory hogs, they get to save first",
            &["ram", "--quit"],
        ),
        (
            "Developer tools",
            "language servers and dev servers left running",
            &["ram", "--dev"],
        ),
        ("Overview", "disk, memory, what can be reclaimed", &["info"]),
        (
            "Storage",
            "what fills the disk, browse it, trash what you pick",
            &["storage"],
        ),
        (
            "Scan",
            "measure every target, delete nothing",
            &["scan", "all"],
        ),
        ("Clean", "pick the targets to clean", &["clean"]),
        (
            "Build residue",
            "node_modules, target/, .venv… per project",
            &["files", "clean"],
        ),
        (
            "Old downloads",
            "installers nobody opened in 6 months",
            &["files", "downloads", "--clean"],
        ),
        (
            "Large files",
            "the biggest files in your home",
            &["files", "large"],
        ),
        ("Applications", "by size, with the unused ones", &["apps"]),
        ("Memory", "what is using the RAM", &["ram"]),
        (
            "App leftovers",
            "files of applications that are gone",
            &["orphans", "--clean"],
        ),
        (
            "Login items",
            "apps that open with your session",
            &["agents", "login"],
        ),
        (
            "Disable startup agents",
            "stop third-party agents from starting",
            &["agents", "disable"],
        ),
        (
            "Enable startup agents",
            "let them start again",
            &["agents", "enable"],
        ),
        ("Watchdog", "notify before the disk or memory runs out", &[]),
        (
            "System",
            "DNS, Spotlight, snapshots, Time Machine, updates",
            &[],
        ),
        ("History", "what detox did, and when", &["history"]),
        (
            "Undo",
            "put back what the last run moved to the trash",
            &["undo"],
        ),
        ("Quit", "", &[]),
    ];
    const SYSTEM: [(&str, &str, &str); 7] = [
        ("Flush DNS cache", "sudo", "dns"),
        ("Rebuild Spotlight index", "sudo", "spotlight"),
        ("Free inactive memory", "sudo", "memory"),
        (
            "Purge Time Machine snapshots",
            "local ones only",
            "snapshots",
        ),
        (
            "Build dirs out of Time Machine",
            "target, node_modules…",
            "exclude-builds",
        ),
        (
            "Prune simulators",
            "devices whose runtime is gone",
            "simulators",
        ),
        ("List macOS updates", "read only", "updates"),
    ];

    let color = ctx.printer.colored();
    let rows: Vec<Row> = ENTRIES
        .iter()
        .map(|(name, what, _)| Row::new(*name, *what))
        .collect();
    let title = format!("detox {}", env!("CARGO_PKG_VERSION"));
    let mut ok = true;

    loop {
        let Some(choice) = tui::menu(&title, &rows, color) else {
            return ok;
        };
        let (name, _, args) = ENTRIES[choice];
        let args: Vec<&str> = match name {
            "Quit" => return ok,
            "Watchdog" => {
                let on = crate::task::watch::installed();
                let rows = [Row::new(
                    if on { "Turn it off" } else { "Turn it on" },
                    "checks every 15 min",
                )];
                match tui::menu(
                    if on {
                        "Watchdog is on"
                    } else {
                        "Watchdog is off"
                    },
                    &rows,
                    color,
                ) {
                    Some(_) => vec!["watch", if on { "off" } else { "on" }],
                    None => continue,
                }
            }
            "System" => {
                let rows: Vec<Row> = SYSTEM.iter().map(|(n, d, _)| Row::new(*n, *d)).collect();
                match tui::menu("System", &rows, color) {
                    Some(i) => vec!["sys", SYSTEM[i].2],
                    None => continue,
                }
            }
            _ => args.to_vec(),
        };

        let command = <Cli as clap::Parser>::try_parse_from(
            std::iter::once("detox").chain(args.iter().copied()),
        )
        .ok()
        .and_then(|cli| cli.command);
        if let Some(command) = command {
            let mutating = changes_something(&command);
            ok = dispatch(ctx, command);
            // A preview from the menu should be one keypress from the real thing.
            if ok && mutating && ctx.dry_run && ctx.printer.confirm("Run it for real?") {
                let real = Ctx {
                    dry_run: false,
                    ..ctx.clone()
                };
                if let Some(again) =
                    <Cli as clap::Parser>::try_parse_from(std::iter::once("detox").chain(args))
                        .ok()
                        .and_then(|cli| cli.command)
                {
                    ok = dispatch(&real, again);
                }
            }
        }
        println!();
        tui::pause(color);
    }
}

fn choose_targets(ctx: &Ctx, preset: Vec<Target>) -> Option<Vec<Target>> {
    if !ctx.interactive() {
        // A script that forgot its targets must not get a default cleanup.
        ctx.printer.error("name the targets to clean, or `all`.");
        return None;
    }
    // What the last scan measured, so the choice is made knowing the stakes.
    let totals = sizes::load_totals();
    let rows: Vec<Row> = Target::EVERY
        .iter()
        .map(|target| {
            let note = if Target::DEFAULT.contains(target) {
                ""
            } else {
                " · your data, think twice"
            };
            let size = totals
                .get(target.slug())
                .map(|bytes| format!("{:>9}  ", format::size(*bytes)))
                .unwrap_or_else(|| format!("{:>9}  ", "?"));
            Row::new(target.label(), format!("{size}{}{note}", target.slug()))
        })
        .collect();
    let ticked = Target::EVERY.iter().map(|t| preset.contains(t)).collect();
    let state = tui::checklist(
        "What should be cleaned?",
        &rows,
        ticked,
        ctx.printer.colored(),
    )?;
    Some(
        Target::EVERY
            .iter()
            .zip(state)
            .filter_map(|(target, on)| on.then_some(*target))
            .collect(),
    )
}

/// Whether the command acts on the machine, so its dry run has a real run.
fn changes_something(command: &Command) -> bool {
    match command {
        Command::Clean { .. }
        | Command::Uninstall { .. }
        | Command::Kill { .. }
        | Command::Ram { quit: true, .. }
        | Command::Ram { dev: true, .. }
        | Command::Watch {
            state: Some(WatchState::On | WatchState::Off),
        }
        | Command::Undo { .. }
        | Command::Orphans { clean: true, .. }
        | Command::Schedule { when: Some(_), .. }
        | Command::Agents {
            command:
                AgentCommand::Disable { .. }
                | AgentCommand::Enable { .. }
                | AgentCommand::Remove { .. }
                | AgentCommand::Login { .. },
        }
        | Command::Files {
            command: FileCommand::Clean { .. } | FileCommand::Downloads { clean: true, .. },
        } => true,
        Command::Sys { command } => !matches!(command, SysCommand::Updates),
        _ => false,
    }
}

/// The command line as typed, without the dry-run flag.
fn real_run() -> String {
    without_dry_run(std::env::args().skip(1))
}

fn without_dry_run(args: impl Iterator<Item = String>) -> String {
    // ponytail: strips `n` from any bundle of short flags (`-yn`); a short
    // option whose glued value holds an `n` (`-xfoo_n`) would be mangled too.
    let args = args.filter_map(|arg| {
        if arg == "-n" || arg == "--dry-run" {
            return None;
        }
        if arg.starts_with('-')
            && !arg.starts_with("--")
            && arg[1..].chars().all(|c| c.is_ascii_alphabetic())
        {
            let kept: String = arg.chars().filter(|&c| c != 'n').collect();
            return (kept != "-").then_some(kept);
        }
        Some(if arg.contains(' ') {
            format!("'{arg}'")
        } else {
            arg
        })
    });
    std::iter::once("detox".to_string())
        .chain(args)
        .collect::<Vec<_>>()
        .join(" ")
}

/// The context with the age floor the command line asked for, if any.
fn with_age(ctx: &Ctx, older_than: Option<u64>) -> Ctx {
    match older_than {
        Some(days) => Ctx {
            min_age_days: days,
            ..ctx.clone()
        },
        None => ctx.clone(),
    }
}

/// The requested targets, or the default selection when none were given.
///
/// The configuration file can override that default; anything it names that
/// is not a target is reported rather than skipped.
fn resolve(ctx: &Ctx, targets: &[TargetArg], fallback: &[Target]) -> Vec<Target> {
    if !targets.is_empty() {
        return TargetArg::expand(targets);
    }

    if ctx.config.default_targets.is_empty() {
        return fallback.to_vec();
    }

    let mut chosen = Vec::new();
    for slug in &ctx.config.default_targets {
        match Target::from_slug(slug) {
            Some(target) if !chosen.contains(&target) => chosen.push(target),
            Some(_) => {}
            None => ctx
                .printer
                .warn(format!("unknown target in your configuration: `{slug}`")),
        }
    }

    if chosen.is_empty() {
        fallback.to_vec()
    } else {
        chosen
    }
}

/// Shape of the JSON output. Bumped whenever a field changes meaning, so a
/// script can tell what it is reading.
const SCHEMA: u32 = 2;

fn emit(mut value: Value) {
    if let Some(object) = value.as_object_mut() {
        object.insert("schema".to_string(), json!(SCHEMA));
    }
    match serde_json::to_string_pretty(&value) {
        Ok(text) => println!("{text}"),
        Err(err) => eprintln!("JSON error: {err}"),
    }
}

/// Keeps the first `top` items, or all of them when `top` is zero.
fn take<T>(items: &[T], top: usize) -> &[T] {
    if top == 0 {
        items
    } else {
        &items[..top.min(items.len())]
    }
}

/// Measures several targets, showing a progress bar.
fn measure_targets(ctx: &Ctx, targets: &[Target]) -> Vec<clean::Measure> {
    // Side by side: the slow targets wait on macOS (TCC refusals, `docker`,
    // `brew`), not on the CPU, so they need not queue behind each other.
    let progress = std::sync::Mutex::new(ctx.printer.bar("Measuring", targets.len()));
    let measures: Vec<clean::Measure> = par::map(
        targets,
        |&target| clean::measure(target, ctx.min_age_days),
        |_, target| {
            if let Ok(mut bar) = progress.lock() {
                bar.advance(target.label());
            }
        },
    );
    if let Ok(mut bar) = progress.lock() {
        bar.finish();
    }

    // Hand the figures to whichever `clean` comes next, so it does not walk
    // the same disk over again.
    let measured: Vec<(PathBuf, u64)> = measures
        .iter()
        .flat_map(|measure| measure.entries.iter().cloned())
        .collect();
    if !measured.is_empty() {
        sizes::save(&measured);
    }
    let totals: Vec<(&str, u64)> = measures
        .iter()
        .filter(|m| m.unavailable.is_none())
        .map(|m| (m.target.slug(), m.bytes))
        .collect();
    sizes::save_totals(&totals);

    measures
}

#[cfg(test)]
mod tests {
    use super::{undo_state, without_dry_run};
    use crate::sys::fsx::{Disposal, Move};
    use crate::task::journal::Run;

    #[test]
    fn undo_state_follows_the_trash() {
        let dir = std::env::temp_dir().join("detox-mac-test-undo-state");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let kept = dir.join("kept");
        std::fs::write(&kept, "x").unwrap();
        let entry = |to: &std::path::Path| Move {
            from: dir.join("from"),
            to: to.to_path_buf(),
            bytes: 1,
        };
        let mut run = Run {
            id: "x".to_string(),
            epoch: 0,
            command: "clean".to_string(),
            disposal: Disposal::Trash,
            freed: 0,
            trashed: 2,
            removed: 2,
            moves: vec![entry(&kept), entry(&dir.join("gone"))],
        };
        assert_eq!(undo_state(&run), "partly 1/2");
        run.moves.truncate(1);
        assert_eq!(undo_state(&run), "undoable");
        std::fs::remove_file(&kept).unwrap();
        assert_eq!(undo_state(&run), "trash emptied");
        run.disposal = Disposal::Purge;
        assert_eq!(undo_state(&run), "permanent");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn run(line: &str) -> String {
        without_dry_run(line.split(' ').map(String::from))
    }

    #[test]
    fn drops_only_the_dry_run_flag() {
        assert_eq!(run("clean cache -n"), "detox clean cache");
        assert_eq!(run("--dry-run orphans --clean"), "detox orphans --clean");
        assert_eq!(run("clean logs -yn"), "detox clean logs -y");
        assert_eq!(run("files dev -o 30"), "detox files dev -o 30");
    }
}
