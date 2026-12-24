//! What the harness asks the machine: memory, CPU time, and facts for the result file.
use serde_json::{json, Value};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug)]
pub struct Memory {
    pub working_set: u64,
    pub private_bytes: u64,
    /// `None` on Windows versions that do not report it.
    pub private_working_set: Option<u64>,
    /// Highest private bytes (commit charge) of the process so far.
    pub peak_private_bytes: u64,
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    /// `PROCESS_MEMORY_COUNTERS_EX2`. Its first eleven fields are `..._EX`.
    #[repr(C)]
    #[derive(Default)]
    pub struct Counters {
        pub cb: u32,
        pub page_faults: u32,
        pub peak_working_set: usize,
        pub working_set: usize,
        pub quota: [usize; 4],
        pub pagefile: usize,
        pub peak_pagefile: usize,
        pub private_usage: usize,
        pub private_working_set: usize,
        pub shared_commit: u64,
    }

    /// `MEMORYSTATUSEX`.
    #[repr(C)]
    #[derive(Default)]
    pub struct MemoryStatus {
        pub length: u32,
        pub load: u32,
        pub total_physical: u64,
        pub rest: [u64; 6],
    }

    // SAFETY: the signatures and struct layouts match the Win32 declarations in psapi.h,
    // sysinfoapi.h and processthreadsapi.h; FILETIME is two u32 and is read here as one u64.
    extern "system" {
        pub fn GetCurrentProcess() -> *mut c_void;
        pub fn K32GetProcessMemoryInfo(process: *mut c_void, counters: *mut Counters, cb: u32) -> i32;
        pub fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32;
        pub fn GetProcessTimes(
            process: *mut c_void,
            created: *mut [u32; 2],
            exited: *mut [u32; 2],
            kernel: *mut [u32; 2],
            user: *mut [u32; 2],
        ) -> i32;
    }
}

#[cfg(windows)]
pub fn memory() -> Option<Memory> {
    let full = std::mem::size_of::<win::Counters>();
    let ex = std::mem::offset_of!(win::Counters, private_working_set);
    // Older systems reject the larger size; ask again for the smaller struct.
    for size in [full, ex] {
        let mut c = win::Counters { cb: size as u32, ..Default::default() };
        // SAFETY: `c` is writable and at least `size` bytes; the pseudo handle needs no closing.
        let ok = unsafe { win::K32GetProcessMemoryInfo(win::GetCurrentProcess(), &mut c, size as u32) };
        if ok != 0 {
            return Some(Memory {
                working_set: c.working_set as u64,
                private_bytes: c.private_usage as u64,
                private_working_set: (size == full).then_some(c.private_working_set as u64),
                peak_private_bytes: c.peak_pagefile as u64,
            });
        }
    }
    None
}

/// Kernel plus user time of this process.
#[cfg(windows)]
pub fn cpu_time() -> Option<Duration> {
    let (mut created, mut exited, mut kernel, mut user) = ([0u32; 2], [0u32; 2], [0u32; 2], [0u32; 2]);
    // SAFETY: four writable FILETIME-sized buffers and the pseudo handle of this process.
    let ok = unsafe {
        win::GetProcessTimes(win::GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user)
    };
    let ticks = |t: [u32; 2]| u64::from(t[0]) | u64::from(t[1]) << 32;
    (ok != 0).then(|| Duration::from_nanos((ticks(kernel) + ticks(user)) * 100))
}

#[cfg(windows)]
fn total_ram() -> Option<u64> {
    let length = std::mem::size_of::<win::MemoryStatus>() as u32;
    let mut s = win::MemoryStatus { length, ..Default::default() };
    // SAFETY: `s` is writable and `length` holds its size, as the call requires.
    let ok = unsafe { win::GlobalMemoryStatusEx(&mut s) };
    (ok != 0).then_some(s.total_physical)
}

#[cfg(not(windows))]
pub fn memory() -> Option<Memory> {
    None
}
#[cfg(not(windows))]
pub fn cpu_time() -> Option<Duration> {
    None
}
#[cfg(not(windows))]
fn total_ram() -> Option<u64> {
    None
}

/// Output of a read-only system tool.
fn output(program: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(program).args(args).output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// Running compilers and linkers, which make timings noisy. `None`: the list could not be read.
pub fn compilers_running() -> Option<Vec<String>> {
    let list = output("tasklist", &["/fo", "csv", "/nh"])?;
    let compiler = ["rustc.exe", "cargo.exe", "link.exe", "cl.exe", "clippy-driver.exe", "rust-lld.exe"];
    let names = list.lines().filter_map(|l| l.split('"').nth(1));
    Some(names.filter(|n| compiler.iter().any(|c| n.eq_ignore_ascii_case(c))).map(String::from).collect())
}

/// `YYYY-MM-DDThh:mm:ssZ`.
fn utc(seconds: u64) -> String {
    let z = (seconds / 86_400) as i64 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + i64::from(month <= 2);
    let t = seconds % 86_400;
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", t / 3600, t / 60 % 60, t % 60)
}

pub fn environment() -> Value {
    let cpu_key = r"HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0";
    let cpu = output("reg", &["query", cpu_key, "/v", "ProcessorNameString"])
        .and_then(|s| s.split_once("REG_SZ").map(|(_, v)| v.trim().to_string()));
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    json!({
        "cpu": cpu,
        "logical_cores": std::thread::available_parallelism().map(|n| n.get()).ok(),
        "ram_bytes": total_ram(),
        "windows": output("cmd", &["/c", "ver"]),
        "power_plan": output("powercfg", &["/getactivescheme"]),
        "rustc": env!("BENCH_RUSTC"),
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "date": utc(now),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc(1_796_083_200 + 3_661), "2026-12-01T01:01:01Z");
    }

    #[cfg(windows)]
    #[test]
    fn process_numbers_are_readable() {
        let m = memory().expect("memory counters");
        assert!(m.working_set > 0 && m.private_bytes > 0);
        assert!(cpu_time().is_some() && total_ram() > Some(0));
    }
}
