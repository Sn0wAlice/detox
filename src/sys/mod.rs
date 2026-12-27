//! Low-level system access: filesystem, processes, machine information.

/// The system this runs on, and who makes it: what the messages name.
pub const OS: &str = if cfg!(windows) { "Windows" } else { "macOS" };
/// What a component of the system is called in a list.
pub const OWN: &str = if cfg!(windows) { "Windows" } else { "Apple" };
pub const MAKER: &str = if cfg!(windows) { "Microsoft" } else { "Apple" };

pub mod bulk;
pub mod cmd;
pub mod fsx;
pub mod machine;
pub mod par;
#[cfg(windows)]
pub mod win;
