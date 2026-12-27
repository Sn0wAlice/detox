//! Running processes: listing them, asking them to close, ending them.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::Mutex;

use windows_sys::Wdk::System::SystemInformation::{
    NtQuerySystemInformation, SystemProcessInformation,
};
use windows_sys::Wdk::System::Threading::{
    NtQueryInformationProcess, ProcessCommandLineInformation,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, FILETIME, HANDLE, HWND, LPARAM, STATUS_INFO_LENGTH_MISMATCH, UNICODE_STRING,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, LookupAccountSidW, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, IsProcessCritical, OpenProcess, OpenProcessToken, PROCESS_ACCESS_RIGHTS,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW,
    TerminateProcess,
};
use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
};
use windows_sys::core::BOOL;

pub struct Process {
    pub pid: u32,
    /// Zero when the parent is gone: Windows keeps its number, and may have
    /// given it to somebody else since.
    pub parent: u32,
    pub name: String,
    /// Empty when Windows refuses to say.
    pub path: String,
    /// Memory nobody else shares, the figure of the Task Manager.
    pub bytes: u64,
    /// Processor time used, in units of 100 ns.
    pub busy: u64,
    /// When it started, in units of 100 ns since 1601.
    pub started: u64,
}

/// An open process, closed when dropped.
struct Open(HANDLE);

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: opened by `open`, and closed only here.
        unsafe { CloseHandle(self.0) };
    }
}

fn open(pid: u32, rights: PROCESS_ACCESS_RIGHTS) -> io::Result<Open> {
    // SAFETY: takes numbers, answers a handle or nothing.
    let handle = unsafe { OpenProcess(rights, 0, pid) };
    if handle.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(Open(handle))
    }
}

/// When each process of the last listing started: a number given again since
/// is a different process, not to be ended in the place of the first.
static LISTED: Mutex<Option<HashMap<u32, u64>>> = Mutex::new(None);

/// Every process, but the idle one.
pub fn list() -> Vec<Process> {
    // Aligned like the structures it receives.
    let mut buffer = vec![0u64; 64 * 1024];
    loop {
        let mut needed = 0;
        // SAFETY: the buffer says its own size.
        let status = unsafe {
            NtQuerySystemInformation(
                SystemProcessInformation,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * 8) as u32,
                &mut needed,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH && buffer.len() < 1 << 24 {
            // Some start between two calls: ask for more than was needed.
            buffer.resize((needed as usize / 8).max(buffer.len()) * 2, 0);
            continue;
        }
        if status < 0 {
            return Vec::new();
        }
        break;
    }

    let mut found = Vec::new();
    let mut at = 0usize;
    loop {
        // SAFETY: Windows filled the buffer with these, each saying where the
        // next one starts, zero for the last. Names point into the buffer.
        let (next, process) = unsafe {
            let entry = &*buffer
                .as_ptr()
                .cast::<u8>()
                .add(at)
                .cast::<SYSTEM_PROCESS_INFORMATION>();
            // Documented nowhere, and the same since Windows Vista: private
            // working set, faults, threads, cycles, start, user and kernel time.
            let times = entry.Reserved1.as_ptr().cast::<u64>();
            let time = |index: usize| times.add(index).read_unaligned();
            let process = Process {
                pid: entry.UniqueProcessId as usize as u32,
                parent: entry.Reserved2 as usize as u32,
                name: text(&entry.ImageName),
                path: String::new(),
                bytes: time(0),
                busy: time(4) + time(5),
                started: time(3),
            };
            (entry.NextEntryOffset as usize, process)
        };
        if process.pid != 0 {
            found.push(process);
        }
        if next == 0 {
            break;
        }
        at += next;
    }

    let started: HashMap<u32, u64> = found.iter().map(|p| (p.pid, p.started)).collect();
    for process in &mut found {
        process.path = path(process.pid);
        if started
            .get(&process.parent)
            .is_none_or(|&parent| parent > process.started)
        {
            process.parent = 0;
        }
    }
    if let Ok(mut listed) = LISTED.lock() {
        *listed = Some(started);
    }
    found
}

/// # Safety
/// The string must point to memory still alive.
unsafe fn text(string: &UNICODE_STRING) -> String {
    if string.Buffer.is_null() {
        return String::new();
    }
    let length = string.Length as usize / 2;
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(string.Buffer, length) })
}

