//! Cleaning targets: measurement and removal.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;

use super::{Ctx, Status, code, docker};
use crate::format;
use crate::sys::{
    cmd,
    fsx::{self, Disposal, Move, Policy},
};

/// How much a target is worth worrying about.
///
/// This is what separates "your next build puts it back" from "you will be
/// downloading this again", and it drives both the ordering of a scan and the
/// number of times the tool asks before acting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Risk {
    /// Pure cache: regenerated on demand, losing it costs nothing.
    Cache,
    /// Rebuildable, but it costs a download or a build.
    Rebuildable,
    /// Your data. Gone is gone.
    Data,
}

impl Risk {
    pub fn label(self) -> &'static str {
        match self {
            Risk::Cache => "cache",
            Risk::Rebuildable => "rebuildable",
            Risk::Data => "data",
        }
    }
}

/// An area of the disk `detox` knows how to measure and clean.
///
/// Each system only uses its own: see `EVERY`.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
#[value(rename_all = "kebab-case")]
pub enum Target {
    /// User caches (`~/Library/Caches`).
    Cache,
    /// Caches of sandboxed applications (`~/Library/Containers`).
    ContainerCache,
    /// Chromium caches kept in Application Support (Electron apps, Chrome).
    AppCache,
    /// Global caches of the package managers (npm, cargo, gradle…).
    PkgCache,
    /// User trash (`~/.Trash`).
    Trash,
    /// User trash plus the trash of every mounted volume.
    TrashAll,
    /// User logs (`~/Library/Logs`).
    Logs,
    /// `.DS_Store` files in the home directory.
    DsStore,
    /// Homebrew download cache.
    Homebrew,
    /// Docker: unused containers, images and build caches (never volumes).
    Docker,
    /// Xcode build data: DerivedData, DeviceSupport, simulator caches.
    Xcode,
    /// Build directories of your projects, trimmed rather than removed.
    Code,
    /// Xcode release archives (your data, asked for explicitly).
    XcodeArchives,
    /// iOS simulator devices (heavy, must be asked for explicitly).
    Simulators,
    /// Local backups of iPhones and iPads (your data, asked for explicitly).
    IosBackups,
    /// Virtual machines and container runtimes (your data, asked for explicitly).
    Vm,
    /// Windows: temporary files, the user's and the system's.
    Temp,
    /// Windows: what Windows Update downloaded.
    Updates,
    /// Windows: shaders compiled by the graphics drivers.
    Shaders,
    /// Windows: crash dumps and error reports.
    CrashDumps,
    /// Windows: Explorer's thumbnail and icon caches.
    Thumbs,
    /// Linux: packages the distribution's manager downloaded.
    SystemPackages,
    /// Linux: old files of the systemd journal.
    Journal,
}

impl Target {
    /// Targets covered by `all`.
    ///
    /// Anything holding data the user cannot get back for free is left out:
    /// simulators and iOS backups have to be named.
    #[cfg(target_os = "macos")]
    pub const DEFAULT: &[Target] = &[
        Target::Cache,
        Target::ContainerCache,
        Target::AppCache,
        Target::PkgCache,
        Target::Trash,
        Target::TrashAll,
        Target::Logs,
        Target::DsStore,
        Target::Homebrew,
        Target::Docker,
        Target::Xcode,
        Target::Code,
    ];

    /// Every target that can be named on the command line.
    #[cfg(target_os = "macos")]
    pub const EVERY: &[Target] = &[
        Target::Cache,
        Target::ContainerCache,
        Target::AppCache,
        Target::PkgCache,
        Target::Trash,
        Target::TrashAll,
        Target::Logs,
        Target::DsStore,
        Target::Homebrew,
        Target::Docker,
        Target::Xcode,
        Target::Code,
        Target::XcodeArchives,
        Target::Simulators,
        Target::IosBackups,
        Target::Vm,
    ];

    /// Targets measured by a bare `detox scan`.
    #[cfg(windows)]
    pub const QUICK: &[Target] = &[
        Target::Temp,
        Target::AppCache,
        Target::PkgCache,
        Target::Trash,
    ];

    #[cfg(windows)]
    pub const DEFAULT: &[Target] = Target::EVERY;

    /// Not `trash-all`: it holds what `trash` does, and would count it twice.
    #[cfg(target_os = "linux")]
    pub const DEFAULT: &[Target] = &[
        Target::Cache,
        Target::ContainerCache,
        Target::AppCache,
        Target::PkgCache,
        Target::Trash,
        Target::Logs,
        Target::Docker,
        Target::Code,
        Target::SystemPackages,
        Target::Journal,
    ];

    #[cfg(target_os = "linux")]
    pub const EVERY: &[Target] = &[
        Target::Cache,
        Target::ContainerCache,
        Target::AppCache,
        Target::PkgCache,
        Target::Trash,
        Target::TrashAll,
        Target::Logs,
        Target::Docker,
        Target::Code,
        Target::Vm,
        Target::SystemPackages,
        Target::Journal,
    ];

