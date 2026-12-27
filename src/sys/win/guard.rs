//! What detox never removes on Windows, whoever asks.
//!
//! Every removal goes through [`keep`], dry runs included. It judges where an
//! entry really is, not how its path was typed: a junction, a short name
//! (`PROGRA~1`) or a different case all lead to the same answer. What cannot
//! be resolved is kept.

use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::OnceLock;

use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_SYSTEM;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Contacts, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads,
    FOLDERID_Favorites, FOLDERID_Links, FOLDERID_LocalAppData, FOLDERID_LocalAppDataLow,
    FOLDERID_Music, FOLDERID_Pictures, FOLDERID_ProgramData, FOLDERID_ProgramFiles,
    FOLDERID_ProgramFilesX86, FOLDERID_Programs, FOLDERID_Public, FOLDERID_RoamingAppData,
    FOLDERID_SavedGames, FOLDERID_Startup, FOLDERID_UserProfiles, FOLDERID_Videos,
    FOLDERID_Windows,
};

use super::registry::{self, HKEY_LOCAL_MACHINE};
use super::{cloud_only, folder, known_folder};
use crate::sys::fsx;
use crate::task::clean::Target;

const SYSTEM: &str = "it belongs to Windows";
const PROGRAMS: &str = "it belongs to an installed program: uninstall it instead";
const NEEDED: &str = "Windows and your apps need this folder";
const KEYS: &str = "it holds your keys";
const CLOUD: &str = "it is synced: removing it here removes it on every device";

/// Folders at the root of any drive that are not the user's.
const ROOTS: [&str; 14] = [
    "windows",
    "windows.old",
    "program files",
    "program files (x86)",
    "programdata",
    "system volume information",
    "recovery",
    "boot",
    "efi",
    "perflogs",
    "documents and settings",
    "config.msi",
    "windowsapps",
    "msocache",
];

/// The places everything is compared with, in lower case.
struct Places {
    /// System folders the clean targets empty.
    emptied: Vec<PathBuf>,
    /// Whole trees that are not the user's.
    system: Vec<PathBuf>,
    programs: Vec<PathBuf>,
    profiles: Option<PathBuf>,
    home: PathBuf,
    /// Neither these folders nor what holds them; what is inside can go.
    needed: Vec<PathBuf>,
    /// Neither these folders, nor what holds them, nor what is inside.
    keys: Vec<PathBuf>,
    synced: Vec<PathBuf>,
}

fn places() -> &'static Places {
    static PLACES: OnceLock<Places> = OnceLock::new();
    PLACES.get_or_init(|| {
        // Compared as they really are, like the entries themselves.
        let real = |paths: Vec<PathBuf>| -> Vec<PathBuf> {
            paths
                .into_iter()
                .filter(|path| path.is_absolute())
                .map(|path| lower(&resolve(&path).unwrap_or(path)))
                .collect()
        };
        let known = |ids: &[_]| ids.iter().filter_map(known_folder).collect::<Vec<_>>();
        let home = fsx::home();
        let local = known_folder(&FOLDERID_LocalAppData);
        let roaming = known_folder(&FOLDERID_RoamingAppData);
        let both = || local.iter().chain(&roaming);

        let mut needed = known(&[
            FOLDERID_Contacts,
            FOLDERID_Desktop,
            FOLDERID_Documents,
            FOLDERID_Downloads,
            FOLDERID_Favorites,
            FOLDERID_Links,
            FOLDERID_LocalAppData,
            FOLDERID_LocalAppDataLow,
            FOLDERID_Music,
            FOLDERID_Pictures,
            FOLDERID_Programs,
            FOLDERID_RoamingAppData,
            FOLDERID_SavedGames,
            FOLDERID_Startup,
            FOLDERID_Videos,
        ]);
        needed.push(home.clone());
        needed.push(std::env::temp_dir());
        if let Some(base) = &local {
            for inside in ["Packages", "Programs", "Temp", r"Microsoft\Windows"] {
                needed.push(base.join(inside));
            }
        }

        let mut keys = vec![home.join(".ssh"), home.join(".gnupg")];
        for base in both() {
            for inside in [
                "Credentials",
                "Crypto",
                "Protect",
                "SystemCertificates",
                "Vault",
            ] {
                keys.push(base.join("Microsoft").join(inside));
            }
        }

        let mut synced: Vec<PathBuf> = ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"]
            .iter()
            .filter_map(|variable| folder(variable))
            .collect();
        synced.extend(sync_roots());

        // Not the temporary folder of the environment: a variable must not
        // be able to open `C:\Windows`. Its usual place is allowed anyway.
        let temp = std::env::temp_dir();
        let emptied = [
            Target::Temp,
            Target::Updates,
            Target::CrashDumps,
            Target::Logs,
            Target::Shaders,
        ]
        .into_iter()
        .flat_map(crate::task::windows::paths)
        .filter(|path| *path != temp)
        .collect();

        Places {
            emptied: real(emptied),
            system: real(known(&[
                FOLDERID_Windows,
                FOLDERID_ProgramData,
                FOLDERID_Public,
            ])),
            programs: real(known(&[FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86])),
            profiles: real(known(&[FOLDERID_UserProfiles])).pop(),
            home: real(vec![home]).pop().unwrap_or_default(),
            needed: real(needed),
            keys: real(keys),
            synced: real(synced),
        }
    })
}

