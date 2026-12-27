//! Installed applications: what `Settings › Apps` lists, how big each one is,
//! when it last ran, and its own uninstaller.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Serialize;
use windows_sys::core::GUID;

use super::super::agents::split_command;
use super::super::ram::is_system;
use super::super::scan::Evidence;
use super::leftovers::{PACKAGES, family_of};
use crate::format;
use crate::sys::win::registry::{self, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use crate::sys::win::{self, folder, known_folder};
use crate::sys::{cmd, fsx};

#[derive(Debug, Clone, Serialize)]
pub struct App {
    pub name: String,
    pub version: String,
    pub publisher: String,
    /// Where it is installed, when it says so.
    pub path: Option<PathBuf>,
    /// Nothing when neither its folder nor its installer tells.
    pub bytes: Option<u64>,
    /// Whether `bytes` was measured, or only declared by its installer.
    pub measured: bool,
    pub unused_days: Option<u64>,
    pub evidence: Option<Evidence>,
    /// Whether it comes from the Store.
    pub store: bool,
    #[serde(skip)]
    pub remover: Remover,
    /// The registry key that says it is installed.
    #[serde(skip)]
    key: (Hive, String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Remover {
    /// A program and its arguments.
    Program(String, String),
    /// A Store package, by its full name.
    Package(String),
    /// It never said how.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Hive {
    Machine,
    User,
}

impl Hive {
    fn root(self) -> HKEY {
        match self {
            Hive::Machine => HKEY_LOCAL_MACHINE,
            Hive::User => HKEY_CURRENT_USER,
        }
    }
}

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALL32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";

/// Every application the user could uninstall, unmeasured.
pub fn list() -> Vec<App> {
    let mut apps = Vec::new();
    for (hive, base) in [
        (Hive::Machine, UNINSTALL),
        (Hive::Machine, UNINSTALL32),
        (Hive::User, UNINSTALL),
    ] {
        for entry in registry::keys(hive.root(), base).unwrap_or_default() {
            apps.extend(classic(hive, format!(r"{base}\{entry}")));
        }
    }
    apps.extend(store());
    apps.sort_by_key(|app| app.name.to_lowercase());
    // The same program can be declared to 32 and 64 bits.
    apps.dedup_by(|a, b| a.name == b.name && a.version == b.version && a.remover == b.remover);
    apps
}

fn classic(hive: Hive, key: String) -> Option<App> {
    let text = |name| registry::text(hive.root(), &key, name);
    let hidden = registry::number(hive.root(), &key, "SystemComponent") == Some(1);
    // Patches name the program they belong to.
    if hidden || text("ParentKeyName").is_some() {
        return None;
    }
    let remover = text("UninstallString").map_or(Remover::None, |command| remover(&command));
    Some(App {
        name: text("DisplayName")?.trim().to_string(),
        version: text("DisplayVersion").unwrap_or_default(),
        publisher: text("Publisher").unwrap_or_default(),
        path: text("InstallLocation").and_then(|path| own_folder(&path)),
        bytes: registry::number(hive.root(), &key, "EstimatedSize")
            .filter(|&kb| kb > 0)
            .map(|kb| u64::from(kb) * 1024),
        measured: false,
        unused_days: None,
        evidence: None,
        store: false,
        remover,
        key: (hive, key),
    })
}

/// A folder that can only be this application's: some installers name the
/// drive, or `Program Files` itself.
fn own_folder(path: &str) -> Option<PathBuf> {
    let path = PathBuf::from(path.trim().trim_matches('"').trim_end_matches('\\'));
    let shared = [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "SystemRoot",
        "ProgramData",
    ]
    .iter()
    .filter_map(|variable| folder(variable))
    .chain([fsx::home()])
    .any(|shared| {
        shared
            .to_string_lossy()
            .to_lowercase()
            .starts_with(&path.to_string_lossy().to_lowercase())
    });
    (path.is_absolute() && path.parent().is_some() && !shared && path.is_dir()).then_some(path)
}

fn remover(command: &str) -> Remover {
    let (program, arguments) = split_command(command);
    let name = win::process::stem(&program).to_lowercase();
    if name == "msiexec" {
        // Many declare `/I`, which offers to repair rather than to remove.
        let arguments = arguments
            .replacen("/I{", "/X{", 1)
            .replacen("/i{", "/X{", 1);
        let system = folder("SystemRoot")
            .unwrap_or_default()
            .join(r"System32\msiexec.exe");
        return Remover::Program(system.to_string_lossy().into_owned(), arguments);
    }
    if Path::new(&program).is_absolute() {
        Remover::Program(program, arguments)
    } else {
        Remover::None
    }
}

/// Parts of Windows that come through the Store: `Settings › Apps` offers no
/// way to remove them either.
const PARTS: &[&str] = &[
    "Microsoft.SecHealthUI",
    "Microsoft.WindowsStore",
    "Microsoft.StorePurchaseApp",
    "Microsoft.DesktopAppInstaller",
];

/// `ms-resource:AppName`, the way a package names itself in its own terms, in
/// those anybody can look up.
fn resource(package: &str, name: &str) -> String {
    let Some(inside) = name.strip_prefix("ms-resource:") else {
        return name.to_string();
    };
    if inside.starts_with("//") {
        return format!("@{{{package}?{name}}}");
    }
    let owner = package.split('_').next().unwrap_or(package);
    let table = if inside.contains('/') {
        ""
    } else {
        "Resources/"
    };
    format!("@{{{package}?ms-resource://{owner}/{table}{inside}}}")
}

/// The packages of the Store that have something to start.
fn store() -> Vec<App> {
    let packages = registry::keys(HKEY_CURRENT_USER, PACKAGES).unwrap_or_default();
    packages
        .into_iter()
        .filter_map(|package| {
            let key = format!(r"{PACKAGES}\{package}");
            let root = registry::text(HKEY_CURRENT_USER, &key, "PackageRootFolder")?;
            // Frameworks start nothing, and what is under Windows is its own.
            if is_system(&root) || registry::keys(HKEY_CURRENT_USER, &key).ok()?.is_empty() {
                return None;
            }
            let parts: Vec<&str> = package.split('_').collect();
            if PARTS.contains(&parts[0]) {
                return None;
            }
            let name = registry::text(HKEY_CURRENT_USER, &key, "DisplayName")
                .and_then(|name| win::indirect(&resource(&package, &name)))
                .unwrap_or_else(|| parts[0].rsplit('.').next().unwrap_or(parts[0]).to_string());
            Some(App {
                name,
                version: parts.get(1).copied().unwrap_or_default().to_string(),
                publisher: String::new(),
                path: Some(PathBuf::from(root)),
                bytes: None,
                measured: false,
                unused_days: None,
                evidence: None,
                store: true,
                remover: Remover::Package(package.clone()),
                key: (Hive::User, key),
            })
        })
        .collect()
}

/// Measures an application on the disk, when it said where it is.
pub fn measure(app: &mut App) {
    let Some(path) = &app.path else {
        return;
    };
    let (bytes, sizer) = fsx::measure_all(std::slice::from_ref(path));
    if bytes > 0 || sizer.denied == 0 {
        app.bytes = Some(bytes);
        app.measured = true;
    }
}

// ── last use ────────────────────────────────────────────────────────────────

/// When each program was last started from the Start menu, the taskbar or
/// Explorer, by path or by application id, in lower case.
///
/// `UserAssist` is where Windows counts them to sort the Start menu. Names
/// are in ROT13, and known folders by their identifier.
pub fn launches() -> HashMap<String, u64> {
    const ASSIST: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\UserAssist\{CEBFF5CD-ACE2-4F4F-9178-9926F41749EA}\Count";
    registry::values(HKEY_CURRENT_USER, ASSIST)
        .unwrap_or_default()
        .iter()
        .filter_map(|name| {
            let data = registry::binary(HKEY_CURRENT_USER, ASSIST, name)?;
            Some((expand(&rot13(name)).to_lowercase(), last_run(&data)?))
        })
        .collect()
}

fn rot13(text: &str) -> String {
    let turn = |c: char, a: u8| char::from((c as u8 - a + 13) % 26 + a);
    text.chars()
        .map(|c| match c {
            'a'..='z' => turn(c, b'a'),
            'A'..='Z' => turn(c, b'A'),
            _ => c,
        })
        .collect()
}

/// Seconds since 1970, out of the 72 bytes kept for each program.
fn last_run(data: &[u8]) -> Option<u64> {
    let time = u64::from_le_bytes(data.get(60..68)?.try_into().ok()?);
    (time / 10_000_000).checked_sub(11_644_473_600)
}

/// `{6D809377-…}\Git\git-bash.exe`, with the folder in full.
fn expand(name: &str) -> String {
    let known = name.strip_prefix('{').and_then(|rest| {
        let (id, inside) = rest.split_once('}')?;
        let id = u128::from_str_radix(&id.replace('-', ""), 16).ok()?;
        let folder = known_folder(&GUID::from_u128(id))?;
        Some(format!("{}{inside}", folder.display()))
    });
    known.unwrap_or_else(|| name.to_string())
}

/// Fills in when an application last ran, and what that rests on. A launch
/// from a terminal is not counted by Windows, so what the application wrote
/// since then counts too: the most recent of the two wins.
pub fn date(app: &mut App, launches: &HashMap<String, u64>) {
    let launch = match (&app.remover, &app.path) {
        (Remover::Package(package), _) => family_of(package).map(|family| family + "!"),
        (_, Some(path)) => Some(path.to_string_lossy().to_lowercase() + "\\"),
        _ => None,
    }
    .and_then(|start| {
        let of_it = launches.iter().filter(|(name, _)| name.starts_with(&start));
        of_it.map(|(_, &when)| when).max()
    });
    let traces = traces(app);
    let (when, evidence) = match (launch, traces) {
        (Some(launch), traces) if traces.is_none_or(|traces| traces <= launch) => {
            (launch, Evidence::Launch)
        }
        (_, Some(traces)) => (traces, Evidence::Traces),
        _ => match app.path.as_deref().map(fsx::mtime) {
            Some(when) if when > 0 => (when, Evidence::Install),
            // Nothing says anything: unknown, which is not unused.
            _ => return,
        },
    };
    app.unused_days = Some(format::epoch_now().saturating_sub(when) / 86_400);
    app.evidence = Some(evidence);
}

/// When its data was last written.
fn traces(app: &App) -> Option<u64> {
    let mut folders = Vec::new();
    if let Remover::Package(package) = &app.remover {
        let data = folder("LOCALAPPDATA")?
            .join("Packages")
            .join(family_of(package)?);
        folders.extend(["Settings", "LocalState", "LocalCache", "AC"].map(|dir| data.join(dir)));
    } else {
        // Its name without the version: `PyCharm 2026.2.3` writes in `PyCharm…`.
        for base in ["APPDATA", "LOCALAPPDATA"].iter().filter_map(|v| folder(v)) {
            folders.push(base.join(&app.name));
            folders.extend(
                app.path
                    .as_ref()
                    .and_then(|path| Some(base.join(path.file_name()?))),
            );
        }
    }
    folders
        .iter()
        .map(|path| fsx::mtime(path))
        .max()
        .filter(|&when| when > 0)
}

// ── uninstalling ────────────────────────────────────────────────────────────

/// Runs the application's own uninstaller and waits for it. Windows asks for
/// administrator rights when it needs them.
pub fn uninstall(app: &App) -> Result<(), String> {
    match &app.remover {
        Remover::Program(program, arguments) => {
            const START: &str = "$ErrorActionPreference='Stop'; \
                $a=@{FilePath=$env:DETOX_PROGRAM; Wait=$true}; \
                if ($env:DETOX_ARGUMENTS) { $a.ArgumentList=$env:DETOX_ARGUMENTS }; \
                Start-Process @a";
            win::powershell(
                START,
                &[("DETOX_PROGRAM", program), ("DETOX_ARGUMENTS", arguments)],
            )
            .map(|_| ())
        }
        Remover::Package(package) => win::powershell(
            "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; \
             Remove-AppxPackage -Package $env:DETOX_PACKAGE",
            &[("DETOX_PACKAGE", package)],
        )
        .map(|_| ()),
        Remover::None => Err("it never told Windows how to uninstall it".to_string()),
    }
}

/// Whether Windows still lists it.
pub fn is_installed(app: &App) -> bool {
    registry::values(app.key.0.root(), &app.key.1).is_ok()
}

/// What would be run, for display.
pub fn command(app: &App) -> Option<String> {
    match &app.remover {
        Remover::Program(program, arguments) => Some(format!("{program} {arguments}")),
        Remover::Package(package) => Some(format!("Remove-AppxPackage {package}")),
        Remover::None => None,
    }
}

/// Processes running from its folder.
pub fn running(app: &App) -> usize {
    let Some(path) = &app.path else {
        return 0;
    };
    let start = path.to_string_lossy().to_lowercase() + "\\";
    win::process::list()
        .iter()
        .filter(|process| process.path.to_lowercase().starts_with(&start))
        .count()
}

/// Whether uninstalling will need rights this session does not have.
pub fn needs_admin(app: &App) -> bool {
    app.key.0 == Hive::Machine && !cmd::is_root()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_uninstaller_is_a_program_and_its_arguments() {
        let Remover::Program(program, arguments) = remover("MsiExec.exe /I{12-34}") else {
            panic!()
        };
        assert!(program.ends_with(r"System32\msiexec.exe") && arguments == "/X{12-34}");
        assert_eq!(
            remover(r#""D:\a b\unins000.exe" /x"#),
            Remover::Program(r"D:\a b\unins000.exe".into(), "/x".into())
        );
        assert_eq!(remover("whatever /s"), Remover::None);
    }

    #[test]
    fn a_shared_folder_is_nobodys() {
        let programs = folder("ProgramFiles").unwrap();
        let shown = programs.to_string_lossy();
        for path in [
            &*shown,
            &format!("\"{shown}\\\""),
            r"C:\",
            "C:",
            "",
            r"C:\Windows",
        ] {
            assert_eq!(own_folder(path), None, "{path}");
        }
        let common = programs.join("Common Files");
        assert_eq!(
            own_folder(&format!("\"{}\\\"", common.display())),
            Some(common)
        );
    }

    #[test]
    fn a_package_names_itself_in_its_own_terms() {
        let full = "A.B_1.0_x64__hash";
        for (name, wanted) in [
            ("Game Bar", "Game Bar"),
            (
                "ms-resource:Title",
                "@{A.B_1.0_x64__hash?ms-resource://A.B/Resources/Title}",
            ),
            (
                "ms-resource:X/Resources/T",
                "@{A.B_1.0_x64__hash?ms-resource://A.B/X/Resources/T}",
            ),
        ] {
            assert_eq!(resource(full, name), wanted);
        }
    }

    #[test]
    fn reads_the_start_menu_counters() {
        assert_eq!(rot13("Zvpebfbsg.Jvaqbjf"), "Microsoft.Windows");
        let programs = expand(r"{6D809377-6AF0-444B-8957-A3773F02200E}\Git\git-bash.exe");
        assert!(
            programs.ends_with(r"Program Files\Git\git-bash.exe"),
            "{programs}"
        );
        let mut data = [0u8; 72];
        assert_eq!(last_run(&data), None);
        data[60..68]
            .copy_from_slice(&((1_790_000_000 + 11_644_473_600) * 10_000_000u64).to_le_bytes());
        assert_eq!(last_run(&data), Some(1_790_000_000));
    }
}