    #[cfg(target_os = "linux")]
    pub const QUICK: &[Target] = &[
        Target::Cache,
        Target::PkgCache,
        Target::Trash,
        Target::Logs,
        Target::SystemPackages,
        Target::Journal,
    ];

    #[cfg(windows)]
    pub const EVERY: &[Target] = &[
        Target::Temp,
        Target::AppCache,
        Target::PkgCache,
        Target::Trash,
        Target::Updates,
        Target::Shaders,
        Target::CrashDumps,
        Target::Logs,
        Target::Thumbs,
        Target::Docker,
    ];

    /// Targets measured by a bare `detox scan`.
    #[cfg(target_os = "macos")]
    pub const QUICK: &[Target] = &[
        Target::Cache,
        Target::PkgCache,
        Target::Trash,
        Target::Logs,
        Target::Xcode,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Target::Cache => "User caches",
            Target::ContainerCache => "Sandboxed app caches",
            Target::AppCache if cfg!(windows) => "Browser & app caches",
            Target::AppCache => "Electron & Chrome caches",
            Target::PkgCache => "Package manager caches",
            Target::Trash if cfg!(windows) => "Recycle Bin",
            Target::Trash => "Trash",
            Target::TrashAll => "Trash (all volumes)",
            Target::Logs => "Logs",
            Target::DsStore => ".DS_Store files",
            Target::Homebrew => "Homebrew cache",
            Target::Docker => "Docker (images, builds)",
            Target::Xcode => "Xcode build data",
            Target::Code => "Project build dirs (sweep)",
            Target::XcodeArchives => "Xcode archives",
            Target::Simulators => "iOS simulators",
            Target::IosBackups => "iOS device backups",
            Target::Vm => "Virtual machines",
            Target::Temp => "Temporary files",
            Target::Updates => "Windows Update downloads",
            Target::Shaders => "Shader caches",
            Target::CrashDumps => "Crash dumps & reports",
            Target::Thumbs => "Thumbnail caches",
            Target::SystemPackages => "System package downloads",
            Target::Journal => "Old system journals",
        }
    }

    /// Short name used on the command line.
    pub fn slug(self) -> &'static str {
        match self {
            Target::Cache => "cache",
            Target::ContainerCache => "container-cache",
            Target::AppCache => "app-cache",
            Target::PkgCache => "pkg-cache",
            Target::Trash => "trash",
            Target::TrashAll => "trash-all",
            Target::Logs => "logs",
            Target::DsStore => "ds-store",
            Target::Homebrew => "homebrew",
            Target::Docker => "docker",
            Target::Xcode => "xcode",
            Target::Code => "code",
            Target::XcodeArchives => "xcode-archives",
            Target::Simulators => "simulators",
            Target::IosBackups => "ios-backups",
            Target::Vm => "vm",
            Target::Temp => "temp",
            Target::Updates => "updates",
            Target::Shaders => "shaders",
            Target::CrashDumps => "crash-dumps",
            Target::Thumbs => "thumbs",
            Target::SystemPackages => "sys-packages",
            Target::Journal => "journal",
        }
    }

    /// The target a command-line slug names.
    pub fn from_slug(slug: &str) -> Option<Target> {
        Target::EVERY
            .iter()
            .copied()
            .find(|target| target.slug() == slug)
    }

    /// Whether cleaning this target this way cannot be undone.
    pub fn is_irreversible(self, disposal: Disposal) -> bool {
        self.always_purges() || disposal == Disposal::Purge
    }

    /// What losing this target actually costs.
    pub fn risk(self) -> Risk {
        match self {
            Target::Cache
            | Target::ContainerCache
            | Target::AppCache
            | Target::Logs
            | Target::DsStore
            | Target::Homebrew
            | Target::Temp
            | Target::Shaders
            | Target::CrashDumps
            | Target::Journal
            | Target::Thumbs => Risk::Cache,
            Target::PkgCache
            | Target::Docker
            | Target::Xcode
            | Target::Code
            | Target::Simulators
            | Target::SystemPackages
            | Target::Updates => Risk::Rebuildable,
            // An archive is the only copy of the dSYMs for a build that
            // shipped. Rebuilding produces different ones, so a crash report
            // from the version already out there stops symbolicating.
            Target::Trash
            | Target::TrashAll
            | Target::XcodeArchives
            | Target::IosBackups
            | Target::Vm => Risk::Data,
        }
    }

    /// The age below which the target leaves things alone. Windows programs
    /// park what they are working on in the temporary folder, an installer
    /// waiting for a restart included.
    fn age_floor(self, min_age_days: u64) -> u64 {
        min_age_days.max(u64::from(self == Target::Temp))
    }

    /// Whether the target needs Full Disk Access to be seen at all.
    pub fn needs_full_disk_access(self) -> bool {
        matches!(self, Target::ContainerCache | Target::IosBackups)
            || cfg!(windows) && matches!(self, Target::Updates | Target::Logs)
    }

    /// Targets for which moving to the trash makes no sense: emptying the
    /// trash into the trash, or piling up thousands of identically named
    /// `.DS_Store` files.
    fn always_purges(self) -> bool {
        matches!(
            self,
            Target::Trash
                | Target::TrashAll
                | Target::DsStore
                | Target::SystemPackages
                | Target::Journal
        )
    }

    #[cfg(windows)]
    fn strategy(self) -> Strategy {
        match self {
            Target::Trash => Strategy::RecycleBin,
            Target::Docker => Strategy::Docker,
            _ => Strategy::Dirs(super::windows::paths(self)),
        }
    }

    #[cfg(target_os = "linux")]
    fn strategy(self) -> Strategy {
        match self {
            Target::Docker => Strategy::Docker,
            Target::Code => Strategy::Code,
            _ => Strategy::Dirs(super::linux::paths(self)),
        }
    }

    #[cfg(target_os = "macos")]
    fn strategy(self) -> Strategy {
        match self {
            Target::Cache => Strategy::Dirs(vec![fsx::home_join("Library/Caches")]),
            Target::ContainerCache => Strategy::Dirs(container_caches()),
            Target::AppCache => {
                let mut found = Vec::new();
                let root = fsx::home_join("Library/Application Support");
                chromium_caches(&root, 4, Path::new(""), &mut found);
                Strategy::Dirs(found)
            }
            Target::PkgCache => Strategy::Dirs(package_caches()),
            Target::Trash => Strategy::Dirs(vec![fsx::home_join(".Trash")]),
            Target::TrashAll => Strategy::Dirs(all_trashes()),
            Target::Logs => Strategy::Dirs(vec![fsx::home_join("Library/Logs")]),
            Target::DsStore => Strategy::DsStore,
            Target::Homebrew => Strategy::Homebrew,
            Target::Docker => Strategy::Docker,
            Target::Code => Strategy::Code,
            Target::XcodeArchives => {
                Strategy::Dirs(vec![fsx::home_join("Library/Developer/Xcode/Archives")])
            }
            Target::Xcode => Strategy::Dirs(vec![
                fsx::home_join("Library/Developer/Xcode/DerivedData"),
                fsx::home_join("Library/Developer/Xcode/iOS DeviceSupport"),
                fsx::home_join("Library/Developer/Xcode/watchOS DeviceSupport"),
                fsx::home_join("Library/Developer/Xcode/tvOS DeviceSupport"),
                fsx::home_join("Library/Developer/CoreSimulator/Caches"),
            ]),
            Target::Simulators => Strategy::Dirs(vec![fsx::home_join(
                "Library/Developer/CoreSimulator/Devices",
            )]),
            Target::IosBackups => Strategy::Dirs(vec![fsx::home_join(
                "Library/Application Support/MobileSync/Backup",
            )]),
            Target::Vm => Strategy::Dirs(virtual_machines()),
            Target::Temp
            | Target::Updates
            | Target::Shaders
            | Target::CrashDumps
            | Target::SystemPackages
            | Target::Journal
            | Target::Thumbs => Strategy::Dirs(Vec::new()),
        }
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
enum Strategy {
    /// Empty the contents of these directories; a file goes whole.
    Dirs(Vec<PathBuf>),
    #[cfg(windows)]
    RecycleBin,
    /// Walk the home directory looking for `.DS_Store` files.
    DsStore,
    /// Delegate to `brew cleanup`.
    Homebrew,
    /// Delegate to the `docker … prune` commands.
    Docker,
    /// Sweep the build directories of every project (see `code`).
    Code,
}

/// Global caches of the package managers.
///
/// All of it is re-downloadable, and all of it is invisible to `files dev`,
/// which only ever looks at what sits inside a project.
#[cfg(target_os = "macos")]
fn package_caches() -> Vec<PathBuf> {
    [
        // JavaScript
        ".npm/_cacache",
        "Library/Caches/Yarn",
        ".cache/yarn",
        "Library/pnpm/store",
        ".local/share/pnpm/store",
        ".bun/install/cache",
        // Rust
        ".cargo/registry/cache",
        ".cargo/registry/src",
        // Go
        "go/pkg/mod/cache/download",
        // JVM
        ".gradle/caches",
        ".m2/repository",
        // Python
        "Library/Caches/pip",
        ".cache/pip",
        "Library/Caches/uv",
        // Swift and Objective-C
        "Library/Caches/org.swift.swiftpm",
        "Library/Caches/CocoaPods",
        // PHP, .NET, Dart
        "Library/Caches/composer",
        ".nuget/packages",
        ".pub-cache",
    ]
    .iter()
    .map(|suffix| fsx::home_join(suffix))
    .collect()
}

/// Where virtual machines and container runtimes keep their disk images.
///
/// Tens of gigabytes that nothing else on the machine accounts for — and real
/// data, so this target is never part of `all`.
#[cfg(target_os = "macos")]
pub fn virtual_machines() -> Vec<PathBuf> {
    [
        ".colima",
        ".lima",
        ".local/share/containers",
        "VirtualBox VMs",
        ".vagrant.d/boxes",
        "Virtual Machines.localized",
        "Parallels",
    ]
    .iter()
    .map(|suffix| fsx::home_join(suffix))
    .collect()
}

/// Caches that sandboxed applications keep inside their own container, out of
/// reach of the plain `~/Library/Caches` sweep.
#[cfg(target_os = "macos")]
fn container_caches() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for root in ["Library/Containers", "Library/Group Containers"] {
        let Ok(entries) = std::fs::read_dir(fsx::home_join(root)) else {
            continue;
        };
        for entry in entries.flatten() {
            let cache = entry.path().join("Data/Library/Caches");
            if cache.is_dir() {
                dirs.push(cache);
            }
            let group_cache = entry.path().join("Library/Caches");
            if group_cache.is_dir() {
                dirs.push(group_cache);
            }
        }
    }
    dirs
}

