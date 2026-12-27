//! What Windows only tells through its own API. Everything here reads.

use std::ffi::{OsStr, OsString, c_void};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN, GetDiskFreeSpaceExW,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::ProcessStatus::{ENUM_PAGE_FILE_INFORMATION, K32EnumPageFilesW};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
use windows_sys::Win32::UI::Shell::{SHGetKnownFolderPath, SHLoadIndirectString};
use windows_sys::core::{BOOL, GUID, PCWSTR};

use super::cmd::{self, Output};
use super::machine::{Disk, Memory, Swap};

pub mod guard;
pub mod process;
pub mod recycle;
pub mod registry;
pub mod vitals;

/// Page size of every Windows that Rust targets.
const PAGE: u64 = 4096;

/// A NUL-terminated UTF-16 copy.
pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// Whether these attributes mark something opening it would download.
pub fn cloud_only(attributes: u32) -> bool {
    attributes & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN) != 0
}

/// A folder named by an environment variable Windows always sets.
pub fn folder(variable: &str) -> Option<PathBuf> {
    std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Where a personal folder really is: OneDrive and the user can move them.
pub fn known_folder(id: &GUID) -> Option<PathBuf> {
    let mut path = null_mut();
    // SAFETY: `id` and `path` outlive the call. Windows allocates the string,
    // to be freed whatever it answers; it is NUL-terminated when it succeeds.
    unsafe {
        let ok = SHGetKnownFolderPath(id, 0, null_mut(), &mut path) >= 0;
        let found = (ok && !path.is_null()).then(|| {
            let length = (0..).take_while(|&i| *path.add(i) != 0).count();
            PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(
                path, length,
            )))
        });
        CoTaskMemFree(path.cast::<c_void>());
        found
    }
}

pub fn memory() -> Memory {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` says its own size and outlives the call.
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return Memory::default();
    }
    Memory {
        total: status.ullTotalPhys,
        used: status.ullTotalPhys.saturating_sub(status.ullAvailPhys),
        free: status.ullAvailPhys,
        pressure: vitals::pressure(),
        ..Memory::default()
    }
}

/// The page files, added up.
pub fn page_file() -> Swap {
    unsafe extern "system" fn add(
        context: *mut c_void,
        info: *mut ENUM_PAGE_FILE_INFORMATION,
        _name: PCWSTR,
    ) -> BOOL {
        // SAFETY: `context` is the `Swap` below, and Windows owns `info`; both
        // live for the whole enumeration.
        let (swap, info) = unsafe { (&mut *context.cast::<Swap>(), &*info) };
        swap.total += info.TotalSize as u64 * PAGE;
        swap.used += info.TotalInUse as u64 * PAGE;
        1
    }
    let mut swap = Swap::default();
    // SAFETY: the callback only runs during the call, while `swap` is alive.
    unsafe { K32EnumPageFilesW(Some(add), (&raw mut swap).cast()) };
    swap
}

pub fn disk(mount: &str) -> Option<Disk> {
    let (mut free, mut total) = (0, 0);
    // SAFETY: the path is NUL-terminated, and both figures outlive the call.
    let ok = unsafe {
        GetDiskFreeSpaceExW(wide(mount).as_ptr(), &mut free, &mut total, null_mut()) != 0
    };
    let used = total.saturating_sub(free);
    ok.then(|| Disk {
        mount: mount.to_string(),
        total,
        used,
        free,
        used_percent: (used * 100).checked_div(total).unwrap_or(0) as u8,
    })
}

/// The drive Windows runs from: `C:\`.
pub fn system_drive() -> String {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
    format!("{drive}\\")
}

/// Bytes and items in this user's Recycle Bin, on every drive, as Explorer
/// counts them: what the listing of `recycle` is checked against.
#[cfg(test)]
pub fn recycle_bin() -> Result<(u64, usize), String> {
    use windows_sys::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
    let mut info = SHQUERYRBINFO {
        cbSize: size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` says its own size; no path means every drive.
    let result = unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) };
    if result < 0 {
        return Err(std::io::Error::from_raw_os_error(result).to_string());
    }
    Ok((info.i64Size.max(0) as u64, info.i64NumItems.max(0) as usize))
}

/// Seconds east of UTC, daylight saving included.
pub fn utc_offset() -> i64 {
    const DAYLIGHT: u32 = 2;
    let mut zone = TIME_ZONE_INFORMATION::default();
    // SAFETY: `zone` outlives the call.
    let extra = match unsafe { GetTimeZoneInformation(&mut zone) } {
        u32::MAX => return 0,
        DAYLIGHT => zone.DaylightBias,
        _ => zone.StandardBias,
    };
    -i64::from(zone.Bias + extra) * 60
}

/// What a name like `@{Package?ms-resource://…}` stands for; a plain one is
/// itself. Nothing when Windows cannot tell.
pub fn indirect(name: &str) -> Option<String> {
    if !name.starts_with('@') {
        return (!name.starts_with("ms-resource:")).then(|| name.to_string());
    }
    let mut buffer = [0u16; 512];
    // SAFETY: the name is NUL-terminated, and the buffer says its own size.
    let result = unsafe {
        SHLoadIndirectString(
            wide(name).as_ptr(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            std::ptr::null(),
        )
    };
    let length = buffer.iter().position(|&unit| unit == 0)?;
    (result >= 0 && length > 0).then(|| String::from_utf16_lossy(&buffer[..length]))
}

/// Runs a script Windows wrote itself no command for. What it works on goes
/// through the environment: nothing in it can be taken for a command.
pub fn powershell(script: &str, given: &[(&str, &str)]) -> Result<Output, String> {
    let program = folder("SystemRoot")
        .ok_or("Windows does not say where it is")?
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let script = format!("[Console]::OutputEncoding=[Text.Encoding]::UTF8; {script}");
    let output = std::process::Command::new(program)
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .envs(given.iter().copied())
        .output()
        .map(cmd::capture)
        .map_err(|err| format!("powershell: {err}"))?;
    cmd::check("powershell", output)
}

/// Shows a file in Explorer.
pub fn reveal(path: &Path) -> Result<(), String> {
    // Explorer reads its own command line, and wants the quotes inside. Its
    // exit code means nothing. A path cannot hold a quote.
    std::process::Command::new("explorer")
        .raw_arg(format!("/select,\"{}\"", path.display()))
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("explorer: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_this_machine() {
        let memory = memory();
        assert!(memory.total > 0 && memory.free <= memory.total);
        let disk = disk(&system_drive()).unwrap();
        assert!(disk.total > 0 && disk.free <= disk.total);
        assert!(super::disk("no such drive").is_none());
        let swap = page_file();
        assert!(swap.used <= swap.total);
        assert!(utc_offset().abs() <= 14 * 3600);
        let desktop = known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_Desktop);
        assert!(desktop.is_some_and(|path| path.is_absolute()));
    }
}
