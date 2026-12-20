//! Live on-demand system and application metrics, latency telemetry, network throughput,
//! file-logging, and administrator/sudo/root-gated kernel/hardware probes.

use crate::commands::CmdResult;
use crate::state::Shared;
use fast_core::platform;
use fast_core::telemetry::{self, TelemetryReport};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
#[cfg(all(unix, not(any(target_os = "android", target_os = "ios"))))]
use sysinfo::{Components, ProcessRefreshKind, ProcessesToUpdate, System};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use sysinfo::{Disks, Networks};
use tauri::State;

static RTT_PROBING: AtomicBool = AtomicBool::new(false);

fn cached_static_sys_info() -> (&'static str, &'static str) {
    static INFO: OnceLock<(String, String)> = OnceLock::new();
    let (os, kern) = INFO.get_or_init(|| {
        #[cfg(windows)]
        {
            let name = fast_core::platform::os_name().to_string();
            let build = win_hw::kernel_build().unwrap_or_default();
            (name, build)
        }
        #[cfg(all(unix, not(any(target_os = "android", target_os = "ios"))))]
        {
            (
                System::long_os_version().unwrap_or_else(|| platform::os_name().to_string()),
                System::kernel_version().unwrap_or_default(),
            )
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            (platform::os_name().to_string(), String::new())
        }
    });
    (os.as_str(), kern.as_str())
}

#[cfg(windows)]
mod win_hw {
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::sync::OnceLock;
    use std::time::Instant;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    impl FileTime {
        fn as_u64(self) -> u64 {
            ((self.high as u64) << 32) | (self.low as u64)
        }
    }

    #[repr(C)]
    #[derive(Default)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct PerformanceInfo {
        cb: u32,
        commit_total: usize,
        commit_limit: usize,
        commit_peak: usize,
        physical_total: usize,
        physical_available: usize,
        system_cache: usize,
        kernel_total: usize,
        kernel_paged: usize,
        kernel_nonpaged: usize,
        page_size: usize,
        handle_count: u32,
        process_count: u32,
        thread_count: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemoryCountersEx {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
        private_usage: usize,
    }

    #[repr(C)]
    #[derive(Default)]
    struct IoCounters {
        read_op: u64,
        write_op: u64,
        other_op: u64,
        read_bytes: u64,
        write_bytes: u64,
        other_bytes: u64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct SysProcPerfInfo {
        idle_time: i64,
        kernel_time: i64,
        user_time: i64,
        dpc_time: i64,
        interrupt_time: i64,
        interrupt_count: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetTickCount64() -> u64;
        fn GlobalMemoryStatusEx(buf: *mut MemoryStatusEx) -> i32;
        fn K32GetPerformanceInfo(info: *mut PerformanceInfo, cb: u32) -> i32;
        fn K32GetProcessMemoryInfo(process: *mut c_void, counters: *mut ProcessMemoryCountersEx, cb: u32) -> i32;
        fn GetProcessIoCounters(process: *mut c_void, counters: *mut IoCounters) -> i32;
        fn GetProcessTimes(process: *mut c_void, c: *mut FileTime, e: *mut FileTime, k: *mut FileTime, u: *mut FileTime) -> i32;
        fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn NtQuerySystemInformation(class: u32, info: *mut c_void, len: u32, ret_len: *mut u32) -> i32;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(
            hkey: isize,
            sub: *const u16,
            val: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut c_void,
            pcb_data: *mut u32,
        ) -> i32;
    }

