//! Machine information.

use serde::Serialize;

#[cfg(target_os = "macos")]
use super::cmd;
#[cfg(windows)]
use super::win;

#[derive(Debug, Default, Clone, Serialize)]
pub struct Machine {
    pub os: String,
    pub build: String,
    pub host: String,
    pub cpu: String,
    pub cores: u32,
    pub memory: Memory,
    pub swap: Swap,
    pub disk: Option<Disk>,
    pub uptime: String,
    /// Whole days since boot.
    pub uptime_days: u64,
    pub battery: Option<Battery>,
}

/// How hard macOS is squeezing memory: the kernel's own verdict, which is what
/// decides when it starts compressing and swapping.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Pressure {
    Normal,
    Warn,
    Critical,
    #[default]
    Unknown,
}

impl Pressure {
    #[cfg(target_os = "macos")]
    pub fn collect() -> Self {
        match cmd::sysctl("kern.memorystatus_vm_pressure_level").as_deref() {
            Some("1") => Self::Normal,
            Some("2") => Self::Warn,
            Some("4") => Self::Critical,
            _ => Self::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Warn => super::by_os(
                "warning — macOS is compressing and swapping",
                "high — programs wait for memory",
                "warning — Windows says memory is low",
            ),
            Self::Critical => super::by_os(
                "critical — apps are being frozen",
                "critical — everything is stalling",
                "critical — nothing left to promise to programs",
            ),
            Self::Unknown => "unknown",
        }
    }
}

/// Battery wear, from the SMC as `ioreg` reports it.
#[derive(Debug, Clone, Serialize)]
pub struct Battery {
    pub cycles: u64,
    pub design_cycles: u64,
    /// Capacity left, as a share of the design capacity.
    pub health_percent: u8,
    pub charge_percent: u8,
    pub plugged: bool,
}

impl Battery {
    /// How many times it was charged, where the machine counts them.
    pub fn cycles_label(&self) -> String {
        match self.cycles {
            0 if cfg!(target_os = "linux") => "cycles not counted".to_string(),
            cycles => format!("{cycles} cycles"),
        }
    }
}

#[cfg(target_os = "macos")]
impl Battery {
    pub fn collect() -> Option<Self> {
        let out = cmd::run("ioreg", &["-rn", "AppleSmartBattery"]).ok()?;
        let text = out.stdout;
        let number = |key: &str| -> Option<u64> {
            let rest = text
                .split(&format!("\"{key}\"="))
                .nth(1)
                .or_else(|| text.split(&format!("\"{key}\" = ")).nth(1))?;
            rest.split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok()
        };
        let design = number("DesignCapacity")?;
        let max = number("AppleRawMaxCapacity")?;
        Some(Self {
            cycles: number("CycleCount").unwrap_or(0),
            design_cycles: number("DesignCycleCount9C").unwrap_or(1000),
            health_percent: (max * 100 / design.max(1)).min(100) as u8,
            charge_percent: number("CurrentCapacity").unwrap_or(0).min(100) as u8,
            plugged: text.contains("\"ExternalConnected\" = Yes"),
        })
    }
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct Memory {
    pub total: u64,
    pub used: u64,
    pub free: u64,
    pub inactive: u64,
    /// Held by the memory compressor.
    pub compressed: u64,
    pub pressure: Pressure,
}

/// Swap file usage.
#[derive(Debug, Default, Clone, Serialize)]
pub struct Swap {
    pub total: u64,
    pub used: u64,
}

#[cfg(not(target_os = "linux"))]
impl Swap {
    #[cfg(windows)]
    pub fn collect() -> Self {
        win::page_file()
    }