/// Caches Chromium keeps next to its profile, in Application Support rather
/// than `~/Library/Caches`: every Electron app (Discord, Slack, VS Code,
/// Notion, Claude…) and Chrome itself. Only directories inside a real
/// Chromium profile — one holding `Preferences` or `Local Storage` — count,
/// so a folder that merely happens to be called `Cache` is left alone.
///
/// Looks `depth` folders under `root`, and never in `skip`.
pub fn chromium_caches(root: &Path, depth: usize, skip: &Path, found: &mut Vec<PathBuf>) {
    const NAMES: [&str; 10] = [
        "Cache",
        "Code Cache",
        "GPUCache",
        "DawnCache",
        "DawnGraphiteCache",
        "DawnWebGPUCache",
        "GrShaderCache",
        "ShaderCache",
        "Service Worker/CacheStorage",
        "Service Worker/ScriptCache",
    ];
    fn visit(dir: &Path, depth: usize, skip: &Path, found: &mut Vec<PathBuf>) {
        if dir == skip {
            return;
        }
        let profile = dir.join("Preferences").is_file() || dir.join("Local Storage").is_dir();
        if profile {
            found.extend(
                NAMES
                    .iter()
                    .map(|name| dir.join(name))
                    .filter(|p| p.is_dir()),
            );
        }
        if depth == 0 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let cache = profile
                && NAMES
                    .iter()
                    .any(|n| n.split('/').next() == Some(name.as_str()));
            if !cache && entry.file_type().is_ok_and(|t| t.is_dir()) {
                visit(&entry.path(), depth - 1, skip, found);
            }
        }
    }
    visit(root, depth, skip, found);
}

