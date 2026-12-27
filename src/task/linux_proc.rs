//! Processes, read from `/proc`: `ps` and `top` are not always installed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::ram::Process;
use crate::sys::{fsx, linux, par};

/// Clock ticks per second in `/proc`, on every architecture Linux gives to
/// programs, whatever the kernel's own rate.
const TICKS: f64 = 100.0;

/// What `/proc/<pid>/stat` says.
struct Stat {
    pid: u32,
    comm: String,
    state: char,
    ppid: u32,
    kernel: bool,
    /// Processor time used, in ticks.
    cpu: u64,
    /// Start, in ticks since boot.
    start: u64,
}

fn parse_stat(text: &str) -> Option<Stat> {
    // The name is in parentheses, and may hold spaces and parentheses.
    let (pid, rest) = text.split_once(" (")?;
    let (comm, rest) = rest.rsplit_once(") ")?;
    let fields: Vec<&str> = rest.split(' ').collect();
    let number = |index: usize| fields.get(index)?.trim().parse::<u64>().ok();
    Some(Stat {
        pid: pid.parse().ok()?,
        comm: comm.to_string(),
        state: fields.first()?.chars().next()?,
        ppid: number(1)? as u32,
        // PF_KTHREAD
        kernel: number(6)? & 0x0020_0000 != 0,
        cpu: number(11)? + number(12)?,
        start: number(19)?,
    })
}

fn stat(pid: u32) -> Option<Stat> {
    parse_stat(&linux::read(format!("/proc/{pid}/stat")))
}

fn stats() -> Vec<Stat> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| stat(entry.file_name().to_str()?.parse().ok()?))
        .filter(|stat| stat.state != 'Z')
        .collect()
}

/// Processor time of every process at some point, and the share of a core
/// each one was using up to there.
struct Sample {
    at: Instant,
    /// By pid and start time: a pid is given again.
    ticks: HashMap<(u32, u64), u64>,
    shares: HashMap<u32, f64>,
}

impl Sample {
    fn take(stats: &[Stat], before: Option<&Sample>) -> Self {
        let at = Instant::now();
        let shares = before.map_or_else(HashMap::new, |before| {
            let seconds = at.duration_since(before.at).as_secs_f64();
            let share = |stat: &Stat| {
                let then = before.ticks.get(&(stat.pid, stat.start)).copied();
                stat.cpu.saturating_sub(then.unwrap_or(0)) as f64 / TICKS / seconds * 100.0
            };
            stats.iter().map(|stat| (stat.pid, share(stat))).collect()
        });
        Self {
            at,
            ticks: stats
                .iter()
                .map(|stat| ((stat.pid, stat.start), stat.cpu))
                .collect(),
            shares,
        }
    }
}

/// Shares of a core used since the last call, or over a moment for the first.
fn cpu_shares(stats: &mut Vec<Stat>) -> HashMap<u32, f64> {
    static LAST: Mutex<Option<Sample>> = Mutex::new(None);
    let mut last = match LAST.lock() {
        Ok(last) => last,
        Err(poisoned) => poisoned.into_inner(),
    };
    // Two calls in a row: too short a time to measure anything over.
    if let Some(sample) = &*last
        && sample.at.elapsed() < Duration::from_millis(250)
    {
        return sample.shares.clone();
    }
    let before = last.take().unwrap_or_else(|| {
        let first = Sample::take(stats, None);
        std::thread::sleep(Duration::from_millis(300));
        *stats = self::stats();
        first
    });
    let now = Sample::take(stats, Some(&before));
    let shares = now.shares.clone();
    *last = Some(now);
    shares
}

/// Lists processes with their memory footprint.
pub fn running() -> Vec<Process> {
    let mut stats = stats();
    let shares = cpu_shares(&mut stats);
    let uptime = linux::uptime();
    // The footprint of a large process takes the kernel milliseconds.
    par::map(
        &stats,
        |stat| {
            let path = program(stat);
            Process {
                pid: stat.pid,
                ppid: stat.ppid,
                user: owner(stat.pid),
                name: Path::new(&path)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string(),
                path,
                bytes: footprint(stat.pid),
                cpu: shares.get(&stat.pid).copied().unwrap_or(0.0),
                elapsed: elapsed((uptime - stat.start as f64 / TICKS).max(0.0) as u64),
                args: None,
            }
        },
        |_, _| {},
    )
}

