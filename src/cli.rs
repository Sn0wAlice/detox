//! Command-line definition.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use crate::format;
use crate::task::agents::Scope;
use crate::task::clean::Target;
use crate::task::schedule::Cadence;
use crate::ui::ColorChoice;

/// Machine maintenance tool: cleanup, diagnostics and startup agents.
#[derive(Debug, Parser)]
#[command(
    name = "detox",
    version,
    about,
    long_about = None,
    propagate_version = true,
    after_help = "Typical session:\n  \
        detox info              what the machine holds, what can be reclaimed\n  \
        detox scan all          measure, delete nothing\n  \
        detox clean <TARGET> -n preview a cleanup\n  \
        detox clean <TARGET>    do it (to the trash)\n  \
        detox undo              put it back"
)]
pub struct Cli {
    #[command(flatten)]
    pub options: Options,

    /// Without a command, an interactive menu opens.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Options valid for every subcommand.
#[derive(Debug, Args)]
pub struct Options {
    /// Change nothing: measure and show what would be done.
    #[arg(short = 'n', long, global = true)]
    pub dry_run: bool,

    /// Answer yes to every confirmation.
    #[arg(short = 'y', long, global = true)]
    pub yes: bool,

    /// Delete for good instead of moving to the trash.
    #[arg(long, global = true)]
    pub purge: bool,

    /// Never touch paths matching this glob (repeatable).
    #[arg(short = 'x', long, global = true, value_name = "GLOB")]
    pub exclude: Vec<String>,

    /// Ignore the configuration file.
    #[arg(long, global = true)]
    pub no_config: bool,

    /// Print warnings and errors only.
    #[arg(short, long, global = true, conflicts_with = "json")]
    pub quiet: bool,

    /// JSON output, for scripts.
    #[arg(long, global = true)]
    pub json: bool,