/// User trash plus the trash of every mounted volume — the current user's own,
/// never the other accounts' on that volume.
#[cfg(target_os = "macos")]
fn all_trashes() -> Vec<PathBuf> {
    let mut dirs = vec![fsx::home_join(".Trash")];
    let uid = fsx::uid();

    if let Ok(volumes) = std::fs::read_dir("/Volumes") {
        for volume in volumes.flatten() {
            let mine = volume.path().join(".Trashes").join(uid.to_string());
            if mine.is_dir() {
                dirs.push(mine);
            }
        }
    }
    dirs
}

/// Space taken by a target.
#[derive(Debug, Clone, Serialize)]
pub struct Measure {
    pub target: Target,
    pub label: &'static str,
    pub risk: Risk,
    /// Reclaimable bytes, counted as blocks on disk.
    pub bytes: u64,
    /// Number of items involved.
    pub items: usize,
    /// Directories that could not be read.
    pub denied: usize,
    /// Why the target is unavailable on this machine.
    pub unavailable: Option<String>,
    /// What each entry weighed, so a `clean` right after need not walk again.
    #[serde(skip)]
    pub entries: Vec<(PathBuf, u64)>,
}

impl Measure {
    fn new(target: Target, bytes: u64, items: usize, denied: usize) -> Self {
        Self {
            target,
            label: target.label(),
            risk: target.risk(),
            bytes,
            items,
            denied,
            unavailable: None,
            entries: Vec::new(),
        }
    }

    fn unavailable(target: Target, reason: impl Into<String>) -> Self {
        Self {
            target,
            label: target.label(),
            risk: target.risk(),
            bytes: 0,
            items: 0,
            denied: 0,
            unavailable: Some(reason.into()),
            entries: Vec::new(),
        }
    }
}

/// Whether there is something to look at. On Windows a target can name a file,
/// and a path it will not even say exists is refused, not missing.
fn is_there(path: &Path) -> bool {
    if cfg!(windows) {
        path.try_exists().unwrap_or(true)
    } else {
        path.is_dir() || cfg!(target_os = "linux") && path.is_file()
    }
}

