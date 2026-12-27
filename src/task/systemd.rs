//! What starts on its own on Linux: `systemd` units, and the applications the
//! desktop opens with the session (XDG autostart).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::agents::{Action, Agent, Scope};
use super::clean::Target;
use super::login::LoginItem;
use super::schedule::{Cadence, refuse};
use super::{Ctx, Outcome, Status, linux};
use crate::format;
use crate::sys::{cmd, fsx};

/// Said wherever systemd is needed and is not what runs this machine.
pub const ABSENT: &str = "systemd does not run this machine";

/// Whether systemd started this machine: the test `sd_booted` does.
pub fn booted() -> bool {
    Path::new("/run/systemd/system").is_dir()
}

fn user_units() -> PathBuf {
    linux::config().join("systemd/user")
}

// ── agents ──────────────────────────────────────────────────────────────────

pub fn dir(scope: Scope) -> PathBuf {
    match scope {
        Scope::User => user_units(),
        Scope::System => PathBuf::from("/etc/systemd/user"),
        Scope::Daemon => PathBuf::from("/etc/systemd/system"),
    }
}

/// Lists the units somebody wrote or enabled, by location then by name.
pub fn collect() -> Vec<Agent> {
    Scope::ALL
        .into_iter()
        .flat_map(|scope| units(&dir(scope), scope))
        .collect()
}

/// A unit file in `dir` was put there by the user or by an installer. One that
/// is only linked from a `*.wants` folder came with a package: it is shown,
/// and left to `systemctl`.
fn units(dir: &Path, scope: Scope) -> Vec<Agent> {
    let is_unit = |path: &Path| {
        path.extension().is_some_and(|ext| {
            ["service", "timer", "socket"]
                .iter()
                .any(|kind| ext == *kind)
        })
    };
    let name = |path: &Path| {
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string()
    };
    let mut found = BTreeMap::new();
    let mut enabled = Vec::new();
    for path in linux::children(dir) {
        let ext = path.extension().unwrap_or_default();
        if ext == "wants" || ext == "requires" {
            enabled.extend(linux::children(&path).into_iter().filter(|p| is_unit(p)));
        } else if is_unit(&path) && path.is_file() && !path.is_symlink() {
            let label = name(&path);
            let agent = Agent {
                // Snap writes its own, and writes them again.
                apple: label.starts_with("snap."),
                loaded: false,
                label: label.clone(),
                path,
                scope,
            };
            found.insert(label, agent);
        }
    }
    for link in enabled {
        let label = name(&link);
        let agent = found.entry(label.clone()).or_insert_with(|| Agent {
            label,
            path: fs::canonicalize(&link).unwrap_or(link),
            scope,
            apple: true,
            loaded: false,
        });
        agent.loaded = true;
    }
    found.into_values().collect()
}

/// Program a unit starts, from its first `ExecStart=`.
pub fn program(unit: &Path) -> Option<String> {
    let text = fs::read_to_string(unit).ok()?;
    let line = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("ExecStart="))?;
    let line = line.trim_start_matches(['@', '-', ':', '+', '!']);
    let program = match line.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next()?,
        None => line.split_whitespace().next()?,
    };
    program.starts_with('/').then(|| program.to_string())
}

/// Applies an action to a unit.
pub fn apply_to_agent(agent: &Agent, action: Action, ctx: &Ctx) -> Outcome {
    let name = format!("{action:?} {}", agent.label);
    if agent.apple {
        return Outcome::skipped(name, "it came with a package — systemctl is the one to ask");
    }
    if agent.scope.needs_root() && !cmd::is_root() {
        return Outcome::skipped(name, "requires sudo");
    }
    if !booted() {
        return Outcome::failed(name, ABSENT);
    }
    let verb = if action == Action::Enable {
        "enable"
    } else {
        "disable"
    };
    let args: &[&str] = match agent.scope {
        Scope::User => &["--user", verb, "--now"],
        // Every user's: it is not running here, but in their sessions.
        Scope::System => &["--global", verb],
        Scope::Daemon => &[verb, "--now"],
    };
    let args = [args, &[agent.label.as_str()]].concat();
    if ctx.dry_run {
        return Outcome::new(name, Status::Simulated).with(format!("systemctl {}", args.join(" ")));
    }
    if let Err(err) = cmd::run("systemctl", &args) {
        return Outcome::failed(name, err);
    }
    if action == Action::Enable {
        // systemctl calls it a success, and nothing starts by itself.
        let mut query = args.clone();
        query.retain(|arg| *arg != "--now");
        let at = query.len() - 2;
        query[at] = "is-enabled";
        if cmd::run("systemctl", &query).is_ok_and(|state| state.stdout.trim() == "static") {
            return Outcome::failed(
                name,
                "it has no [Install] section: nothing starts it at boot",
            );
        }
    }
    let mut outcome = Outcome::ok(&name, false);
    if action == Action::Remove {
        if let Err(err) = fsx::remove(&agent.path, &ctx.policy()) {
            return Outcome::failed(name, err);
        }
        let gone = if ctx.policy().disposal.is_trash() {
            "moved to the trash"
        } else {
            "removed"
        };
        outcome.push(format!("{gone}: {}", format::tilde(&agent.path)));
        let reload: &[&str] = match agent.scope {
            Scope::User => &["--user", "daemon-reload"],
            _ => &["daemon-reload"],
        };
        let _ = cmd::run("systemctl", reload);
    }
    outcome
}