/// Folders a cloud client declared to Windows (OneDrive, iCloud, Dropbox…).
fn sync_roots() -> Vec<PathBuf> {
    const MANAGER: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\SyncRootManager";
    let mut roots = Vec::new();
    for provider in registry::keys(HKEY_LOCAL_MACHINE, MANAGER).unwrap_or_default() {
        let users = format!(r"{MANAGER}\{provider}\UserSyncRoots");
        for user in registry::values(HKEY_LOCAL_MACHINE, &users).unwrap_or_default() {
            roots.extend(registry::text(HKEY_LOCAL_MACHINE, &users, &user).map(PathBuf::from));
        }
    }
    roots
}

fn lower(path: &Path) -> PathBuf {
    path.to_string_lossy().to_lowercase().into()
}

/// Where an entry really is, as `C:\…`. A link is judged where it stands, not
/// where it leads: removing it removes the link.
pub fn resolve(path: &Path) -> Option<PathBuf> {
    let meta = fs::symlink_metadata(path).ok()?;
    let real = if meta.file_type().is_symlink() {
        let path = std::path::absolute(path).ok()?;
        fs::canonicalize(path.parent()?)
            .ok()?
            .join(path.file_name()?)
    } else {
        fs::canonicalize(path).ok()?
    };
    let text = real.to_str()?;
    Some(PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text)))
}

/// Why an entry must stay where it is, if so.
pub fn keep(path: &Path) -> Option<&'static str> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Some("it could not be read");
    };
    let Some(real) = resolve(path) else {
        return Some("where it really is could not be checked");
    };
    judge(
        &lower(&real),
        meta.is_dir(),
        meta.file_attributes(),
        places(),
    )
}

