//! Where Windows and its applications pile things up.

use std::path::{Path, PathBuf};

pub mod apps;
pub mod leftovers;
pub mod tasks;

use windows_sys::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Videos,
};

use super::clean::Target;
use super::storage::Category;
use crate::sys::fsx::{self, Policy, Removal};
use crate::sys::win::recycle::{self, Item};
use crate::sys::win::{folder, known_folder, system_drive};

/// Paths under a folder named by an environment variable.
fn under(variable: &str, paths: &[&str]) -> Vec<PathBuf> {
    folder(variable).map_or_else(Vec::new, |base| {
        paths.iter().map(|p| base.join(p)).collect()
    })
}

/// The folders a target empties, and the files it takes whole.
pub fn paths(target: Target) -> Vec<PathBuf> {
    match target {
        Target::Temp => {
            let mut dirs = vec![std::env::temp_dir()];
            dirs.extend(under("SystemRoot", &["Temp"]));
            dirs
        }
        Target::AppCache => {
            let mut dirs = chromium();
            dirs.extend(firefox());
            dirs.extend(under(
                "LOCALAPPDATA",
                &[r"Spotify\Data", r"Spotify\Browser\Cache"],
            ));
            dirs
        }
        Target::PkgCache => {
            let mut dirs = under(
                "LOCALAPPDATA",
                &[
                    "npm-cache",
                    r"Yarn\Cache",
                    r"pnpm\store",
                    r"pip\Cache",
                    r"uv\cache",
                    r"NuGet\v3-cache",
                ],
            );
            dirs.extend(
                [
                    r".nuget\packages",
                    r".gradle\caches",
                    r".m2\repository",
                    r".cargo\registry\cache",
                    r".cargo\registry\src",
                    r"go\pkg\mod\cache\download",
                ]
                .map(fsx::home_join),
            );
            dirs
        }
        Target::Updates => under(
            "SystemRoot",
            &[
                r"SoftwareDistribution\Download",
                r"ServiceProfiles\NetworkService\AppData\Local\Microsoft\Windows\DeliveryOptimization\Cache",
            ],
        ),
        Target::Shaders => {
            let mut dirs = under(
                "LOCALAPPDATA",
                &[
                    "D3DSCache",
                    r"NVIDIA\DXCache",
                    r"NVIDIA\GLCache",
                    r"NVIDIA Corporation\NV_Cache",
                    r"AMD\DxCache",
                    r"AMD\DxcCache",
                    r"AMD\VkCache",
                    r"AMD\GLCache",
                    r"Intel\ShaderCache",
                ],
            );
            dirs.extend(under("ProgramData", &[r"NVIDIA Corporation\NV_Cache"]));
            dirs
        }
        Target::CrashDumps => {
            let mut dirs = under("LOCALAPPDATA", &["CrashDumps", r"Microsoft\Windows\WER"]);
            dirs.extend(under("SystemRoot", &["Minidump", "MEMORY.DMP"]));
            dirs.extend(under(
                "ProgramData",
                &[
                    r"Microsoft\Windows\WER\ReportArchive",
                    r"Microsoft\Windows\WER\ReportQueue",
                    r"Microsoft\Windows\WER\Temp",
                ],
            ));
            dirs
        }
        Target::Logs => under(
            "SystemRoot",
            &[
                r"Logs\CBS",
                r"Logs\DISM",
                r"Logs\MoSetup",
                r"Logs\WindowsUpdate",
                "Panther",
                r"inf\setupapi.dev.log",
                r"SoftwareDistribution\DataStore\Logs",
            ],
        ),
        // Among other files that are not caches.
        Target::Thumbs => under("LOCALAPPDATA", &[r"Microsoft\Windows\Explorer"])
            .iter()
            .flat_map(|dir| children(dir))
            .filter(|path| {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                name.contains("cache_") && name.ends_with(".db")
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// What this user deleted at least so many days ago, on every drive.
pub fn deleted(min_age_days: u64) -> (Vec<Item>, usize) {
    let (mut items, denied) = recycle::items(&recycle::bins());
    let now = crate::format::epoch_now();
    items.retain(|item| now.saturating_sub(item.deleted) / 86_400 >= min_age_days);
    (items, denied)
}

/// Removes deleted items for good. An exclusion names where the item was: its
/// name in the bin means nothing to anybody.
pub fn empty(mut items: Vec<Item>, policy: &Policy) -> Removal {
    let before = items.len();
    items.retain(|item| !policy.excludes.blocks(&item.original));
    let contents: Vec<PathBuf> = items.iter().map(|item| item.content.clone()).collect();
    let mut removal = fsx::remove_entries(&contents, policy);
    removal.excluded += before - items.len();
    if !policy.dry_run {
        contents.iter().for_each(|content| recycle::forget(content));
        recycle::refresh();
    }
    removal
}

/// Running programs whose cache `app-cache` empties, by the name of their
/// folder: `…\Google\Chrome\User Data` is `chrome.exe`.
pub fn running_browsers() -> Vec<String> {
    let caches: Vec<String> = paths(Target::AppCache)
        .iter()
        .filter(|path| path.exists())
        .map(|path| path.to_string_lossy().to_lowercase())
        .collect();
    let mut names: Vec<String> = crate::sys::win::process::list()
        .iter()
        .map(|process| process.name.to_lowercase())
        .filter(|name| {
            let stem = name.trim_end_matches(".exe");
            let folder = match stem {
                "msedge" => "edge",
                "brave" => "brave-browser",
                "ms-teams" => "msteams",
                other => other,
            };
            caches
                .iter()
                .any(|path| path.split('\\').any(|part| part == folder))
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// What a folder holds; nothing when it is missing or refused.
fn children(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default()
}

/// Caches of Chrome, Edge, Brave and every Electron application.
fn chromium() -> Vec<PathBuf> {
    let mut found = Vec::new();
    // Counted by `temp`.
    let temp = folder("LOCALAPPDATA").unwrap_or_default().join("Temp");
    for (variable, inside, depth) in [
        ("APPDATA", "", 4),
        ("LOCALAPPDATA", "", 4),
        // The new Teams sits deeper than the walk above goes.
        (
            "LOCALAPPDATA",
            r"Packages\MSTeams_8wekyb3d8bbwe\LocalCache\Microsoft\MSTeams",
            3,
        ),
    ] {
        if let Some(base) = folder(variable) {
            super::clean::chromium_caches(&base.join(inside), depth, &temp, &mut found);
        }
    }
    found
}

fn firefox() -> Vec<PathBuf> {
    under("LOCALAPPDATA", &[r"Mozilla\Firefox\Profiles"])
        .iter()
        .flat_map(|profiles| children(profiles))
        .flat_map(|profile| {
            [
                "cache2",
                "startupCache",
                "thumbnails",
                "jumpListCache",
                "shader-cache",
            ]
            .map(|name| profile.join(name))
        })
        .collect()
}

/// The folders of `detox storage`. One may hold another: see `children`.
pub fn categories() -> Vec<Category> {
    let known = |ids: &[_]| ids.iter().filter_map(known_folder).collect::<Vec<_>>();
    let mut apps: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)"]
        .iter()
        .filter_map(|variable| folder(variable))
        .collect();
    apps.extend(under("LOCALAPPDATA", &["Programs"]));
    let mut developer: Vec<PathBuf> = [
        ".cargo", ".rustup", ".nuget", ".gradle", ".m2", "go", ".docker", ".vscode",
    ]
    .map(fsx::home_join)
    .to_vec();
    developer.extend(under(
        "LOCALAPPDATA",
        &["Docker", "npm-cache", "pnpm", "Yarn", "pip", "NuGet"],
    ));
    let mut data: Vec<PathBuf> = folder("APPDATA").into_iter().collect();
    data.extend(folder("LOCALAPPDATA"));
    data.extend(folder("ProgramData"));

    [
        ("Apps", apps),
        ("Windows", folder("SystemRoot").into_iter().collect()),
        ("Developer", developer),
        (
            "Documents",
            known(&[FOLDERID_Documents, FOLDERID_Desktop, FOLDERID_Downloads]),
        ),
        ("Pictures", known(&[FOLDERID_Pictures])),
        ("Videos", known(&[FOLDERID_Videos])),
        ("Music", known(&[FOLDERID_Music])),
        ("App data", data),
        ("Temporary files", under("LOCALAPPDATA", &["Temp"])),
        ("Home folder", vec![fsx::home()]),
        ("Rest of the disk", vec![system_drive().into()]),
    ]
    .into_iter()
    .map(|(name, roots)| Category { name, roots })
    .collect()
}
