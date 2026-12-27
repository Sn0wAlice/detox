//! Where Linux distributions and applications pile things up.

use std::fs;
use std::path::{Path, PathBuf};

use super::clean::{Cleaned, Measure, Target};
use super::storage::Category;
use super::{Ctx, Outcome, Status, ram};
use crate::format;
use crate::sys::trash::{self, xdg};
use crate::sys::{cmd, fsx, linux};

pub fn cache() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache")
}
pub fn config() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
}
fn data() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share")
}
fn state() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state")
}

fn home(paths: &[&str]) -> Vec<PathBuf> {
    paths.iter().map(|path| fsx::home_join(path)).collect()
}

fn inside(base: &Path, paths: &[&str]) -> Vec<PathBuf> {
    paths.iter().map(|path| base.join(path)).collect()
}

/// What a folder holds; nothing when it is missing or refused.
pub fn children(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default()
}

/// A folder the desktop names in the user's language: `Téléchargements`.
pub fn user_dir(kind: &str, fallback: &str) -> PathBuf {
    named_dir(&linux::read(config().join("user-dirs.dirs")), kind)
        // Set to the home itself, it means that there is none.
        .filter(|dir| *dir != fsx::home())
        .unwrap_or_else(|| fsx::home_join(fallback))
}

/// Reads `XDG_DOWNLOAD_DIR="$HOME/Téléchargements"`.
fn named_dir(text: &str, kind: &str) -> Option<PathBuf> {
    let key = format!("XDG_{kind}_DIR=");
    let value = text
        .lines()
        .find_map(|line| line.trim().strip_prefix(&key))?;
    let value = value.trim_matches('"');
    match value.strip_prefix("$HOME") {
        Some(rest) => Some(fsx::home_join(rest.trim_matches('/'))),
        None => Some(PathBuf::from(value)).filter(|dir| dir.is_absolute()),
    }
}

// ── cleaning ────────────────────────────────────────────────────────────────

/// Folders of `~/.cache` that cost a download or a long build to get back:
/// `pkg-cache` holds them, so `cache` leaves them out.
const DOWNLOADS: &[&str] = &[
    "pip",
    "uv",
    "pypoetry",
    "yarn",
    "pnpm",
    "deno",
    "node-gyp",
    "electron",
    "ms-playwright",
    "puppeteer",
    "Cypress",
    "go-build",
    "composer",
    "Homebrew",
    "huggingface",
    "torch",
];

/// Caches of package managers outside `~/.cache`.
const PACKAGES: &[&str] = &[
    ".npm/_cacache",
    ".bun/install/cache",
    ".cargo/registry/cache",
    ".cargo/registry/src",
    "go/pkg/mod/cache/download",
    ".gradle/caches",
    ".m2/repository",
    ".nuget/packages",
    ".pub-cache",
];

/// The folders a target empties, and the files it takes whole.
pub fn paths(target: Target) -> Vec<PathBuf> {
    match target {
        // Folder by folder: each keeps its place, and its permissions.
        Target::Cache => children(&cache())
            .into_iter()
            // What a link leads to is not a cache for being linked from here.
            .filter(|dir| !dir.is_symlink())
            .filter(|dir| !DOWNLOADS.iter().any(|name| dir.ends_with(name)))
            .collect(),
        Target::PkgCache => {
            let mut dirs = inside(&cache(), DOWNLOADS);
            dirs.extend(home(PACKAGES));
            dirs.push(data().join("pnpm/store"));
            dirs
        }
        Target::ContainerCache => sandboxed(),
        Target::AppCache => {
            let mut found = Vec::new();
            super::clean::chromium_caches(&config(), 4, Path::new(""), &mut found);
            found
        }
        Target::Trash => vec![trash::home_trash().join("files")],
        Target::TrashAll => trash::all().iter().map(|dir| dir.join("files")).collect(),
        Target::Logs => {
            let mut logs = home(&[".xsession-errors", ".xsession-errors.old", ".npm/_logs"]);
            logs.push(data().join("xorg"));
            // Electron applications keep theirs next to their profile.
            logs.extend(
                children(&config())
                    .iter()
                    .filter(|dir| dir.join("Local Storage").is_dir())
                    .map(|dir| dir.join("logs")),
            );
            logs
        }
        Target::Vm => virtual_machines(),
        Target::SystemPackages => PACKAGE_MANAGERS
            .iter()
            .filter(|manager| linux::exists(manager.program))
            .flat_map(|manager| manager.cache)
            .map(PathBuf::from)
            .collect(),
        Target::Journal => old_journals(),
        _ => Vec::new(),
    }
}

