//! Low-level system access: filesystem, processes, machine information.

pub mod bulk;
pub mod cmd;
pub mod fsx;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod machine;
pub mod par;
#[cfg(target_os = "linux")]
pub mod trash;
#[cfg(windows)]
pub mod win;

/// The words for the system this runs on.
pub const fn by_os(mac: &'static str, linux: &'static str, windows: &'static str) -> &'static str {
    if cfg!(windows) {
        windows
    } else if cfg!(target_os = "linux") {
        linux
    } else {
        mac
    }
}

/// What to call the system in a sentence.
pub const OS: &str = by_os("macOS", "Linux", "Windows");
/// What a component of the system is called in a list, and who makes it.
pub const OWN: &str = by_os("Apple", "from packages", "Windows");
pub const MAKER: &str = by_os("Apple", "from packages", "Microsoft");
