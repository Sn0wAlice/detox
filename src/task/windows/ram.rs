//! What `ram` needs to know about Windows: which processes run, which
//! application each belongs to, and how to stop them.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use super::{Group, Killed, Process};
use crate::sys::machine::Memory;
use crate::sys::win::{folder, process};
use crate::task::agents;

/// 100 ns since 1601, the clock of processes.
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            since.as_nanos() as u64 / 100 + 116_444_736_000_000_000
        })
}

/// Processor time each process had used at the last listing, and when that
/// was: what makes `top` live rather than an average since launch.
static LAST: Mutex<Option<Listing>> = Mutex::new(None);

/// The time of a listing, and the processor time of each `(pid, start)`.
type Listing = (u64, HashMap<(u32, u64), u64>);

pub fn running_processes() -> Vec<Process> {
    let list = process::list();
    let now = now();
    let mut last = LAST.lock().ok();
    let before = last.as_mut().and_then(|last| last.take());
    let found = list
        .iter()
        .map(|process| {
            let seen = before.as_ref().and_then(|(at, busy)| {
                // Two listings too close to each other measure noise.
                let since = now.saturating_sub(*at);
                let used = busy.get(&(process.pid, process.started))?;
                (since > 2_000_000).then(|| (process.busy.saturating_sub(*used), since))
            });
            let age = now.saturating_sub(process.started);
            // The first seconds of a program say nothing: ours looked greedy.
            let (busy, over) = seen.unwrap_or((process.busy, age.max(100_000_000)));
            Process {
                pid: process.pid,
                ppid: process.parent,
                user: process::user(process.pid),
                name: process
                    .name
                    .strip_suffix(".exe")
                    .unwrap_or(&process.name)
                    .to_string(),
                path: process.path.clone(),
                bytes: process.bytes,
                cpu: busy as f64 * 100.0 / over as f64,
                elapsed: elapsed(age / 10_000_000),
                args: None,
            }
        })
        .collect();
    if let Some(mut last) = last {
        *last = Some((
            now,
            list.iter().map(|p| ((p.pid, p.started), p.busy)).collect(),
        ));
    }
    found
}

/// The way `ps` writes it: `3-04:12:33`.
fn elapsed(seconds: u64) -> String {
    let (days, hours) = (seconds / 86_400, seconds / 3600 % 24);
    let rest = format!("{:02}:{:02}", seconds / 60 % 60, seconds % 60);
    match (days, hours) {
        (0, 0) => rest,
        (0, _) => format!("{hours:02}:{rest}"),
        _ => format!("{days}-{hours:02}:{rest}"),
    }
}

pub fn command_lines() -> HashMap<u32, String> {
    process::list()
        .iter()
        .filter_map(|p| Some((p.pid, process::command_line(p.pid)?)))
        .collect()
}

pub fn free_percent() -> Option<u8> {
    let memory = Memory::collect();
    (memory.free * 100)
        .checked_div(memory.total)
        .map(|share| share as u8)
}

/// Folders that belong to a publisher and hold one folder per application.
const VENDORS: [&str; 16] = [
    "adobe",
    "amd",
    "bravesoftware",
    "common files",
    "corsair",
    "docker",
    "google",
    "intel",
    "jetbrains",
    "lenovo",
    "logitech",
    "microsoft",
    "mozilla",
    "nvidia corporation",
    "programs",
    "realtek",
];

/// The folder an application is installed in, and its name.
pub fn bundle_of(path: &str) -> Option<(String, PathBuf)> {
    let homes = [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "LOCALAPPDATA",
        "APPDATA",
    ]
    .iter()
    .filter_map(|variable| folder(variable))
    .map(|folder| folder.to_string_lossy().into_owned())
    .collect::<Vec<_>>();
    bundle_in(path, &homes)
}

fn bundle_in(path: &str, homes: &[String]) -> Option<(String, PathBuf)> {
    if is_system(path) {
        return None;
    }
    let parts: Vec<&str> = path.split('\\').collect();
    // `parts[..end]` is the folder; its last part, the name. The executable
    // itself is never one.
    let bundle = |end: usize| {
        (end < parts.len()).then(|| (parts[end - 1].to_string(), parts[..end].join("\\").into()))
    };
    let after = |name: &str| {
        parts
            .iter()
            .position(|part| part.eq_ignore_ascii_case(name))
    };
    if let Some(at) = after("WindowsApps")
        && at + 2 < parts.len()
    {
        // `Microsoft.WindowsTerminal_1.2.3.0_x64__8wekyb3d8bbwe`
        let (_, folder) = bundle(at + 2)?;
        let package = parts[at + 1].split('_').next()?;
        return Some((package.rsplit('.').next()?.to_string(), folder));
    }
    if let Some(at) = after("steamapps")
        && parts
            .get(at + 1)
            .is_some_and(|part| part.eq_ignore_ascii_case("common"))
    {
        return bundle(at + 3);
    }
    let home = homes.iter().find(|home| {
        path.get(..home.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(home))
            && path[home.len()..].starts_with('\\')
    })?;
    let mut end = home.split('\\').count() + 1;
    if parts
        .get(end - 1)
        .is_some_and(|part| part.eq_ignore_ascii_case("Temp"))
    {
        return None;
    }
    while end + 1 < parts.len() && VENDORS.contains(&parts[end - 1].to_lowercase().as_str()) {
        end += 1;
    }
    bundle(end)
}

