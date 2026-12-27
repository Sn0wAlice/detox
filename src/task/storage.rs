//! What fills the disk, by category: the data behind `detox storage`.

use std::fs;
use std::io;
use std::path::PathBuf;

#[cfg(not(windows))]
use crate::sys::fsx;

/// A family of folders the user thinks of as one thing.
pub struct Category {
    pub name: &'static str,
    pub roots: Vec<PathBuf>,
}

#[cfg(windows)]
pub use super::windows::categories;

/// Every category, in display order. The folders never overlap, so the totals
/// add up; whatever none of them holds is shown as "System & other".
#[cfg(not(windows))]
pub fn categories() -> Vec<Category> {
    let home = |paths: &[&str]| paths.iter().map(|p| fsx::home_join(p)).collect();
    let mut apps: Vec<PathBuf> = vec!["/Applications".into()];
    apps.extend(home(&["Applications"]));
    vec![
        Category {
            name: "Apps",
            roots: apps,
        },
        Category {
            name: "Developer",
            roots: home(&[
                "Library/Developer",
                ".cargo",
                ".rustup",
                ".npm",
                ".pnpm-store",
                ".gradle",
                ".m2",
                "go",
                ".docker",
                ".orbstack",
                "Library/Containers/com.docker.docker",
            ]),
        },
        Category {
            name: "Documents",
            roots: home(&["Documents", "Desktop", "Downloads"]),
        },
        Category {
            name: "Photos",
            roots: home(&["Pictures"]),
        },
        Category {
            name: "Movies",
            roots: home(&["Movies"]),
        },
        Category {
            name: "Music",
            roots: home(&["Music"]),
        },
        Category {
            name: "Mail & messages",
            roots: home(&["Library/Mail", "Library/Messages"]),
        },
        Category {
            name: "Caches",
            roots: home(&["Library/Caches"]),
        },
        Category {
            name: "Trash",
            roots: home(&[".Trash"]),
        },
    ]
}

/// One entry directly inside a listed folder.
pub struct Child {
    pub path: PathBuf,
    pub dir: bool,
}

/// The entries directly inside some folders, and how many of those folders
/// could not be read. A folder that does not exist is not a refusal: it just
/// holds nothing.
pub fn children(roots: &[PathBuf]) -> (Vec<Child>, usize) {
    let mut out = Vec::new();
    let mut denied = 0;
    for root in roots {
        match fs::read_dir(root) {
            Ok(entries) => out.extend(entries.flatten().map(|entry| Child {
                dir: entry.file_type().is_ok_and(|kind| kind.is_dir()),
                path: entry.path(),
            })),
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

        let (kids, denied) = children(&[dir.clone(), dir.join("missing")]);
        assert_eq!(denied, 0, "a missing folder is not a refusal");
        assert_eq!(kids.len(), 2);
        assert!(kids.iter().any(|k| k.dir && k.path.ends_with("sub")));

        // A file where a folder was expected cannot be read: that counts.
        let (_, denied) = children(&[dir.join("file")]);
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
            let (kids, _) = children(&category.roots);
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
    fn categories_never_share_a_folder() {
        let all: Vec<PathBuf> = categories().into_iter().flat_map(|c| c.roots).collect();
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert!(!a.starts_with(b) && !b.starts_with(a), "{a:?} / {b:?}");
            }
        }
    }
}