    /// When to colourise the output.
    #[arg(long, global = true, value_name = "WHEN", default_value = "auto")]
    pub color: ColorChoice,
}

/// A cleaning target as accepted on the command line, or `all`. Each system
/// only accepts its own.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
#[value(rename_all = "kebab-case")]
pub enum TargetArg {
    #[cfg_attr(
        not(windows),
        doc = "Every target except the iOS simulators, which must be asked for."
    )]
    #[cfg_attr(windows, doc = "Every target.")]
    #[cfg_attr(
        target_os = "linux",
        value(help = "Every target, less your data: `trash-all` and `vm` must be asked for")
    )]
    All,
    /// User caches (`~/Library/Caches`).
    #[cfg_attr(windows, value(skip))]
    #[cfg_attr(
        target_os = "linux",
        value(help = "User caches (`~/.cache`), less those of the package managers")
    )]
    Cache,
    /// Caches of sandboxed applications (`~/Library/Containers`).
    #[cfg_attr(windows, value(skip))]
    #[cfg_attr(
        target_os = "linux",
        value(help = "Caches of Flatpak and Snap applications")
    )]
    ContainerCache,
    #[cfg_attr(
        not(windows),
        doc = "Electron apps and Chrome: Cache, Code Cache, GPUCache… in Application Support."
    )]
    #[cfg_attr(
        windows,
        doc = "Browsers and Electron apps: Cache, Code Cache, GPUCache…"
    )]
    #[cfg_attr(
        target_os = "linux",
        value(help = "Electron apps and Chrome: Cache, Code Cache, GPUCache… in `~/.config`")
    )]
    AppCache,
    /// Global caches of the package managers (npm, cargo, gradle…).
    PkgCache,
    #[cfg_attr(not(windows), doc = "User trash (`~/.Trash`).")]
    #[cfg_attr(windows, doc = "Your Recycle Bin, on every drive.")]
    #[cfg_attr(
        target_os = "linux",
        value(help = "User trash (`~/.local/share/Trash`)")
    )]
    Trash,
    /// User trash plus the trash of every mounted volume.
    #[cfg_attr(windows, value(skip))]
    TrashAll,
    #[cfg_attr(not(windows), doc = "User logs (`~/Library/Logs`).")]
    #[cfg_attr(windows, doc = "Logs of Windows: updates, servicing, setup.")]
    #[cfg_attr(
        target_os = "linux",
        value(help = "User logs (X session, npm, Electron apps)")
    )]
    Logs,
    /// `.DS_Store` files in the home directory.
    #[cfg_attr(not(target_os = "macos"), value(skip))]
    DsStore,
    /// Homebrew download cache.
    #[cfg_attr(not(target_os = "macos"), value(skip))]
    Homebrew,
    /// Docker: unused containers, images and build caches.
    Docker,
    /// Xcode build data: DerivedData, DeviceSupport, simulator caches.
    #[cfg_attr(not(target_os = "macos"), value(skip))]
    Xcode,
    /// Your projects' build dirs, trimmed: stale artifacts and caches (cargo sweep…).
    #[cfg_attr(windows, value(skip))]
    Code,
    /// Xcode release archives, with the dSYMs of builds you shipped.
    #[cfg_attr(not(target_os = "macos"), value(skip))]
    XcodeArchives,
    /// iOS simulator devices.
    #[cfg_attr(not(target_os = "macos"), value(skip))]
    Simulators,
    /// Local backups of iPhones and iPads.
    #[cfg_attr(not(target_os = "macos"), value(skip))]
    IosBackups,
    /// Virtual machines and container runtimes.
    #[cfg_attr(windows, value(skip))]
    Vm,
    /// Temporary files, yours and those of Windows.
    #[cfg_attr(not(windows), value(skip))]
    Temp,
    /// What Windows Update downloaded.
    #[cfg_attr(not(windows), value(skip))]
    Updates,
    /// Shaders compiled by the graphics drivers.
    #[cfg_attr(not(windows), value(skip))]
    Shaders,
    /// Crash dumps and error reports.
    #[cfg_attr(not(windows), value(skip))]
    CrashDumps,
    /// Thumbnail and icon caches of Explorer.
    #[cfg_attr(not(windows), value(skip))]
    Thumbs,
    /// Packages apt, dnf, pacman, zypper or apk downloaded (root).
    #[cfg_attr(not(target_os = "linux"), value(skip))]
    #[value(name = "sys-packages")]
    SystemPackages,
    /// Files of the systemd journal older than 14 days (root).
    #[cfg_attr(not(target_os = "linux"), value(skip))]
    Journal,
}

impl TargetArg {
    /// The concrete target, or `None` for `all`.
    fn target(self) -> Option<Target> {
        match self {
            TargetArg::All => None,
            TargetArg::Cache => Some(Target::Cache),
            TargetArg::ContainerCache => Some(Target::ContainerCache),
            TargetArg::AppCache => Some(Target::AppCache),
            TargetArg::PkgCache => Some(Target::PkgCache),
            TargetArg::Trash => Some(Target::Trash),
            TargetArg::TrashAll => Some(Target::TrashAll),
            TargetArg::Logs => Some(Target::Logs),
            TargetArg::DsStore => Some(Target::DsStore),
            TargetArg::Homebrew => Some(Target::Homebrew),
            TargetArg::Docker => Some(Target::Docker),
            TargetArg::Xcode => Some(Target::Xcode),
            TargetArg::Code => Some(Target::Code),
            TargetArg::XcodeArchives => Some(Target::XcodeArchives),
            TargetArg::Simulators => Some(Target::Simulators),
            TargetArg::IosBackups => Some(Target::IosBackups),
            TargetArg::Vm => Some(Target::Vm),
            TargetArg::Temp => Some(Target::Temp),
            TargetArg::Updates => Some(Target::Updates),
            TargetArg::Shaders => Some(Target::Shaders),
            TargetArg::CrashDumps => Some(Target::CrashDumps),
            TargetArg::Thumbs => Some(Target::Thumbs),
            TargetArg::SystemPackages => Some(Target::SystemPackages),
            TargetArg::Journal => Some(Target::Journal),
        }
    }

