//! What is wrong with the machine right now, and what to do about it.
//!
//! One list of findings, ordered by how much they hurt, each with the command
//! that fixes it. `doctor` prints it, the watchdog turns the worst of it into
//! notifications.

use crate::sys::by_os;
use serde::Serialize;

use super::ram;
use crate::format;
use crate::sys::fsx;
use crate::sys::machine::{Machine, Pressure};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Bad,
    Warn,
    Info,
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub level: Level,
    pub text: String,
    /// The command that addresses it.
    pub fix: Option<String>,
}

fn finding(level: Level, text: impl Into<String>, fix: Option<&str>) -> Finding {
    Finding {
        level,
        text: text.into(),
        fix: fix.map(str::to_string),
    }
}

/// Everything worth saying about the machine, the worst first.
pub fn check(machine: &Machine, snapshot: &ram::Snapshot, dev: &[ram::DevProcess]) -> Vec<Finding> {
    let mut found = Vec::new();
    let gb = |bytes: u64| bytes as f64 / 1_073_741_824.0;

    if let Some(disk) = &machine.disk {
        let free_share = (disk.free * 100).checked_div(disk.total).unwrap_or(100);
        if disk.free < 10 * 1_073_741_824 || free_share < 5 {
            found.push(finding(
                Level::Bad,
                format!(
                    "only {} free on disk: {} slows down and updates fail",
                    format::size(disk.free),
                    crate::sys::OS
                ),
                Some("detox clean"),
            ));
        } else if free_share < 15 {
            found.push(finding(
                Level::Warn,
                format!("{} free on disk ({free_share}%)", format::size(disk.free)),
                Some("detox scan all"),
            ));
        }
    }

    match machine.memory.pressure {
        Pressure::Critical => found.push(finding(
            Level::Bad,
            by_os(
                "memory pressure is critical: apps are being frozen",
                "memory pressure is critical: apps stall, and may be killed",
                "memory pressure is critical: programs may fail to get any",
            ),
            Some("detox ram --quit"),
        )),
        Pressure::Warn => found.push(finding(
            Level::Warn,
            by_os(
                "memory pressure is high: macOS is compressing and swapping",
                "memory pressure is high: programs wait for memory",
                "memory pressure is high: Windows is compressing and paging",
            ),
            Some("detox ram --quit"),
        )),
        _ => {}
    }

    let swap = &machine.swap;
    // A full page file grows on Windows: the pressure tells when it cannot.
    if !cfg!(windows) && swap.total > 0 && swap.used * 100 / swap.total >= 90 {
        found.push(finding(
            Level::Warn,
            format!(
                "swap nearly full: {} of {}",
                format::size(swap.used),
                format::size(swap.total)
            ),
            Some("detox ram --quit"),
        ));
    }
    // Swap is only given back when what sits in it is touched again, and
    // most of it never is: a restart is the one thing that clears it.
    if machine.uptime_days >= 7 && gb(swap.used) >= 2.0 {
        found.push(finding(
            Level::Warn,
            format!(
                "up for {} days with {} in swap: a restart gives it back",
                machine.uptime_days,
                format::size(swap.used)
            ),
            Some(by_os(
                "Apple menu › Restart",
                "sudo reboot",
                "Start menu › Restart",
            )),
        ));
    }

    let idle: Vec<&ram::DevProcess> = dev.iter().filter(|d| d.orphaned && !d.daemon).collect();
    if !idle.is_empty() {
        let bytes: u64 = idle.iter().map(|d| d.process.bytes).sum();
        found.push(finding(
            Level::Warn,
            format!(
                "{} developer tool(s) outlived their editor or terminal ({})",
                idle.len(),
                format::size(bytes)
            ),
            Some("detox ram --dev"),
        ));
    }
    let dev_bytes: u64 = dev.iter().map(|d| d.process.bytes).sum();
    if dev_bytes >= 1_073_741_824 {
        found.push(finding(
            Level::Info,
            format!("developer tools hold {} of memory", format::size(dev_bytes)),
            Some("detox ram --dev"),
        ));
    }

    for group in snapshot.groups.iter().filter(|g| !g.system) {
        let cpu: f64 = group.processes.iter().map(|p| p.cpu).sum();
        if cpu >= 80.0 {
            found.push(finding(
                Level::Warn,
                format!("{} is using {:.0}% CPU", group.name, cpu),
                Some("detox top"),
            ));
        }
    }
    if let Some(heaviest) = snapshot.groups.iter().find(|g| !g.system)
        && machine.memory.total > 0
        && heaviest.bytes * 100 / machine.memory.total >= 15
    {
        found.push(finding(
            Level::Info,
            format!(
                "{} alone holds {}",
                heaviest.name,
                format::size(heaviest.bytes)
            ),
            Some("detox ram --quit"),
        ));
    }

    if !fsx::has_full_disk_access() {
        found.push(finding(
            Level::Info,
            if cfg!(windows) {
                "not an administrator: the logs and updates of Windows cannot be measured"
            } else {
                "no Full Disk Access: the trash and some caches cannot be measured"
            },
            Some("detox doctor --fix"),
        ));
    }

    #[cfg(target_os = "linux")]
    for (what, command) in super::linux::system_leftovers() {
        found.push(finding(Level::Info, what, Some(&command)));
    }

    if let Some(battery) = &machine.battery
        && battery.health_percent < 80
    {
        found.push(finding(
            Level::Warn,
            format!(
                "battery at {}% of its design capacity ({}): service is recommended",
                battery.health_percent,
                battery.cycles_label()
            ),
            None,
        ));
    }

    found.sort_by_key(|f| f.level);
    found
}

/// Opens the Full Disk Access pane of System Settings.
pub fn open_full_disk_access() -> Result<(), String> {
    if cfg!(windows) {
        return Err(fsx::full_disk_access_hint().to_string());
    }
    crate::sys::cmd::run(
        "open",
        &["x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles"],
    )
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::machine::{Disk, Memory, Swap};

    fn machine(free_gb: u64, swap_used_gb: u64, days: u64, pressure: Pressure) -> Machine {
        let gb = 1_073_741_824;
        Machine {
            memory: Memory {
                total: 16 * gb,
                pressure,
                ..Memory::default()
            },
            swap: Swap {
                total: 4 * gb,
                used: swap_used_gb * gb,
            },
            disk: Some(Disk {
                total: 460 * gb,
                free: free_gb * gb,
                ..Disk::default()
            }),
            uptime_days: days,
            ..Machine::default()
        }
    }

    fn snapshot() -> ram::Snapshot {
        ram::Snapshot {
            memory: Memory::default(),
            swap: Swap::default(),
            free_percent: None,
            groups: Vec::new(),
            hidden_groups: 0,
            hidden_bytes: 0,
        }
    }

    #[test]
    fn a_long_uptime_with_swap_asks_for_a_restart() {
        let found = check(&machine(100, 3, 10, Pressure::Normal), &snapshot(), &[]);
        assert!(found.iter().any(|f| f.text.contains("restart")));
        let fresh = check(&machine(100, 3, 1, Pressure::Normal), &snapshot(), &[]);
        assert!(!fresh.iter().any(|f| f.text.contains("restart")));
    }

    #[test]
    fn a_full_disk_comes_first() {
        let found = check(&machine(5, 0, 0, Pressure::Warn), &snapshot(), &[]);
        assert_eq!(found[0].level, Level::Bad);
        assert!(found[0].text.contains("disk"));
    }
}