    pub fn kernel_build() -> Option<String> {
        const HKEY_LOCAL_MACHINE: isize = -2147483646; // 0x80000002
        const RRF_RT_REG_SZ: u32 = 0x0000_0002;
        let sub: Vec<u16> = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\0".encode_utf16().collect();
        let val: Vec<u16> = "CurrentBuildNumber\0".encode_utf16().collect();
        let mut buf = [0u16; 64];
        let mut bytes = (buf.len() * 2) as u32;
        // SAFETY: buffers are NUL-terminated and caller owns output slice.
        let status = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, sub.as_ptr(), val.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut bytes) };
        if status != 0 || bytes < 2 {
            return None;
        }
        let n = (bytes as usize / 2).min(buf.len());
        let end = buf[..n].iter().position(|&c| c == 0).unwrap_or(n);
        Some(String::from_utf16_lossy(&buf[..end]))
    }

    pub fn cached_cpu_mhz() -> u64 {
        static MHZ: OnceLock<u64> = OnceLock::new();
        *MHZ.get_or_init(|| {
            const HKEY_LOCAL_MACHINE: isize = -2147483646;
            const RRF_RT_REG_DWORD: u32 = 0x0000_0010;
            let sub: Vec<u16> = "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0\0".encode_utf16().collect();
            let val: Vec<u16> = "~MHz\0".encode_utf16().collect();
            let mut mhz = 0u32;
            let mut bytes = 4u32;
            // SAFETY: scalar u32 output buffer matches `RRF_RT_REG_DWORD`.
            let status = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, sub.as_ptr(), val.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut mhz as *mut u32).cast(), &mut bytes) };
            if status == 0 { mhz as u64 } else { 0 }
        })
    }

    #[derive(Default)]
    pub struct WinCpuState {
        prev_sys: Option<(u64, u64, u64)>,
        prev_proc: Option<(u64, Instant)>,
        prev_cores: Vec<(i64, i64, i64)>,
    }

    pub struct WinSample {
        pub uptime_secs: u64,
        pub cpu_percent: f32,
        pub per_core_cpu: Vec<f32>,
        pub cpu_freq_mhz: u64,
        pub logical_cores: usize,
        pub mem_total: u64,
        pub mem_used: u64,
        pub mem_avail: u64,
        pub swap_total: u64,
        pub swap_used: u64,
        pub app_pid: u32,
        pub app_cpu_percent: f32,
        pub app_memory_bytes: u64,
        pub app_virtual_bytes: u64,
        pub app_disk_read_total: u64,
        pub app_disk_write_total: u64,
    }

    pub fn sample(state: &mut WinCpuState, now: Instant) -> WinSample {
        let logical_cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
        // SAFETY: Win32 structs zero-initialized and populated by kernel32/ntdll calls.
        unsafe {
            let proc_h = GetCurrentProcess();
            let uptime_secs = GetTickCount64() / 1000;

            let mut mem = MemoryStatusEx { length: size_of::<MemoryStatusEx>() as u32, ..Default::default() };
            let _ = GlobalMemoryStatusEx(&mut mem);
            let mem_total = mem.total_phys;
            let mem_avail = mem.avail_phys;
            let mem_used = mem_total.saturating_sub(mem_avail);

            let mut perf = PerformanceInfo { cb: size_of::<PerformanceInfo>() as u32, ..Default::default() };
            let (swap_total, swap_used) = if K32GetPerformanceInfo(&mut perf, perf.cb) != 0 {
                let page = perf.page_size as u64;
                let tot = page.saturating_mul((perf.commit_limit as u64).saturating_sub(perf.physical_total as u64));
                let used = page.saturating_mul((perf.commit_total as u64).saturating_sub(perf.physical_total as u64));
                (tot, used)
            } else {
                (0, 0)
            };

            let mut pmc = ProcessMemoryCountersEx { cb: size_of::<ProcessMemoryCountersEx>() as u32, ..Default::default() };
            let (app_memory_bytes, app_virtual_bytes) = if K32GetProcessMemoryInfo(proc_h, &mut pmc, pmc.cb) != 0 {
                (pmc.working_set_size as u64, pmc.private_usage as u64)
            } else {
                (0, 0)
            };

            let mut io = IoCounters::default();
            let (app_disk_read_total, app_disk_write_total) = if GetProcessIoCounters(proc_h, &mut io) != 0 {
                (io.read_bytes, io.write_bytes)
            } else {
                (0, 0)
            };

            let (mut idle_ft, mut kern_ft, mut user_ft) = (FileTime::default(), FileTime::default(), FileTime::default());
            let mut cpu_percent = 0.0f32;
            if GetSystemTimes(&mut idle_ft, &mut kern_ft, &mut user_ft) != 0 {
                let cur = (idle_ft.as_u64(), kern_ft.as_u64(), user_ft.as_u64());
                if let Some(prev) = state.prev_sys {
                    let di = cur.0.saturating_sub(prev.0);
                    let dk = cur.1.saturating_sub(prev.1);
                    let du = cur.2.saturating_sub(prev.2);
                    let total = dk.saturating_add(du);
                    if total > 0 {
                        let busy = total.saturating_sub(di);
                        cpu_percent = ((busy as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32;
                    }
                }
                state.prev_sys = Some(cur);
            }

            let (mut c_ft, mut e_ft, mut pk_ft, mut pu_ft) = (FileTime::default(), FileTime::default(), FileTime::default(), FileTime::default());
            let mut app_cpu_percent = 0.0f32;
            if GetProcessTimes(proc_h, &mut c_ft, &mut e_ft, &mut pk_ft, &mut pu_ft) != 0 {
                let cpu_100ns = pk_ft.as_u64().saturating_add(pu_ft.as_u64());
                if let Some((prev_cpu, prev_at)) = state.prev_proc {
                    let wall_100ns = now.saturating_duration_since(prev_at).as_secs_f64() * 10_000_000.0;
                    if wall_100ns > 1.0 {
                        let delta = cpu_100ns.saturating_sub(prev_cpu) as f64;
                        app_cpu_percent = ((delta / (wall_100ns * logical_cores as f64)) * 100.0).clamp(0.0, 100.0) as f32;
                    }
                }
                state.prev_proc = Some((cpu_100ns, now));
            }

            // Per-core CPU usage via SystemProcessorPerformanceInformation (class 8, ~48B per logical core, zero PDH DLLs).
            let mut core_buf = vec![zeroed::<SysProcPerfInfo>(); logical_cores];
            let mut ret_bytes = 0u32;
            let mut per_core_cpu = Vec::with_capacity(logical_cores);
            const SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION: u32 = 8;
            let status = NtQuerySystemInformation(
                SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION,
                core_buf.as_mut_ptr().cast(),
                (core_buf.len() * size_of::<SysProcPerfInfo>()) as u32,
                &mut ret_bytes,
            );
            if status >= 0 {
                let count = (ret_bytes as usize / size_of::<SysProcPerfInfo>()).min(core_buf.len());
                if state.prev_cores.len() != count {
                    state.prev_cores.resize(count, (0, 0, 0));
                    per_core_cpu.extend(std::iter::repeat_n(0.0, count));
                    for (i, item) in core_buf[..count].iter().enumerate() {
                        state.prev_cores[i] = (item.idle_time, item.kernel_time, item.user_time);
                    }
                } else {
                    for (i, item) in core_buf[..count].iter().enumerate() {
                        let prev = state.prev_cores[i];
                        let di = (item.idle_time - prev.0).max(0) as f64;
                        let dk = (item.kernel_time - prev.1).max(0) as f64;
                        let du = (item.user_time - prev.2).max(0) as f64;
                        let total = dk + du;
                        let pct = if total > 0.0 { (((total - di).max(0.0)) / total * 100.0).clamp(0.0, 100.0) as f32 } else { 0.0 };
                        per_core_cpu.push(pct);
                        state.prev_cores[i] = (item.idle_time, item.kernel_time, item.user_time);
                    }
                }
            }

            WinSample {
                uptime_secs,
                cpu_percent,
                per_core_cpu,
                cpu_freq_mhz: cached_cpu_mhz(),
                logical_cores,
                mem_total,
                mem_used,
                mem_avail,
                swap_total,
                swap_used,
                app_pid: std::process::id(),
                app_cpu_percent,
                app_memory_bytes,
                app_virtual_bytes,
                app_disk_read_total,
                app_disk_write_total,
            }
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct DesktopHardwareState {
    #[cfg(windows)]
    win: Option<win_hw::WinCpuState>,
    #[cfg(unix)]
    sys: Option<System>,
    networks: Option<Networks>,
    #[cfg(unix)]
    components: Option<Components>,
    disks: Option<Disks>,
    last_net_refresh: Option<Instant>,
    last_slow_refresh: Option<Instant>,
    last_disk_read: u64,
    last_disk_write: u64,
    last_net_rx: u64,
    last_net_tx: u64,
    cached_net_rx_per_sec: f64,
    cached_net_tx_per_sec: f64,
    cached_net_total_rx: u64,
    cached_net_total_tx: u64,
    cached_interfaces: Vec<NetIfaceMetric>,
    cached_threads: usize,
    cached_handles: u32,
    cached_disks: Vec<DiskVolumeMetric>,
    cached_temps: Vec<TempMetric>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Default for DesktopHardwareState {
    fn default() -> Self {
        Self {
            #[cfg(windows)]
            win: None,
            #[cfg(unix)]
            sys: None,
            networks: None,
            #[cfg(unix)]
            components: None,
            disks: None,
            last_net_refresh: None,
            last_slow_refresh: None,
            last_disk_read: 0,
            last_disk_write: 0,
            last_net_rx: 0,
            last_net_tx: 0,
            cached_net_rx_per_sec: 0.0,
            cached_net_tx_per_sec: 0.0,
            cached_net_total_rx: 0,
            cached_net_total_tx: 0,
            cached_interfaces: Vec::new(),
            cached_threads: 0,
            cached_handles: 0,
            cached_disks: Vec::new(),
            cached_temps: Vec::new(),
        }
    }
}

#[derive(Default)]
struct SamplerState {
    subscribers: HashSet<String>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    hw: DesktopHardwareState,
    last_sample: Option<Instant>,
    last_remote_read: u64,
    last_remote_write: u64,
    rtt_cache: HashMap<String, (Instant, Option<f64>)>,
}

impl SamplerState {
    fn clear_samplers(&mut self) {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            self.hw = DesktopHardwareState::default();
        }
        self.last_sample = None;
        self.rtt_cache.clear();
    }
}

fn sampler() -> &'static Mutex<SamplerState> {
    static S: OnceLock<Mutex<SamplerState>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn trim_working_set() {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> *mut c_void;
            fn SetProcessWorkingSetSize(process: *mut c_void, min: usize, max: usize) -> i32;
        }
        // SAFETY: Passing (usize::MAX, usize::MAX) instructs Windows to trim unused pages from the working set.
        unsafe {
            let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        }
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `malloc_trim(0)` releases free heap pages back to the OS.
    unsafe {
        let _ = libc::malloc_trim(0);
    }
}

pub fn set_active(client: &str, active: bool) {
    let became_inactive = {
        let mut g = sampler().lock();
        if active {
            g.subscribers.insert(client.to_string());
        } else {
            g.subscribers.remove(client);
        }
        let any = !g.subscribers.is_empty();
        telemetry::set_active(any);
        if !any {
            g.clear_samplers();
            true
        } else {
            false
        }
    };
    if became_inactive {
        trim_working_set();
    }
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct NetIfaceMetric {
    pub name: String,
    pub rx_per_sec: f64,
    pub tx_per_sec: f64,
    pub total_rx: u64,
    pub total_tx: u64,
    pub packets_rx: u64,
    pub packets_tx: u64,
    pub errors_rx: u64,
    pub errors_tx: u64,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TempMetric {
    pub label: String,
    pub celsius: f32,
    pub max_celsius: Option<f32>,
    pub critical_celsius: Option<f32>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DiskVolumeMetric {
    pub name: String,
    pub mount: String,
    pub fs: String,
    pub kind: String,
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub read_only: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEndpointMetric {
    pub url: String,
    pub host: String,
    pub port: u16,
    pub idle_connections: usize,
    pub rtt_ms: Option<f64>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct MetricsSnapshot {
    pub sampled_at_ms: u64,
    pub is_elevated: bool,
    pub can_elevate: bool,
    pub os_name: String,
    pub kernel_version: String,
    pub uptime_secs: u64,
    pub load_avg: [f64; 3],
    // CPU
    pub cpu_percent: f32,
    pub per_core_cpu: Vec<f32>,
    pub cpu_freq_mhz: u64,
    pub physical_cores: usize,
    pub logical_cores: usize,
    // Memory & Swap
    pub memory_total_bytes: u64,
    pub memory_used_bytes: u64,
    pub memory_available_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    // App process
    pub app_pid: u32,
    pub app_uptime_secs: u64,
    pub app_cpu_percent: f32,
    pub app_memory_bytes: u64,
    pub app_virtual_bytes: u64,
    pub app_threads: usize,
    pub app_handles: u32,
    pub app_disk_read_per_sec: f64,
    pub app_disk_write_per_sec: f64,
    pub app_disk_read_total: u64,
    pub app_disk_write_total: u64,
    // Network
    pub net_rx_per_sec: f64,
    pub net_tx_per_sec: f64,
    pub net_total_rx: u64,
    pub net_total_tx: u64,
    pub interfaces: Vec<NetIfaceMetric>,
    // Remote / app network speeds
    pub remote_read_per_sec: f64,
    pub remote_write_per_sec: f64,
    pub remote_read_total: u64,
    pub remote_write_total: u64,
    pub remotes: Vec<RemoteEndpointMetric>,
    // App caches, workers & queues
    pub index_entries: usize,
    pub index_memory_bytes: usize,
    pub index_state: String,
    pub listings_cached: usize,
    pub listings_memory_bytes: usize,
    pub folder_sizes_cached: usize,
    pub folder_sizes_memory_bytes: usize,
    pub active_transfers: usize,
    pub active_deletes: usize,
    pub active_analyses: usize,
    pub active_shares: usize,
    pub watched_dirs: usize,
    pub open_terminals: usize,
    pub thumb_workers_busy: usize,
    pub thumb_workers_total: usize,
    pub slow_workers_busy: usize,
    pub slow_workers_total: usize,
    // Volumes & Temperatures
    pub disks: Vec<DiskVolumeMetric>,
    pub temperatures: Vec<TempMetric>,
    // Operation latencies & expectations
    pub telemetry: TelemetryReport,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct AdminKernelMetrics {
    pub non_paged_pool_bytes: Option<u64>,
    pub paged_pool_bytes: Option<u64>,
    pub commit_bytes: Option<u64>,
    pub commit_limit_bytes: Option<u64>,
    pub page_faults_per_sec: Option<u64>,
    pub context_switches_per_sec: Option<u64>,
    pub system_calls_per_sec: Option<u64>,
    pub interrupt_percent: Option<f64>,
    pub dpc_percent: Option<f64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct AdminDiskPerf {
    pub name: String,
    pub queue_length: f64,
    pub avg_read_ms: f64,
    pub avg_write_ms: f64,
    pub busy_percent: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct AdminSocketSummary {
    pub tcp_established: u64,
    pub tcp_listening: u64,
    pub tcp_time_wait: u64,
    pub tcp_total: u64,
    pub udp_endpoints: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct AdminGpuMetric {
    pub name: String,
    pub dedicated_used_bytes: u64,
    pub shared_used_bytes: u64,
    pub engine_percent: Option<f64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct AdminThermalZone {
    pub name: String,
    pub celsius: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct PrivilegedMetrics {
    pub collected_at_ms: u64,
    pub elevated_identity: String,
    pub kernel: AdminKernelMetrics,
    pub physical_disks: Vec<AdminDiskPerf>,
    pub sockets: AdminSocketSummary,
    pub thermal_zones: Vec<AdminThermalZone>,
    pub gpu_adapters: Vec<AdminGpuMetric>,
    pub notes: Vec<String>,
}

pub fn is_process_elevated() -> bool {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        const TOKEN_QUERY: u32 = 0x0008;
        const TOKEN_ELEVATION_CLASS: u32 = 20;
        #[repr(C)]
        struct TokenElevation {
            token_is_elevated: u32,
        }
        #[link(name = "advapi32")]
        extern "system" {
            fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
            fn GetTokenInformation(
                token: *mut c_void,
                info_class: u32,
                info: *mut c_void,
                len: u32,
                ret_len: *mut u32,
            ) -> i32;
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> *mut c_void;
            fn CloseHandle(handle: *mut c_void) -> i32;
        }
        let mut token: *mut c_void = std::ptr::null_mut();
        // SAFETY: `OpenProcessToken` opens the current process token and `CloseHandle` closes it.
        unsafe {
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return false;
            }
            let mut elev = TokenElevation { token_is_elevated: 0 };
            let mut returned = 0u32;
            let ok = GetTokenInformation(
                token,
                TOKEN_ELEVATION_CLASS,
                &mut elev as *mut _ as *mut c_void,
                std::mem::size_of::<TokenElevation>() as u32,
                &mut returned,
            );
            CloseHandle(token);
            ok != 0 && elev.token_is_elevated != 0
        }
    }
    #[cfg(unix)]
    {
        extern "C" {
            fn geteuid() -> u32;
        }
        // SAFETY: `geteuid` has no preconditions and returns the effective UID cleanly on all Unix targets.
        unsafe { geteuid() == 0 }
    }
    #[cfg(not(any(windows, unix)))]
    {
        false
    }
}

fn process_handles() -> u32 {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> *mut c_void;
            fn GetProcessHandleCount(process: *mut c_void, count: *mut u32) -> i32;
        }
        let mut count = 0u32;
        // SAFETY: `count` points to valid stack storage.
        unsafe {
            let _ = GetProcessHandleCount(GetCurrentProcess(), &mut count);
        }
        count
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_dir("/proc/self/fd").map(|d| d.count() as u32).unwrap_or(0)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        0
    }
}

fn process_threads() -> usize {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        // Count live threads belonging to the current process via Windows ToolHelp.
        let pid = std::process::id();
        #[repr(C)]
        #[allow(non_snake_case)]
        struct ThreadEntry32 {
            dwSize: u32,
            cntUsage: u32,
            th32ThreadID: u32,
            th32OwnerProcessID: u32,
            tpBasePri: i32,
            tpDeltaPri: i32,
            dwFlags: u32,
        }
        const TH32CS_SNAPTHREAD: u32 = 0x0000_0004;
        const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;
        #[link(name = "kernel32")]
        extern "system" {
            fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
            fn Thread32First(snap: *mut c_void, entry: *mut ThreadEntry32) -> i32;
            fn Thread32Next(snap: *mut c_void, entry: *mut ThreadEntry32) -> i32;
            fn CloseHandle(handle: *mut c_void) -> i32;
        }
        let mut n = 0usize;
        // SAFETY: ToolHelp snapshot handle is checked against `INVALID_HANDLE_VALUE` and closed.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snap != INVALID_HANDLE_VALUE {
                let mut entry = std::mem::zeroed::<ThreadEntry32>();
                entry.dwSize = std::mem::size_of::<ThreadEntry32>() as u32;
                if Thread32First(snap, &mut entry) != 0 {
                    loop {
                        if entry.th32OwnerProcessID == pid {
                            n += 1;
                        }
                        if Thread32Next(snap, &mut entry) == 0 {
                            break;
                        }
                    }
                }
                CloseHandle(snap);
            }
        }
        n
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_dir("/proc/self/task").map(|d| d.count()).unwrap_or(0)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        0
    }
}

fn spawn_rtt_probes(endpoints: Vec<(String, String, u16)>) {
    if endpoints.is_empty() || RTT_PROBING.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::Builder::new()
        .name("metrics-rtt".into())
        .spawn(move || {
            let mut results = Vec::new();
            for (url, host, port) in endpoints {
                if host.is_empty() || port == 0 {
                    continue;
                }
                let rtt = (host.as_str(), port)
                    .to_socket_addrs()
                    .ok()
                    .and_then(|mut addrs| addrs.next())
                    .and_then(|addr| {
                        let t0 = Instant::now();
                        TcpStream::connect_timeout(&addr, Duration::from_millis(800))
                            .ok()
                            .map(|_| t0.elapsed().as_secs_f64() * 1000.0)
                    });
                results.push((url, rtt));
            }
            let now = Instant::now();
            let mut g = sampler().lock();
            if !g.subscribers.is_empty() {
                for (url, rtt) in results {
                    g.rtt_cache.insert(url, (now, rtt));
                }
            }
            RTT_PROBING.store(false, Ordering::Release);
        })
        .ok();
}

#[tauri::command]
pub async fn metrics_set_active(client: String, active: bool) -> CmdResult<()> {
    set_active(&client, active);
    Ok(())
}

#[tauri::command]
pub async fn metrics_reset() -> CmdResult<()> {
    telemetry::reset();
    Ok(())
}

#[tauri::command]
pub async fn metrics_snapshot(state: State<'_, Shared>) -> CmdResult<MetricsSnapshot> {
    let st = state.inner().clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    st.pools.metrics().spawn(move || {
        let _ = tx.send(collect_snapshot(&st));
    });
    rx.await.map_err(|_| "Metrics sampler channel closed.".to_string())?
}

struct HardwareSample {
    os_name: String,
    kernel_version: String,
    uptime_secs: u64,
    load_avg: [f64; 3],
    cpu_percent: f32,
    per_core_cpu: Vec<f32>,
    cpu_freq_mhz: u64,
    physical_cores: usize,
    logical_cores: usize,
    mem_total: u64,
    mem_used: u64,
    mem_avail: u64,
    swap_total: u64,
    swap_used: u64,
    app_pid: u32,
    app_cpu_percent: f32,
    app_memory_bytes: u64,
    app_virtual_bytes: u64,
    app_threads: usize,
    app_handles: u32,
    app_disk_read_per_sec: f64,
    app_disk_write_per_sec: f64,
    app_disk_read_total: u64,
    app_disk_write_total: u64,
    net_rx_per_sec: f64,
    net_tx_per_sec: f64,
    net_total_rx: u64,
    net_total_tx: u64,
    interfaces: Vec<NetIfaceMetric>,
    disks_out: Vec<DiskVolumeMetric>,
    temps_out: Vec<TempMetric>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn sample_hardware(g: &mut SamplerState, now: Instant, dt: f64) -> CmdResult<HardwareSample> {
    let had_prev = g.last_sample.is_some();
    let hw = &mut g.hw;
    let do_slow = hw.last_slow_refresh.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(2));

    #[cfg(windows)]
    let (
        uptime_secs,
        load_avg,
        cpu_percent,
        per_core_cpu,
        cpu_freq_mhz,
        physical_cores,
        logical_cores,
        mem_total,
        mem_used,
        mem_avail,
        swap_total,
        swap_used,
        app_pid,
        app_cpu_percent,
        app_memory_bytes,
        app_virtual_bytes,
        disk_read_total,
        disk_write_total,
    ) = {
        let win_state = hw.win.get_or_insert_with(Default::default);
        let ws = win_hw::sample(win_state, now);
        (
            ws.uptime_secs,
            [0.0, 0.0, 0.0],
            ws.cpu_percent,
            ws.per_core_cpu,
            ws.cpu_freq_mhz,
            ws.logical_cores,
            ws.logical_cores,
            ws.mem_total,
            ws.mem_used,
            ws.mem_avail,
            ws.swap_total,
            ws.swap_used,
            ws.app_pid,
            ws.app_cpu_percent,
            ws.app_memory_bytes,
            ws.app_virtual_bytes,
            ws.app_disk_read_total,
            ws.app_disk_write_total,
        )
    };

    #[cfg(unix)]
    let (
        uptime_secs,
        load_avg,
        cpu_percent,
        per_core_cpu,
        cpu_freq_mhz,
        physical_cores,
        logical_cores,
        mem_total,
        mem_used,
        mem_avail,
        swap_total,
        swap_used,
        app_pid,
        app_cpu_percent,
        app_memory_bytes,
        app_virtual_bytes,
        disk_read_total,
        disk_write_total,
    ) = {
        let pid = sysinfo::get_current_pid().map_err(|e| e.to_string())?;
        let sys = hw.sys.get_or_insert_with(System::new);
        sys.refresh_memory();
        sys.refresh_cpu_usage();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory().with_disk_usage(),
        );
        let p = sys.process(pid).ok_or("Could not inspect current process.")?;
        let proc_disk = p.disk_usage();
        let per_core: Vec<f32> = sys.cpus().iter().map(|c| c.cpu_usage()).collect();
        let mem_t = sys.total_memory();
        let mem_a = sys.available_memory();
        let load = System::load_average();
        (
            System::uptime(),
            [load.one, load.five, load.fifteen],
            sys.global_cpu_usage(),
            per_core.clone(),
            sys.cpus().first().map(|c| c.frequency()).unwrap_or(0),
            sys.physical_core_count().unwrap_or(per_core.len().max(1)),
            per_core.len().max(1),
            mem_t,
            mem_t.saturating_sub(mem_a),
            mem_a,
            sys.total_swap(),
            sys.used_swap(),
            pid.as_u32(),
            p.cpu_usage(),
            p.memory(),
            p.virtual_memory(),
            proc_disk.total_read_bytes,
            proc_disk.total_written_bytes,
        )
    };

    let net_due = hw.last_net_refresh.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(90));
    if net_due {
        let net_dt = hw.last_net_refresh.map(|t| now.saturating_duration_since(t).as_secs_f64()).unwrap_or(0.0);
        let networks = hw.networks.get_or_insert_with(Networks::new_with_refreshed_list);
        networks.refresh(false);
        let mut net_total_rx = 0u64;
        let mut net_total_tx = 0u64;
        let mut interfaces = Vec::new();
        for (name, data) in networks.iter() {
            let rx_t = data.total_received();
            let tx_t = data.total_transmitted();
            net_total_rx = net_total_rx.saturating_add(rx_t);
            net_total_tx = net_total_tx.saturating_add(tx_t);
            let (rx_rate, tx_rate) = if net_dt > 0.01 {
                (data.received() as f64 / net_dt, data.transmitted() as f64 / net_dt)
            } else {
                (0.0, 0.0)
            };
            if rx_t > 0 || tx_t > 0 || rx_rate > 0.0 || tx_rate > 0.0 {
                interfaces.push(NetIfaceMetric {
                    name: name.clone(),
                    rx_per_sec: rx_rate,
                    tx_per_sec: tx_rate,
                    total_rx: rx_t,
                    total_tx: tx_t,
                    packets_rx: data.total_packets_received(),
                    packets_tx: data.total_packets_transmitted(),
                    errors_rx: data.total_errors_on_received(),
                    errors_tx: data.total_errors_on_transmitted(),
                });
            }
        }
        interfaces.sort_by(|a, b| (b.rx_per_sec + b.tx_per_sec).total_cmp(&(a.rx_per_sec + a.tx_per_sec)).then_with(|| a.name.cmp(&b.name)));

        hw.cached_net_rx_per_sec = if net_dt > 0.01 && hw.last_net_refresh.is_some() {
            net_total_rx.saturating_sub(hw.last_net_rx) as f64 / net_dt
        } else {
            0.0
        };
        hw.cached_net_tx_per_sec = if net_dt > 0.01 && hw.last_net_refresh.is_some() {
            net_total_tx.saturating_sub(hw.last_net_tx) as f64 / net_dt
        } else {
            0.0
        };
        hw.last_net_rx = net_total_rx;
        hw.last_net_tx = net_total_tx;
        hw.cached_net_total_rx = net_total_rx;
        hw.cached_net_total_tx = net_total_tx;
        hw.cached_interfaces = interfaces;
        hw.last_net_refresh = Some(now);
    }

    let net_rx_per_sec = hw.cached_net_rx_per_sec;
    let net_tx_per_sec = hw.cached_net_tx_per_sec;
    let net_total_rx = hw.cached_net_total_rx;
    let net_total_tx = hw.cached_net_total_tx;
    let interfaces = hw.cached_interfaces.clone();

    let app_disk_read_per_sec = if dt > 0.002 && had_prev {
        disk_read_total.saturating_sub(hw.last_disk_read) as f64 / dt
    } else {
        0.0
    };
    let app_disk_write_per_sec = if dt > 0.002 && had_prev {
        disk_write_total.saturating_sub(hw.last_disk_write) as f64 / dt
    } else {
        0.0
    };

    if do_slow {
        hw.cached_threads = process_threads();
        hw.cached_handles = process_handles();
        // Keep slow hardware/disk probes off the critical sampler lock when previously sampled within 6s.
        let disk_due = hw.disks.is_none() || hw.last_slow_refresh.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(6));
        if disk_due {
            let disks = hw.disks.get_or_insert_with(Disks::new_with_refreshed_list);
            disks.refresh(false);
            hw.cached_disks = disks
                .iter()
                .map(|d| DiskVolumeMetric {
                    name: d.name().to_string_lossy().into_owned(),
                    mount: d.mount_point().to_string_lossy().into_owned(),
                    fs: d.file_system().to_string_lossy().into_owned(),
                    kind: format!("{:?}", d.kind()),
                    total_bytes: d.total_space(),
                    available_bytes: d.available_space(),
                    read_only: d.is_read_only(),
                })
                .collect();
        }

        #[cfg(unix)]
        {
            let comps = hw.components.get_or_insert_with(Components::new_with_refreshed_list);
            comps.refresh(true);
            hw.cached_temps = comps
                .iter()
                .filter_map(|c| {
                    let t = c.temperature()?;
                    Some(TempMetric {
                        label: c.label().to_string(),
                        celsius: t,
                        max_celsius: c.max(),
                        critical_celsius: c.critical(),
                    })
                })
                .collect();
        }
        hw.last_slow_refresh = Some(now);
    }

    hw.last_disk_read = disk_read_total;
    hw.last_disk_write = disk_write_total;

    let (os_name, kernel_version) = cached_static_sys_info();
    Ok(HardwareSample {
        os_name: os_name.to_string(),
        kernel_version: kernel_version.to_string(),
        uptime_secs,
        load_avg,
        cpu_percent,
        per_core_cpu,
        cpu_freq_mhz,
        physical_cores,
        logical_cores,
        mem_total,
        mem_used,
        mem_avail,
        swap_total,
        swap_used,
        app_pid,
        app_cpu_percent,
        app_memory_bytes,
        app_virtual_bytes,
        app_threads: hw.cached_threads,
        app_handles: hw.cached_handles,
        app_disk_read_per_sec,
        app_disk_write_per_sec,
        app_disk_read_total: disk_read_total,
        app_disk_write_total: disk_write_total,
        net_rx_per_sec,
        net_tx_per_sec,
        net_total_rx,
        net_total_tx,
        interfaces,
        disks_out: hw.cached_disks.clone(),
        temps_out: hw.cached_temps.clone(),
    })
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn sample_hardware(_g: &mut SamplerState, _now: Instant, _dt: f64) -> CmdResult<HardwareSample> {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let (os_name, kernel_version) = cached_static_sys_info();
    Ok(HardwareSample {
        os_name: os_name.to_string(),
        kernel_version: kernel_version.to_string(),
        uptime_secs: 0,
        load_avg: [0.0, 0.0, 0.0],
        cpu_percent: 0.0,
        per_core_cpu: Vec::new(),
        cpu_freq_mhz: 0,
        physical_cores: cores,
        logical_cores: cores,
        mem_total: 0,
        mem_used: 0,
        mem_avail: 0,
        swap_total: 0,
        swap_used: 0,
        app_pid: std::process::id(),
        app_cpu_percent: 0.0,
        app_memory_bytes: 0,
        app_virtual_bytes: 0,
        app_threads: process_threads(),
        app_handles: process_handles(),
        app_disk_read_per_sec: 0.0,
        app_disk_write_per_sec: 0.0,
        app_disk_read_total: 0,
        app_disk_write_total: 0,
        net_rx_per_sec: 0.0,
        net_tx_per_sec: 0.0,
        net_total_rx: 0,
        net_total_tx: 0,
        interfaces: Vec::new(),
        disks_out: Vec::new(),
        temps_out: Vec::new(),
    })
}

fn collect_snapshot(st: &Shared) -> CmdResult<MetricsSnapshot> {
    let mut g = sampler().lock();
    if g.subscribers.is_empty() {
        // If invoked directly (e.g. initial open), ensure active tracking is enabled.
        g.subscribers.insert("default".into());
        telemetry::set_active(true);
    }

    let now = Instant::now();
    let dt = g.last_sample.map(|t| now.saturating_duration_since(t).as_secs_f64()).unwrap_or(0.0);
    let hw = sample_hardware(&mut g, now, dt)?;

    let (remote_read_total, remote_write_total) = telemetry::remote_io_totals();
    let remote_read_per_sec = if dt > 0.002 && g.last_sample.is_some() {
        remote_read_total.saturating_sub(g.last_remote_read) as f64 / dt
    } else {
        0.0
    };
    let remote_write_per_sec = if dt > 0.002 && g.last_sample.is_some() {
        remote_write_total.saturating_sub(g.last_remote_write) as f64 / dt
    } else {
        0.0
    };

    g.last_sample = Some(now);
    g.last_remote_read = remote_read_total;
    g.last_remote_write = remote_write_total;

    // Remote endpoint inspection + background RTT probe scheduling
    let raw_remotes: Vec<(String, String, u16, usize)> = {
        let map = st.remotes.lock();
        map.values().map(|r| r.summary()).collect()
    };
    let mut stale_endpoints = Vec::new();
    let mut remotes_out = Vec::new();
    for (url, host, port, idle) in &raw_remotes {
        let cached = g.rtt_cache.get(url);
        let rtt_ms = cached.and_then(|(_, ms)| *ms);
        if cached.is_none_or(|(at, _)| now.saturating_duration_since(*at) >= Duration::from_secs(3)) {
            stale_endpoints.push((url.clone(), host.clone(), *port));
        }
        remotes_out.push(RemoteEndpointMetric {
            url: url.clone(),
            host: host.clone(),
            port: *port,
            idle_connections: *idle,
            rtt_ms,
        });
    }
    drop(g);
    spawn_rtt_probes(stale_endpoints);

    let (index_entries, index_memory_bytes) = {
        let idx = st.index.read();
        (idx.len(), idx.memory_bytes())
    };
    let index_state = st.index_status.lock().state.clone();
    let (listings_cached, listings_memory_bytes) = {
        let l = st.listings.lock();
        (l.len(), l.memory_bytes())
    };
    let (folder_sizes_cached, folder_sizes_memory_bytes) = {
        let f = st.folder_sizes.lock();
        let fs = st.folder_stats_cache.lock();
        (f.len().saturating_add(fs.len()), f.memory_bytes().saturating_add(fs.memory_bytes()))
    };
    let budget = st.budget.read().clone();
    let thumb_sem = st.thumb_permits.read().clone();
    let slow_sem = st.slow_thumb_permits.read().clone();
    let thumb_workers_total = budget.thumb_threads.max(1);
    let slow_workers_total = budget.slow_thumb_threads.max(1);
    let thumb_workers_busy = thumb_workers_total.saturating_sub(thumb_sem.available_permits());
    let slow_workers_busy = slow_workers_total.saturating_sub(slow_sem.available_permits());

    let watched_dirs: usize = st.watch_sets.lock().values().map(|v| v.len()).sum();
    #[cfg(desktop)]
    let open_terminals = st.terminal.active_ssh_count();
    #[cfg(not(desktop))]
    let open_terminals = 0usize;

    let sampled_at_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);

    Ok(MetricsSnapshot {
        sampled_at_ms,
        is_elevated: is_process_elevated(),
        can_elevate: cfg!(desktop),
        os_name: hw.os_name,
        kernel_version: hw.kernel_version,
        uptime_secs: hw.uptime_secs,
        load_avg: hw.load_avg,
        cpu_percent: hw.cpu_percent,
        per_core_cpu: hw.per_core_cpu,
        cpu_freq_mhz: hw.cpu_freq_mhz,
        physical_cores: hw.physical_cores,
        logical_cores: hw.logical_cores,
        memory_total_bytes: hw.mem_total,
        memory_used_bytes: hw.mem_used,
        memory_available_bytes: hw.mem_avail,
        swap_total_bytes: hw.swap_total,
        swap_used_bytes: hw.swap_used,
        app_pid: hw.app_pid,
        app_uptime_secs: st.started.elapsed().as_secs(),
        app_cpu_percent: hw.app_cpu_percent,
        app_memory_bytes: hw.app_memory_bytes,
        app_virtual_bytes: hw.app_virtual_bytes,
        app_threads: hw.app_threads,
        app_handles: hw.app_handles,
        app_disk_read_per_sec: hw.app_disk_read_per_sec,
        app_disk_write_per_sec: hw.app_disk_write_per_sec,
        app_disk_read_total: hw.app_disk_read_total,
        app_disk_write_total: hw.app_disk_write_total,
        net_rx_per_sec: hw.net_rx_per_sec,
        net_tx_per_sec: hw.net_tx_per_sec,
        net_total_rx: hw.net_total_rx,
        net_total_tx: hw.net_total_tx,
        interfaces: hw.interfaces,
        remote_read_per_sec,
        remote_write_per_sec,
        remote_read_total,
        remote_write_total,
        remotes: remotes_out,
        index_entries,
        index_memory_bytes,
        index_state,
        listings_cached,
        listings_memory_bytes,
        folder_sizes_cached,
        folder_sizes_memory_bytes,
        active_transfers: st.transfers.lock().len(),
        active_deletes: st.deletes.lock().len(),
        active_analyses: st.analyses.lock().len(),
        active_shares: st.shares.list().len(),
        watched_dirs,
        open_terminals,
        thumb_workers_busy,
        thumb_workers_total,
        slow_workers_busy,
        slow_workers_total,
        disks: hw.disks_out,
        temperatures: hw.temps_out,
        telemetry: telemetry::snapshot(),
    })
}

#[tauri::command]
pub async fn metrics_collect_admin(state: State<'_, Shared>) -> CmdResult<PrivilegedMetrics> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if is_process_elevated() {
            return Ok(collect_admin_now());
        }
        std::fs::create_dir_all(&st.paths.scratch).map_err(|e| e.to_string())?;
        let out = st.paths.scratch.join(format!("admin-metrics-{}.json", st.next_id.fetch_add(1, Ordering::Relaxed)));
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let args = vec!["--admin-metrics".to_string(), out.to_string_lossy().into_owned()];
        let res = platform::run_elevated(&exe, &args).map_err(|e| e.to_string())?;
        let text = std::fs::read_to_string(&out).unwrap_or_default();
        let _ = std::fs::remove_file(&out);
        if matches!(res, platform::Elevation::Declined) {
            return Err("Administrator permission was not given.".to_string());
        }
        if text.trim().is_empty() {
            return Err("Privileged telemetry helper returned no data.".to_string());
        }
        serde_json::from_str(&text).map_err(|e| format!("Could not read privileged metrics: {e}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Entrypoint for headless `--admin-metrics <out.json>` helper.
pub fn admin_helper_main(args: &[String]) -> i32 {
    let Some(i) = args.iter().position(|a| a == "--admin-metrics") else { return 2 };
    let Some(out_path) = args.get(i + 1) else { return 2 };
    let data = collect_admin_now();
    match serde_json::to_vec(&data).ok().and_then(|b| std::fs::write(out_path, b).ok()) {
        Some(()) => 0,
        None => 1,
    }
}

fn collect_admin_now() -> PrivilegedMetrics {
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let mut out = PrivilegedMetrics {
        collected_at_ms: now_ms,
        elevated_identity: if is_process_elevated() { "Administrator / root".into() } else { "Standard".into() },
        ..Default::default()
    };

    #[cfg(windows)]
    {
        const SCRIPT: &str = r#"[Console]::OutputEncoding=[System.Text.Encoding]::UTF8
$ErrorActionPreference='SilentlyContinue'
$mem = Get-CimInstance Win32_PerfFormattedData_PerfOS_Memory | Select-Object -First 1 PoolNonpagedBytes,PoolPagedBytes,CommittedBytes,CommitLimit,PageFaultsPersec
$sys = Get-CimInstance Win32_PerfFormattedData_PerfOS_System | Select-Object -First 1 ContextSwitchesPersec,SystemCallsPersec
$cpu = Get-CimInstance Win32_PerfFormattedData_PerfOS_Processor -Filter "Name='_Total'" | Select-Object -First 1 PercentInterruptTime,PercentDPCTime
$disks = @(Get-CimInstance Win32_PerfFormattedData_PerfDisk_PhysicalDisk | Where-Object { $_.Name -ne '_Total' } | ForEach-Object {
  [pscustomobject]@{ name=$_.Name; queueLength=[double]$_.CurrentDiskQueueLength; avgReadMs=([double]$_.AvgDisksecPerRead)*1000.0; avgWriteMs=([double]$_.AvgDisksecPerWrite)*1000.0; busyPercent=[double]$_.PercentDiskTime }
})
$zones = @(Get-CimInstance -Namespace root\WMI MSAcpi_ThermalZoneTemperature | ForEach-Object {
  [pscustomobject]@{ name=$_.InstanceName; celsius=([double]$_.CurrentTemperature / 10.0) - 273.15 }
})
$tcp = @(Get-NetTCPConnection)
$udp = @(Get-NetUDPEndpoint)
$gpuMem = @(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUAdapterMemory)
$gpuEng = @(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine)
$gpus = @($gpuMem | ForEach-Object {
  [pscustomobject]@{ name=$_.Name; dedicatedUsedBytes=[uint64]$_.DedicatedUsage; sharedUsedBytes=[uint64]$_.SharedUsage; enginePercent=($gpuEng | Measure-Object -Property UtilizationPercentage -Sum).Sum }
})
[pscustomobject]@{
  kernel=@{
    nonPagedPoolBytes=$mem.PoolNonpagedBytes; pagedPoolBytes=$mem.PoolPagedBytes;
    commitBytes=$mem.CommittedBytes; commitLimitBytes=$mem.CommitLimit;
    pageFaultsPerSec=$mem.PageFaultsPersec; contextSwitchesPerSec=$sys.ContextSwitchesPersec;
    systemCallsPerSec=$sys.SystemCallsPersec; interruptPercent=$cpu.PercentInterruptTime; dpcPercent=$cpu.PercentDPCTime
  };
  physicalDisks=$disks;
  thermalZones=$zones;
  sockets=@{
    tcpEstablished=@($tcp | Where-Object { $_.State -eq 'Established' }).Count;
    tcpListening=@($tcp | Where-Object { $_.State -eq 'Listen' }).Count;
    tcpTimeWait=@($tcp | Where-Object { $_.State -eq 'TimeWait' }).Count;
    tcpTotal=$tcp.Count;
    udpEndpoints=$udp.Count
  };
  gpuAdapters=$gpus
} | ConvertTo-Json -Depth 5 -Compress"#;
        let mut cmd = std::process::Command::new("powershell");
        fast_core::proc::quiet(&mut cmd);
        cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", SCRIPT]);
        if let Ok(o) = cmd.output() {
            if o.status.success() {
                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&o.stdout) {
                    if let Ok(k) = serde_json::from_value(v["kernel"].clone()) {
                        out.kernel = k;
                    }
                    if let Ok(d) = serde_json::from_value(v["physicalDisks"].clone()) {
                        out.physical_disks = d;
                    }
                    if let Ok(z) = serde_json::from_value(v["thermalZones"].clone()) {
                        out.thermal_zones = z;
                    }
                    if let Ok(s) = serde_json::from_value(v["sockets"].clone()) {
                        out.sockets = s;
                    }
                    if let Ok(g) = serde_json::from_value(v["gpuAdapters"].clone()) {
                        out.gpu_adapters = g;
                    }
                }
            }
        }
        out.notes.push("Collected with Windows Administrator WMI/CIM kernel & physical disk counters.".into());
    }

    #[cfg(unix)]
    {
        if let Ok(mem) = std::fs::read_to_string("/proc/meminfo") {
            let mut slab = None;
            let mut commit = None;
            let mut limit = None;
            for line in mem.lines() {
                let mut parts = line.split_whitespace();
                let key = parts.next().unwrap_or("");
                let kb = parts.next().and_then(|v| v.parse::<u64>().ok()).map(|n| n * 1024);
                match key {
                    "Slab:" => slab = kb,
                    "Committed_AS:" => commit = kb,
                    "CommitLimit:" => limit = kb,
                    _ => {}
                }
            }
            out.kernel.non_paged_pool_bytes = slab;
            out.kernel.commit_bytes = commit;
            out.kernel.commit_limit_bytes = limit;
        }
        if let Ok(stat) = std::fs::read_to_string("/proc/stat") {
            for line in stat.lines() {
                if let Some(n) = line.strip_prefix("ctxt ").and_then(|v| v.trim().parse::<u64>().ok()) {
                    out.kernel.context_switches_per_sec = Some(n);
                }
            }
        }
        out.notes.push("Collected with elevated Unix privileges.".into());
    }

    out
}

/// Write a single metrics snapshot or append a JSON/CSV log line safely into `folder`.
#[tauri::command]
pub async fn metrics_save_file(state: State<'_, Shared>, folder: String, filename: String, content: String, append: bool) -> CmdResult<String> {
    let _ = state;
    tauri::async_runtime::spawn_blocking(move || save_metrics_file_sync(&folder, &filename, &content, append))
        .await
        .map_err(|e| e.to_string())?
}

pub fn save_metrics_file_sync(folder: &str, filename: &str, content: &str, append: bool) -> CmdResult<String> {
    let dir = Path::new(folder.trim());
    if dir.as_os_str().is_empty() {
        return Err("Choose a folder first.".into());
    }
    if !dir.exists() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Could not open folder '{}': {e}", dir.display()))?;
    }
    if !dir.is_dir() {
        return Err(format!("'{}' is not a folder.", dir.display()));
    }
    let trimmed = filename.trim();
    let leaf = Path::new(trimmed)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| "Invalid metrics log filename.".to_string())?;
    if leaf.is_empty() || leaf == "." || leaf == ".." {
        return Err("Invalid metrics log filename.".into());
    }
    let clean = fast_core::remote::safe_name(&leaf);
    let clean_s = clean.to_string_lossy();
    if clean_s.is_empty() || clean_s == "." || clean_s == ".." {
        return Err("Invalid metrics log filename.".into());
    }
    let target = dir.join(clean);
    if append {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&target)
            .map_err(|e| format!("Could not write metrics log '{}': {e}", target.display()))?;
        f.write_all(content.as_bytes()).map_err(|e| format!("Could not write metrics log: {e}"))?;
    } else {
        std::fs::write(&target, content.as_bytes()).map_err(|e| format!("Could not save metrics file '{}': {e}", target.display()))?;
    }
    Ok(target.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_appends_metrics_logs_in_chosen_folder() {
        let dir = tempfile::tempdir().unwrap();
        let path = save_metrics_file_sync(&dir.path().to_string_lossy(), "session.jsonl", "{\"a\":1}\n", true).unwrap();
        save_metrics_file_sync(&dir.path().to_string_lossy(), "../session.jsonl", "{\"a\":2}\n", true).unwrap();
        let body = std::fs::read_to_string(&path).unwrap();
        assert!(body.contains("{\"a\":1}"));
        assert!(body.contains("{\"a\":2}"));
        assert_eq!(Path::new(&path).parent().unwrap(), dir.path());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn sampler_only_tracks_current_process_and_clears_on_close() {
        set_active("test-mem", true);
        {
            let mut g = sampler().lock();
            let hw = sample_hardware(&mut g, Instant::now(), 0.1).unwrap();
            #[cfg(unix)]
            assert_eq!(g.hw.sys.as_ref().unwrap().processes().len(), 1);
            assert!(hw.app_memory_bytes > 0);
            assert!(hw.app_memory_bytes < 150 * 1024 * 1024, "unexpectedly high test process RSS: {}", hw.app_memory_bytes);
        }
        set_active("test-mem", false);
        #[cfg(windows)]
        assert!(sampler().lock().hw.win.is_none());
        #[cfg(unix)]
        assert!(sampler().lock().hw.sys.is_none());
    }

    #[test]
    fn run_helper_routes_admin_metrics_flag_and_writes_json() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("admin-test.json");
        let code = crate::run_helper(&[
            "fast-file-explorer".into(),
            "--admin-metrics".into(),
            out.to_string_lossy().into_owned(),
        ]);
        assert_eq!(code, 0);
        let raw = std::fs::read_to_string(&out).unwrap();
        let parsed: PrivilegedMetrics = serde_json::from_str(&raw).unwrap();
        assert!(parsed.collected_at_ms > 0);
    }

    #[test]
    fn metrics_file_sync_rejects_empty_and_dot_filenames_and_flattens_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        for bad in ["", ".", "..", "///"] {
            assert!(
                save_metrics_file_sync(&root, bad, "x", false).is_err(),
                "must reject invalid metrics filename {bad:?}"
            );
        }
        let saved = save_metrics_file_sync(&root, "../../../outside/report.jsonl", "line1\n", false).unwrap();
        assert_eq!(Path::new(&saved).parent().unwrap(), dir.path());
        assert_eq!(std::fs::read_to_string(&saved).unwrap(), "line1\n");
    }
}