    /// Reads `vm.swapusage`: `total = 4096.00M  used = 2520.88M  free = 1575.12M`.
    #[cfg(not(windows))]
    pub fn collect() -> Self {
        let Some(raw) = cmd::sysctl("vm.swapusage") else {
            return Self::default();
        };

        let field = |key: &str| -> u64 {
            raw.split(key)
                .nth(1)
                .and_then(|rest| rest.split_whitespace().next())
                .and_then(parse_swap_size)
                .unwrap_or(0)
        };

        Self {
            total: field("total ="),
            used: field("used ="),
        }
    }
}

/// Parses a `vm.swapusage` size: `4096.00M`, `1.50G`.
#[cfg(any(target_os = "macos", test))]
fn parse_swap_size(input: &str) -> Option<u64> {
    let split = input.find(|c: char| !c.is_ascii_digit() && c != '.')?;
    let (number, unit) = input.split_at(split);
    let value: f64 = number.parse().ok()?;

    let multiplier = match unit {
        "K" => 1024.0,
        "M" => 1024.0 * 1024.0,
        "G" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };

    Some((value * multiplier) as u64)
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct Disk {
    pub mount: String,
    pub total: u64,
    pub used: u64,
    pub free: u64,
    pub used_percent: u8,
}

impl Machine {
    #[cfg(windows)]
    pub fn collect() -> Self {
        win::vitals::machine()
    }

    /// Gathers everything that is available.
    #[cfg(not(windows))]
    pub fn collect() -> Self {
        let (os, build) = os_version();
        let (cpu, cores) = cpu();
        Self {
            os,
            build,
            host: host(),
            cpu,
            cores,
            memory: Memory::collect(),
            swap: Swap::collect(),
            disk: Disk::main(),
            uptime: uptime(),
            uptime_days: uptime_days(),
            battery: Battery::collect(),
        }
    }
}

#[cfg(target_os = "linux")]
use super::linux::{cpu, os_version};

#[cfg(target_os = "linux")]
fn host() -> String {
    super::linux::read("/proc/sys/kernel/hostname")
}

#[cfg(target_os = "linux")]
fn uptime_days() -> u64 {
    super::linux::uptime() as u64 / 86_400
}

#[cfg(target_os = "linux")]
fn uptime() -> String {
    let minutes = super::linux::uptime() as u64 / 60;
    let clock = format!("{}:{:02}", minutes / 60 % 24, minutes % 60);
    match minutes / 1440 {
        0 => clock,
        days => format!("{days} days, {clock}"),
    }
}

#[cfg(target_os = "macos")]
fn host() -> String {
    cmd::run("scutil", &["--get", "ComputerName"])
        .map(|o| o.stdout)
        .unwrap_or_default()
}

/// Processor name and number of cores.
#[cfg(target_os = "macos")]
fn cpu() -> (String, u32) {
    let cores = cmd::sysctl("hw.ncpu").and_then(|v| v.parse().ok());
    let name = cmd::sysctl("machdep.cpu.brand_string").unwrap_or_default();
    (name, cores.unwrap_or(0))
}

/// macOS name + version, and build number.
#[cfg(target_os = "macos")]
fn os_version() -> (String, String) {
    let Ok(output) = cmd::run("sw_vers", &[] as &[&str]) else {
        return (String::new(), String::new());
    };

    let (mut name, mut version, mut build) = (String::new(), String::new(), String::new());
    for line in output.stdout.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim().to_string();
        match key.trim() {
            "ProductName" => name = value,
            "ProductVersion" => version = value,
            "BuildVersion" => build = value,
            _ => {}
        }
    }

    (format!("{name} {version}").trim().to_string(), build)
}

#[cfg(target_os = "macos")]
fn uptime_days() -> u64 {
    // `{ sec = 1794776939, usec = 255056 } Sun Nov 15 …`
    cmd::sysctl("kern.boottime")
        .and_then(|raw| {
            raw.split("sec = ")
                .nth(1)?
                .split(',')
                .next()?
                .trim()
                .parse::<u64>()
                .ok()
        })
        .map(|boot| crate::format::epoch_now().saturating_sub(boot) / 86_400)
        .unwrap_or(0)
}

#[cfg(target_os = "macos")]
fn uptime() -> String {
    let Ok(output) = cmd::run("uptime", &[] as &[&str]) else {
        return String::new();
    };
    output
        .stdout
        .split("up ")
        .nth(1)
        .map(|rest| {
            // `uptime` pads its fields, so collapse the runs of spaces.
            rest.split(',')
                .take(2)
                .map(|part| part.split_whitespace().collect::<Vec<_>>().join(" "))
                .collect::<Vec<_>>()
                .join(", ")
                .trim()
                .to_string()
        })
        .unwrap_or_default()
}

#[cfg(not(target_os = "linux"))]
impl Memory {
    #[cfg(windows)]
    pub fn collect() -> Self {
        win::memory()
    }