/// Caches that Flatpak and Snap applications keep in their own folder.
fn sandboxed() -> Vec<PathBuf> {
    let flatpak = children(&fsx::home_join(".var/app"));
    let snap = children(&fsx::home_join("snap"));
    (flatpak.iter().map(|app| app.join("cache")))
        .chain(snap.iter().map(|app| app.join("common/.cache")))
        .filter(|dir| dir.is_dir())
        .collect()
}

fn virtual_machines() -> Vec<PathBuf> {
    let mut dirs = home(&[
        "VirtualBox VMs",
        ".vagrant.d/boxes",
        ".lima",
        ".colima",
        ".var/app/org.gnome.Boxes/data/gnome-boxes/images",
    ]);
    dirs.extend(inside(
        &data(),
        &["containers", "libvirt/images", "gnome-boxes/images"],
    ));
    dirs
}

/// The package manager of a distribution, and what it says without root.
pub struct PackageManager {
    pub program: &'static str,
    /// Where it keeps the packages it downloaded.
    cache: &'static [&'static str],
    /// Empties that cache, as root.
    clean: &'static [&'static str],
    /// Lists what could be updated, changing nothing.
    pub updates: &'static [&'static str],
    /// Removes a package, as root.
    pub remove: &'static str,
}

pub const PACKAGE_MANAGERS: &[PackageManager] = &[
    PackageManager {
        program: "apt-get",
        cache: &["/var/cache/apt/archives"],
        clean: &["clean"],
        updates: &["-s", "-q", "upgrade"],
        remove: "sudo apt remove",
    },
    PackageManager {
        program: "dnf",
        cache: &["/var/cache/dnf", "/var/cache/libdnf5"],
        clean: &["clean", "all"],
        updates: &["-q", "check-update"],
        remove: "sudo dnf remove",
    },
    PackageManager {
        program: "zypper",
        cache: &["/var/cache/zypp/packages"],
        clean: &["clean"],
        updates: &["-q", "list-updates"],
        remove: "sudo zypper remove",
    },
    PackageManager {
        program: "pacman",
        cache: &["/var/cache/pacman/pkg"],
        clean: &["-Scc", "--noconfirm"],
        updates: &["-Qu"],
        remove: "sudo pacman -R",
    },
    PackageManager {
        program: "apk",
        cache: &["/var/cache/apk", "/etc/apk/cache"],
        clean: &["cache", "clean"],
        updates: &["version", "-l", "<"],
        remove: "sudo apk del",
    },
];

/// How long the system journal is kept by `clean journal`.
const JOURNAL_DAYS: u64 = 14;

/// Closed files of the system journal that are old enough to go. The one being
/// written to is `system.journal`; an `@` marks those that are finished.
fn old_journals() -> Vec<PathBuf> {
    children(Path::new("/var/log/journal"))
        .iter()
        .flat_map(|machine| children(machine))
        .filter(|file| {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            name.contains('@') && fsx::age_days(file) >= JOURNAL_DAYS
        })
        .collect()
}

/// The commands that clean what belongs to the system, for root.
fn system_commands(target: Target) -> Vec<Vec<String>> {
    let line = |program: &str, args: &[&str]| {
        std::iter::once(program)
            .chain(args.iter().copied())
            .map(str::to_string)
            .collect()
    };
    match target {
        Target::Journal => vec![line(
            "journalctl",
            &["--rotate", &format!("--vacuum-time={JOURNAL_DAYS}d")],
        )],
        _ => PACKAGE_MANAGERS
            .iter()
            .filter(|manager| linux::exists(manager.program))
            .map(|manager| line(manager.program, manager.clean))
            .collect(),
    }
}

/// Why a system target has nothing to show, when that is not "it is empty".
pub fn unavailable(target: Target) -> Option<String> {
    let journal = Path::new("/var/log/journal");
    match target {
        Target::SystemPackages if system_commands(target).is_empty() => {
            Some("no package manager detox knows".to_string())
        }
        Target::Journal if !journal.is_dir() => Some("no journal kept on this disk".to_string()),
        Target::Journal if fs::read_dir(journal).is_err() => {
            Some(format!("unreadable — {}", fsx::full_disk_access_hint()))
        }
        Target::Journal => Some(format!("nothing older than {JOURNAL_DAYS} days")),
        _ => None,
    }
}