/// The entries a target would act on: everything in its directories, minus
/// what is too recent to be considered idle.
/// The entries of the target's directories, and how many of those could not
/// be listed at all. Skipping one quietly is how an unreadable `~/.Trash`
/// used to measure a confident 0 B.
fn entries_of(dirs: &[&PathBuf], min_age_days: u64) -> (Vec<PathBuf>, usize) {
    // In parallel: a sandboxed container macOS refuses costs a few
    // milliseconds of TCC each, and there are hundreds of them.
    let list = |dir: &&PathBuf| {
        if dir.is_file() {
            Ok(vec![(*dir).clone()])
        } else {
            fsx::entries_of(dir)
        }
    };
    let listed = crate::sys::par::map(dirs, list, |_, _| {});

    let mut entries = Vec::new();
    let mut unreadable = 0;
    for found in listed {
        let Ok(found) = found else {
            unreadable += 1;
            continue;
        };
        for path in found {
            if min_age_days == 0 || fsx::age_days(&path) >= min_age_days {
                entries.push(path);
            }
        }
    }
    (entries, unreadable)
}

/// Measures the reclaimable space of a target, changing nothing.
///
/// `min_age_days` leaves alone anything touched recently — a cache an
/// application is using right now is not reclaimable in any useful sense.
pub fn measure(target: Target, min_age_days: u64) -> Measure {
    match target.strategy() {
        Strategy::Dirs(dirs) => {
            let existing: Vec<&PathBuf> = dirs.iter().filter(|d| is_there(d)).collect();
            if existing.is_empty() {
                #[cfg(target_os = "linux")]
                if let Some(reason) = super::linux::unavailable(target) {
                    return Measure::unavailable(target, reason);
                }
                return Measure::unavailable(target, "directory not found");
            }

            // Every entry of the target measured in one pass: the threads share
            // one set of counted inodes, so a file hard-linked between two
            // package stores is counted once, not once per store.
            let (entries, unlisted) = entries_of(&existing, target.age_floor(min_age_days));
            let (each, sizer) = fsx::measure_each(&entries);
            let bytes = each.iter().sum();
            let items = entries.len();
            let denied = sizer.denied + unlisted;

            let mut measure = Measure::new(target, bytes, items, denied);
            measure.entries = entries.into_iter().zip(each).collect();
            if denied > 0 && bytes == 0 {
                measure.unavailable =
                    Some(format!("unreadable — {}", fsx::full_disk_access_hint()));
            }
            measure
        }
        #[cfg(windows)]
        Strategy::RecycleBin => {
            let (items, unlisted) = super::windows::deleted(min_age_days);
            let paths: Vec<PathBuf> = items.into_iter().map(|item| item.content).collect();
            let (bytes, sizer) = fsx::measure_all(&paths);
            Measure::new(target, bytes, paths.len(), sizer.denied + unlisted)
        }
        Strategy::DsStore => {
            let _ = min_age_days;
            let (files, denied) = ds_store_files();
            let bytes = files.iter().map(|(_, size)| size).sum();
            Measure::new(target, bytes, files.len(), denied)
        }
        Strategy::Docker => match docker::availability().and_then(|()| docker::reclaimable()) {
            Ok(reclaimable) => {
                Measure::new(target, reclaimable.bytes, reclaimable.details.len(), 0)
            }
            Err(reason) => Measure::unavailable(target, reason),
        },
        Strategy::Code => {
            let sweeps = code::plan(code::threshold(min_age_days), &|_| {});
            let bytes = sweeps.iter().map(code::Sweep::bytes).sum();
            let mut measure = Measure::new(target, bytes, sweeps.len(), 0);
            measure.entries = sweeps
                .iter()
                .flat_map(|sweep| sweep.paths.iter().cloned())
                .collect();
            measure
        }
        Strategy::Homebrew => match homebrew_cache() {
            Ok(cache) => Measure::new(
                target,
                fsx::size_of(&cache),
                std::fs::read_dir(&cache)
                    .map(|entries| entries.flatten().count())
                    .unwrap_or(0),
                0,
            ),
            Err(reason) => Measure::unavailable(target, reason),
        },
    }
}

/// Applications that are running right now and whose cache is about to go.
///
/// Emptying the cache of a live application ranges from harmless to a
/// corrupted profile, and the memory snapshot already knows exactly who is
/// running — so this costs one existing call and no new dependency.
pub fn running_conflicts(targets: &[Target]) -> Vec<String> {
    let touches_caches = targets.iter().any(|target| {
        matches!(
            target,
            Target::Cache | Target::ContainerCache | Target::AppCache
        )
    });
    if !touches_caches {
        return Vec::new();
    }
    #[cfg(windows)]
    return super::windows::running_browsers();

    #[cfg(target_os = "linux")]
    return super::linux::running_conflicts();

    #[cfg(target_os = "macos")]
    mac_conflicts()
}

#[cfg(target_os = "macos")]
fn mac_conflicts() -> Vec<String> {
    let snapshot = super::ram::snapshot(false);
    let mut names = Vec::new();

    for group in &snapshot.groups {
        let Some(bundle) = &group.bundle else {
            continue;
        };
        let Some(id) = super::orphans::bundle_id(bundle) else {
            continue;
        };

        let support = fsx::home_join("Library/Application Support").join(&group.name);
        let has_cache = support.join("Cache").is_dir()
            || support.join("Code Cache").is_dir()
            || fsx::home_join("Library/Caches").join(&id).is_dir()
            || fsx::home_join("Library/Containers")
                .join(&id)
                .join("Data/Library/Caches")
                .is_dir();

        if has_cache {
            names.push(group.name.clone());
        }
    }

    names.sort();
    names.dedup();
    names
}

