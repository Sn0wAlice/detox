//! What fills the disk, by category: the data behind `detox storage`.

use std::fs;
use std::io;
#[cfg(target_os = "macos")]
use std::path::Path;
use std::path::PathBuf;

#[cfg(target_os = "macos")]
use crate::sys::fsx::home_join;

/// A family of folders the user thinks of as one thing.
pub struct Category {
    pub name: &'static str,
    pub roots: Vec<PathBuf>,
}

#[cfg(target_os = "linux")]
pub use super::linux::{categories, keep};
#[cfg(windows)]
pub use {super::windows::categories, crate::sys::win::guard::keep};

/// Every category, in display order. One may hold the folder of another
/// (`Home folder` holds them all): the most precise keeps it, see `children`,
/// so the totals add up. What none of them can see is the rest of the disk.
#[cfg(target_os = "macos")]
pub fn categories() -> Vec<Category> {
    let home = |paths: &[&str]| -> Vec<PathBuf> { paths.iter().map(|p| home_join(p)).collect() };
    let at = |paths: &[&str]| -> Vec<PathBuf> { paths.iter().map(PathBuf::from).collect() };
    let mut virtualised = home(&[
        "Library/Containers/com.docker.docker",
        "Library/Containers/com.utmapp.UTM",
        "Library/Application Support/com.apple.container",
        ".docker",
        ".orbstack",
    ]);
    virtualised.extend(super::clean::virtual_machines());
    let mut developer = home(&[
        "Library/Developer",
        "Library/Android",
        "Library/pnpm",
        ".cache",
        ".cargo",
        ".rustup",
        ".npm",
        ".nvm",
        ".pnpm-store",
        ".gradle",
        ".m2",
        ".vscode",
        "go",
    ]);
    developer.extend(at(&["/opt/homebrew", "/Library/Developer"]));

    [
        (
            "Apps",
            [at(&["/Applications"]), home(&["Applications"])].concat(),
        ),
        ("Developer", developer),
        ("Containers & VMs", virtualised),
        (
            "Documents",
            home(&[
                "Documents",
                "Desktop",
                "Downloads",
                "Library/CloudStorage",
                "Library/Mobile Documents",
            ]),
        ),
        ("Media", home(&["Pictures", "Movies", "Music"])),
        (
            "App data",
            home(&[
                "Library/Application Support",
                "Library/Containers",
                "Library/Group Containers",
                "Library/Mail",
                "Library/Messages",
            ]),
        ),
        ("Caches", home(&["Library/Caches"])),
        ("Temporary", at(&["/private/tmp", "/private/var/folders"])),
        ("Home folder", home(&[""])),
        (
            // Not Preboot: its files share their blocks with the system, and
            // add up to several times what it occupies.
            "System",
            at(&[
                "/Library",
                "/opt",
                "/private",
                "/usr/local",
                "/Users",
                "/System/Volumes/Data/System/Library",
                "/System/Volumes/VM",
            ]),
        ),
        ("Trash", home(&[".Trash"])),
    ]
    .into_iter()
    .map(|(name, roots)| Category { name, roots })
    .collect()
}

/// Why something listed here must not be moved to the trash, if so. The view
/// shows the whole disk; what it offers to remove stays the user's own files.
#[cfg(target_os = "macos")]
pub fn keep(path: &Path) -> Option<&'static str> {
    let Ok(inside) = path.strip_prefix(home_join("")) else {
        let removable = ["/Applications", "/private/tmp"];
        let ours = removable.iter().any(|dir| path.starts_with(dir));
        return (!ours).then_some("it belongs to the system");
    };
    let mut parts = inside.iter().filter_map(|part| part.to_str());
    match (parts.next(), parts.next(), parts.next()) {
        (Some("Library"), Some("Keychains"), _) | (Some(".ssh" | ".gnupg"), ..) => {
            Some("it holds your keys")
        }
        (Some("Library"), _, None) | (None, ..) => Some("macOS and your apps need this folder"),
        _ => None,
    }
}

/// The folders that are a category's own.
pub fn claimed() -> Vec<PathBuf> {
    let roots = categories().into_iter().flat_map(|c| c.roots);
    #[cfg(target_os = "linux")]
    let roots = roots.chain(super::linux::hidden());
    roots.collect()
}

/// One entry directly inside a listed folder.
pub struct Child {
    pub path: PathBuf,
    pub dir: bool,
}