/// Cleans what belongs to the system with the system's own tool. Without root
/// it says what to run, and runs nothing.
pub fn clean_system(target: Target, ctx: &Ctx, measured: &Measure) -> Cleaned {
    let result = |status, messages| Cleaned {
        status,
        messages,
        ..Cleaned::skipped(target, "")
    };
    if let Some(reason) = &measured.unavailable {
        return Cleaned::skipped(target, reason);
    }
    if measured.bytes == 0 {
        return Cleaned::skipped(target, "nothing to clean");
    }
    let commands = system_commands(target);
    let lines: Vec<String> = commands.iter().map(|command| command.join(" ")).collect();
    if !cmd::is_root() {
        let lines: Vec<String> = lines.iter().map(|line| format!("sudo {line}")).collect();
        return Cleaned::skipped(target, format!("needs root, run: {}", lines.join(" && ")));
    }
    if ctx.config.exclude.blocks(Path::new("/var/cache"))
        || (measured.entries.iter()).any(|(path, _)| ctx.config.exclude.blocks(path))
    {
        return Cleaned::skipped(target, "left alone by your exclusions");
    }
    if ctx.dry_run {
        return Cleaned {
            freed: measured.bytes,
            ..result(Status::Simulated, lines)
        };
    }
    for command in &commands {
        if let Err(err) = cmd::run(&command[0], &command[1..]) {
            return result(Status::Failed, vec![format!("{}: {err}", command[0])]);
        }
    }
    let left: Vec<PathBuf> = (measured.entries.iter())
        .map(|(path, _)| path.clone())
        .filter(|path| path.exists())
        .collect();
    Cleaned {
        freed: measured.bytes.saturating_sub(fsx::measure_all(&left).0),
        removed: measured.entries.len() - left.len(),
        ..result(Status::Ok, lines)
    }
}