/// The executable: a path, or a bare name when it cannot be known, which is
/// enough to be treated as the system's (see `is_system`).
fn program(stat: &Stat) -> String {
    if stat.kernel {
        return stat.comm.clone();
    }
    if let Ok(exe) = std::fs::read_link(format!("/proc/{}/exe", stat.pid)) {
        let exe = exe.to_string_lossy();
        // Replaced by an update while it runs.
        return exe.strip_suffix(" (deleted)").unwrap_or(&exe).to_string();
    }
    // Somebody else's: its command line stays readable.
    let line = linux::read(format!("/proc/{}/cmdline", stat.pid));
    let first = line.split('\0').next().unwrap_or_default();
    if first.starts_with('/') {
        first.split(' ').next().unwrap_or(first).to_string()
    } else {
        stat.comm.clone()
    }
}

/// Memory held, shared pages split between those that share them. Resident
/// size for a process that is not the user's: the kernel keeps the rest.
fn footprint(pid: u32) -> u64 {
    let figure = |file: &str, key: &str| {
        let text = linux::read(format!("/proc/{pid}/{file}"));
        let line = text.lines().find_map(|line| line.strip_prefix(key))?;
        Some(line.split_whitespace().next()?.parse::<u64>().ok()? * 1024)
    };
    figure("smaps_rollup", "Pss:")
        .or_else(|| figure("status", "VmRSS:"))
        .unwrap_or(0)
}

/// Time since launch the way `ps` writes it: `3-04:12:33`.
fn elapsed(seconds: u64) -> String {
    let (days, hours) = (seconds / 86_400, seconds / 3600 % 24);
    let rest = format!("{:02}:{:02}", seconds / 60 % 60, seconds % 60);
    match (days, hours) {
        (0, 0) => rest,
        (0, _) => format!("{hours:02}:{rest}"),
        _ => format!("{days}-{hours:02}:{rest}"),
    }
}

/// Accounts of `/etc/passwd`, by number.
fn accounts() -> &'static HashMap<u32, String> {
    static ACCOUNTS: OnceLock<HashMap<u32, String>> = OnceLock::new();
    ACCOUNTS.get_or_init(|| {
        linux::read("/etc/passwd")
            .lines()
            .filter_map(|line| {
                let mut fields = line.split(':');
                let name = fields.next()?.to_string();
                Some((fields.nth(1)?.parse().ok()?, name))
            })
            .collect()
    })
}

/// Name of an account, or its number when a directory server knows it alone.
fn account(uid: u32) -> String {
    (accounts().get(&uid).cloned()).unwrap_or_else(|| uid.to_string())
}

/// Name of the user running detox.
pub fn me() -> String {
    account(fsx::uid())
}

fn owner(pid: u32) -> String {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(format!("/proc/{pid}"))
        .map(|meta| account(meta.uid()))
        .unwrap_or_default()
}

/// Programs that make the session: stopping one takes the desktop, the sound
/// or the terminal with it. Matched against the start of the name.
const SESSION: &[&str] = &[
    "systemd",
    "(sd-pam)",
    "dbus-",
    "init",
    "login",
    "sshd",
    "sudo",
    "su",
    "bash",
    "zsh",
    "fish",
    "dash",
    "sh",
    "ash",
    "busybox",
    "tmux",
    "screen",
    "Xorg",
    "Xwayland",
    "gnome-shell",
    "gnome-session",
    "gnome-keyring",
    "gsd-",
    "gdm-",
    "sddm",
    "lightdm",
    "kwin",
    "plasma",
    "kded",
    "ksmserver",
    "kwalletd",
    "startplasma",
    "sway",
    "Hyprland",
    "cinnamon-",
    "xfce4-",
    "xfwm4",
    "mate-",
    "lxqt-",
    "pipewire",
    "wireplumber",
    "pulseaudio",
    "gvfsd",
    "xdg-",
    "at-spi",
    "ibus-",
    "fcitx",
    "polkit",
    "goa-",
    "dconf-",
    "evolution-",
    "tracker-",
    "localsearch",
    "ssh-agent",
    "gpg-agent",
];

/// Whether a process belongs to the system or to the session, rather than
/// being an application one may want to stop.
pub fn is_system(process: &Process) -> bool {
    let number = accounts()
        .iter()
        .find(|(_, name)| **name == process.user)
        .map(|(uid, _)| *uid)
        .or_else(|| process.user.parse().ok());
    !process.path.starts_with('/')
        // Up to 999: accounts of services. 65534: nobody.
        || number.is_none_or(|uid| uid < 1000 || uid == 65534)
        || SESSION.iter().any(|name| {
            // `sh` must not stand for `shotwell`.
            process.name == *name
                || (name.len() > 4 && process.name.starts_with(name))
        })
}

