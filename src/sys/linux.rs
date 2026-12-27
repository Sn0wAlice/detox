//! What Linux says about itself, read from `/proc` and `/sys`: a minimal
//! install has no `ps`, no `which` and no `free`.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::machine::{Battery, Disk, Memory, Pressure, Swap};
use super::{cmd, fsx};

/// A small file as text, empty when it cannot be read.
pub fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path)
        .map(|text| text.trim().to_string())
        .unwrap_or_default()
}

// ── mounts ──────────────────────────────────────────────────────────────────

/// One line of `/proc/self/mountinfo`.
#[derive(Debug, Clone, PartialEq)]
pub struct Mount {
    /// Folder of the filesystem that is mounted: `/`, or a subvolume.
    root: PathBuf,
    pub point: PathBuf,
    fstype: String,
    source: String,
}

fn parse_mounts(text: &str) -> Vec<Mount> {
    text.lines()
        .filter_map(|line| {
            // `36 35 98:0 /root /point rw,noatime master:1 - ext4 /dev/sda1 rw`
            let (left, right) = line.split_once(" - ")?;
            let mut left = left.split(' ').skip(3);
            let mut right = right.split(' ');
            Some(Mount {
                root: unescape(left.next()?),
                point: unescape(left.next()?),
                fstype: right.next()?.to_string(),
                source: right.next()?.to_string(),
            })
        })
        .collect()
}

/// The kernel writes a space as `\040`, and a backslash as `\134`.
fn unescape(raw: &str) -> PathBuf {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let octal = (bytes[at] == b'\\')
            .then(|| raw.get(at + 1..at + 4))
            .flatten()
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        out.push(octal.unwrap_or(bytes[at]));
        at += if octal.is_some() { 4 } else { 1 };
    }
    PathBuf::from(OsString::from_vec(out))
}

/// Everything mounted right now.
pub fn mounts() -> Vec<Mount> {
    parse_mounts(&read("/proc/self/mountinfo"))
}

/// The mounts holding files of this machine's own disks. Left out: what is
/// not a disk (`/proc`, tmpfs, overlays, snap images), what is elsewhere
/// (network), what was plugged in, and what is already seen at another place.
fn own(mounts: &[Mount]) -> Vec<&Mount> {
    let disks: Vec<&Mount> = mounts
        .iter()
        .filter(|m| {
            let device = m.source.starts_with("/dev/") && !m.source.starts_with("/dev/loop");
            let image = matches!(m.fstype.as_str(), "squashfs" | "erofs" | "iso9660" | "udf");
            let guest = ["/media", "/mnt", "/run", "/sysroot"];
            // A container's is an overlay, a live system's too.
            m.point == Path::new("/")
                || ((device && !image && !m.fstype.starts_with("fuse")) || m.fstype == "zfs")
                    && !guest.iter().any(|dir| m.point.starts_with(dir))
        })
        .collect();
    disks
        .iter()
        .enumerate()
        .filter(|(index, mount)| {
            // A bind mount shows a folder that another mount already holds.
            !disks.iter().enumerate().any(|(other, held)| {
                held.source == mount.source
                    && mount.root.starts_with(&held.root)
                    && (held.root != mount.root || other < *index)
            })
        })
        .map(|(_, mount)| *mount)
        .collect()
}

fn foreign(mounts: &[Mount]) -> HashSet<PathBuf> {
    let own = own(mounts);
    mounts
        .iter()
        .map(|mount| &mount.point)
        .filter(|point| !own.iter().any(|mount| mount.point == **point))
        .cloned()
        .collect()
}

/// Whether something that is not this machine's disk is mounted there: a walk
/// must not enter it, nor count what it holds.
///
/// ponytail: read once, so what gets mounted during a run is not noticed, and
/// compared by path, so neither is a mount reached through a symlink.
pub fn is_foreign(path: &Path) -> bool {
    static FOREIGN: OnceLock<HashSet<PathBuf>> = OnceLock::new();
    FOREIGN.get_or_init(|| foreign(&mounts())).contains(path)
}

/// The mount a path lives on.
fn mount_of<'a>(mounts: &'a [Mount], path: &Path) -> Option<&'a Mount> {
    mounts
        .iter()
        .filter(|mount| path.starts_with(&mount.point))
        // The last one wins: it was mounted over the others.
        .max_by_key(|mount| mount.point.components().count())
}

/// Top folder of the volume a path lives on.
pub fn top_dir(path: &Path) -> PathBuf {
    mount_of(&mounts(), path).map_or_else(|| PathBuf::from("/"), |mount| mount.point.clone())
}

