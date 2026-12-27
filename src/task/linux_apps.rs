//! Installed applications on Linux: Flatpak, Snap, AppImage, `/opt`, and what
//! the distribution's package manager put in the menu.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::linux::{self, PACKAGE_MANAGERS, children};
use super::orphans::{Item, Leftover};
use super::scan::Entry;
use super::systemd::desktop_key;
use crate::format;
use crate::sys::{cmd, fsx, trash::xdg};

/// Where the package manager leaves the menu entries of its applications.
const MENU: &str = "/usr/share/applications";
const SNAPS: &str = "/var/lib/snapd/snaps";

/// Where an application comes from, told by where it is.
#[derive(Debug, PartialEq)]
enum Source {
    Flatpak,
    Snap,
    Package,
    /// A file or a folder of its own: an AppImage, or something in `/opt`.
    Alone,
}

fn source(path: &Path) -> Source {
    if path
        .parent()
        .is_some_and(|dir| dir.ends_with("flatpak/app"))
    {
        Source::Flatpak
    } else if path.starts_with(SNAPS) {
        Source::Snap
    } else if path.starts_with(MENU) {
        Source::Package
    } else {
        Source::Alone
    }
}

/// Name an application goes by, on screen and on the command line.
pub fn name(path: &Path) -> String {
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    match source(path) {
        Source::Snap => file.split('_').next().unwrap_or_default().to_string(),
        Source::Flatpak => file.to_string(),
        _ => file
            .strip_suffix(".desktop")
            .or_else(|| file.strip_suffix(".AppImage"))
            .unwrap_or(&file)
            .to_string(),
    }
}

/// Every installed application, unmeasured.
pub fn installed() -> Vec<PathBuf> {
    let mut apps = Vec::new();
    let mine = xdg("XDG_DATA_HOME", ".local/share").join("flatpak/app");
    for store in [PathBuf::from("/var/lib/flatpak/app"), mine] {
        apps.extend(children(&store));
    }
    apps.extend(latest_snaps(children(Path::new(SNAPS))));
    for dir in ["Applications", "AppImages", ".local/bin"] {
        apps.extend(
            children(&fsx::home_join(dir))
                .into_iter()
                .filter(|path| path.extension().is_some_and(|ext| ext == "AppImage")),
        );
    }
    let menu: Vec<PathBuf> = children(Path::new(MENU))
        .into_iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "desktop"))
        .filter(|path| desktop_key(&crate::sys::linux::read(path), "NoDisplay") != Some("true"))
        .collect();
    let programs: Vec<PathBuf> = menu.iter().filter_map(|entry| program_of(entry)).collect();
    apps.extend(
        children(Path::new("/opt"))
            .into_iter()
            .filter(|dir| dir.is_dir())
            // Chrome is in both: its package knows it better.
            .filter(|dir| !programs.iter().any(|program| program.starts_with(dir))),
    );
    apps.extend(menu);
    apps.sort();
    apps
}

/// The program a menu entry starts, links followed.
fn program_of(entry: &Path) -> Option<PathBuf> {
    let text = crate::sys::linux::read(entry);
    let command = desktop_key(&text, "Exec")?;
    let program = command.trim_start_matches('"').split(['"', ' ']).next()?;
    // A bare name is looked for where the packages put theirs.
    fs::canonicalize(Path::new("/usr/bin").join(program)).ok()
}

/// The newest revision of each snap (`firefox_4848.snap`), less those that are
/// the system the others run on.
fn latest_snaps(files: Vec<PathBuf>) -> Vec<PathBuf> {
    let revision = |path: &Path| -> u64 {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let last = stem.rsplit('_').next().unwrap_or_default();
        last.trim_start_matches('x').parse().unwrap_or(0)
    };
    let base = |name: &str| {
        let rest = name.strip_prefix("core");
        rest.is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()))
            || matches!(name, "snapd" | "bare")
    };
    let mut files: Vec<PathBuf> = files
        .into_iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "snap") && !base(&name(path)))
        .collect();
    files.sort_by_key(|path| (name(path), std::cmp::Reverse(revision(path))));
    files.dedup_by_key(|path| name(path));
    files
}

/// Measures one application. A package's size is the one its manager
/// announces: its files are spread over the whole system.
pub fn measure(path: &Path) -> Entry {
    let bytes = match source(path) {
        // Written by hand: what it starts is all there is to weigh.
        Source::Package => package_of(path)
            .map(|(_, bytes)| bytes)
            .or_else(|| program_of(path).map(|program| fsx::size_of(&program)))
            .unwrap_or(0),
        _ => fsx::size_of(path),
    };
    Entry {
        name: name(path),
        path: path.to_path_buf(),
        bytes,
        unused_days: None,
        evidence: None,
    }
}