    /// Expands the arguments into concrete targets, in order and without duplicates.
    pub fn expand(args: &[TargetArg]) -> Vec<Target> {
        fn push(targets: &mut Vec<Target>, target: Target) {
            if !targets.contains(&target) {
                targets.push(target);
            }
        }

        let mut targets = Vec::new();
        for arg in args {
            match arg.target() {
                Some(target) => push(&mut targets, target),
                None => Target::DEFAULT
                    .iter()
                    .for_each(|&target| push(&mut targets, target)),
            }
        }

        targets
    }
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Machine summary and reclaimable space.
    Info,

    /// What is wrong with the machine right now, and the command for each.
    Doctor {
        #[cfg_attr(
            not(windows),
            doc = "Open the Full Disk Access settings when it is missing."
        )]
        #[cfg_attr(windows, doc = "Say how to read what only an administrator can.")]
        #[cfg_attr(
            target_os = "linux",
            arg(help = "Nothing to open on Linux: every fix is a command")
        )]
        #[arg(long)]
        fix: bool,
    },

    /// Live memory and CPU by application; Enter quits the one selected.
    Top,

    /// What fills the disk, by category, in a full-screen view you can browse.
    Storage,

    /// Notify when the disk fills up or memory runs out (checks every 15 min).
    Watch {
        /// `on`, `off`; leave it out to show the state.
        #[arg(value_name = "STATE")]
        state: Option<WatchState>,
    },

    /// Measure reclaimable space without deleting anything.
    Scan {
        /// Targets to measure; `all` measures everything (default: the quick ones).
        #[arg(value_name = "TARGET")]
        targets: Vec<TargetArg>,

        /// Ignore anything touched in the last N days.
        #[arg(short = 'o', long, value_name = "DAYS")]
        older_than: Option<u64>,
    },

    /// Clean one or more targets; `all` cleans everything at once.
    Clean {
        /// Targets to clean, or `all`. None: pick them from a checklist.
        #[arg(value_name = "TARGET")]
        targets: Vec<TargetArg>,

        /// Leave alone anything touched in the last N days.
        #[arg(short = 'o', long, value_name = "DAYS")]
        older_than: Option<u64>,
    },

    /// List installed applications by size.
    Apps {
        /// Number of applications shown (0 = all).
        #[arg(short, long, value_name = "N", default_value_t = 15)]
        top: usize,

        /// Only those with no sign of use for N days.
        #[arg(short, long, value_name = "DAYS")]
        unused: Option<u64>,
    },

    /// Explore files: large files and build residue.
    Files {
        #[command(subcommand)]
        command: FileCommand,
    },

    /// Inspect memory, grouped by application.
    Ram {
        /// Number of groups shown (0 = all).
        #[arg(short, long, value_name = "N", default_value_t = 15)]
        top: usize,

        #[cfg_attr(not(windows), doc = "Include macOS and Apple processes.")]
        #[cfg_attr(windows, doc = "Include the processes of Windows.")]
        #[cfg_attr(
            target_os = "linux",
            arg(help = "Include the processes of the system and of the session")
        )]
        #[arg(short, long)]
        all: bool,

        /// List the processes of every group.
        #[arg(short, long)]
        detail: bool,

        /// Hide groups below this size.
        #[arg(short, long, value_name = "SIZE", default_value = "0", value_parser = format::parse_size)]
        min: u64,

        /// Pick applications to quit (they can save first).
        #[arg(long, conflicts_with = "dev")]
        quit: bool,

        /// Developer tools still running: language servers, dev servers, daemons, VMs.
        #[arg(long)]
        dev: bool,
    },

    /// Detail the processes of one application.
    Inspect {
        /// Application name, or the number shown by `detox ram`.
        #[arg(value_name = "TARGET", required = true, num_args = 1..)]
        target: Vec<String>,

        /// Hide command lines.
        #[arg(short, long)]
        short: bool,
    },

    /// Stop every process of one application.
    Kill {
        /// Application name, or the number shown by `detox ram`.
        #[arg(value_name = "TARGET", required = true, num_args = 1..)]
        target: Vec<String>,

        #[cfg_attr(
            not(windows),
            doc = "Send SIGKILL instead of SIGTERM (no chance to save)."
        )]
        #[cfg_attr(
            windows,
            doc = "End it at once instead of closing its windows (no chance to save)."
        )]
        #[arg(short, long)]
        force: bool,

        #[cfg_attr(
            not(windows),
            doc = "Allow targeting a macOS component or an Apple application."
        )]
        #[cfg_attr(windows, doc = "Allow targeting a component of Windows.")]
        #[cfg_attr(
            target_os = "linux",
            arg(help = "Allow targeting a part of the system or of the session")
        )]
        #[arg(long)]
        system: bool,
    },

    #[cfg_attr(
        not(windows),
        doc = "Remove an application and everything it left behind."
    )]
    #[cfg_attr(windows, doc = "Run the uninstaller of an application.")]
    Uninstall {
        #[cfg_attr(
            not(windows),
            doc = "Application name, as it appears in the Applications folder."
        )]
        #[cfg_attr(windows, doc = "Application name, as `detox apps` shows it.")]
        #[cfg_attr(
            target_os = "linux",
            arg(help = "Application name, as `detox apps` shows it")
        )]
        #[arg(value_name = "APP", required = true, num_args = 1..)]
        target: Vec<String>,
    },

    #[cfg_attr(not(windows), doc = "Run a cleanup on its own, through launchd.")]
    #[cfg_attr(windows, doc = "Run a cleanup on its own, through the Task Scheduler.")]
    #[cfg_attr(
        target_os = "linux",
        command(about = "Run a cleanup on its own, through a systemd timer")
    )]
    Schedule {
        /// `daily`, `weekly`, or `off` to remove the schedule.
        /// Leave it out to show what is scheduled.
        #[arg(value_name = "WHEN")]
        when: Option<Cadence>,

        #[cfg_attr(not(windows), doc = "Targets to clean (default: cache, logs).")]
        #[cfg_attr(windows, doc = "Targets to clean (default: temp, crash-dumps).")]
        #[arg(short, long, value_name = "TARGET", num_args = 1..)]
        targets: Vec<TargetArg>,

        /// Hour of the day it runs.
        #[arg(long, value_name = "HOUR", default_value_t = 3)]
        at: u32,
    },

    /// Find what uninstalled applications left behind.
    Orphans {
        /// Remove the leftovers instead of only listing them.
        #[arg(long)]
        clean: bool,

        #[cfg_attr(not(windows), doc = "Restrict to these bundle identifiers.")]
        #[cfg_attr(windows, doc = "Restrict to these packages.")]
        #[cfg_attr(not(windows), arg(value_name = "BUNDLE_ID"))]
        #[cfg_attr(windows, arg(value_name = "PACKAGE"))]
        #[cfg_attr(target_os = "linux", arg(help = "Restrict to these applications"))]
        only: Vec<String>,

        /// Number of applications shown (0 = all).
        #[arg(short, long, value_name = "N", default_value_t = 20)]
        top: usize,
    },

    /// What was removed, and when.
    History {
        /// Number of runs shown (0 = all).
        #[arg(short, long, value_name = "N", default_value_t = 20)]
        top: usize,
    },

    /// Put back what a run moved to the trash.
    Undo {
        /// Identifier shown by `detox history` (default: the last run).
        #[arg(value_name = "ID")]
        id: Option<String>,
    },

    #[cfg_attr(not(windows), doc = "Manage startup agents and daemons.")]
    #[cfg_attr(windows, doc = "Manage what starts with Windows.")]
    Agents {
        #[command(subcommand)]
        command: AgentCommand,
    },

    /// One-off system operations.
    Sys {
        #[command(subcommand)]
        command: SysCommand,
    },

    /// Generate shell completions.
    Completions {
        /// Target shell.
        #[arg(value_name = "SHELL")]
        shell: clap_complete::Shell,
    },
}