fn path(pid: u32) -> String {
    let Ok(process) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else {
        return String::new();
    };
    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    // SAFETY: the buffer holds `length` characters.
    let ok = unsafe { QueryFullProcessImageNameW(process.0, 0, buffer.as_mut_ptr(), &mut length) };
    if ok == 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

/// The account a process runs as; empty when Windows refuses to say.
pub fn user(pid: u32) -> String {
    let Ok(process) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else {
        return String::new();
    };
    // Aligned like the structure it starts with; the SID follows it.
    let mut buffer = [0u64; 32];
    let (mut token, mut size) = (null_mut(), 0);
    let (mut name, mut domain) = ([0u16; 257], [0u16; 257]);
    let (mut name_length, mut domain_length) = (257, 257);
    let mut kind = 0;
    // SAFETY: the token is closed, and every buffer says its own size.
    unsafe {
        if OpenProcessToken(process.0, TOKEN_QUERY, &mut token) == 0 {
            return String::new();
        }
        let token = Open(token);
        let ok = GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut size,
        ) != 0
            && LookupAccountSidW(
                std::ptr::null(),
                (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid,
                name.as_mut_ptr(),
                &mut name_length,
                domain.as_mut_ptr(),
                &mut domain_length,
                &mut kind,
            ) != 0;
        if !ok {
            return String::new();
        }
    }
    String::from_utf16_lossy(&name[..name_length as usize])
}

/// The command line a process was started with, when Windows says.
pub fn command_line(pid: u32) -> Option<String> {
    let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    // A command line has 32 767 characters at most, after its description.
    let mut buffer = vec![0u64; 8 * 1024 + 8];
    let mut size = 0;
    // SAFETY: the buffer says its own size, and the string points into it.
    unsafe {
        let status = NtQueryInformationProcess(
            process.0,
            ProcessCommandLineInformation,
            buffer.as_mut_ptr().cast(),
            (buffer.len() * 8) as u32,
            &mut size,
        );
        (status >= 0).then(|| text(&*buffer.as_ptr().cast::<UNICODE_STRING>()))
    }
}

/// When the process that has this number now started.
fn started(process: &Open) -> Option<u64> {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: the four outlive the call.
    let ok = unsafe { GetProcessTimes(process.0, created, exited, kernel, user) };
    let done = u64::from(exited.dwHighDateTime) << 32 | u64::from(exited.dwLowDateTime);
    (ok != 0 && done == 0)
        .then(|| u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}

fn listed(pid: u32) -> Option<u64> {
    LISTED.lock().ok()?.as_ref()?.get(&pid).copied()
}

/// Whether the process last listed under this number still runs.
pub fn is_alive(pid: u32) -> bool {
    is_still(pid, listed(pid))
}

fn is_still(pid: u32, known: Option<u64>) -> bool {
    let Ok(process) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else {
        // Refused is not gone.
        const NO_SUCH_PROCESS: i32 = 87;
        return io::Error::last_os_error().raw_os_error() != Some(NO_SUCH_PROCESS);
    };
    started(&process).is_some_and(|now| known.is_none_or(|then| then == now))
}

/// Whether Windows stops when this process does. Unknown counts as yes.
fn is_critical(process: &Open) -> bool {
    let mut critical = 0;
    // SAFETY: `critical` outlives the call.
    let ok = unsafe { IsProcessCritical(process.0, &mut critical) };
    ok == 0 || critical != 0
}

/// Ends a process at once: it gets no chance to save. One that is already
/// gone is fine; one Windows cannot live without is refused.
pub fn terminate(pid: u32) -> io::Result<()> {
    terminate_same(pid, listed(pid))
}

fn terminate_same(pid: u32, known: Option<u64>) -> io::Result<()> {
    if !is_still(pid, known) {
        return Ok(());
    }
    let process = open(pid, PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION)?;
    if is_critical(&process) {
        return Err(io::Error::other(
            "Windows stops at once without it: it is left alone",
        ));
    }
    // SAFETY: the handle has the right to do this.
    if unsafe { TerminateProcess(process.0, 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Asks the windows of some processes to close, as their cross does: each can
/// still offer to save. Says how many were asked; none from another session.
pub fn close_windows(pids: &[u32]) -> usize {
    struct Search<'a> {
        pids: &'a [u32],
        asked: usize,
    }
    unsafe extern "system" fn visit(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `search` is the one below, alive for the whole enumeration.
        unsafe {
            let search = &mut *(search as *mut Search);
            let mut pid = 0;
            GetWindowThreadProcessId(window, &mut pid);
            if search.pids.contains(&pid)
                && IsWindowVisible(window) != 0
                && PostMessageW(window, WM_CLOSE, 0, 0) != 0
            {
                search.asked += 1;
            }
        }
        1
    }
    let mut search = Search { pids, asked: 0 };
    // SAFETY: the callback only runs during the call, while `search` is alive.
    unsafe { EnumWindows(Some(visit), (&raw mut search) as LPARAM) };
    search.asked
}

/// File name of a path, without its extension.
pub fn stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_itself_and_ends_only_what_it_listed() {
        let mut child = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let me = std::process::id();
        let all = list();
        let mine = all.iter().find(|p| p.pid == me).unwrap();
        let exe = std::env::current_exe().unwrap();
        assert!(mine.path.eq_ignore_ascii_case(&exe.to_string_lossy()));
        assert!(mine.bytes > 100_000 && mine.started > 0, "{}", mine.bytes);
        assert!(!user(me).is_empty());
        assert!(command_line(me).unwrap().contains("detox"));

        let ping = all.iter().find(|p| p.pid == child.id()).unwrap();
        assert_eq!((ping.parent, ping.name.as_str()), (me, "PING.EXE"));
        assert!(command_line(ping.pid).unwrap().contains("127.0.0.1"));

        // Another process under the same number is not the one that was listed.
        terminate_same(ping.pid, Some(1)).unwrap();
        assert!(child.try_wait().unwrap().is_none(), "ended somebody else");
        assert!(is_still(ping.pid, Some(ping.started)));
        terminate_same(ping.pid, Some(ping.started)).unwrap();
        child.wait().unwrap();
        assert!(!is_still(ping.pid, Some(ping.started)));

        // Only asked, never tried: ending this one is a blue screen.
        let open = |pid| open(pid, PROCESS_QUERY_LIMITED_INFORMATION);
        let csrss = all
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case("csrss.exe"));
        if let Ok(csrss) = open(csrss.unwrap().pid) {
            assert!(is_critical(&csrss));
        }
        assert!(!is_critical(&open(me).unwrap()));
    }
}
