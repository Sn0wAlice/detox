//! Directory listing with attributes, in bulk: one system call per batch of
//! entries instead of one per entry.

use std::ffi::OsString;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::read_dir;
#[cfg(target_os = "macos")]
pub use macos::read_dir;
#[cfg(windows)]
pub use windows::{entry, read_dir};

/// What a walk needs to know about one entry.
#[derive(Debug, Clone)]
pub struct Entry {
    pub name: OsString,
    pub kind: Kind,
    /// Bytes allocated on disk (all forks), 0 for directories
    /// except on Linux, where they take room.
    pub allocated: u64,
    pub dev: u64,
    pub ino: u64,
    pub nlink: u32,
    /// `st_flags`, where `SF_DATALESS` marks a file kept in the cloud only.
    pub flags: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Symlink,
    /// Sockets, devices: Windows has none.
    #[cfg_attr(windows, allow(dead_code))]
    Other,
}
