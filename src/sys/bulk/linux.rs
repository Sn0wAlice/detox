//! Directory listing with attributes. Linux has no call that returns both at
//! once, but `DirEntry::metadata` asks relative to the open directory, which
//! saves resolving the whole path for every file.

use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use super::{Entry, Kind};
use crate::sys::linux;

/// Lists a directory with the attributes of every entry.
///
/// What is mounted from elsewhere is left out: see [`linux::is_foreign`]. An
/// entry that goes away meanwhile is skipped.
pub fn read_dir(dir: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let Ok(meta) = entry.metadata() else { continue };
        let kind = match meta.file_type() {
            kind if kind.is_dir() => Kind::Dir,
            kind if kind.is_symlink() => Kind::Symlink,
            kind if kind.is_file() => Kind::File,
            _ => Kind::Other,
        };
        if kind == Kind::Dir && linux::is_foreign(&entry.path()) {
            continue;
        }
        entries.push(Entry {
            name: entry.file_name(),
            kind,
            // A folder takes room too, unlike on APFS.
            allocated: meta.blocks() * 512,
            dev: meta.dev(),
            ino: meta.ino(),
            nlink: u32::try_from(meta.nlink()).unwrap_or(u32::MAX),
            flags: 0,
        });
    }
    Ok(entries)
}