/// The rules, on a path already resolved and in lower case.
fn judge(real: &Path, dir: bool, attributes: u32, places: &Places) -> Option<&'static str> {
    let mut parts = real.components();
    let local = matches!(
        parts.next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_))
    ) && parts.next() == Some(Component::RootDir);
    if !local {
        return Some("it is not on a disk of this machine");
    }
    let names: Vec<String> = parts
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    let Some(top) = names.first() else {
        return Some("it is a whole drive");
    };
    let within = |trees: &[PathBuf]| trees.iter().any(|tree| real.starts_with(tree));
    let holds = |trees: &[PathBuf]| trees.iter().any(|tree| tree.starts_with(real));

    if cloud_only(attributes) || within(&places.synced) || holds(&places.synced) {
        return Some(CLOUD);
    }
    if within(&places.keys) || holds(&places.keys) {
        return Some(KEYS);
    }
    // What is inside a folder detox empties, or a file it takes whole.
    let emptied = |tree: &PathBuf| real.starts_with(tree) && (real != tree || !dir);
    if places.emptied.iter().any(emptied) {
        return None;
    }
    if top.starts_with("program files") || within(&places.programs) || holds(&places.programs) {
        return Some(PROGRAMS);
    }
    if top.starts_with('$')
        || ROOTS.contains(&top.as_str())
        || within(&places.system)
        || holds(&places.system)
        || attributes & FILE_ATTRIBUTE_SYSTEM != 0
    {
        return Some(SYSTEM);
    }
    if holds(&places.needed) {
        return Some(NEEDED);
    }
    if real.starts_with(&places.home) {
        // The user's registry, which Windows holds open all along.
        let hive = names
            .last()
            .is_some_and(|name| name.starts_with("ntuser.") || name.starts_with("usrclass.dat"));
        return hive.then_some(SYSTEM);
    }
    if places
        .profiles
        .as_ref()
        .is_some_and(|all| real.starts_with(all))
    {
        return Some("it belongs to another account");
    }
    // `pagefile.sys` and its like say so themselves; not all of them do.
    let system_drive = lower(Path::new(&super::system_drive()));
    (names.len() == 1 && !dir && real.starts_with(system_drive)).then_some(SYSTEM)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine with everything where Windows puts it.
    fn usual() -> Places {
        let at = |paths: &[&str]| paths.iter().map(PathBuf::from).collect();
        Places {
            emptied: at(&[r"c:\windows\temp", r"c:\windows\memory.dmp"]),
            system: at(&[r"c:\windows", r"c:\programdata", r"c:\users\public"]),
            programs: at(&[r"c:\program files", r"e:\apps"]),
            profiles: Some(r"c:\users".into()),
            home: r"c:\users\me".into(),
            needed: at(&[
                r"c:\users\me",
                r"c:\users\me\downloads",
                r"c:\users\me\appdata\local\packages",
                r"d:\photos",
            ]),
            keys: at(&[r"c:\users\me\.ssh"]),
            synced: at(&[r"c:\users\me\onedrive"]),
        }
    }

    #[test]
    fn only_the_users_own_files_can_go() {
        let places = usual();
        let dir = |path: &str| judge(Path::new(path), true, 0, &places);
        let file = |path: &str| judge(Path::new(path), false, 0, &places);
        for path in [
            r"c:\",
            r"d:\",
            r"c:\windows",
            r"c:\windows\system32",
            r"c:\windows\temp",
            r"d:\windows",
            r"c:\program files\app",
            r"d:\program files (x86)\app",
            r"e:\apps\app",
            r"c:\programdata\app",
            r"c:\$recycle.bin",
            r"c:\$winreagent",
            r"c:\users",
            r"c:\users\public\documents",
            r"c:\users\other\file",
            r"c:\users\me",
            r"c:\users\me\downloads",
            r"c:\users\me\appdata",
            r"c:\users\me\appdata\local\packages",
            r"c:\users\me\.ssh",
            r"c:\users\me\.ssh\id_ed25519",
            r"c:\users\me\onedrive",
            r"c:\users\me\onedrive\report",
            r"d:\photos",
            r"\\server\share\x",
            r"relative\path",
        ] {
            assert!(dir(path).is_some(), "{path}");
        }
        assert!(file(r"c:\pagefile.sys").is_some());
        assert!(file(r"c:\users\me\ntuser.dat").is_some());
        for path in [
            r"c:\windows\temp\x",
            r"c:\users\me\downloads\setup",
            r"c:\users\me\appdata\local\packages\app",
            r"c:\users\me\.cache",
            r"c:\games",
            r"d:\photos\2019",
            r"d:\windowsgames",
        ] {
            assert_eq!(dir(path), None, "{path}");
        }
        assert_eq!(file(r"c:\windows\memory.dmp"), None);
        assert_eq!(file(r"d:\film.mkv"), None);
        let cloud = windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_RECALL_ON_OPEN;
        assert!(judge(Path::new(r"d:\x"), false, cloud, &places).is_some());
        assert!(judge(Path::new(r"d:\x"), true, FILE_ATTRIBUTE_SYSTEM, &places).is_some());
    }

    #[test]
    fn this_machine_is_protected_however_it_is_spelled() {
        let windows = folder("SystemRoot").unwrap();
        let shouted = PathBuf::from(windows.to_string_lossy().to_uppercase());
        let roundabout = windows.join(r"System32\..\System32\drivers\etc");
        let home = fsx::home();
        for path in [
            windows,
            shouted,
            roundabout,
            home.clone(),
            home.join("AppData"),
        ] {
            assert!(keep(&path).is_some(), "{}", path.display());
        }
        assert!(keep(&home.join("AppData/Local")).is_some());
        assert!(keep(Path::new(r"C:\Documents and Settings")).is_some());
        assert!(keep(Path::new(r"C:\detox no such file")).is_some());
    }

    #[test]
    fn a_junction_is_judged_where_it_leads() {
        let base = std::env::temp_dir().join(format!("detox-junction-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let link = base.join("link");
        let made = crate::sys::cmd::run(
            "cmd",
            &["/c", "mklink", "/J", &link.to_string_lossy(), r"C:\Windows"],
        );
        made.unwrap();
        // What is behind it is Windows; the link itself is the user's.
        assert!(keep(&link.join("System32")).is_some());
        assert_eq!(keep(&link), None);
        fs::remove_dir(&link).unwrap();
        assert!(Path::new(r"C:\Windows\System32").is_dir());
        fs::remove_dir_all(&base).unwrap();
    }
}
