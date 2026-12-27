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

/// What to call the system in a sentence.
pub const OS: &str = if cfg!(windows) {
    "Windows"
} else if cfg!(target_os = "linux") {
    "Linux"
} else {
    "macOS"
};