impl Disk {
    /// `df` in 1 KB blocks. Its own "used" is kept: total minus free would
    /// count the blocks ext4 reserves for root as files.
    pub fn collect(mount: &str) -> Option<Self> {
        let output = cmd::run("df", &["-kP", mount]).ok()?;
        parse_df(output.stdout.lines().nth(1)?).map(|(_, disk)| disk)
    }

    /// The disk of the home, or the system's when it is closer to being full:
    /// that is the one to worry about.
    pub fn main() -> Option<Self> {
        let disks = [
            Self::collect(&fsx::home().to_string_lossy()),
            Self::collect("/"),
        ];
        let fullest = disks.into_iter().flatten();
        fullest.max_by_key(|disk| disk.used_percent)
    }

    /// Every disk of the machine put together, for the view that shows them
    /// all: `/home` is often a disk of its own.
    pub fn whole() -> Option<Self> {
        let mounts = mounts();
        let mut points = vec![PathBuf::from("/"), fsx::home()];
        points.extend(own(&mounts).iter().map(|mount| mount.point.clone()));
        let mut args = vec!["-kP".into()];
        args.extend(points.into_iter().map(PathBuf::into_os_string));
        // It complains about a mount it may not enter, and lists the others.
        let output = cmd::run_raw("df", &args).ok()?;
        sum(output.stdout.lines().skip(1).filter_map(parse_df))
    }
}

/// Adds disks up, each once.
fn sum(rows: impl Iterator<Item = (String, Disk)>) -> Option<Disk> {
    let mut seen: Vec<(String, u64, u64)> = Vec::new();
    let mut all: Option<Disk> = None;
    for (source, disk) in rows {
        // Two mounts of one filesystem: same figures, whatever they are called.
        // A container's overlay carries those of the disk under it, and `free`
        // may move between two lines of `df`.
        let device = |source: &str| source.starts_with("/dev/");
        if seen.iter().any(|(s, t, f)| {
            (*t, *f) == (disk.total, disk.free)
                || (*s == source && device(&source))
                || (*t == disk.total && device(s) != device(&source))
        }) {
            continue;
        }
        // The datasets of a ZFS pool each announce the pool's free space.
        let pool = source.split('/').next().unwrap_or_default().to_string();
        let shared = !pool.is_empty()
            && seen
                .iter()
                .any(|(s, _, f)| s.split('/').next() == Some(&pool) && *f == disk.free);
        seen.push((source, disk.total, disk.free));
        let whole = all.get_or_insert_with(|| Disk {
            mount: disk.mount.clone(),
            ..Disk::default()
        });
        whole.used += disk.used;
        whole.total += if shared { disk.used } else { disk.total };
        whole.free += if shared { 0 } else { disk.free };
    }
    let mut whole = all?;
    whole.used_percent = percent(whole.used, whole.free);
    Some(whole)
}

/// One line of `df -kP`: device, total, used, available, percentage, mount.
fn parse_df(line: &str) -> Option<(String, Disk)> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    let kb = |index: usize| Some(fields.get(index)?.parse::<u64>().ok()? * 1024);
    let (total, used, free) = (kb(1)?, kb(2)?, kb(3)?);
    let disk = Disk {
        mount: fields.get(5..)?.join(" "),
        total,
        used,
        free,
        used_percent: percent(used, free),
    };
    Some((fields[0].to_string(), disk))
}

/// Share of what files may use, the way `df` counts it.
fn percent(used: u64, free: u64) -> u8 {
    (used * 100).div_ceil((used + free).max(1)) as u8
}

// ── machine ─────────────────────────────────────────────────────────────────

/// A figure of `/proc/meminfo`, in bytes.
fn meminfo(text: &str, key: &str) -> Option<u64> {
    let line = text.lines().find_map(|l| l.strip_prefix(key))?;
    let kb = line.strip_prefix(':')?.split_whitespace().next()?;
    Some(kb.parse::<u64>().ok()? * 1024)
}

impl Memory {
    pub fn collect() -> Self {
        let text = read("/proc/meminfo");
        let figure = |key| meminfo(&text, key);
        let total = figure("MemTotal").unwrap_or(0);
        let free = figure("MemFree").unwrap_or(0);
        // Files kept in memory "in case": given back as soon as it is needed.
        let available = figure("MemAvailable").unwrap_or(free);
        Self {
            total,
            used: total.saturating_sub(available),
            free,
            inactive: available.saturating_sub(free),
            compressed: figure("Zswap").unwrap_or(0) + zram(),
            pressure: Pressure::collect(),
        }
    }
}