// ── applications opened with the session ────────────────────────────────────

/// Value of a key in the `[Desktop Entry]` part of a `.desktop` file.
pub fn desktop_key<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .map(str::trim)
        .skip_while(|line| *line != "[Desktop Entry]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .find_map(|line| line.strip_prefix(key)?.trim_start().strip_prefix('='))
        .map(str::trim)
}

fn autostart() -> PathBuf {
    linux::config().join("autostart")
}

/// Applications the desktop opens at login. A file of the user's replaces the
/// system's of the same name.
pub fn login_items() -> Vec<LoginItem> {
    let mut files = BTreeMap::new();
    for dir in [PathBuf::from("/etc/xdg/autostart"), autostart()] {
        for path in linux::children(&dir) {
            if path.extension().is_some_and(|ext| ext == "desktop") {
                files.insert(path.file_name().map(ToOwned::to_owned), path);
            }
        }
    }
    files
        .into_values()
        .filter_map(|path| {
            let text = fs::read_to_string(&path).ok()?;
            let set = |key, value| desktop_key(&text, key) == Some(value);
            // Without a face, it is a part of the desktop, not an application.
            if set("Hidden", "true")
                || set("NoDisplay", "true")
                || set("X-GNOME-Autostart-enabled", "false")
            {
                return None;
            }
            Some(LoginItem {
                name: desktop_key(&text, "Name")?.to_string(),
                path: path.to_string_lossy().into_owned(),
            })
        })
        .collect()
}