    #[cfg(not(windows))]
    pub fn collect() -> Self {
        let total = cmd::sysctl("hw.memsize")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let page_size: u64 = cmd::sysctl("hw.pagesize")
            .and_then(|v| v.parse().ok())
            .unwrap_or(16384);

        let Ok(output) = cmd::run("vm_stat", &[] as &[&str]) else {
            return Self {
                total,
                ..Self::default()
            };
        };

        let (mut free, mut active, mut inactive, mut wired, mut compressed) = (0, 0, 0, 0, 0);
        for line in output.stdout.lines() {
            let Some((label, value)) = line.split_once(':') else {
                continue;
            };
            let pages: u64 = value
                .trim()
                .trim_end_matches('.')
                .parse()
                .unwrap_or_default();
            let bytes = pages * page_size;

            match label.trim() {
                "Pages free" => free = bytes,
                "Pages active" => active = bytes,
                "Pages inactive" => inactive = bytes,
                l if l.starts_with("Pages wired") => wired = bytes,
                l if l.contains("occupied by compressor") => compressed = bytes,
                _ => {}
            }
        }

        Self {
            total,
            used: active + wired + compressed,
            free,
            inactive,
            compressed,
            pressure: Pressure::collect(),
        }
    }
}

/// Free space on a mount, right now.
///
/// Read again after a cleanup, it is the only honest answer to "did that
/// actually give me anything back?".
pub fn free_space(mount: &str) -> Option<u64> {
    // `/home` is often a disk of its own.
    #[cfg(target_os = "linux")]
    let home = super::fsx::home_join(mount.trim_start_matches('/'));
    #[cfg(target_os = "linux")]
    let mount = &home.to_string_lossy();
    #[cfg(windows)]
    let mount = &if mount == "/" {
        win::system_drive()
    } else {
        mount.to_string()
    };
    Disk::collect(mount).map(|disk| disk.free)
}

#[cfg(not(target_os = "linux"))]
impl Disk {
    /// The disk your files live on.
    pub fn main() -> Option<Self> {
        #[cfg(windows)]
        return win::disk(&win::system_drive());
        // `/` is the sealed system snapshot: its "used" is macOS alone.
        // Your files live on the Data volume of the same container.
        #[cfg(not(windows))]
        Self::collect("/System/Volumes/Data").or_else(|| Self::collect("/"))
    }

    #[cfg(windows)]
    pub fn collect(mount: &str) -> Option<Self> {
        win::disk(mount)
    }

    #[cfg(not(windows))]
    pub fn collect(mount: &str) -> Option<Self> {
        // `df -k` reports 1 KB blocks, whatever the locale.
        let output = cmd::run("df", &["-k", mount]).ok()?;
        let line = output.stdout.lines().nth(1)?;
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 6 {
            return None;
        }

        let kb = |index: usize| -> u64 { fields[index].parse::<u64>().unwrap_or(0) * 1024 };

        // APFS volumes share their container: what one volume reports as
        // used leaves out the others, so used is whatever is not free.
        let (total, free) = (kb(1), kb(3));
        let used = total.saturating_sub(free);
        Some(Self {
            mount: fields.last().unwrap_or(&mount).to_string(),
            total,
            used,
            free,
            used_percent: (used * 100).checked_div(total).unwrap_or(0) as u8,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_swap_sizes() {
        assert_eq!(parse_swap_size("4096.00M"), Some(4096 * 1024 * 1024));
        assert_eq!(parse_swap_size("1.50G"), Some(1024 * 1024 * 1024 * 3 / 2));
        assert_eq!(parse_swap_size("0"), None);
    }
}