#[derive(Debug, Subcommand)]
pub enum FileCommand {
    /// List the largest files.
    Large {
        /// Minimum size (e.g. 500M, 1.5G).
        #[arg(short, long, value_name = "SIZE", default_value = "500M", value_parser = format::parse_size)]
        min: u64,

        /// Number of files shown (0 = all).
        #[arg(short, long, value_name = "N", default_value_t = 20)]
        top: usize,

        /// Starting directory (default: the home directory).
        #[arg(short, long, value_name = "PATH")]
        path: Option<PathBuf>,

        /// Maximum walk depth.
        #[arg(short, long, value_name = "N", default_value_t = 8)]
        depth: usize,
    },

    /// List installers and archives you downloaded and never opened.
    Downloads {
        /// Not opened for N days.
        #[arg(short = 'o', long, value_name = "DAYS", default_value_t = 180)]
        older_than: u64,

        /// Directory to look in (default: `~/Downloads`).
        #[arg(short, long, value_name = "PATH")]
        path: Option<PathBuf>,

        /// Every file, not only installers and archives.
        #[arg(short, long)]
        all: bool,

        /// Remove them instead of only listing them.
        #[arg(long)]
        clean: bool,

        /// Number of files shown (0 = all).
        #[arg(short, long, value_name = "N", default_value_t = 20)]
        top: usize,
    },