/// Memory held by compressed swap devices, Fedora's default.
fn zram() -> u64 {
    let Ok(devices) = fs::read_dir("/sys/block") else {
        return 0;
    };
    devices
        .flatten()
        .filter(|device| device.file_name().to_string_lossy().starts_with("zram"))
        // `orig_data_size compr_data_size mem_used_total …`
        .filter_map(|device| {
            let stat = read(device.path().join("mm_stat"));
            stat.split_whitespace().nth(2)?.parse::<u64>().ok()
        })
        .sum()
}

impl Swap {
    pub fn collect() -> Self {
        let text = read("/proc/meminfo");
        let total = meminfo(&text, "SwapTotal").unwrap_or(0);
        Self {
            total,
            used: total.saturating_sub(meminfo(&text, "SwapFree").unwrap_or(0)),
        }
    }
}

impl Pressure {
    pub fn collect() -> Self {
        pressure(&read("/proc/pressure/memory"))
    }
}

/// Reads the kernel's stall figures: the share of the last minute that some,
/// or all, of the tasks spent waiting for memory. A kernel that does not keep
/// them gives no verdict.
fn pressure(text: &str) -> Pressure {
    // Judgement calls: systemd-oomd starts killing at 60 % of `full`.
    const SOME: f64 = 10.0;
    const FULL: f64 = 20.0;
    let stalled = |kind: &str| -> Option<f64> {
        let line = text.lines().find(|line| line.starts_with(kind))?;
        line.split("avg60=").nth(1)?.split(' ').next()?.parse().ok()
    };
    match (stalled("some"), stalled("full")) {
        (_, Some(full)) if full >= FULL => Pressure::Critical,
        (Some(some), _) if some >= SOME => Pressure::Warn,
        (Some(_), _) => Pressure::Normal,
        _ => Pressure::Unknown,
    }
}

impl Battery {
    pub fn collect() -> Option<Self> {
        fs::read_dir("/sys/class/power_supply")
            .ok()?
            .flatten()
            .find_map(|supply| battery(&supply.path()))
    }
}

fn battery(dir: &Path) -> Option<Battery> {
    let number = |name: &str| read(dir.join(name)).parse::<u64>().ok();
    // A wireless mouse has one too, with the scope `Device`.
    if read(dir.join("type")) != "Battery" || read(dir.join("scope")) == "Device" {
        return None;
    }
    // In energy or in charge, depending on the driver.
    let either = |what: &str| {
        number(&format!("energy_{what}")).or_else(|| number(&format!("charge_{what}")))
    };
    Some(Battery {
        cycles: number("cycle_count").unwrap_or(0),
        // Nobody says how many it was built for.
        design_cycles: 0,
        health_percent: (either("full")? * 100 / either("full_design")?.max(1)).min(100) as u8,
        charge_percent: number("capacity")?.min(100) as u8,
        plugged: read(dir.join("status")) != "Discharging",
    })
}

/// Distribution and kernel.
pub fn os_version() -> (String, String) {
    let release = read("/etc/os-release");
    let name = release
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))
        .map_or("Linux", |name| name.trim_matches('"'));
    (name.to_string(), read("/proc/sys/kernel/osrelease"))
}

/// Processor name and number of cores.
pub fn cpu() -> (String, u32) {
    let info = read("/proc/cpuinfo");
    let named = |key: &str| {
        let line = info.lines().find(|line| line.starts_with(key))?;
        Some(line.split_once(':')?.1.trim().to_string())
    };
    // ARM kernels give no name.
    let name = named("model name")
        .or_else(|| named("Model"))
        .unwrap_or_else(|| std::env::consts::ARCH.to_string());
    let cores = info.lines().filter(|line| line.starts_with("processor"));
    (name, cores.count() as u32)
}

/// Seconds since boot.
pub fn uptime() -> f64 {
    let text = read("/proc/uptime");
    let first = text.split(' ').next().unwrap_or_default();
    first.parse().unwrap_or(0.0)
}

/// Whether an executable is reachable through `PATH`.
pub fn exists(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).any(|dir| {
        fs::metadata(dir.join(program))
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    })
}