/// The entries directly inside some folders, and how many of those folders
/// could not be read. A folder that does not exist is not a refusal: it just
/// holds nothing.
///
/// What is in `claimed` belongs to another category and is left out. A folder
/// that holds some of it is replaced by its own entries, without those.
pub fn children(roots: &[PathBuf], claimed: &[PathBuf]) -> (Vec<Child>, usize) {
    let mut out = Vec::new();
    let mut denied = 0;
    let mut pile = roots.to_vec();
    while let Some(root) = pile.pop() {
        match fs::read_dir(&root) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if claimed.contains(&path) {
                        continue;
                    }
                    let dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
                    #[cfg(target_os = "linux")]
                    if dir && crate::sys::linux::is_foreign(&path) {
                        continue;
                    }
                    if dir && claimed.iter().any(|c| c.starts_with(&path) && c.exists()) {
                        pile.push(path);
                    } else {
                        out.push(Child { path, dir });
                    }
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(_) => denied += 1,
        }
    }
    (out, denied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_children_and_tells_missing_from_refused() {
        let dir = std::env::temp_dir().join("detox-test-storage-children");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("file"), "x").unwrap();

        let (kids, denied) = children(&[dir.clone(), dir.join("missing")], &[]);
        assert_eq!(denied, 0, "a missing folder is not a refusal");
        assert_eq!(kids.len(), 2);
        assert!(kids.iter().any(|k| k.dir && k.path.ends_with("sub")));

        // A file where a folder was expected cannot be read: that counts.
        let (_, denied) = children(&[dir.join("file")], &[]);
        assert_eq!(denied, 1);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Not a check, a stopwatch for this machine:
    /// `cargo test --release time_every_category -- --ignored --nocapture`
    #[test]
    #[ignore = "reads the whole disk"]
    fn time_every_category() {
        // The first one again at the end, now that the system has it in cache.
        let mut all = categories();
        all.extend(categories().into_iter().take(1));
        for category in all {
            let (kids, _) = children(&category.roots, &claimed());
            let paths: Vec<PathBuf> = kids.into_iter().map(|kid| kid.path).collect();
            let start = std::time::Instant::now();
            let first = std::sync::OnceLock::new();
            let (sizes, sizer) = crate::sys::fsx::measure_each_with(&paths, &|_, _| {
                first.get_or_init(|| start.elapsed());
            });
            println!(
                "{:<16} {:>7.1} s, first size after {:>5.1} s, {:>10}, {} entries, {} refused",
                category.name,
                start.elapsed().as_secs_f64(),
                first.get().copied().unwrap_or_default().as_secs_f64(),
                crate::format::size(sizes.iter().sum()),
                paths.len(),
                sizer.denied,
            );
        }
    }

    #[test]
    fn categories_never_share_an_entry() {
        let mut all = claimed();
        all.sort();
        assert!(all.windows(2).all(|two| two[0] != two[1]), "{all:?}");
    }

    #[test]
    fn a_folder_claimed_elsewhere_is_left_out_however_deep() {
        let dir = std::env::temp_dir().join(format!("detox-claimed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for sub in [
            "top",
            "Library/Caches",
            "Library/Prefs",
            "Library/Apps/one",
            "Library/Apps/vm",
        ] {
            fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let claimed = ["Library/Caches", "Library/Apps/vm", "top/missing"].map(|c| dir.join(c));

        let (kids, denied) = children(std::slice::from_ref(&dir), &claimed);
        let mut names: Vec<_> = kids
            .iter()
            .map(|kid| kid.path.strip_prefix(&dir).unwrap().to_path_buf())
            .collect();
        names.sort();
        assert_eq!(denied, 0);
        let expected = ["Library/Apps/one", "Library/Prefs", "top"].map(PathBuf::from);
        assert_eq!(names, expected);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_the_users_own_files_can_go_to_the_trash() {
        for path in [
            "/opt/homebrew/bin",
            "/Library/Fonts",
            "/private/var/db",
            "/Users/Shared/x",
        ] {
            assert!(keep(Path::new(path)).is_some(), "{path}");
        }
        for path in [
            "",
            ".ssh",
            ".ssh/id",
            "Library",
            "Library/Preferences",
            "Library/Keychains/x",
        ] {
            assert!(keep(&home_join(path)).is_some(), "~/{path}");
        }
        for path in [
            ".cache/uv",
            "Library/Caches/x",
            "Library/Application Support/x",
            "Movies/x",
        ] {
            assert!(keep(&home_join(path)).is_none(), "~/{path}");
        }
        assert!(keep(Path::new("/Applications/X.app")).is_none());
        assert!(keep(Path::new("/private/tmp/x")).is_none());
    }
}