    /// List the build residue of local projects (read only).
    Dev {
        #[command(flatten)]
        filter: DevFilter,

        /// Number of directories shown (0 = all).
        #[arg(short, long, value_name = "N", default_value_t = 20)]
        top: usize,
    },

    /// Delete the build residue of local projects, through the language's
    /// own tool (`cargo clean`, `swift package reset`…) when it has one.
    Clean {
        #[command(flatten)]
        filter: DevFilter,

        /// Remove the directories directly, skipping the language's tool.
        #[arg(long)]
        raw: bool,

        /// Remove everything found without offering to keep any of it.
        #[arg(long)]
        all: bool,
    },
}

/// Which build residue to consider.
#[derive(Debug, Args)]
pub struct DevFilter {
    /// Keep only what has not changed for N days.
    #[arg(short = 'o', long, value_name = "DAYS", default_value_t = 7)]
    pub older_than: u64,

    /// Starting directory (default: the home directory).
    #[arg(short, long, value_name = "PATH")]
    pub path: Option<PathBuf>,

    /// Maximum walk depth.
    #[arg(short, long, value_name = "N", default_value_t = 8)]
    pub depth: usize,

    /// Restrict to some languages (rust, node, python…).
    #[arg(short, long, value_name = "LANGUAGE", num_args = 1..)]
    pub lang: Vec<String>,
}

impl DevFilter {
    /// The options that differ from their default, ready to paste after a
    /// command, so a hint acts on exactly what was just listed.
    pub fn args(&self) -> String {
        let mut out = String::new();
        if self.older_than != 7 {
            out.push_str(&format!(" -o {}", self.older_than));
        }
        if let Some(path) = &self.path {
            out.push_str(&format!(" -p '{}'", path.display()));
        }
        if self.depth != 8 {
            out.push_str(&format!(" -d {}", self.depth));
        }
        if !self.lang.is_empty() {
            out.push_str(&format!(" -l {}", self.lang.join(" ")));
        }
        out
    }
}

#[derive(Debug, Subcommand)]
pub enum AgentCommand {
    #[cfg_attr(not(windows), doc = "List installed agents.")]
    #[cfg_attr(windows, doc = "List startup programs and services.")]
    List {
        /// Show third-party agents only.
        #[arg(short, long)]
        third_party: bool,

        /// Restrict to one location.
        #[arg(short, long, value_name = "LOCATION")]
        scope: Option<Scope>,
    },