/// Result of cleaning a target.
#[derive(Debug, Clone, Serialize)]
pub struct Cleaned {
    pub target: Target,
    pub label: &'static str,
    pub status: Status,
    /// What was done to the entries.
    pub disposal: Disposal,
    /// Bytes removed for good (or that would be, in dry-run mode).
    pub freed: u64,
    /// Bytes moved to the trash: recoverable, reclaimed once it is emptied.
    pub trashed: u64,
    /// Items removed.
    pub removed: usize,
    /// Items the configuration protected.
    pub excluded: usize,
    pub messages: Vec<String>,
    /// Trash moves, kept for the journal rather than for display.
    #[serde(skip)]
    pub moves: Vec<Move>,
}

impl Cleaned {
    /// Space the run accounted for, wherever it went.
    pub fn total(&self) -> u64 {
        self.freed + self.trashed
    }

    pub(super) fn skipped(target: Target, reason: impl Into<String>) -> Self {
        Self {
            target,
            label: target.label(),
            status: Status::Skipped,
            disposal: Disposal::Purge,
            freed: 0,
            trashed: 0,
            removed: 0,
            excluded: 0,
            messages: vec![reason.into()],
            moves: Vec::new(),
        }
    }
}

/// Cleans a target, reusing whatever a recent scan already measured.
pub fn clean(target: Target, ctx: &Ctx, known: &super::sizes::Sizes) -> Cleaned {
    #[cfg(target_os = "linux")]
    if matches!(target, Target::SystemPackages | Target::Journal) {
        return super::linux::clean_system(target, ctx, &measure(target, 0));
    }
    // Some targets can only ever be purged, whatever the user asked for.
    let policy = if target.always_purges() {
        ctx.policy().purging()
    } else {
        ctx.policy()
    };

    match target.strategy() {
        Strategy::Dirs(dirs) => clean_dirs(target, &dirs, &policy, ctx, known),
        #[cfg(windows)]
        Strategy::RecycleBin => {
            let (items, denied) = super::windows::deleted(ctx.min_age_days);
            if items.is_empty() && denied > 0 {
                return Cleaned {
                    status: Status::Failed,
                    messages: vec![format!("{denied} deleted item(s) could not be read")],
                    ..Cleaned::skipped(target, "")
                };
            }
            finish(
                target,
                super::windows::empty(items, &policy),
                Vec::new(),
                &policy,
                ctx,
            )
        }
        Strategy::DsStore => clean_ds_store(target, &policy, ctx),
        Strategy::Homebrew => clean_homebrew(target, ctx),
        Strategy::Docker => clean_docker(target, ctx),
        Strategy::Code => clean_code(target, &policy, ctx),
    }
}

fn clean_code(target: Target, policy: &Policy, ctx: &Ctx) -> Cleaned {
    let days = code::threshold(ctx.min_age_days);
    let mut removal = fsx::Removal::default();
    let mut messages = vec![format!("stale for {days}+ day(s)")];
    let mut tool_freed = 0;
    let mut failed = Vec::new();
    let mut planned = 0;

    let log = |line: String| ctx.printer.log(line);
    log(format!("finding projects under ~ (stale = {days}+ day(s))"));
    let sweeps = code::plan(days, &log);
    log(format!(
        "{} project(s) with something to trim",
        sweeps.len()
    ));
    for sweep in sweeps {
        if policy.excludes.blocks(&sweep.dir) {
            removal.excluded += 1;
            continue;
        }
        let project = format::tilde(&sweep.project);
        if sweep.commands.is_empty() {
            for (path, bytes) in &sweep.paths {
                let verb = if ctx.dry_run {
                    "would remove"
                } else {
                    "removing"
                };
                log(format!(
                    "{verb} {} ({})",
                    format::tilde(path),
                    format::size(*bytes)
                ));
            }
            let paths: Vec<PathBuf> = sweep.paths.iter().map(|(p, _)| p.clone()).collect();
            let sizes: Vec<Option<u64>> = sweep.paths.iter().map(|(_, b)| Some(*b)).collect();
            removal.merge(fsx::remove_measured(&paths, &sizes, policy));
            messages.push(format!("{project} — {}", format::size(sweep.bytes())));
            continue;
        }
        planned += sweep.commands.len();
        for command in &sweep.commands {
            messages.push(format!("{project} — {}", command.join(" ")));
            if ctx.dry_run {
                continue;
            }
            log(format!("{project}: {}", command.join(" ")));
            match code::run(command, &sweep.project, &sweep.dir) {
                Ok(freed) => {
                    log(format!("  freed {}", format::size(freed)));
                    tool_freed += freed;
                }
                Err(err) => failed.push(err),
            }
        }
        if ctx.dry_run {
            tool_freed += sweep.estimate;
        }
    }

    let prunes = code::prunes();
    planned += prunes.len();
    for prune in prunes {
        messages.push(prune.command.join(" "));
        if ctx.dry_run {
            continue;
        }
        log(format!(
            "{} (in {})",
            prune.command.join(" "),
            format::tilde(&prune.dir)
        ));
        match code::run(&prune.command, &fsx::home(), &prune.dir) {
            Ok(freed) => {
                log(format!("  freed {}", format::size(freed)));
                tool_freed += freed;
            }
            Err(err) => failed.push(err),
        }
    }

    // A tool's work counts as removal: the bytes are gone for good.
    removal.freed += tool_freed;
    if failed.len() < planned {
        removal.removed += planned - failed.len();
    }
    removal.errors.extend(failed);
    finish(target, removal, messages, policy, ctx)
}