/// The package a file came with, and its installed size.
fn package_of(path: &Path) -> Option<(String, u64)> {
    let path = path.to_str()?;
    let ask = |program: &str, args: &[&str]| {
        // Sizes and words come translated otherwise.
        let args = [&["LC_ALL=C", program], args].concat();
        cmd::run("env", &args).ok().map(|output| output.stdout)
    };
    if cmd::exists("dpkg-query") {
        let owner = ask("dpkg-query", &["-S", path])?;
        // `google-chrome-stable: /opt/…`, `libc6:amd64: /lib/…`
        let package = owner.lines().next()?.rsplit_once(": ")?.0;
        let package = package.split(',').next()?.to_string();
        let kb = ask("dpkg-query", &["-W", "-f", "${Installed-Size}", &package])?;
        Some((package, kb.parse::<u64>().ok()? * 1024))
    } else if cmd::exists("rpm") {
        let line = ask("rpm", &["-qf", "--qf", "%{NAME} %{SIZE}\n", path])?;
        let (package, bytes) = line.lines().next()?.split_once(' ')?;
        Some((package.to_string(), bytes.parse().ok()?))
    } else if cmd::exists("pacman") {
        let package = ask("pacman", &["-Qqo", path])?;
        let about = ask("pacman", &["-Qi", &package])?;
        let line = about
            .lines()
            .find(|line| line.starts_with("Installed Size"))?;
        Some((package, human_size(line.split_once(':')?.1)?))
    } else if cmd::exists("apk") {
        // `/usr/share/… is owned by foo-1.2-r0`
        let owner = ask("apk", &["info", "-W", path])?;
        let versioned = owner.rsplit(' ').next()?;
        let package = versioned.rsplitn(3, '-').nth(2)?.to_string();
        let size = ask("apk", &["info", "-s", &package])?;
        Some((package, human_size(size.lines().last()?)?))
    } else {
        None
    }
}

/// `12.34 MiB`, `1234 KiB`, `512 B`.
fn human_size(text: &str) -> Option<u64> {
    let (number, unit) = text.trim().split_once(' ')?;
    let power = "BKMGT".find(unit.chars().next()?.to_ascii_uppercase())?;
    Some((number.parse::<f64>().ok()? * 1024_f64.powi(power as i32)) as u64)
}

/// How to remove an application that a manager installed: it alone knows
/// everything that goes with it, and most need root.
pub fn uninstall_command(path: &Path) -> Option<String> {
    let app = name(path);
    match source(path) {
        Source::Flatpak => Some(format!("flatpak uninstall --delete-data {app}")),
        Source::Snap => Some(format!("sudo snap remove {app}")),
        Source::Package | Source::Alone => {
            let (package, _) = package_of(path)?;
            let manager = PACKAGE_MANAGERS
                .iter()
                .find(|manager| cmd::exists(manager.program))?;
            Some(format!("{} {package}", manager.remove))
        }
    }
}

/// Days since something of an application's was last written: its settings,
/// its data, its cache.
pub fn days_since_traces(path: &Path) -> Option<u64> {
    let app = name(path);
    // `org.gnome.Nautilus` calls its folder `nautilus`.
    let short = app.rsplit('.').next().unwrap_or(&app).to_string();
    let mut places = vec![
        fsx::home_join(".var/app").join(&app),
        fsx::home_join("snap").join(&app),
    ];
    for base in [
        linux::config(),
        linux::cache(),
        xdg("XDG_DATA_HOME", ".local/share"),
    ] {
        for wanted in [&app, &short] {
            places.push(base.join(wanted));
            places.push(base.join(wanted.to_lowercase()));
        }
    }
    let latest = places
        .iter()
        .flat_map(|dir| children(dir).into_iter().chain([dir.clone()]))
        .map(|path| fsx::mtime(&path))
        .max()?;
    (latest > 0).then(|| format::epoch_now().saturating_sub(latest) / 86_400)
}

/// Days since an entry arrived where it is, or was opened if that came later.
/// `None` when it cannot be read.
///
/// Opening is only known to the day, and not at all on a disk mounted with
/// `noatime`. A folder is "opened" by whatever lists it, so only its arrival
/// counts. The date of last change, which an archive carries, is no answer.
pub fn days_since_used(path: &Path) -> Option<u64> {
    let meta = fs::symlink_metadata(path).ok()?;
    let opened = if meta.is_dir() { 0 } else { meta.atime() };
    let latest = u64::try_from(opened.max(meta.ctime())).ok()?;
    Some(format::epoch_now().saturating_sub(latest) / 86_400)
}

// ── leftovers ───────────────────────────────────────────────────────────────