    #[cfg_attr(
        not(windows),
        doc = "Disable third-party agents (`launchctl unload`, without deleting)."
    )]
    #[cfg_attr(
        windows,
        doc = "Disable third-party startup programs, as the Task Manager does."
    )]
    #[cfg_attr(
        target_os = "linux",
        command(about = "Disable units (`systemctl disable --now`, without deleting)")
    )]
    Disable {
        #[command(flatten)]
        selection: Selection,
    },

    #[cfg_attr(not(windows), doc = "Re-enable third-party agents (`launchctl load`).")]
    #[cfg_attr(windows, doc = "Re-enable third-party startup programs.")]
    #[cfg_attr(
        target_os = "linux",
        command(about = "Enable units again (`systemctl enable --now`)")
    )]
    Enable {
        #[command(flatten)]
        selection: Selection,
    },

    #[cfg_attr(
        not(windows),
        doc = "Remove third-party agents (their definition goes to the trash)."
    )]
    #[cfg_attr(
        windows,
        doc = "Remove third-party startup programs (prints the way back)."
    )]
    Remove {
        #[command(flatten)]
        selection: Selection,
    },

    /// Stop apps from opening at login (none named: pick from a list).
    Login {
        #[cfg_attr(not(windows), doc = "Login item names, as System Settings shows them.")]
        #[cfg_attr(windows, doc = "Names, as `detox agents list` shows them.")]
        #[cfg_attr(
            target_os = "linux",
            arg(help = "Names, as `detox agents list` shows them")
        )]
        #[arg(value_name = "NAME")]
        names: Vec<String>,
    },
}

/// Agent selection: explicit labels, or every third-party agent.
#[derive(Debug, Args)]
pub struct Selection {
    #[cfg_attr(
        not(windows),
        doc = "Labels to act on (e.g. com.docker.helper). None: pick from a list."
    )]
    #[cfg_attr(
        windows,
        doc = "Names to act on (e.g. OneDrive). None: pick from a list."
    )]
    #[cfg_attr(
        target_os = "linux",
        arg(help = "Units to act on (e.g. backup.timer). None: pick from a list")
    )]
    #[arg(value_name = "LABEL")]
    pub labels: Vec<String>,

    #[cfg_attr(
        not(windows),
        doc = "Every third-party agent. Apple agents are never touched."
    )]
    #[cfg_attr(
        windows,
        doc = "Every third-party one. Those of Windows are never touched."
    )]
    #[cfg_attr(
        target_os = "linux",
        arg(help = "Every unit you or an installer wrote. Those of a package are never touched")
    )]
    #[arg(long, conflicts_with = "labels")]
    pub all_third_party: bool,

    /// Restrict to one location.
    #[arg(short, long, value_name = "LOCATION")]
    pub scope: Option<Scope>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum WatchState {
    On,
    Off,
    /// One check, as the agent runs it.
    #[value(hide = true)]
    Check,
}

#[derive(Debug, Subcommand)]
pub enum SysCommand {
    #[cfg_attr(not(windows), doc = "Flush the DNS cache (sudo).")]
    #[cfg_attr(windows, doc = "Flush the DNS cache.")]
    Dns,
    /// Rebuild the Spotlight index (sudo).
    #[cfg_attr(not(target_os = "macos"), command(hide = true))]
    Spotlight,
    /// Free inactive memory (sudo).
    #[cfg_attr(windows, command(hide = true))]
    #[cfg_attr(
        target_os = "linux",
        command(about = "Drop the files kept in memory (sudo)")
    )]
    Memory,
    /// Purge local Time Machine snapshots.
    #[cfg_attr(not(target_os = "macos"), command(hide = true))]
    Snapshots,
    /// Delete simulator devices whose runtime is gone.
    #[cfg_attr(not(target_os = "macos"), command(hide = true))]
    Simulators,
    /// Keep project build dirs out of Time Machine (target, node_modules…).
    #[cfg_attr(not(target_os = "macos"), command(hide = true))]
    ExcludeBuilds,
    #[cfg_attr(not(windows), doc = "List available macOS updates.")]
    #[cfg_attr(windows, doc = "List available Windows updates.")]
    #[cfg_attr(
        target_os = "linux",
        command(about = "List the updates your package manager knows of")
    )]
    Updates,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn all_expands_to_every_default_target() {
        assert_eq!(
            TargetArg::expand(&[TargetArg::All]),
            Target::DEFAULT.to_vec()
        );
    }

    #[test]
    fn expansion_keeps_order_and_drops_duplicates() {
        let targets = TargetArg::expand(&[TargetArg::Logs, TargetArg::All, TargetArg::Simulators]);
        assert_eq!(targets[0], Target::Logs);
        assert_eq!(targets.last(), Some(&Target::Simulators));
        assert_eq!(targets.iter().filter(|t| **t == Target::Logs).count(), 1);
    }
}
