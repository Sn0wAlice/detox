//! Running external commands.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

/// Output of a finished command.
#[derive(Debug, Clone)]
pub struct Output {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    /// The first non-empty stream (stdout, otherwise stderr).
    pub fn text(&self) -> &str {
        if self.stdout.is_empty() {
            &self.stderr
        } else {
            &self.stdout
        }
    }
}

pub(super) fn capture(output: std::process::Output) -> Output {
    Output {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).trim().to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
    }
}

pub(super) fn check(program: &str, output: Output) -> Result<Output, String> {
    if output.code == 0 {
        Ok(output)
    } else if !output.stderr.is_empty() {
        Err(output.stderr)
    } else {
        Err(format!("{program} failed (exit code {})", output.code))
    }
}

/// Where a program is: `npm` is `npm.cmd` on Windows, which only looks for
/// `.exe` by itself. Never the current folder.
#[cfg(windows)]
fn find(program: &str) -> Option<std::path::PathBuf> {
    let path = Path::new(program);
    if path.components().count() > 1 {
        return path.is_file().then(|| path.to_path_buf());
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| ["", ".exe", ".cmd", ".bat"].map(|ext| dir.join(format!("{program}{ext}"))))
        .find(|path| path.extension().is_some() && path.is_file())
}

fn command(program: &str) -> Command {
    #[cfg(windows)]
    if let Some(path) = find(program) {
        return Command::new(path);
    }
    Command::new(program)
}

/// Runs a command and returns its output whatever the exit code.
pub fn run_raw<S: AsRef<OsStr>>(program: &str, args: &[S]) -> Result<Output, String> {
    command(program)
        .args(args)
        .output()
        .map(capture)
        .map_err(|err| format!("{program}: {err}"))
}

/// Runs a command, failing when its exit code is not zero.
pub fn run<S: AsRef<OsStr>>(program: &str, args: &[S]) -> Result<Output, String> {
    check(program, run_raw(program, args)?)
}

/// Runs a command from a given directory, failing when it fails.
pub fn run_in<S: AsRef<OsStr>>(dir: &Path, program: &str, args: &[S]) -> Result<Output, String> {
    // Looked for from the current folder otherwise, on Windows only.
    #[cfg(windows)]
    let program = &match program.strip_prefix("./") {
        Some(inside) => dir.join(inside).to_string_lossy().into_owned(),
        None => program.to_string(),
    };
    let output = command(program)
        .args(args)
        .current_dir(dir)
        .output()
        .map(capture)
        .map_err(|err| format!("{program}: {err}"))?;

    check(program, output)
}

#[cfg(target_os = "linux")]
pub use super::linux::exists;

/// Whether an executable is reachable through `PATH`.
#[cfg(not(target_os = "linux"))]
pub fn exists(program: &str) -> bool {
    #[cfg(windows)]
    return find(program).is_some();
    #[cfg(not(windows))]
    run("which", &[program]).is_ok()
}

/// Value of a `sysctl` key.
#[cfg_attr(target_os = "linux", allow(dead_code))]
#[cfg(not(windows))]
pub fn sysctl(key: &str) -> Option<String> {
    run("sysctl", &["-n", key]).ok().map(|o| o.stdout)
}

/// Whether the process runs with root privileges.
pub fn is_root() -> bool {
    // SAFETY: takes nothing.
    #[cfg(windows)]
    return unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() } != 0;
    #[cfg(not(windows))]
    run("id", &["-u"]).map(|o| o.stdout == "0").unwrap_or(false)
}
