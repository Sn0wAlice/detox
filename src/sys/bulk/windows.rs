//! `GetFileInformationByHandleEx` returns the name, attributes, allocated size
//! and file id of a whole batch of entries in one call.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr::{addr_of, addr_of_mut};

use windows_sys::Win32::Foundation::{ERROR_NO_MORE_FILES, GetLastError};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_COMPRESSED, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SPARSE_FILE,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_BOTH_DIR_INFO,
    FILE_LIST_DIRECTORY, FILE_STANDARD_INFO, FileIdBothDirectoryInfo, FileStandardInfo,
    GetCompressedFileSizeW, GetFileInformationByHandle, GetFileInformationByHandleEx,
};

use super::{Entry, Kind};
use crate::sys::{fsx::SF_DATALESS, win};

/// Set on the reparse tags that stand for another path: symlinks, junctions,
/// mounted volumes. The others (OneDrive, deduplication) are the real thing.
const NAME_SURROGATE: u32 = 0x2000_0000;

/// Opens a file or directory itself, never what a link points to.
fn open(path: &Path, access: u32) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(access)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn information(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open and `info` outlives the call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

/// What a file holds on disk. The listing overstates sparse and compressed
/// files on some volumes, so those are asked for by name.
fn allocated(path: &Path, attributes: u32, listed: i64) -> u64 {
    let listed = listed.max(0) as u64;
    if attributes & (FILE_ATTRIBUTE_SPARSE_FILE | FILE_ATTRIBUTE_COMPRESSED) == 0 {
        return listed;
    }
    let mut high = 0;
    // SAFETY: the path is NUL-terminated and `high` outlives the call.
    let low = unsafe { GetCompressedFileSizeW(win::wide(path).as_ptr(), &mut high) };
    // SAFETY: reads this thread's last error, nothing else.
    if low == u32::MAX && unsafe { GetLastError() } != 0 {
        return listed;
    }
    u64::from(high) << 32 | u64::from(low)
}

fn flags(attributes: u32) -> u32 {
    if attributes & FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS != 0 {
        SF_DATALESS
    } else {
        0
    }
}

/// One entry, looked at on its own. For a file: directories are listed.
pub fn entry(path: &Path) -> io::Result<Entry> {
    let file = open(path, 0)?;
    let info = information(&file)?;
    let mut size = FILE_STANDARD_INFO::default();
    // SAFETY: `size` is the structure this class fills, with its exact length.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStandardInfo,
            addr_of_mut!(size).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Entry {
        name: path.file_name().unwrap_or_default().to_os_string(),
        kind: Kind::File,
        allocated: allocated(path, info.dwFileAttributes, size.AllocationSize),
        dev: u64::from(info.dwVolumeSerialNumber),
        ino: u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
        nlink: info.nNumberOfLinks,
        flags: flags(info.dwFileAttributes),
    })
}

/// Lists a directory with the attributes of every entry. An error opening or
/// reading it is returned, like `fs::read_dir`.
pub fn read_dir(dir: &Path) -> io::Result<Vec<Entry>> {
    let handle = open(dir, FILE_LIST_DIRECTORY)?;
    let dev = u64::from(information(&handle)?.dwVolumeSerialNumber);
    // `u64`s, for the 8-byte alignment the records need.
    let mut buf = vec![0u64; 8 * 1024];
    let mut entries = Vec::new();

    loop {
        // SAFETY: the buffer outlives the call, which is told its size.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle.as_raw_handle(),
                FileIdBothDirectoryInfo,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
            )
        };
        if ok == 0 {
            let err = io::Error::last_os_error();
            return if err.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                Ok(entries)
            } else {
                Err(err)
            };
        }

        let mut at = 0usize;
        loop {
            // SAFETY: Windows filled the buffer with a chain of these records,
            // each `NextEntryOffset` bytes after the last. Fields are read one
            // by one: the last record may be shorter than the whole structure.
            let (next, attributes, tag, id, size, name) = unsafe {
                let info = buf
                    .as_ptr()
                    .cast::<u8>()
                    .add(at)
                    .cast::<FILE_ID_BOTH_DIR_INFO>();
                let length = (*info).FileNameLength as usize / 2;
                let name = addr_of!((*info).FileName).cast::<u16>();
                (
                    (*info).NextEntryOffset as usize,
                    (*info).FileAttributes,
                    // Holds the reparse tag when there is one.
                    (*info).EaSize,
                    (*info).FileId as u64,
                    (*info).AllocationSize,
                    OsString::from_wide(std::slice::from_raw_parts(name, length)),
                )
            };
            if name != "." && name != ".." {
                let kind = if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
                    && tag & NAME_SURROGATE != 0
                {
                    Kind::Symlink
                } else if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
                    Kind::Dir
                } else {
                    Kind::File
                };
                entries.push(Entry {
                    kind,
                    allocated: if kind == Kind::File {
                        allocated(&dir.join(&name), attributes, size)
                    } else {
                        0
                    },
                    dev,
                    ino: id,
                    // The listing has no link count. "Several" makes the walk
                    // remember every file by id, so a second link is not
                    // counted twice. No usable id: nothing to compare.
                    nlink: if id == 0 || id == u64::MAX { 1 } else { 2 },
                    flags: flags(attributes),
                    name,
                });
            }
            if next == 0 {
                break;
            }
            at += next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_files_folders_and_hard_links_and_never_follows_a_junction() {
        let dir = std::env::temp_dir().join("detox-test-bulk");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub").join("inside"), vec![7u8; 300_000]).unwrap();
        std::fs::write(dir.join("big"), vec![7u8; 300_000]).unwrap();
        std::fs::hard_link(dir.join("big"), dir.join("twin")).unwrap();
        // A junction needs no privilege, unlike a symlink.
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(dir.join("junction"))
            .arg(dir.join("sub"))
            .output()
            .unwrap();
        assert!(made.status.success());

        let mut entries = read_dir(&dir).unwrap();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let kinds: Vec<_> = entries
            .iter()
            .map(|e| (e.name.to_string_lossy().to_string(), e.kind))
            .collect();
        assert_eq!(
            kinds,
            [
                ("big".to_string(), Kind::File),
                ("junction".to_string(), Kind::Symlink),
                ("sub".to_string(), Kind::Dir),
                ("twin".to_string(), Kind::File),
            ]
        );
        assert_eq!(entries[0].ino, entries[3].ino);

        // Alone or in a listing, a file is the same file.
        let alone = entry(&dir.join("big")).unwrap();
        assert_eq!((alone.dev, alone.ino), (entries[0].dev, entries[0].ino));
        assert_eq!(alone.nlink, 2);
        assert!(alone.allocated >= 300_000);

        // One copy of `big` and one of `inside`: not the twin, not the junction.
        let bytes = crate::sys::fsx::size_of(&dir);
        assert!((600_000..900_000).contains(&bytes), "{bytes}");

        assert!(read_dir(&dir.join("big")).is_err());
        assert!(read_dir(&dir.join("missing")).is_err());
        std::fs::remove_dir(dir.join("junction")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