/// The folder of an application that has one of its own, and its name. What
/// sits in a folder shared by all, like `/usr/bin`, has none.
pub fn bundle_of(path: &str) -> Option<(String, PathBuf)> {
    let parts: Vec<&str> = path.strip_prefix('/')?.split('/').collect();
    let (&program, folders) = parts.split_last()?;
    let depth = match folders {
        // `/opt/google/chrome/chrome`: those three file theirs by vendor.
        ["opt", "google" | "microsoft" | "brave.com", _, ..] => 3,
        ["opt", _, ..] | ["snap", _, ..] => 2,
        // `/usr/lib/firefox/firefox`, not `/usr/lib/x86_64-linux-gnu/…`.
        ["usr", "lib" | "lib64" | "share", name, ..]
            if program.starts_with(name) || name.starts_with(program) =>
        {
            3
        }
        _ => return None,
    };
    let folder = PathBuf::from(format!("/{}", folders[..depth].join("/")));
    Some((folders[depth - 1].to_string(), folder))
}

/// Full command lines, per PID.
pub fn command_lines() -> HashMap<u32, String> {
    stats()
        .into_iter()
        .map(|stat| {
            let line = linux::read(format!("/proc/{}/cmdline", stat.pid));
            (stat.pid, line.replace('\0', " ").trim().to_string())
        })
        .filter(|(_, line)| !line.is_empty())
        .collect()
}

/// True while the process runs: one that ended and that its parent has not
/// noticed yet is gone.
pub fn is_alive(pid: u32) -> bool {
    stat(pid).is_some_and(|stat| stat.state != 'Z')
}

/// Sends `-TERM` or `-KILL`. The `kill` command is not always there.
pub fn signal(name: &str, pid: u32) -> Result<(), String> {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    let number = if name == "-KILL" { 9 } else { 15 };
    // Zero and the negative ones stand for whole groups of processes.
    let pid = i32::try_from(pid).ok().filter(|pid| *pid > 0);
    let pid = pid.ok_or("not a process")?;
    // SAFETY: takes two integers, and touches no memory of ours.
    if unsafe { kill(pid, number) } == 0 {
        return Ok(());
    }
    let err = std::io::Error::last_os_error();
    Err(match err.raw_os_error() {
        Some(3) => "No such process".to_string(),
        _ => err.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_with_parentheses_does_not_shift_the_fields() {
        let line = "42 (a) (b c) S 7 42 42 0 -1 4194304 1 0 0 0 150 50 0 0 20 0 1 0 9000 1 1";
        let stat = parse_stat(line).unwrap();
        assert_eq!((stat.pid, stat.ppid, stat.state), (42, 7, 'S'));
        assert_eq!((stat.cpu, stat.start), (200, 9000));
        assert_eq!(stat.comm, "a) (b c");
        assert!(!stat.kernel);
    }

    #[test]
    fn a_share_is_what_was_used_between_two_samples() {
        let at = |cpu, start| {
            vec![Stat {
                pid: 5,
                comm: String::new(),
                state: 'R',
                ppid: 1,
                kernel: false,
                cpu,
                start,
            }]
        };
        let mut before = Sample::take(&at(1000, 1), None);
        before.at -= Duration::from_secs(10);
        let share = |cpu, start| Sample::take(&at(cpu, start), Some(&before)).shares[&5];
        assert!((share(1500, 1) - 50.0).abs() < 1.0);
        // The pid was given to another process, which used 1 s of its own.
        assert!((share(100, 2) - 10.0).abs() < 1.0);
    }

    #[test]
    fn an_application_is_found_by_its_folder() {
        let name = |path| bundle_of(path).map(|(name, _)| name);
        assert_eq!(name("/opt/google/chrome/chrome").as_deref(), Some("chrome"));
        assert_eq!(name("/opt/Obsidian/obsidian").as_deref(), Some("Obsidian"));
        assert_eq!(name("/usr/share/code/code").as_deref(), Some("code"));
        assert_eq!(
            name("/snap/firefox/12/usr/lib/firefox/firefox").as_deref(),
            Some("firefox")
        );
        for shared in [
            "/usr/bin/node",
            "/usr/lib/x86_64-linux-gnu/libexec/kf6/kiod6",
            "/opt/tool",
            "bash",
        ] {
            assert_eq!(name(shared), None, "{shared}");
        }
    }

    #[test]
    fn this_very_test_is_a_process_like_another() {
        let pid = std::process::id();
        let all = running();
        let me = all.iter().find(|process| process.pid == pid).unwrap();
        assert!(me.bytes > 0 && me.path.starts_with('/'), "{me:?}");
        assert!(is_alive(pid) && !is_alive(u32::MAX));
        assert!(command_lines().contains_key(&pid));
        assert!(signal("-TERM", 0).is_err(), "never a whole group");
        assert_eq!(elapsed(3 * 86_400 + 4 * 3600 + 61), "3-04:01:01");
    }
}