fn clean_docker(target: Target, ctx: &Ctx) -> Cleaned {
    if let Err(reason) = docker::availability() {
        return Cleaned::skipped(target, reason);
    }

    let reclaimable = docker::reclaimable().unwrap_or_default();

    if ctx.dry_run {
        let mut messages = reclaimable.details.clone();
        messages.extend(docker::planned_commands());
        return Cleaned {
            status: Status::Simulated,
            freed: reclaimable.bytes,
            messages,
            ..Cleaned::skipped(target, "")
        };
    }

    if reclaimable.bytes == 0 {
        return Cleaned::skipped(target, "nothing to reclaim");
    }

    match docker::prune() {
        Ok(pruned) => Cleaned {
            status: Status::Ok,
            freed: pruned.freed,
            messages: pruned.messages,
            ..Cleaned::skipped(target, "")
        },
        Err(err) => Cleaned {
            status: Status::Failed,
            messages: vec![err],
            ..Cleaned::skipped(target, "")
        },
    }
}

fn clean_dirs(
    target: Target,
    dirs: &[PathBuf],
    policy: &Policy,
    ctx: &Ctx,
    known: &super::sizes::Sizes,
) -> Cleaned {
    let existing: Vec<&PathBuf> = dirs.iter().filter(|d| is_there(d)).collect();
    if existing.is_empty() {
        return Cleaned::skipped(target, "directory not found");
    }

    let mut messages = Vec::new();
    for dir in &existing {
        messages.push(format::tilde(dir));
    }

    // The same list the measurement used: what was announced is what goes.
    let age = target.age_floor(ctx.min_age_days);
    let (entries, unlisted) = entries_of(&existing, age);
    if age > ctx.min_age_days {
        messages.push("what changed in the last day is left alone".to_string());
    }
    if entries.is_empty() && unlisted > 0 {
        // A failure, not a skip: what was asked for did not happen.
        return Cleaned {
            status: Status::Failed,
            messages: vec![format!("unreadable — {}", fsx::full_disk_access_hint())],
            ..Cleaned::skipped(target, "")
        };
    }
    let sizes = known.lookup(&entries);
    let removal = fsx::remove_measured(&entries, &sizes, policy);

    if removal.removed == 0 {
        messages.clear();
    }
    finish(target, removal, messages, policy, ctx)
}

fn clean_ds_store(target: Target, policy: &Policy, ctx: &Ctx) -> Cleaned {
    let mut removal = fsx::Removal::default();
    let (files, _) = ds_store_files();

    for (path, _) in files {
        match fsx::remove(&path, policy) {
            Ok(result) => removal.merge(result),
            Err(err) => removal.errors.push(err),
        }
    }

    finish(target, removal, Vec::new(), policy, ctx)
}

fn clean_homebrew(target: Target, ctx: &Ctx) -> Cleaned {
    let cache = match homebrew_cache() {
        Ok(cache) => cache,
        Err(reason) => return Cleaned::skipped(target, reason),
    };

    let before = fsx::size_of(&cache);
    if before == 0 {
        return Cleaned::skipped(target, "cache already empty");
    }

    if ctx.dry_run {
        return Cleaned {
            status: Status::Simulated,
            freed: before,
            messages: vec!["brew cleanup --prune=all -s".to_string()],
            ..Cleaned::skipped(target, "")
        };
    }

    match cmd::run("brew", &["cleanup", "--prune=all", "-s"]) {
        Ok(_) => {
            let after = fsx::size_of(&cache);
            Cleaned {
                status: Status::Ok,
                freed: before.saturating_sub(after),
                messages: vec![format::tilde(&cache)],
                ..Cleaned::skipped(target, "")
            }
        }
        Err(err) => Cleaned {
            status: Status::Failed,
            messages: vec![err],
            ..Cleaned::skipped(target, "")
        },
    }
}

