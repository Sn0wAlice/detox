//! `code`: trims the build directories of projects you still work on.
//!
//! `files clean` removes a whole `target` or `node_modules` once a project has
//! gone dormant. This is the other half: in every project, active or not, drop
//! what the next build does not need — stale compiler artifacts, bundler and
//! linter caches — so the project keeps building, just from a leaner tree.
//! Where the ecosystem ships a tool for it (`cargo sweep`, `pnpm store
//! prune`…) that tool does the work.

use std::path::{Path, PathBuf};

use super::dev::{self, Residue};
use crate::sys::{cmd, fsx};

/// Below this age a stale artifact is assumed to still be in use.
pub const DEFAULT_DAYS: u64 = 14;

/// What sweeping one project means.
#[derive(Debug, Clone)]
pub struct Sweep {
    pub project: PathBuf,
    /// The build directory the sweep works inside.
    pub dir: PathBuf,
    /// Paths that go, measured.
    pub paths: Vec<(PathBuf, u64)>,
    /// The ecosystem's own tool, run from the project instead of removing
    /// `paths` by hand.
    pub commands: Vec<Vec<String>>,
    /// What the tool said it would free, in its own dry run.
    pub estimate: u64,
}

impl Sweep {
    pub fn bytes(&self) -> u64 {
        self.estimate + self.paths.iter().map(|(_, bytes)| bytes).sum::<u64>()
    }
}

/// The age threshold of a run: `--older-than` when given, else two weeks.
pub fn threshold(min_age_days: u64) -> u64 {
    if min_age_days > 0 {
        min_age_days
    } else {
        DEFAULT_DAYS
    }
}

/// Every project under the home directory and what sweeping it removes.
/// `log` hears about each project as it is looked at.
pub fn plan(days: u64, log: &(dyn Fn(String) + Sync)) -> Vec<Sweep> {
    let filter = dev::Filter {
        root: fsx::home(),
        max_depth: 8,
        // Active projects are the point: every one is looked at.
        min_age_days: 0,
        languages: Vec::new(),
    };
    let cargo_sweep = cmd::exists("cargo-sweep");

    let mut sweeps: Vec<Sweep> = crate::sys::par::map(
        &dev::candidates(&filter, &|_| {}),
        |residue| {
            log(format!(
                "looking at {} ({} {})",
                crate::format::tilde(&residue.project),
                residue.language,
                residue.kind
            ));
            sweep_of(residue, days, cargo_sweep)
        },
        |_, _| {},
    )
    .into_iter()
    .flatten()
    .collect();
    sweeps.sort_by_key(|sweep| std::cmp::Reverse(sweep.bytes()));
    sweeps
}

fn sweep_of(residue: &Residue, days: u64, cargo_sweep: bool) -> Option<Sweep> {
    let dir = &residue.path;
    let paths: Vec<PathBuf> = match (residue.language, residue.kind.as_str()) {
        // `cargo sweep` reads cargo's own fingerprints: finer than mtimes.
        ("rust", "target") if cargo_sweep => Vec::new(),
        ("rust", "target") => rust_stale(dir, days),
        ("node", "node_modules") => vec![dir.join(".cache"), dir.join(".vite")],
        ("node", ".next" | ".angular") => vec![dir.join("cache")],
        // Pure caches: the whole directory.
        ("node", ".turbo" | ".parcel-cache")
        | ("python", _)
        | ("zig", "zig-cache" | ".zig-cache") => vec![dir.clone()],
        _ => Vec::new(),
    };

    let paths: Vec<(PathBuf, u64)> = paths
        .into_iter()
        .filter(|path| path.exists() && dev::age(path).as_secs() / 86_400 >= days)
        .map(|path| {
            let bytes = fsx::size_of(&path);
            (path, bytes)
        })
        .filter(|(_, bytes)| *bytes > 0)
        .collect();

    let mut commands = Vec::new();
    let mut estimate = 0;
    if residue.language == "rust" && cargo_sweep {
        commands.push(strings(&["cargo", "sweep", "--time", &days.to_string()]));
        if cmd::exists("rustup") {
            // Artifacts of toolchains no longer installed are dead weight.
            commands.push(strings(&["cargo", "sweep", "--installed"]));
        }
        // The two overlap, so the larger is the honest figure.
        estimate = commands
            .iter()
            .map(|command| {
                let mut dry = command[2..].to_vec();
                dry.push("--dry-run".into());
                cmd::run_in(
                    &residue.project,
                    "cargo-sweep",
                    &[&["sweep".to_string()][..], &dry].concat(),
                )
                .map(|out| would_clean(out.text()))
                .unwrap_or(0)
            })
            .max()
            .unwrap_or(0);
        if estimate == 0 {
            // Nothing stale: no point running it for real.
            commands.clear();
        }
    }

    (!paths.is_empty() || !commands.is_empty()).then(|| Sweep {
        project: residue.project.clone(),
        dir: dir.clone(),
        paths,
        commands,
        estimate,
    })
}