/// Windows itself. What it will not name is its own too: guessing the other
/// way would offer to end it.
pub fn is_system(path: &str) -> bool {
    let path = path.to_lowercase();
    let windows = folder("SystemRoot").map_or_else(
        || r"c:\windows".to_string(),
        |windows| windows.to_string_lossy().to_lowercase(),
    );
    !path.contains('\\')
        || path.starts_with(&format!(r"{windows}\"))
        || path.contains(r"\windowsapps\microsoftwindows.")
        || path.contains(r"\programdata\microsoft\")
        || path.contains(r"\program files\windows defender")
}

pub fn autostart_groups() -> HashMap<String, Vec<String>> {
    let mut groups: HashMap<String, Vec<String>> = HashMap::new();
    for agent in agents::collect() {
        if agent.apple || !agent.loaded {
            continue;
        }
        let Some(program) = agent.program.as_deref() else {
            continue;
        };
        let name = bundle_of(program).map_or_else(|| process::stem(program), |(name, _)| name);
        groups.entry(name).or_default().push(agent.label);
    }
    groups
}

/// Asks the windows of an application to close; with `force`, ends its
/// processes at once. The first can refuse, or ask to save.
pub fn kill(group: &Group, force: bool, dry_run: bool) -> Killed {
    let own = std::process::id();
    let targets: Vec<&Process> = group.processes.iter().filter(|p| p.pid != own).collect();
    let pids: Vec<u32> = targets.iter().map(|p| p.pid).collect();
    let mut report = Killed {
        group: group.name.clone(),
        signal: if force { "terminate" } else { "close" },
        bytes: group.bytes,
        terminated: Vec::new(),
        survived: Vec::new(),
        errors: Vec::new(),
    };
    if dry_run {
        report.terminated = pids;
        return report;
    }
    if force {
        for process in &targets {
            if let Err(err) = process::terminate(process.pid) {
                report
                    .errors
                    .push(format!("{} [{}]: {err}", process.name, process.pid));
            }
        }
    } else if process::close_windows(&pids) == 0 {
        report.errors.push(
            "it shows no window this session can close: --force ends it, without saving"
                .to_string(),
        );
        report.survived = pids;
        return report;
    }
    // Closing takes a moment, and may be waiting for an answer.
    for _ in 0..if force { 5 } else { 30 } {
        std::thread::sleep(Duration::from_millis(100));
        if !pids.iter().any(|&pid| process::is_alive(pid)) {
            break;
        }
    }
    (report.survived, report.terminated) =
        pids.into_iter().partition(|&pid| process::is_alive(pid));
    report
}

/// Closes an application. The service it may have installed goes on: it
/// belongs to the system, and shows no window.
pub fn quit(group: &Group, dry_run: bool) -> Killed {
    let me = std::env::var("USERNAME").unwrap_or_default();
    let mut group = group.clone();
    group.processes.retain(|process| process.user == me);
    kill(&group, false, dry_run)
}

/// Ends one developer tool. They have no window to close: at once, then.
pub fn stop(pid: u32, dry_run: bool) -> Result<(), String> {
    if dry_run {
        return Ok(());
    }
    process::terminate(pid).map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_belongs_to_the_folder_of_its_application() {
        let homes = [
            r"C:\Program Files",
            r"C:\Program Files (x86)",
            r"C:\Users\me\AppData\Local",
        ]
        .map(String::from);
        let name = |path: &str| bundle_in(path, &homes).map(|(name, _)| name);
        for (path, expected) in [
            (
                r"C:\Program Files\Mozilla Firefox\firefox.exe",
                "Mozilla Firefox",
            ),
            (
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                "Chrome",
            ),
            (
                r"c:\program files (x86)\Microsoft\Edge\Application\1\msedge.exe",
                "Edge",
            ),
            (
                r"C:\Program Files\JetBrains\PyCharm 2026.2.3\bin\pycharm64.exe",
                "PyCharm 2026.2.3",
            ),
            (
                r"C:\Users\me\AppData\Local\Programs\Microsoft VS Code\Code.exe",
                "Microsoft VS Code",
            ),
            (
                r"C:\Users\me\AppData\Local\Discord\app-1.0\Discord.exe",
                "Discord",
            ),
            (
                r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.2_x64__8wekyb3d8bbwe\wt.exe",
                "WindowsTerminal",
            ),
            (
                r"D:\steam\steamapps\common\Some Game\bin\game.exe",
                "Some Game",
            ),
        ] {
            assert_eq!(name(path).as_deref(), Some(expected), "{path}");
        }
        for path in [
            r"C:\Windows\System32\svchost.exe",
            r"C:\Users\me\AppData\Local\Temp\setup.exe",
            r"C:\Program Files\lonely.exe",
            r"C:\Program Files (x86)x\App\a.exe",
            r"D:\tools\thing.exe",
            "",
        ] {
            assert_eq!(name(path), None, "{path}");
        }
        assert!(is_system("") && is_system("Registry") && is_system(r"C:\WINDOWS\explorer.exe"));
        assert!(!is_system(r"D:\tools\thing.exe") && !is_system(r"C:\WindowsOld\x.exe"));
    }

    #[test]
    fn elapsed_reads_like_ps() {
        assert_eq!(elapsed(753), "12:33");
        assert_eq!(elapsed(15_153), "04:12:33");
        assert_eq!(elapsed(3 * 86_400 + 753), "3-00:12:33");
    }
}
