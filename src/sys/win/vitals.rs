//! What this machine is, and how hard its memory is squeezed.

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Memory::{
    CreateMemoryResourceNotification, LowMemoryResourceNotification,
    QueryMemoryResourceNotification,
};
use windows_sys::Win32::System::SystemInformation::{
    GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};

use super::registry::{HKEY_LOCAL_MACHINE, number, text};
use crate::sys::machine::{Disk, Machine, Memory, Pressure, Swap};

/// Everything but the battery: Windows only tells its wear to `powercfg`.
pub fn machine() -> Machine {
    const NT: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    const CPU: &str = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";
    let nt = |name| text(HKEY_LOCAL_MACHINE, NT, name).unwrap_or_default();
    let build = nt("CurrentBuildNumber");
    let version = nt("DisplayVersion");
    // SAFETY: takes nothing.
    let minutes = unsafe { GetTickCount64() } / 60_000;
    let days = minutes / 1440;
    let clock = format!("{}:{:02}", minutes / 60 % 24, minutes % 60);
    Machine {
        os: format!("{} {version}", product(&nt("ProductName"), &build))
            .trim()
            .to_string(),
        build: match number(HKEY_LOCAL_MACHINE, NT, "UBR") {
            Some(revision) => format!("{build}.{revision}"),
            None => build,
        },
        host: std::env::var("COMPUTERNAME").unwrap_or_default(),
        cpu: text(HKEY_LOCAL_MACHINE, CPU, "ProcessorNameString")
            .map(|name| name.trim().to_string())
            .unwrap_or_default(),
        cores: std::thread::available_parallelism().map_or(0, |cores| cores.get() as u32),
        memory: Memory::collect(),
        swap: Swap::collect(),
        disk: Disk::main(),
        uptime: match days {
            0 => clock,
            1 => format!("1 day, {clock}"),
            _ => format!("{days} days, {clock}"),
        },
        uptime_days: days,
        battery: None,
    }
}

/// Windows 11 still calls itself 10 in the registry.
fn product(name: &str, build: &str) -> String {
    if build.parse::<u32>().is_ok_and(|build| build >= 22_000) {
        name.replace("Windows 10", "Windows 11")
    } else {
        name.to_string()
    }
}

/// What Windows itself says of memory, then how much it can still promise:
/// once nothing is left of that, programs fail whatever is free.
pub fn pressure() -> Pressure {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` says its own size and outlives the call.
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return Pressure::Unknown;
    }
    let mut low = 0;
    // SAFETY: the handle is closed, and `low` outlives the call.
    let known = unsafe {
        let signal = CreateMemoryResourceNotification(LowMemoryResourceNotification);
        if signal.is_null() {
            return Pressure::Unknown;
        }
        let known = QueryMemoryResourceNotification(signal, &mut low) != 0;
        CloseHandle(signal);
        known
    };
    if status.ullAvailPageFile < status.ullTotalPageFile / 20 {
        Pressure::Critical
    } else if !known {
        Pressure::Unknown
    } else if low != 0 {
        Pressure::Warn
    } else {
        Pressure::Normal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_machine_has_a_name_and_a_processor() {
        assert_eq!(product("Windows 10 Pro", "26100"), "Windows 11 Pro");
        assert_eq!(product("Windows 10 Pro", "19045"), "Windows 10 Pro");
        let machine = machine();
        assert!(machine.os.starts_with("Windows"), "{}", machine.os);
        assert!(!machine.cpu.is_empty() && machine.cores > 0 && !machine.host.is_empty());
        assert!(machine.memory.total > 0 && machine.disk.is_some());
        assert_ne!(machine.memory.pressure, Pressure::Unknown);
    }
}
