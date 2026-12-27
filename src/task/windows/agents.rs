//! What starts with Windows: the Run keys, the Startup folders, and services.
//!
//! Entries are switched the way the Task Manager does it, by a mark next to
//! them (`StartupApproved`): nothing is deleted, and either tool can undo the
//! other. Services are listed and left alone: stopping the wrong one breaks
//! more than it saves.

use std::io;
use std::path::PathBuf;

use serde::Serialize;
use windows_sys::Win32::UI::Shell::{FOLDERID_CommonStartup, FOLDERID_Startup};

use super::{Ctx, Outcome, Status};
use crate::format;
use crate::sys::win::registry::{self, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use crate::sys::win::{folder, known_folder, process};
use crate::sys::{cmd, fsx};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
#[value(rename_all = "kebab-case")]
pub enum Scope {
    /// Your own Run key and Startup folder.
    User,
    /// Those of every account.
    System,
    /// Services that start with Windows.
    Daemon,
}

impl Scope {
    pub const ALL: [Scope; 3] = [Scope::User, Scope::System, Scope::Daemon];

    pub fn label(self) -> &'static str {
        match self {
            Scope::User => "Your startup programs",
            Scope::System => "Startup programs of every account",
            Scope::Daemon => "Services that start with Windows (listed only)",
        }
    }
}

/// Where an entry is written, which is where its switch is too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Run,
    /// The same key, for 32-bit programs.
    Run32,
    Folder,
    Service,
}

impl Place {
    fn key(self) -> &'static str {
        match self {
            Place::Run32 => r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run",
            _ => r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run",
        }
    }

    fn switch(self) -> String {
        let name = match self {
            Place::Run32 => "Run32",
            Place::Folder => "StartupFolder",
            _ => "Run",
        };
        format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\{name}")
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Agent {
    pub label: String,
    /// The program, or the shortcut that starts it.
    pub path: PathBuf,
    pub scope: Scope,
    /// Part of Windows: never modified by this tool.
    pub apple: bool,
    /// Whether it starts.
    pub loaded: bool,
    /// The program, when the entry names one.
    #[serde(skip)]
    pub program: Option<String>,
    #[serde(skip)]
    place: Place,
    /// Its name in the registry, or its file name.
    #[serde(skip)]
    entry: String,
}

fn hive(scope: Scope) -> registry::HKEY {
    if scope == Scope::User {
        HKEY_CURRENT_USER
    } else {
        HKEY_LOCAL_MACHINE
    }
}

/// Task Manager writes an even number for on, an odd one for off, and nothing
/// for what it never touched, which is on.
fn is_on(mark: Option<&[u8]>) -> bool {
    mark.and_then(|mark| mark.first())
        .is_none_or(|first| first % 2 == 0)
}

fn enabled(scope: Scope, place: Place, entry: &str) -> bool {
    is_on(registry::binary(hive(scope), &place.switch(), entry).as_deref())
}

pub fn collect() -> Vec<Agent> {
    let mut agents = Vec::new();
    for (scope, place) in [
        (Scope::User, Place::Run),
        (Scope::System, Place::Run),
        (Scope::System, Place::Run32),
    ] {
        for entry in registry::values(hive(scope), place.key()).unwrap_or_default() {
            let Some(command) = registry::text(hive(scope), place.key(), &entry) else {
                continue;
            };
            let (program, _) = split_command(&command);
            agents.push(Agent {
                label: entry.clone(),
                path: PathBuf::from(&program),
                scope,
                apple: super::ram::is_system(&program),
                loaded: enabled(scope, place, &entry),
                program: Some(program),
                place,
                entry,
            });
        }
    }
    for (scope, id) in [
        (Scope::User, FOLDERID_Startup),
        (Scope::System, FOLDERID_CommonStartup),
    ] {
        let entries = known_folder(&id).and_then(|dir| std::fs::read_dir(dir).ok());
        for file in entries.into_iter().flatten().flatten() {
            let path = file.path();
            let entry = file.file_name().to_string_lossy().into_owned();
            if entry.eq_ignore_ascii_case("desktop.ini") {
                continue;
            }
            agents.push(Agent {
                label: process::stem(&entry),
                path,
                scope,
                apple: false,
                loaded: enabled(scope, Place::Folder, &entry),
                program: None,
                place: Place::Folder,
                entry,
            });
        }
    }
    agents.extend(services());
    agents
}

/// Services set to start with Windows; drivers are not among them.
fn services() -> Vec<Agent> {
    const SERVICES: &str = r"SYSTEM\CurrentControlSet\Services";
    const AUTOMATIC: u32 = 2;
    const WIN32: u32 = 0x30;
    registry::keys(HKEY_LOCAL_MACHINE, SERVICES)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| {
            let key = format!(r"{SERVICES}\{entry}");
            let number = |name| registry::number(HKEY_LOCAL_MACHINE, &key, name);
            if number("Start")? != AUTOMATIC || number("Type")? & WIN32 == 0 {
                return None;
            }
            let command = registry::text(HKEY_LOCAL_MACHINE, &key, "ImagePath")?;
            let (program, _) = split_command(&command);
            Some(Agent {
                label: entry.clone(),
                path: PathBuf::from(&program),
                scope: Scope::Daemon,
                apple: super::ram::is_system(&program),
                loaded: true,
                program: Some(program),
                place: Place::Service,
                entry,
            })
        })
        .collect()
}