/// Reads `[INFO] Would clean: 244.85 MiB from "…"`; `nothing` is zero.
fn would_clean(output: &str) -> u64 {
    output
        .lines()
        .filter_map(|line| line.split_once("Would clean: ")?.1.split_once(" from"))
        .filter_map(|(size, _)| crate::format::parse_size(&size.replace("iB", "B")).ok())
        .sum()
}

/// The stale part of a cargo `target`, without `cargo sweep`.
///
/// A profile (`debug`, `release`, `<triple>/debug`…) untouched for `days`
/// goes whole: cargo rebuilds it from scratch. In a live profile only the
/// incremental sessions that old go — never a lone `.rlib`, whose fingerprint
/// would then claim it is still there.
fn rust_stale(target: &Path, days: u64) -> Vec<PathBuf> {
    let mut stale = Vec::new();
    for profile in profiles(target) {
        if dev::age(&profile).as_secs() / 86_400 >= days {
            stale.push(profile);
        } else if let Ok(sessions) = fsx::entries_of(&profile.join("incremental")) {
            stale.extend(sessions);
        }
    }
    stale
}

/// Profile directories: those holding a `.fingerprint`, one level down for
/// cross-compilation targets.
fn profiles(target: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for dir in subdirs(target) {
        if dir.join(".fingerprint").is_dir() {
            found.push(dir);
        } else {
            found.extend(
                subdirs(&dir)
                    .into_iter()
                    .filter(|d| d.join(".fingerprint").is_dir()),
            );
        }
    }
    found
}

fn subdirs(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default()
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| arg.to_string()).collect()
}

/// A store-wide prune a package manager offers: removes what no project
/// references any more, keeps the rest.
pub struct Prune {
    pub command: Vec<String>,
    /// Where it works, to measure the gain.
    pub dir: PathBuf,
}

/// The prunes available on this machine.
pub fn prunes() -> Vec<Prune> {
    let mut found = Vec::new();
    let mut add = |program: &str, args: &[&str], dir: Option<PathBuf>| {
        if let Some(dir) = dir.filter(|d| d.is_dir()) {
            let mut command = vec![program.to_string()];
            command.extend(strings(args));
            found.push(Prune { command, dir });
        }
    };
    let path_from = |program: &str, args: &[&str]| -> Option<PathBuf> {
        cmd::exists(program)
            .then(|| cmd::run(program, args).ok())
            .flatten()
            .map(|out| PathBuf::from(out.text().trim()))
    };

    add(
        "pnpm",
        &["store", "prune"],
        path_from("pnpm", &["store", "path"]),
    );
    add(
        "uv",
        &["cache", "prune"],
        path_from("uv", &["cache", "dir"]),
    );
    if cmd::exists("npm") {
        // Garbage-collects the content cache, keeps what is valid.
        add(
            "npm",
            &["cache", "verify"],
            Some(fsx::home_join(".npm/_cacache")),
        );
    }
    if cmd::exists("cargo-cache") {
        add(
            "cargo",
            &["cache", "--autoclean"],
            Some(fsx::home_join(".cargo")),
        );
    }
    if cmd::exists("go") {
        add(
            "go",
            &["clean", "-testcache"],
            path_from("go", &["env", "GOCACHE"]),
        );
    }
    found
}

/// Runs one command, returning the bytes it freed in `dir`.
pub fn run(command: &[String], cwd: &Path, dir: &Path) -> Result<u64, String> {
    let before = fsx::size_of(dir);
    cmd::run_in(cwd, &command[0], &command[1..])
        .map_err(|err| format!("{}: {err}", command.join(" ")))?;
    Ok(before.saturating_sub(fsx::size_of(dir)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_rust_profile_only_loses_its_old_incremental_sessions() {
        let root = std::env::temp_dir().join("detox-mac-test-code-sweep");
        let _ = std::fs::remove_dir_all(&root);
        let debug = root.join("target/debug");
        std::fs::create_dir_all(debug.join(".fingerprint")).unwrap();
        std::fs::create_dir_all(debug.join("incremental/app-1")).unwrap();
        std::fs::create_dir_all(root.join("target/aarch64-apple-darwin/release/.fingerprint"))
            .unwrap();

        // Fresh, so with a threshold of 0 days every profile counts as stale…
        let all = rust_stale(&root.join("target"), 0);
        assert_eq!(all.len(), 2);
        assert!(all.contains(&debug));
        // …and with a real threshold only incremental sessions would go.
        let live = rust_stale(&root.join("target"), 30);
        assert_eq!(live, vec![debug.join("incremental/app-1")]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reads_what_cargo_sweep_would_clean() {
        let out = "[INFO] Would clean: 244.85 MiB from \"/p/target\"\n";
        assert_eq!(would_clean(out), (244.85 * 1024.0 * 1024.0) as u64);
        assert_eq!(would_clean("[INFO] Would clean: nothing from \"/p\""), 0);
    }

    #[test]
    fn the_threshold_defaults_to_two_weeks() {
        assert_eq!(threshold(0), DEFAULT_DAYS);
        assert_eq!(threshold(3), 3);
    }
}