/// Running applications whose cache is about to go, by the name of its folder.
pub fn running_conflicts() -> Vec<String> {
    let kept: Vec<String> = [cache(), config()]
        .iter()
        .flat_map(|base| children(base))
        .filter(|dir| dir.starts_with(cache()) || dir.join("Cache").is_dir())
        .filter_map(|dir| Some(dir.file_name()?.to_str()?.to_lowercase()))
        .collect();
    let mut names: Vec<String> = ram::snapshot(false)
        .groups
        .into_iter()
        .map(|group| group.name)
        .filter(|name| {
            let name = name.to_lowercase();
            // Those whose folder has another name than their program.
            let known = match name.split(['-', ' ']).next().unwrap_or_default() {
                "firefox" => "mozilla",
                "chrome" => "google-chrome",
                "brave" => "bravesoftware",
                _ => name.as_str(),
            };
            kept.iter().any(|dir| dir == known)
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

// ── storage ─────────────────────────────────────────────────────────────────

/// Every category of `detox storage`. One may hold another, see `children`:
/// `System` starts at `/`, so whatever no other category claims shows there.
pub fn categories() -> Vec<Category> {
    let at = |paths: &[&str]| -> Vec<PathBuf> { paths.iter().map(PathBuf::from).collect() };
    let (cache, config, data) = (cache(), config(), data());

    let mut apps = at(&["/opt", "/var/lib/flatpak", "/var/lib/snapd"]);
    apps.extend(home(&["Applications", "AppImages"]));
    apps.extend(inside(&data, &["flatpak", "Steam"]));

    let mut developer = home(&[
        ".cargo",
        ".rustup",
        ".npm",
        ".nvm",
        ".bun",
        ".deno",
        ".gradle",
        ".m2",
        ".nuget",
        ".pub-cache",
        ".pyenv",
        ".conda",
        "miniconda3",
        "anaconda3",
        ".vscode",
        ".vscode-server",
        "go",
    ]);
    developer.extend(inside(&cache, DOWNLOADS));
    developer.extend(inside(&data, &["pnpm", "uv", "virtualenvs"]));
    developer.extend(at(&["/home/linuxbrew"]));

    let mut virtualised = at(&[
        "/var/lib/docker",
        "/var/lib/containerd",
        "/var/lib/containers",
        "/var/lib/libvirt",
        "/var/lib/lxc",
        "/var/lib/lxd",
        "/var/lib/incus",
        "/var/lib/machines",
    ]);
    virtualised.extend(home(&[".docker"]));
    virtualised.extend(virtual_machines());

    let mut own = vec![config, data, state()];
    own.extend(home(&[".var/app", "snap", ".mozilla", ".thunderbird"]));

    let mut categories: Vec<Category> = [
        ("Apps", apps),
        ("Developer", developer),
        ("Containers & VMs", virtualised),
        (
            "Documents",
            vec![
                user_dir("DOCUMENTS", "Documents"),
                user_dir("DESKTOP", "Desktop"),
                user_dir("DOWNLOAD", "Downloads"),
            ],
        ),
        (
            "Media",
            vec![
                user_dir("PICTURES", "Pictures"),
                user_dir("VIDEOS", "Videos"),
                user_dir("MUSIC", "Music"),
            ],
        ),
        ("App data", own),
        ("Caches", vec![cache]),
        ("Temporary", at(&["/tmp", "/var/tmp"])),
        ("Home folder", vec![fsx::home()]),
        ("System", at(&["/"])),
        ("Trash", vec![trash::home_trash().join("files")]),
    ]
    .into_iter()
    .map(|(name, roots)| Category { name, roots })
    .collect();

    // A variable can send two of them to the same folder: the first keeps it.
    // `/tmp` is often in memory, and `/var/lib/docker` can be on a server.
    let mut seen: Vec<PathBuf> = Vec::new();
    for category in &mut categories {
        category.roots.retain(|root| {
            let new = !seen.contains(root) && (*root == fsx::home() || !linux::is_foreign(root));
            seen.push(root.clone());
            new
        });
    }
    categories
}

/// What the trash keeps about its files: not an application's data.
pub fn hidden() -> Vec<PathBuf> {
    inside(
        &trash::home_trash(),
        &["info", "directorysizes", "expunged"],
    )
}

/// Why something must not be moved to the trash, if so.
pub fn keep(path: &Path) -> Option<&'static str> {
    if path.starts_with(trash::home_trash()) {
        return Some("it is in the trash, which detox clean trash empties");
    }
    let home = fsx::home();
    let Ok(inside) = path.strip_prefix(&home) else {
        let ours = ["/tmp", "/var/tmp"]
            .iter()
            .any(|dir| path.starts_with(dir) && path != Path::new(dir));
        return (!ours).then_some("it belongs to the system");
    };
    // Their folder, what it holds, and any folder it is in.
    let touches = |dir: &Path| path.starts_with(dir) || dir.starts_with(path);
    let (config, data) = (config(), data());
    if inside.as_os_str().is_empty() {
        return Some("it is your whole home");
    }
    let keys = [".ssh", ".gnupg", ".pki", ".password-store", ".aws", ".kube"];
    let rings = [data.join("keyrings"), data.join("kwalletd")];
    if keys.iter().any(|dir| touches(&home.join(dir))) || rings.iter().any(|dir| touches(dir)) {
        return Some("it holds your keys");
    }
    if [&config, &data, &cache(), &state()]
        .iter()
        .any(|dir| dir.starts_with(path))
        || [".var", ".var/app", "snap"]
            .iter()
            .any(|dir| path == home.join(dir))
    {
        return Some("your session and your apps need this folder");
    }
    if path.starts_with(data.join("flatpak")) {
        return Some("Flatpak manages it: use flatpak uninstall");
    }
    None
}

// ── system operations ───────────────────────────────────────────────────────

/// Runs one command as root, or says that it takes root.
fn as_root(action: &str, ctx: &Ctx, command: &[&str]) -> Outcome {
    if !cmd::is_root() {
        return Outcome::skipped(action, "requires sudo — run the command again with sudo");
    }
    if ctx.dry_run {
        return Outcome::new(action, Status::Simulated).with(command.join(" "));
    }
    match cmd::run(command[0], &command[1..]) {
        Ok(_) => Outcome::ok(action, false).with(command.join(" ")),
        Err(err) => Outcome::failed(action, err),
    }
}

/// Empties the DNS cache of whatever keeps one here, if anything does.
pub fn flush_dns(ctx: &Ctx) -> Outcome {
    let action = "DNS cache";
    if Path::new("/run/systemd/resolve").is_dir() {
        as_root(action, ctx, &["resolvectl", "flush-caches"])
    } else if Path::new("/run/nscd/socket").exists() {
        as_root(action, ctx, &["nscd", "-i", "hosts"])
    } else {
        Outcome::skipped(
            action,
            "neither systemd-resolved nor nscd runs here: nothing is cached",
        )
    }
}

/// Drops the files kept in memory. Linux gives that memory back by itself.
pub fn drop_caches(ctx: &Ctx) -> Outcome {
    let command = ["sh", "-c", "sync && echo 3 > /proc/sys/vm/drop_caches"];
    as_root("Files kept in memory", ctx, &command)
}

/// Lists the updates the package manager knows of. It does not refresh what it
/// knows, which takes root.
pub fn check_updates() -> Outcome {
    let action = "Updates";
    let manager = PACKAGE_MANAGERS
        .iter()
        .find(|manager| linux::exists(manager.program));
    let Some(manager) = manager else {
        return Outcome::skipped(action, "no package manager detox knows");
    };
    let command = format!("{} {}", manager.program, manager.updates.join(" "));
    let output = match cmd::run_raw(manager.program, manager.updates) {
        Ok(output) => output,
        Err(err) => return Outcome::failed(action, err),
    };
    // dnf says 100 when there are some, pacman 1 when there are none.
    let expected = match manager.program {
        "dnf" => output.code == 0 || output.code == 100,
        "pacman" => output.code == 0 || (output.code == 1 && output.stderr.is_empty()),
        _ => output.code == 0,
    };
    if !expected {
        return Outcome::failed(action, output.text().to_string());
    }
    let mut outcome = Outcome::ok(action, false);
    for line in updates(manager.program, &output.stdout) {
        outcome.push(line);
    }
    if outcome.messages.is_empty() {
        outcome.push("none known");
    }
    outcome.with(format!("from {command}, as of its last refresh"))
}

/// The lines that name a package, among what a package manager prints.
fn updates(program: &str, text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| match program {
            // `Inst curl [8.14.1-2] (8.14.1-3 Debian:13/stable [arm64])`
            "apt-get" => line.strip_prefix("Inst "),
            "apk" => line.contains(" < ").then_some(line),
            _ => (!line.trim().is_empty()).then_some(line),
        })
        .map(|line| line.trim().to_string())
        .collect()
}

// ── health ──────────────────────────────────────────────────────────────────

/// What root could give back: too big to be left unsaid, and never done here.
pub fn system_leftovers() -> Vec<(String, String)> {
    [
        (Target::SystemPackages, "downloaded packages"),
        (Target::Journal, "old system journals"),
    ]
    .into_iter()
    .filter_map(|(target, what)| {
        let bytes = super::clean::measure(target, 0).bytes;
        let command = system_commands(target).first()?.join(" ");
        (bytes >= 512 * 1024 * 1024).then(|| {
            (
                format!("{} of {what}", format::size(bytes)),
                format!("sudo {command}"),
            )
        })
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_found_in_the_users_language() {
        let text = "# comment\nXDG_DOWNLOAD_DIR=\"$HOME/Téléchargements\"\nXDG_MUSIC_DIR=\"/srv/music\"\nXDG_VIDEOS_DIR=\"$HOME/\"\n";
        let find = |kind| named_dir(text, kind);
        assert_eq!(find("DOWNLOAD"), Some(fsx::home_join("Téléchargements")));
        assert_eq!(find("MUSIC"), Some(PathBuf::from("/srv/music")));
        assert_eq!(find("VIDEOS"), Some(fsx::home_join("")));
        assert_eq!(find("DOCUMENTS"), None);
    }

    #[test]
    fn updates_are_the_lines_that_name_a_package() {
        let apt = "Reading package lists...\nInst curl [1] (2 Debian:13 [arm64])\nConf curl (2)";
        assert_eq!(updates("apt-get", apt), ["curl [1] (2 Debian:13 [arm64])"]);
        let apk = "Installed:      Available:\nbusybox-1.36-r1   < 1.36-r2";
        assert_eq!(updates("apk", apk).len(), 1);
        assert!(updates("dnf", "\n").is_empty());
    }

    #[test]
    fn no_folder_is_cleaned_by_two_targets() {
        let (cache, packages) = (paths(Target::Cache), paths(Target::PkgCache));
        assert!(cache.iter().all(|dir| !packages.contains(dir)));
    }

    #[test]
    fn keys_the_system_and_the_session_stay() {
        for path in [
            "/",
            "/usr/bin/ls",
            "/etc/fstab",
            "/var/lib/dpkg",
            "/home",
            "/opt/app",
            "/tmp",
        ] {
            assert!(keep(Path::new(path)).is_some(), "{path}");
        }
        for path in [
            "",
            ".ssh",
            ".ssh/id_ed25519",
            ".gnupg",
            ".config",
            ".local",
            ".local/share",
            ".local/share/keyrings/login.keyring",
            ".local/share/Trash/files/x",
            ".cache",
            ".var/app",
        ] {
            assert!(keep(&fsx::home_join(path)).is_some(), "~/{path}");
        }
        for path in [
            ".cache/thumbnails",
            ".config/Slack",
            ".var/app/org.x.Y",
            "Videos/x",
        ] {
            assert!(keep(&fsx::home_join(path)).is_none(), "~/{path}");
        }
        assert!(keep(Path::new("/tmp/x")).is_none());
    }
}