fn finish(
    target: Target,
    removal: fsx::Removal,
    mut messages: Vec<String>,
    policy: &Policy,
    ctx: &Ctx,
) -> Cleaned {
    let failed = removal.removed == 0 && !removal.errors.is_empty();

    if removal.excluded > 0 {
        messages.push(format!(
            "{} item(s) left alone by your exclusions",
            removal.excluded
        ));
    }
    messages.extend(removal.errors.iter().take(5).cloned());
    if removal.errors.len() > 5 {
        messages.push(format!("… and {} more error(s)", removal.errors.len() - 5));
    }

    let status = if failed {
        Status::Failed
    } else if removal.removed == 0 {
        Status::Skipped
    } else {
        Status::done(ctx.dry_run)
    };

    if status == Status::Skipped && messages.is_empty() {
        messages.push("nothing to clean".to_string());
    }

    Cleaned {
        target,
        label: target.label(),
        status,
        disposal: policy.disposal,
        freed: removal.freed,
        trashed: removal.trashed,
        removed: removal.removed,
        excluded: removal.excluded,
        messages,
        moves: removal.moves,
    }
}

/// Path of the Homebrew cache, or why there is none.
fn homebrew_cache() -> Result<PathBuf, String> {
    if !cmd::exists("brew") {
        return Err("Homebrew is not installed".to_string());
    }
    let cache = cmd::run("brew", &["--cache"])?;
    let path = PathBuf::from(cache.stdout);
    if path.is_dir() {
        Ok(path)
    } else {
        Err("cache already empty".to_string())
    }
}

/// The `.DS_Store` files of the home directory with their size, and how many
/// directories refused to be read along the way.
fn ds_store_files() -> (Vec<(PathBuf, u64)>, usize) {
    let files = Mutex::new(Vec::new());

    // Finder only leaves these where someone browsed, which is never inside
    // a hidden directory nor a build tree — and build trees are most of a
    // developer's home: 998k of 1.18M files on the machine this was tuned on.
    let prune = |name: &std::ffi::OsStr| {
        name.as_encoded_bytes().first() == Some(&b'.') || name == "target" || name == "__pycache__"
    };
    let wanted = |name: &std::ffi::OsStr| name == ".DS_Store";
    let sizer = fsx::walk_files(&fsx::home(), 12, &prune, &wanted, &|path, size| {
        if path.file_name().is_some_and(|name| name == ".DS_Store")
            && let Ok(mut found) = files.lock()
        {
            found.push((path.to_path_buf(), size));
        }
    });

    (files.into_inner().unwrap_or_default(), sizer.denied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_target_has_a_distinct_slug() {
        let mut slugs: Vec<&str> = Target::EVERY.iter().map(|t| t.slug()).collect();
        let count = slugs.len();
        slugs.sort_unstable();
        slugs.dedup();
        assert_eq!(slugs.len(), count);
    }

    #[test]
    fn all_leaves_out_what_cannot_be_downloaded_again() {
        assert!(!Target::DEFAULT.contains(&Target::Simulators));
        assert!(!Target::DEFAULT.contains(&Target::IosBackups));
        assert!(!Target::DEFAULT.contains(&Target::Vm));
        assert!(!Target::DEFAULT.contains(&Target::XcodeArchives));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn release_archives_are_not_filed_with_the_build_cache() {
        // They used to ride along inside `xcode`, which `all` sweeps and
        // which calls itself rebuildable. DerivedData is; the dSYMs of a
        // build that already shipped are not — rebuilding makes different
        // ones, and the crash reports from the shipped version stop
        // symbolicating. So they need naming, like every other target that
        // holds something the disk is the only copy of.
        assert_eq!(Target::XcodeArchives.risk(), Risk::Data);
        assert_eq!(Target::Xcode.risk(), Risk::Rebuildable);

        let archives = fsx::home_join("Library/Developer/Xcode/Archives");
        assert!(dirs_of(Target::XcodeArchives).contains(&archives));
        assert!(!dirs_of(Target::Xcode).contains(&archives));
    }

    /// The directories a `Dirs` target would act on.
    #[cfg(target_os = "macos")]
    fn dirs_of(target: Target) -> Vec<PathBuf> {
        match target.strategy() {
            Strategy::Dirs(dirs) => dirs,
            _ => Vec::new(),
        }
    }

    #[test]
    fn every_target_is_reachable_by_its_slug() {
        for &target in Target::EVERY {
            assert_eq!(Target::from_slug(target.slug()), Some(target));
        }
    }

    #[test]
    fn nothing_holding_user_data_is_swept_by_all() {
        // The trash is the exception: emptying it is the point.
        for &target in Target::DEFAULT {
            if matches!(target, Target::Trash | Target::TrashAll) {
                continue;
            }
            assert_ne!(target.risk(), Risk::Data, "{} holds data", target.slug());
        }
    }

    #[test]
    fn the_trash_is_never_moved_to_the_trash() {
        assert!(Target::Trash.always_purges());
        assert!(Target::TrashAll.always_purges());
        assert!(!Target::Cache.always_purges());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn volume_trashes_belong_to_the_current_user() {
        // Never the whole `.Trashes`, which holds every account's deletions.
        for dir in all_trashes().iter().skip(1) {
            assert!(dir.ends_with(fsx::uid().to_string()));
        }
    }
}