/// Shows a file's folder in the file manager.
pub fn reveal(path: &Path) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let screen = ["DISPLAY", "WAYLAND_DISPLAY"];
    // Without one it would start a text browser over this very screen.
    if !screen.iter().any(|name| std::env::var_os(name).is_some()) {
        return Err("no graphical session to open a file manager in".to_string());
    }
    Command::new("xdg-open")
        .arg(path.parent().unwrap_or(path))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("xdg-open: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOUNTS: &str = r"22 1 0:20 / /proc rw - proc proc rw
23 1 0:21 / /sys rw - sysfs sysfs rw
24 1 259:2 /@ / rw,relatime shared:1 - btrfs /dev/nvme0n1p2 rw,subvol=/@
25 24 259:2 /@home /home rw - btrfs /dev/nvme0n1p2 rw,subvol=/@home
26 24 259:1 / /boot rw - ext4 /dev/nvme0n1p1 rw
27 24 7:1 / /snap/core/1 ro - squashfs /dev/loop1 ro
28 24 0:50 / /tmp rw - tmpfs tmpfs rw
29 24 0:60 / /home/alice/nas rw - nfs4 nas:/export rw
30 24 0:61 / /home/alice/ssh rw - fuse.sshfs alice@host:/ rw
31 24 8:17 / /media/alice/My\040Key rw - vfat /dev/sdb1 rw
32 24 0:70 / /var/lib/docker/overlay2/x/merged rw - overlay overlay rw
33 24 259:2 /@home/alice/data /srv/data rw - btrfs /dev/nvme0n1p2 rw";

    #[test]
    fn a_walk_stays_on_the_disks_of_the_machine() {
        let mounts = parse_mounts(MOUNTS);
        assert_eq!(mounts.len(), 12);
        let foreign = foreign(&mounts);
        for inside in ["/", "/home", "/boot"] {
            assert!(!foreign.contains(Path::new(inside)), "{inside}");
        }
        // The last one is a bind mount: its files are counted in /home.
        for outside in [
            "/proc",
            "/sys",
            "/snap/core/1",
            "/tmp",
            "/home/alice/nas",
            "/home/alice/ssh",
            "/media/alice/My Key",
            "/var/lib/docker/overlay2/x/merged",
            "/srv/data",
        ] {
            assert!(foreign.contains(Path::new(outside)), "{outside}");
        }
    }

    #[test]
    fn a_path_belongs_to_the_closest_mount() {
        let mounts = parse_mounts(MOUNTS);
        let point = |path: &str| mount_of(&mounts, Path::new(path)).unwrap().point.clone();
        assert_eq!(
            point("/media/alice/My Key/x"),
            Path::new("/media/alice/My Key")
        );
        assert_eq!(point("/home/alice/x"), Path::new("/home"));
        assert_eq!(point("/homework"), Path::new("/"));
    }

    #[test]
    fn a_disk_is_added_once() {
        let rows = |text: &str| sum(text.lines().filter_map(parse_df)).unwrap();
        // One disk, though `free` moved while `df` was reading.
        let moved = rows("overlay 100 50 50 50% /\n/dev/vda1 100 51 49 51% /data");
        assert_eq!(moved.total, 100 * 1024);
        let two = rows(
            "/dev/sda1 1000 600 350 64% /\n/dev/sda1 1000 600 350 64% /home\n/dev/sda2 100 10 90 10% /boot",
        );
        assert_eq!((two.total, two.used), (1100 * 1024, 610 * 1024));
        // 50 blocks are reserved for root: neither used nor free.
        assert_eq!(two.free, 440 * 1024);
        let pool = rows("tank/root 500 100 400 20% /\ntank/home 700 300 400 43% /home");
        assert_eq!((pool.total, pool.free), (800 * 1024, 400 * 1024));
    }

    #[test]
    fn pressure_is_the_kernels_and_unknown_without_it() {
        let psi = |some: &str, full: &str| {
            pressure(&format!(
                "some avg10=0.00 avg60={some} avg300=0.00 total=1\nfull avg10=0.00 avg60={full} avg300=0.00 total=1"
            ))
        };
        assert_eq!(psi("0.00", "0.00"), Pressure::Normal);
        assert_eq!(psi("12.50", "3.00"), Pressure::Warn);
        assert_eq!(psi("60.00", "45.10"), Pressure::Critical);
        assert_eq!(pressure(""), Pressure::Unknown);
    }

    #[test]
    fn reads_meminfo_and_a_battery() {
        let text = "MemTotal:       16000 kB\nMemFree:  100 kB";
        assert_eq!(meminfo(text, "MemTotal"), Some(16000 * 1024));
        assert_eq!(meminfo(text, "Mem"), None);

        let dir = std::env::temp_dir().join(format!("detox-battery-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for (name, value) in [
            ("type", "Battery\n"),
            ("charge_full", "4000000\n"),
            ("charge_full_design", "5000000\n"),
            ("capacity", "57\n"),
            ("status", "Discharging\n"),
        ] {
            fs::write(dir.join(name), value).unwrap();
        }
        let found = battery(&dir).unwrap();
        assert_eq!((found.health_percent, found.charge_percent), (80, 57));
        assert!(!found.plugged);
        fs::write(dir.join("scope"), "Device\n").unwrap();
        assert!(battery(&dir).is_none(), "a mouse is not the machine");
        fs::remove_dir_all(&dir).unwrap();
    }
}