/// The program of a command line and its arguments. Unquoted paths with
/// spaces are common: the program then ends at the first `.exe`.
pub fn split_command(command: &str) -> (String, String) {
    let command = command.trim();
    let (program, rest) = if let Some(quoted) = command.strip_prefix('"') {
        quoted.split_once('"').unwrap_or((quoted, ""))
    } else {
        let lower = command.to_ascii_lowercase();
        let end = lower
            .match_indices(".exe")
            .map(|(at, found)| at + found.len())
            .find(|&end| lower[end..].is_empty() || lower[end..].starts_with(' '))
            .or_else(|| command.find(' '))
            .unwrap_or(command.len());
        command.split_at(end)
    };
    // The way drivers and services write it.
    let program = program.strip_prefix(r"\??\").unwrap_or(program);
    let inside = program
        .get(..12)
        .filter(|start| start.eq_ignore_ascii_case(r"\SystemRoot\"))
        .map(|_| &program[12..])
        .or_else(|| {
            program
                .get(..9)
                .filter(|start| start.eq_ignore_ascii_case(r"System32\"))
                .map(|_| program)
        });
    let program = match (inside, folder("SystemRoot")) {
        (Some(inside), Some(windows)) => windows.join(inside).to_string_lossy().into_owned(),
        _ => program.to_string(),
    };
    (program, rest.trim().to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Disable,
    Enable,
    Remove,
}

pub fn apply(agent: &Agent, action: Action, ctx: &Ctx) -> Outcome {
    if action != Action::Remove {
        return switch(agent, action == Action::Enable, ctx.dry_run);
    }
    let name = format!("Remove {}", agent.label);
    if let Some(reason) = untouchable(agent) {
        return Outcome::skipped(name, reason);
    }
    let shown = format::tilde(&agent.path);
    if agent.place == Place::Folder {
        return match fsx::remove(&agent.path, &ctx.policy()) {
            Ok(_) => {
                let verb = if ctx.disposal().is_trash() {
                    "to the Recycle Bin"
                } else {
                    "removed for good"
                };
                Outcome::ok(name, ctx.dry_run).with(format!("{verb}: {shown}"))
            }
            Err(err) => Outcome::failed(name, err),
        };
    }
    let (hive, key) = (hive(agent.scope), agent.place.key());
    // Written down before it is gone: this is the only way back.
    let Some((expand, command)) = registry::literal(hive, key, &agent.entry) else {
        return Outcome::failed(name, "its command could not be read, so it stays");
    };
    let undo = format!(
        "undo: reg add \"{}\\{key}\" /v \"{}\" /t {} /d \"{}\" /f",
        if agent.scope == Scope::User {
            "HKCU"
        } else {
            "HKLM"
        },
        agent.entry,
        if expand { "REG_EXPAND_SZ" } else { "REG_SZ" },
        command.replace('"', "\\\"")
    );
    if ctx.dry_run {
        return Outcome::new(name, Status::Simulated).with(shown).with(undo);
    }
    match registry::delete_value(hive, key, &agent.entry) {
        Ok(()) => {
            let _ = registry::delete_value(hive, &agent.place.switch(), &agent.entry);
            Outcome::ok(name, false).with(undo)
        }
        Err(err) => Outcome::failed(name, err.to_string()),
    }
}

fn untouchable(agent: &Agent) -> Option<&'static str> {
    if agent.apple {
        Some("part of Windows — skipped for safety")
    } else if agent.place == Place::Service {
        Some("a service: change its startup type in services.msc")
    } else if agent.scope != Scope::User && !cmd::is_root() {
        Some("requires an administrator terminal")
    } else {
        None
    }
}

/// Lets an entry start or not, like the Startup tab of the Task Manager.
pub fn switch(agent: &Agent, on: bool, dry_run: bool) -> Outcome {
    let name = format!("{} {}", if on { "Enable" } else { "Disable" }, agent.label);
    if let Some(reason) = untouchable(agent) {
        return Outcome::skipped(name, reason);
    }
    if agent.loaded == on {
        return Outcome::skipped(name, if on { "already on" } else { "already off" });
    }
    let done = if dry_run { Ok(()) } else { mark(agent, on) };
    match done {
        Ok(()) => Outcome::ok(name, dry_run).with(format::tilde(&agent.path)),
        Err(err) => Outcome::failed(name, err.to_string()),
    }
}

fn mark(agent: &Agent, on: bool) -> io::Result<()> {
    let mut mark = [0u8; 12];
    mark[0] = if on { 2 } else { 3 };
    if !on {
        // When it was turned off, which the Task Manager also writes.
        let now = (format::epoch_now() + 11_644_473_600) * 10_000_000;
        mark[4..].copy_from_slice(&now.to_le_bytes());
    }
    registry::set_binary(
        hive(agent.scope),
        &agent.place.switch(),
        &agent.entry,
        &mark,
    )
}

pub fn summary(agents: &[Agent]) -> (usize, usize) {
    let own = agents.iter().filter(|agent| agent.apple).count();
    (own, agents.len() - own)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_program_of_a_command() {
        let split = |text: &str| {
            let (program, rest) = split_command(text);
            (program.to_lowercase(), rest)
        };
        for (command, program, rest) in [
            (
                r#""C:\A b\x.exe" --go "y z""#,
                r"c:\a b\x.exe",
                r#"--go "y z""#,
            ),
            (r"C:\A b\x.exe -s", r"c:\a b\x.exe", "-s"),
            (r"C:\x.exe.d\y.EXE", r"c:\x.exe.d\y.exe", ""),
            ("MsiExec.exe /X{1}", "msiexec.exe", "/X{1}"),
            ("rundll32 a,b", "rundll32", "a,b"),
            (r"\??\C:\x.exe", r"c:\x.exe", ""),
        ] {
            assert_eq!(split(command), (program.into(), rest.into()), "{command}");
        }
        for command in [r"\SystemRoot\System32\a.exe", r"system32\a.exe -k"] {
            assert!(
                split(command).0.ends_with(r":\windows\system32\a.exe"),
                "{command}"
            );
        }
    }

    #[test]
    fn reads_the_switch_of_the_task_manager() {
        for (mark, on) in [
            (None, true),
            (Some([2u8, 0]), true),
            (Some([4, 0]), true),
            (Some([3, 0]), false),
            (Some([7, 0]), false),
        ] {
            assert_eq!(is_on(mark.as_ref().map(|m| m.as_slice())), on, "{mark:?}");
        }
        // Windows always has some of its own, and none of it can be touched.
        let own: Vec<Agent> = collect().into_iter().filter(|a| a.apple).collect();
        assert!(!own.is_empty() && own.iter().all(|agent| untouchable(agent).is_some()));
    }
}