/// The same file, told not to start.
fn hidden(text: &str) -> String {
    text.lines()
        .filter(|line| !line.trim_start().starts_with("Hidden"))
        .flat_map(|line| {
            let also = (line.trim() == "[Desktop Entry]").then_some("Hidden=true");
            std::iter::once(line).chain(also)
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

/// Stops an item from opening at login, with a file of the user's that hides
/// it: the application and the system's own file are not touched.
pub fn remove_login_item(item: &LoginItem, dry_run: bool) -> Outcome {
    let action = format!("Login item {}", item.name);
    let source = Path::new(&item.path);
    let file = autostart().join(source.file_name().unwrap_or_default());
    let undo = format!(
        "undo: remove the line Hidden=true from {}",
        format::tilde(&file)
    );
    if dry_run {
        return Outcome::new(action, Status::Simulated).with(undo);
    }
    let written = fs::read_to_string(source).and_then(|text| {
        fs::create_dir_all(autostart())?;
        fs::write(&file, hidden(&text))
    });
    match written {
        Ok(()) => Outcome::ok(action, false).with(undo),
        Err(err) => Outcome::failed(action, format!("{}: {err}", format::tilde(&file))),
    }
}

// ── what detox installs for itself ──────────────────────────────────────────

const CLEANUP: &str = "detox-cleanup";
const WATCH: &str = "detox-watch";

fn timer(name: &str) -> PathBuf {
    user_units().join(format!("{name}.timer"))
}

/// Where the timer of the scheduled cleanup lives.
pub fn schedule_path() -> PathBuf {
    timer(CLEANUP)
}

pub fn watch_path() -> PathBuf {
    timer(WATCH)
}

/// A word of a command line, the way systemd reads them.
fn quote(word: &str) -> String {
    let word = word
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$");
    format!("\"{word}\"")
}

/// The service and its timer.
fn unit_files(what: &str, command: &[String], when: &str) -> (String, String) {
    let command: Vec<String> = command.iter().map(|word| quote(word)).collect();
    (
        format!(
            "[Unit]\nDescription={what}\n\n[Service]\nType=oneshot\nNice=10\nExecStart={}\n",
            command.join(" ")
        ),
        format!(
            "[Unit]\nDescription={what}\n\n[Timer]\n{when}\n\n[Install]\nWantedBy=timers.target\n"
        ),
    )
}

fn install(name: &str, what: &str, command: &[String], when: &str) -> Result<(), String> {
    let (service, timer) = unit_files(what, command, when);
    let dir = user_units();
    fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", format::tilde(&dir)))?;
    for (kind, text) in [("service", service), ("timer", timer)] {
        let path = dir.join(format!("{name}.{kind}"));
        fs::write(&path, text).map_err(|err| format!("{}: {err}", format::tilde(&path)))?;
    }
    let unit = format!("{name}.timer");
    let started = cmd::run("systemctl", &["--user", "daemon-reload"])
        .and_then(|_| cmd::run("systemctl", &["--user", "enable", &unit]))
        // Not `--now`: a timer already running would keep its old hour.
        .and_then(|_| cmd::run("systemctl", &["--user", "restart", &unit]));
    if let Err(err) = started {
        // Left there, `detox schedule` would show it as set up.
        let _ = uninstall(name);
        return Err(format!("systemctl refused it: {err}"));
    }
    Ok(())
}

fn uninstall(name: &str) -> Result<(), String> {
    let _ = cmd::run(
        "systemctl",
        &["--user", "disable", "--now", &format!("{name}.timer")],
    );
    for kind in ["timer", "service"] {
        let path = user_units().join(format!("{name}.{kind}"));
        if let Err(err) = fs::remove_file(&path)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            return Err(format!("{}: {err}", format::tilde(&path)));
        }
    }
    let _ = cmd::run("systemctl", &["--user", "daemon-reload"]);
    Ok(())
}

fn this_program() -> Result<String, String> {
    std::env::current_exe()
        .map(|path| path.to_string_lossy().into_owned())
        .map_err(|_| "cannot find where this binary lives".to_string())
}

/// Installs, replaces or removes the scheduled cleanup.
pub fn schedule(cadence: Cadence, targets: &[Target], hour: u32, ctx: &Ctx) -> Outcome {
    let (action, day, cron, every) = match cadence {
        Cadence::Off => return remove_timer(CLEANUP, "Scheduled cleanup removed", ctx.dry_run),
        Cadence::Daily => ("Daily cleanup", "", "*", "every day"),
        Cadence::Weekly => ("Weekly cleanup", "Sun ", "0", "every Sunday"),
    };
    if let Some(reason) = refuse(targets) {
        return Outcome::failed(action, reason);
    }
    if ctx.purge {
        return Outcome::failed(
            action,
            "--purge cannot be scheduled: an unattended run must stay undoable",
        );
    }
    let program = match this_program() {
        Ok(program) => program,
        Err(err) => return Outcome::failed(action, err),
    };
    let slugs: Vec<&str> = targets.iter().map(|target| target.slug()).collect();
    let mut command = vec![program, "clean".to_string()];
    command.extend(slugs.iter().map(|slug| slug.to_string()));
    command.extend(["--yes".to_string(), "--quiet".to_string()]);
    let summary = format!("{every} at {hour:02}:00 — clean {}", slugs.join(", "));

    if !booted() {
        return Outcome::failed(action, ABSENT).with(format!(
            "with cron, add this line in `crontab -e`: 0 {hour} * * {cron} {}",
            command.join(" ")
        ));
    }
    if ctx.dry_run {
        return Outcome::new(action, Status::Simulated)
            .with(summary)
            .with(format::tilde(&schedule_path()));
    }
    let when = format!("OnCalendar={day}*-*-* {hour:02}:00:00\nPersistent=true");
    match install(CLEANUP, "Scheduled cleanup by detox", &command, &when) {
        Ok(()) => Outcome::ok(action, false)
            .with(summary)
            .with(format::tilde(&schedule_path()))
            .with(format!("log: journalctl --user -u {CLEANUP}")),
        Err(err) => Outcome::failed(action, err),
    }
}

fn remove_timer(name: &str, action: &str, dry_run: bool) -> Outcome {
    let shown = format::tilde(&timer(name));
    if !timer(name).exists() {
        return Outcome::skipped(action, "it was not set up");
    }
    if dry_run {
        return Outcome::ok(action, true).with(shown);
    }
    match uninstall(name) {
        Ok(()) => Outcome::ok(action, false).with(shown),
        Err(err) => Outcome::failed(action, err),
    }
}

/// What is scheduled right now, if anything.
pub fn scheduled() -> Option<String> {
    let timer = fs::read_to_string(schedule_path()).ok()?;
    let service = fs::read_to_string(schedule_path().with_extension("service")).ok()?;
    Some(summary(&timer, &service))
}

fn summary(timer: &str, service: &str) -> String {
    let when = timer
        .lines()
        .find_map(|line| line.strip_prefix("OnCalendar="))
        .unwrap_or_default();
    let targets: Vec<&str> = service
        .lines()
        .find_map(|line| line.split_once("\"clean\" "))
        .map(|(_, rest)| rest.split(' ').map(|word| word.trim_matches('"')).collect())
        .unwrap_or_default();
    let targets: Vec<&str> = (targets.into_iter())
        .take_while(|word| !word.starts_with("--"))
        .collect();
    let every = if when.starts_with("Sun") {
        "every Sunday"
    } else {
        "every day"
    };
    let hour = when.rsplit(' ').next().unwrap_or_default();
    let hour = hour.strip_suffix(":00").unwrap_or(hour);
    format!("{every} at {hour} — clean {}", targets.join(", "))
}

/// Installs (`on`) or removes the watchdog, which runs every `minutes`.
pub fn watch(on: bool, minutes: u32, dry_run: bool) -> Outcome {
    if !on {
        return remove_timer(WATCH, "Watchdog removed", dry_run);
    }
    if !booted() {
        return Outcome::failed("Watchdog", ABSENT);
    }
    if !cmd::exists("notify-send") {
        return Outcome::failed(
            "Watchdog",
            "it warns with notify-send, which is not installed (package libnotify-bin or libnotify)",
        );
    }
    let shown = format::tilde(&watch_path());
    let every = format!("checks every {minutes} min, notifies when it matters");
    if dry_run {
        return Outcome::ok("Watchdog", true).with(every).with(shown);
    }
    let when = format!("OnActiveSec=1min\nOnUnitActiveSec={minutes}min");
    let installed = this_program().and_then(|program| {
        let command = [program, "watch".to_string(), "check".to_string()];
        install(WATCH, "Watchdog of detox", &command, &when)
    });
    match installed {
        Ok(()) => Outcome::ok("Watchdog on", false).with(every).with(shown),
        Err(err) => Outcome::failed("Watchdog", err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_are_told_apart_by_who_put_them_there() {
        let dir = std::env::temp_dir().join(format!("detox-units-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("default.target.wants")).unwrap();
        fs::create_dir_all(dir.join("lib")).unwrap();
        for file in [
            "mine.service",
            "idle.timer",
            "snap.x.service",
            "notes.txt",
            "lib/cups.service",
        ] {
            fs::write(dir.join(file), "[Service]\nExecStart=-/opt/x/bin --a\n").unwrap();
        }
        for (to, link) in [
            ("mine.service", "mine.service"),
            ("lib/cups.service", "cups.service"),
        ] {
            let link = dir.join("default.target.wants").join(link);
            std::os::unix::fs::symlink(dir.join(to), link).unwrap();
        }
        let found: Vec<(String, bool, bool)> = units(&dir, Scope::User)
            .into_iter()
            .map(|agent| (agent.label, agent.apple, agent.loaded))
            .collect();
        let expected = [
            ("cups.service", true, true),
            ("idle.timer", false, false),
            ("mine.service", false, true),
            ("snap.x.service", true, false),
        ];
        assert_eq!(found, expected.map(|(name, a, b)| (name.to_string(), a, b)));
        assert_eq!(
            program(&dir.join("mine.service")).as_deref(),
            Some("/opt/x/bin")
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_units_say_what_runs_and_when() {
        let command = ["/home/a b/100%/detox", "clean", "cache", "logs", "--yes"].map(String::from);
        let (service, timer) = unit_files(
            "x",
            &command,
            "OnCalendar=Sun *-*-* 03:00:00\nPersistent=true",
        );
        // A lone `%` stands for something else in a unit.
        assert!(service.contains(r#"ExecStart="/home/a b/100%%/detox" "clean" "cache""#));
        assert!(timer.contains("WantedBy=timers.target"));
        assert_eq!(
            summary(&timer, &service),
            "every Sunday at 03:00 — clean cache, logs"
        );
    }

    #[test]
    fn a_login_item_is_hidden_once_and_only_in_its_main_part() {
        let text = "[Desktop Entry]\nName=App\nHidden=false\n\n[Desktop Action new]\nName=New\n";
        let once = hidden(text);
        assert_eq!(desktop_key(&once, "Hidden"), Some("true"));
        assert_eq!(desktop_key(&once, "Name"), Some("App"));
        assert_eq!(once.matches("Hidden").count(), 1);
        assert_eq!(hidden(&once), once);
    }
}