/// Folders where Flatpak and Snap keep the data of each application, with the
/// names of those that are installed. `None` where the manager cannot say:
/// everything would look like a leftover.
fn stores() -> Vec<(&'static str, PathBuf, Option<Vec<String>>)> {
    let list = |program: &str, args: &[&str], skip: usize| {
        let output = cmd::run(program, args).ok()?;
        let names: Vec<String> = output
            .stdout
            .lines()
            .skip(skip)
            .filter_map(|line| line.split_whitespace().next())
            .map(str::to_string)
            .collect();
        (!names.is_empty()).then_some(names)
    };
    vec![
        (
            "Flatpak data",
            fsx::home_join(".var/app"),
            list("flatpak", &["list", "--app", "--columns=application"], 0),
        ),
        (
            "Snap data",
            fsx::home_join("snap"),
            list("snap", &["list"], 1),
        ),
    ]
}

/// Names of the applications Flatpak and Snap know.
pub fn known() -> Vec<String> {
    let known = stores().into_iter().filter_map(|(_, _, names)| names);
    known.flatten().collect()
}

/// Data of the applications that are gone.
pub fn leftovers(progress: &mut impl FnMut(&str)) -> Vec<Leftover> {
    let mut found = Vec::new();
    for (kind, dir, names) in stores() {
        let Some(names) = names else { continue };
        for path in gone(&dir, &names) {
            let id = name(&path);
            progress(&id);
            let bytes = fsx::size_of(&path);
            found.push(Leftover {
                bundle_id: id,
                bytes,
                items: vec![Item { kind, path, bytes }],
            });
        }
    }
    found.sort_by_key(|leftover| std::cmp::Reverse(leftover.bytes));
    found
}

fn gone(dir: &Path, installed: &[String]) -> Vec<PathBuf> {
    children(dir)
        .into_iter()
        .filter(|path| path.is_dir() && !path.is_symlink())
        .filter(|path| !installed.iter().any(|known| path.ends_with(known)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_application_is_named_after_where_it_comes_from() {
        for (path, expected, from) in [
            (
                "/var/lib/flatpak/app/org.mozilla.firefox",
                "org.mozilla.firefox",
                Source::Flatpak,
            ),
            ("/var/lib/snapd/snaps/code_159.snap", "code", Source::Snap),
            (
                "/usr/share/applications/org.gnome.Maps.desktop",
                "org.gnome.Maps",
                Source::Package,
            ),
            (
                "/home/a/Applications/Krita-5.2.AppImage",
                "Krita-5.2",
                Source::Alone,
            ),
            ("/opt/node.js", "node.js", Source::Alone),
        ] {
            let path = Path::new(path);
            assert_eq!((name(path).as_str(), source(path)), (expected, from));
        }
    }

    #[test]
    fn one_revision_of_each_snap_and_no_base() {
        let files = [
            "code_9.snap",
            "code_10.snap",
            "core22_1.snap",
            "snapd_5.snap",
            "corebird_1.snap",
        ];
        let kept = latest_snaps(
            files
                .iter()
                .map(|file| Path::new(SNAPS).join(file))
                .collect(),
        );
        let kept: Vec<_> = kept.iter().map(|path| path.file_name().unwrap()).collect();
        assert_eq!(kept, ["code_10.snap", "corebird_1.snap"]);
    }

    #[test]
    fn reads_the_sizes_of_pacman_and_apk() {
        assert_eq!(human_size(" 1.50 MiB"), Some(1536 * 1024));
        assert_eq!(human_size("12 KiB"), Some(12 * 1024));
        assert_eq!(human_size("0.00 B"), Some(0));
        assert_eq!(human_size("much"), None);
    }

    #[test]
    fn only_the_data_of_what_is_gone_is_left_over() {
        let dir = std::env::temp_dir().join(format!("detox-gone-{}", std::process::id()));
        for app in ["org.a.Here", "org.a.HereToo", "org.b.Gone"] {
            fs::create_dir_all(dir.join(app)).unwrap();
        }
        fs::write(dir.join("a file"), "x").unwrap();
        let known = ["org.a.Here", "org.a.HereToo"].map(String::from);
        assert_eq!(gone(&dir, &known), [dir.join("org.b.Gone")]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_just_arrived_was_just_used_however_old_it_says_it_is() {
        let file = std::env::temp_dir().join(format!("detox-arrived-{}", std::process::id()));
        fs::write(&file, "x").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(400 * 86_400);
        let times = fs::FileTimes::new().set_modified(old).set_accessed(old);
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_times(times)
            .unwrap();
        assert!(fsx::age_days(&file) >= 399);
        assert_eq!(days_since_used(&file), Some(0));
        fs::remove_file(&file).unwrap();
        assert_eq!(days_since_used(&file), None);
    }
}
