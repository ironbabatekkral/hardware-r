use crate::fans;
use crate::nvml::Nvml;
use crate::settings::{read_dword, read_string, wide};
use std::collections::HashMap;
use std::ffi::c_void;
use std::time::{Duration, Instant};
use windows::Wdk::Graphics::Direct3D::*;
use windows::Wdk::System::SystemInformation::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
};
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::*;
use windows::Win32::System::Performance::*;
use windows::Win32::System::Power::{
    CallNtPowerInformation, SYSTEM_BATTERY_STATE, SystemBatteryState,
};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::core::{HSTRING, PCWSTR, w};

pub const HISTORY: usize = 60;
const VOLUME_RESCAN_SECS: u64 = 10;
/// Each reading interrupts the BIOS, and fans change slowly.
const FAN_SECS: u64 = 3;
const FAN_ATTEMPTS: u32 = 3;
/// HP firmware may drop fan settings that are not renewed within two minutes.
const FAN_RENEW_SECS: u64 = 60;

/// One value per sampling interval, oldest first. NaN marks values not measured yet.
#[derive(Clone, Copy)]
pub struct History(pub [f32; HISTORY]);

impl Default for History {
    fn default() -> Self {
        Self([f32::NAN; HISTORY])
    }
}

impl History {
    fn push(&mut self, value: f32) {
        self.0.copy_within(1.., 0);
        self.0[HISTORY - 1] = value;
    }

    pub fn max(&self) -> f32 {
        self.0.iter().copied().fold(0.0, f32::max)
    }
}

#[derive(Clone, Default)]
pub struct Cpu {
    pub name: String,
    pub load: f32,
    pub cores: Vec<f32>,
    pub mhz: Option<f32>,
    pub temp: Option<f32>,
    pub processes: u32,
    pub threads: u32,
    pub history: History,
}

#[derive(Clone, Default)]
pub struct Memory {
    pub load: f32,
    pub used: u64,
    pub total: u64,
    pub history: History,
    /// Commit charge: what programs reserved across RAM and the page file.
    pub virtual_load: f32,
    pub virtual_used: u64,
    pub virtual_total: u64,
    pub virtual_history: History,
}

#[derive(Clone, Default)]
pub struct Gpu {
    pub name: String,
    pub load: f32,
    pub temp: Option<f32>,
    pub watts: Option<f32>,
    pub mhz: Option<u32>,
    pub memory_used: u64,
    pub memory_total: u64,
    pub asleep: bool,
    pub history: History,
    luid: u64,
    /// NVML device index, set for NVIDIA adapters only.
    nvidia: Option<u32>,
}

impl Gpu {
    /// Shares the processor's die, judged by its small dedicated memory.
    pub fn integrated(&self) -> bool {
        self.nvidia.is_none() && self.memory_total < 2 << 30
    }
}

#[derive(Clone, Default)]
pub struct Disk {
    pub model: String,
    pub letters: String,
    pub load: f32,
    pub read: f64,
    pub write: f64,
    pub free: u64,
    pub total: u64,
    pub temp: Option<f32>,
    pub history: History,
}

#[derive(Clone, Default)]
pub struct Network {
    pub name: String,
    pub down: f64,
    pub up: f64,
    pub history: History,
}

#[derive(Clone, Default)]
pub struct Battery {
    pub percent: f32,
    pub on_ac: bool,
    pub charging: bool,
    pub watts: Option<f32>,
    pub minutes_left: Option<u32>,
}

#[derive(Clone, Default)]
pub struct Fans {
    pub cpu: u32,
    pub gpu: u32,
    /// Held at full speed, by this program or another one.
    pub max: bool,
    /// Full speed was switched on because of the temperature.
    pub guarded: bool,
    pub error: Option<String>,
    pub history: History,
}

#[derive(Clone, Default)]
pub struct App {
    pub name: String,
    pub count: u32,
    pub cpu: f32,
    pub memory: u64,
    pub gpu: f32,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub cpu: Cpu,
    pub memory: Memory,
    pub gpus: Vec<Gpu>,
    pub disks: Vec<Disk>,
    pub network: Option<Network>,
    pub battery: Option<Battery>,
    /// Set only when running as administrator on a supported laptop.
    pub fans: Option<Fans>,
    pub apps: Vec<App>,
}

/// Cumulative (idle, total) time per logical processor, in 100 ns units.
#[derive(Default)]
pub struct CpuTimes(Vec<(i64, i64)>);

impl CpuTimes {
    /// Replaces the stored times and returns each core's load since the last call.
    pub fn update(&mut self) -> Vec<f32> {
        #[repr(C)]
        #[derive(Clone, Copy, Default)]
        struct Times {
            idle: i64,
            kernel: i64,
            user: i64,
            dpc: i64,
            interrupt: i64,
            interrupts: u32,
        }
        let mut raw = [Times::default(); 64];
        let mut size = 0u32;
        let status = unsafe {
            NtQuerySystemInformation(
                SystemProcessorPerformanceInformation,
                raw.as_mut_ptr() as *mut c_void,
                size_of_val(&raw) as u32,
                &mut size,
            )
        };
        if status.is_err() {
            return Vec::new();
        }
        // Kernel time already includes idle time.
        let now: Vec<_> = raw[..size as usize / size_of::<Times>()]
            .iter()
            .map(|t| (t.idle, t.kernel + t.user))
            .collect();
        let loads = now
            .iter()
            .zip(&self.0)
            .map(|(now, old)| {
                let total = (now.1 - old.1) as f32;
                let idle = (now.0 - old.0) as f32;
                if total > 0.0 {
                    ((1.0 - idle / total) * 100.0).clamp(0.0, 100.0)
                } else {
                    0.0
                }
            })
            .collect();
        self.0 = now;
        loads
    }
}

pub fn mean(values: &[f32]) -> f32 {
    values.iter().sum::<f32>() / values.len().max(1) as f32
}

pub fn memory_status() -> MEMORYSTATUSEX {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe {
        let _ = GlobalMemoryStatusEx(&mut status);
    }
    status
}

struct DiskHandle {
    handle: HANDLE,
    number: u32,
    previous: Option<DISK_PERFORMANCE>,
    info: Disk,
}

struct Counters {
    query: PDH_HQUERY,
    gpu_engine: PDH_HCOUNTER,
    gpu_memory: PDH_HCOUNTER,
    cpu_performance: PDH_HCOUNTER,
    buffer: Vec<u64>,
}

pub struct Sampler {
    interval: Duration,
    measure_power: bool,
    last: Option<Instant>,
    last_volume_scan: Option<Instant>,
    base_mhz: Option<u32>,
    cpu_times: CpuTimes,
    counters: Counters,
    nvml: Option<Nvml>,
    fans: Option<fans::Fans>,
    fan_failures: u32,
    last_fans: Option<Instant>,
    /// When this program last asked for full speed. None once it no longer applies.
    fans_held: Option<Instant>,
    heat_guard: fans::HeatGuard,
    disks: Vec<DiskHandle>,
    network_totals: Option<(String, u64, u64)>,
    process_times: HashMap<(usize, i64), i64>,
    process_buffer: Vec<u64>,
    state: Snapshot,
}

// Every handle in here is process-wide; the sampler moves between executor
// threads but is only ever used by one at a time.
unsafe impl Send for Sampler {}

impl Sampler {
    pub fn new() -> Self {
        let cpu_key = w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0");
        let name =
            read_string(HKEY_LOCAL_MACHINE, cpu_key, w!("ProcessorNameString")).unwrap_or_default();
        let name = name.split(" with ").next().unwrap_or_default().trim();
        let mut sampler = Self {
            interval: Duration::ZERO,
            measure_power: false,
            last: None,
            last_volume_scan: None,
            base_mhz: read_dword(HKEY_LOCAL_MACHINE, cpu_key, w!("~MHz")),
            cpu_times: CpuTimes::default(),
            counters: Counters::open(),
            nvml: None,
            fans: None,
            fan_failures: 0,
            last_fans: None,
            fans_held: None,
            heat_guard: Default::default(),
            disks: Vec::new(),
            network_totals: None,
            process_times: HashMap::new(),
            process_buffer: vec![0; 64 * 1024],
            state: Snapshot {
                cpu: Cpu {
                    name: name.to_string(),
                    ..Default::default()
                },
                gpus: list_gpus(),
                ..Default::default()
            },
        };
        if crate::admin::is_elevated() && fans::supported() {
            let mut state = Fans::default();
            match fans::Fans::open() {
                Ok(fans) => sampler.fans = Some(fans),
                Err(error) => state.error = Some(error.message()),
            }
            sampler.state.fans = Some(state);
        }
        sampler.measure();
        sampler
    }

    pub fn sample(
        &mut self,
        interval: Duration,
        measure_power: bool,
        fan_limit: Option<f32>,
    ) -> Snapshot {
        self.measure_power = measure_power;
        if self.interval != interval {
            self.interval = interval;
            self.reset_histories();
        }
        self.measure();
        self.guard_heat(fan_limit);
        self.state.clone()
    }

    fn measure(&mut self) {
        let now = Instant::now();
        let first = self.last.is_none();
        let elapsed = self
            .last
            .map_or(1.0, |t| (now - t).as_secs_f64())
            .max(0.001);
        self.last = Some(now);
        if elapsed > self.interval.as_secs_f64() + 3.0 {
            self.reset_histories();
        }

        self.measure_battery();
        self.measure_cpu();
        self.measure_memory();
        let gpu_by_pid = self.measure_gpus(first);
        self.measure_disks(now);
        self.measure_fans(now);
        self.measure_network(elapsed);
        self.measure_processes(elapsed, &gpu_by_pid);

        if !first {
            self.record_histories();
        }
    }

    /// After sleep or a minimized period the gap would be drawn as if it were
    /// one interval long, so the traces start over instead.
    fn reset_histories(&mut self) {
        let s = &mut self.state;
        s.cpu.history = History::default();
        s.memory.history = History::default();
        s.memory.virtual_history = History::default();
        s.gpus
            .iter_mut()
            .for_each(|g| g.history = History::default());
        self.disks
            .iter_mut()
            .for_each(|d| d.info.history = History::default());
        if let Some(n) = &mut s.network {
            n.history = History::default();
        }
        if let Some(f) = &mut s.fans {
            f.history = History::default();
        }
    }

    fn record_histories(&mut self) {
        let s = &mut self.state;
        s.cpu.history.push(s.cpu.load);
        s.memory.history.push(s.memory.load);
        s.memory.virtual_history.push(s.memory.virtual_load);
        for gpu in &mut s.gpus {
            gpu.history.push(gpu.load);
        }
        for disk in &mut self.disks {
            disk.info
                .history
                .push((disk.info.read + disk.info.write) as f32);
        }
        s.disks = self.disks.iter().map(|d| d.info.clone()).collect();
        if let Some(n) = &mut s.network {
            n.history.push((n.down + n.up) as f32);
        }
        if let Some(f) = &mut s.fans {
            f.history.push(f.cpu.max(f.gpu) as f32);
        }
    }

    /// The part that must go on while the window is minimized.
    pub fn watch_fans(&mut self, limit: Option<f32>) {
        if self.fans.is_none() {
            return;
        }
        for gpu in self.state.gpus.iter_mut().filter(|g| !g.asleep) {
            gpu.temp = adapter_sensors(gpu.luid).0;
        }
        self.measure_fans(Instant::now());
        self.guard_heat(limit);
    }

    /// The integrated GPU's sensor also stands for the CPU, see `measure_gpus`.
    fn guard_heat(&mut self, limit: Option<f32>) {
        if self.fans.is_none() {
            return;
        }
        let hottest = self
            .state
            .gpus
            .iter()
            .filter_map(|g| g.temp)
            .reduce(f32::max);
        let max = self.state.fans.as_ref().is_some_and(|f| f.max);
        if self.heat_guard.active && !max {
            // Another program took the fans back. Start over if it is still hot.
            self.heat_guard = Default::default();
        }
        // Full speed picked by hand is not the guard's to end.
        if !self.heat_guard.active && (max || limit.is_none()) {
            return;
        }
        if let Some(on) = self.heat_guard.step(hottest, limit, Instant::now()) {
            self.switch_fans(on);
            self.last_fans = None;
            self.measure_fans(Instant::now());
        }
        if let Some(state) = &mut self.state.fans {
            state.guarded = self.heat_guard.active;
        }
    }

    /// A choice made by hand, which also ends the guard's turn.
    pub fn set_fans_max(&mut self, on: bool) {
        self.heat_guard = Default::default();
        if let Some(state) = &mut self.state.fans {
            state.guarded = false;
        }
        self.switch_fans(on);
    }

    fn switch_fans(&mut self, on: bool) {
        let Some(reader) = &self.fans else {
            return;
        };
        if reader.set_max(on).is_ok() {
            self.fans_held = on.then(Instant::now);
        }
        // Read back at once, so the interface shows what really happened.
        self.last_fans = None;
    }

    fn measure_fans(&mut self, now: Instant) {
        let (Some(reader), Some(state)) = (&self.fans, &mut self.state.fans) else {
            return;
        };
        if self
            .last_fans
            .is_some_and(|t| (now - t).as_secs_f64() < FAN_SECS as f64 - 0.5)
        {
            return;
        }
        self.last_fans = Some(now);
        if let Ok(max) = reader.is_max() {
            state.max = max;
            if !max {
                self.fans_held = None;
            } else if self
                .fans_held
                .is_some_and(|t| (now - t).as_secs() >= FAN_RENEW_SECS)
                && reader.set_max(true).is_ok()
            {
                self.fans_held = Some(now);
            }
        }
        match reader.read() {
            Ok([cpu, gpu]) => {
                (state.cpu, state.gpu, state.error) = (cpu, gpu, None);
                self.fan_failures = 0;
            }
            Err(error) => {
                self.fan_failures += 1;
                if self.fan_failures == FAN_ATTEMPTS {
                    state.error = Some(error.message());
                    self.fans = None;
                }
            }
        }
    }

    fn measure_cpu(&mut self) {
        let cpu = &mut self.state.cpu;
        cpu.cores = self.cpu_times.update();
        cpu.load = mean(&cpu.cores);
        unsafe {
            PdhCollectQueryData(self.counters.query);
        }
        cpu.mhz = self
            .counters
            .value(self.counters.cpu_performance)
            .zip(self.base_mhz)
            .map(|(percent, base)| percent as f32 / 100.0 * base as f32);
    }

    fn measure_memory(&mut self) {
        let m = memory_status();
        let memory = &mut self.state.memory;
        memory.total = m.ullTotalPhys;
        memory.used = m.ullTotalPhys - m.ullAvailPhys;
        memory.load = memory.used as f32 / m.ullTotalPhys.max(1) as f32 * 100.0;
        memory.virtual_total = m.ullTotalPageFile;
        memory.virtual_used = m.ullTotalPageFile - m.ullAvailPageFile;
        memory.virtual_load = memory.virtual_used as f32 / m.ullTotalPageFile.max(1) as f32 * 100.0;
    }

    fn measure_battery(&mut self) {
        let mut b = SYSTEM_BATTERY_STATE::default();
        let status = unsafe {
            CallNtPowerInformation(
                SystemBatteryState,
                None,
                0,
                Some(&mut b as *mut _ as *mut c_void),
                size_of::<SYSTEM_BATTERY_STATE>() as u32,
            )
        };
        self.state.battery = (status.is_ok() && b.BatteryPresent && b.MaxCapacity > 0).then(|| {
            let milliwatts = (b.Rate as i32).unsigned_abs();
            Battery {
                percent: b.RemainingCapacity as f32 / b.MaxCapacity as f32 * 100.0,
                on_ac: b.AcOnLine,
                charging: b.Charging,
                watts: (milliwatts != 0 && milliwatts < 1_000_000)
                    .then(|| milliwatts as f32 / 1000.0),
                minutes_left: (b.Discharging && b.EstimatedTime != u32::MAX)
                    .then_some(b.EstimatedTime / 60),
            }
        });
    }

    /// Returns GPU load per process id.
    fn measure_gpus(&mut self, first: bool) -> HashMap<usize, f32> {
        // Load on an adapter is that of its busiest engine, as in Task Manager.
        let mut engines: HashMap<(u64, u32), f32> = HashMap::new();
        let mut processes: HashMap<(usize, u64, u32), f32> = HashMap::new();
        self.counters.each(self.counters.gpu_engine, |name, value| {
            if value > 0.0
                && let Some((pid, luid, engine)) = parse_engine(name)
            {
                *engines.entry((luid, engine)).or_default() += value;
                *processes.entry((pid, luid, engine)).or_default() += value;
            }
        });
        let mut memory: HashMap<u64, u64> = HashMap::new();
        self.counters.each(self.counters.gpu_memory, |name, value| {
            if let Some(luid) = parse_luid(name) {
                *memory.entry(luid).or_default() += value as u64;
            }
        });

        let on_battery = self.state.battery.as_ref().is_some_and(|b| !b.on_ac);
        for gpu in &mut self.state.gpus {
            gpu.load = engines
                .iter()
                .filter(|((luid, _), _)| *luid == gpu.luid)
                .map(|(_, load)| *load)
                .fold(0.0, f32::max)
                .min(100.0);
            gpu.memory_used = memory.get(&gpu.luid).copied().unwrap_or(0);

            // Querying the NVIDIA driver keeps the GPU powered, so an idle one
            // is left alone while running on battery.
            gpu.asleep = gpu.nvidia.is_some() && on_battery && gpu.load < 0.5;
            (gpu.temp, gpu.mhz, gpu.watts) = (None, None, None);
            if gpu.asleep || first {
                continue;
            }
            (gpu.temp, gpu.mhz) = adapter_sensors(gpu.luid);
            if let Some(index) = gpu.nvidia
                && self.measure_power
            {
                if self.nvml.is_none() {
                    self.nvml = Nvml::load();
                }
                gpu.watts = self.nvml.as_ref().and_then(|n| n.watts(index));
            }
        }
        if !self.measure_power || self.state.gpus.iter().any(|g| g.asleep) {
            self.nvml = None;
        }
        // On an APU the integrated GPU shares the CPU die and its sensor.
        self.state.cpu.temp = self
            .state
            .gpus
            .iter()
            .filter(|g| g.integrated())
            .find_map(|g| g.temp);

        let mut by_pid: HashMap<usize, f32> = HashMap::new();
        for ((pid, _, _), load) in processes {
            let entry = by_pid.entry(pid).or_default();
            *entry = entry.max(load);
        }
        by_pid
    }

    fn measure_disks(&mut self, now: Instant) {
        if self
            .last_volume_scan
            .is_none_or(|t| (now - t).as_secs() >= VOLUME_RESCAN_SECS)
        {
            self.last_volume_scan = Some(now);
            self.scan_volumes();
        }
        for disk in &mut self.disks {
            let Some(perf) =
                ioctl::<(), DISK_PERFORMANCE>(disk.handle, IOCTL_DISK_PERFORMANCE, None)
            else {
                continue;
            };
            if let Some(old) = disk.previous.replace(perf) {
                let span = (perf.QueryTime - old.QueryTime).max(1) as f64;
                let seconds = span / 1e7;
                let idle = (perf.IdleTime - old.IdleTime) as f64 / span;
                disk.info.load = ((1.0 - idle) * 100.0).clamp(0.0, 100.0) as f32;
                disk.info.read = (perf.BytesRead - old.BytesRead).max(0) as f64 / seconds;
                disk.info.write = (perf.BytesWritten - old.BytesWritten).max(0) as f64 / seconds;
            }
        }
    }

    fn scan_volumes(&mut self) {
        let mask = unsafe { GetLogicalDrives() };
        let mut found: Vec<(u32, String, u64, u64)> = Vec::new();
        for i in (0..26).filter(|i| mask & (1 << i) != 0) {
            let letter = (b'A' + i as u8) as char;
            let root = HSTRING::from(format!("{letter}:\\"));
            let kind = unsafe { GetDriveTypeW(&root) };
            // DRIVE_REMOVABLE and DRIVE_FIXED; network and optical drives have no disk counters.
            if kind != 2 && kind != 3 {
                continue;
            }
            let (mut free, mut total) = (0u64, 0u64);
            if unsafe { GetDiskFreeSpaceExW(&root, None, Some(&mut total), Some(&mut free)) }
                .is_err()
            {
                continue;
            }
            let Some(volume) = open_device(&format!("\\\\.\\{letter}:")) else {
                continue;
            };
            let number =
                ioctl::<(), STORAGE_DEVICE_NUMBER>(volume, IOCTL_STORAGE_GET_DEVICE_NUMBER, None);
            unsafe {
                let _ = CloseHandle(volume);
            }
            let Some(number) = number.map(|n| n.DeviceNumber) else {
                continue;
            };
            match found.iter_mut().find(|f| f.0 == number) {
                Some(f) => {
                    f.1.push_str(&format!(" {letter}:"));
                    f.2 += free;
                    f.3 += total;
                }
                None => found.push((number, format!("{letter}:"), free, total)),
            }
        }

        self.disks.retain(|d| {
            let keep = found.iter().any(|f| f.0 == d.number);
            if !keep {
                unsafe {
                    let _ = CloseHandle(d.handle);
                }
            }
            keep
        });
        for (number, letters, free, total) in found {
            let index = match self.disks.iter().position(|d| d.number == number) {
                Some(index) => index,
                None => {
                    let Some(handle) = open_device(&format!("\\\\.\\PhysicalDrive{number}")) else {
                        continue;
                    };
                    self.disks.push(DiskHandle {
                        handle,
                        number,
                        previous: None,
                        info: Disk {
                            model: disk_model(handle),
                            ..Default::default()
                        },
                    });
                    self.disks.len() - 1
                }
            };
            let disk = &mut self.disks[index];
            disk.info.letters = letters;
            disk.info.free = free;
            disk.info.total = total;
            disk.info.temp = disk_temperature(disk.handle);
        }
        self.disks
            .sort_by(|a, b| a.info.letters.cmp(&b.info.letters));
    }

    fn measure_network(&mut self, elapsed: f64) {
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if unsafe { GetIfTable2(&mut table) }.is_err() {
            return;
        }
        let rows = unsafe {
            std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize)
        };
        const HARDWARE: u8 = 1;
        const FILTER: u8 = 2;
        // Only physical adapters: VPN and VM adapters would count the same bytes twice.
        let busiest = rows
            .iter()
            .filter(|r| {
                let flags = r.InterfaceAndOperStatusFlags._bitfield;
                flags & HARDWARE != 0 && flags & FILTER == 0 && r.OperStatus == IfOperStatusUp
            })
            .max_by_key(|r| r.InOctets)
            .map(|r| (wide(&r.Alias), r.InOctets, r.OutOctets));
        unsafe { FreeMibTable(table as *const c_void) };

        let previous = self.network_totals.take();
        self.network_totals = busiest;
        let Some((name, down, up)) = &self.network_totals else {
            self.state.network = None;
            return;
        };
        let network = self.state.network.get_or_insert_default();
        match previous {
            Some((old, old_down, old_up)) if old == *name => {
                network.down = down.saturating_sub(old_down) as f64 / elapsed;
                network.up = up.saturating_sub(old_up) as f64 / elapsed;
            }
            _ => {
                *network = Network {
                    name: name.clone(),
                    ..Default::default()
                }
            }
        }
    }

    fn measure_processes(&mut self, elapsed: f64, gpu_by_pid: &HashMap<usize, f32>) {
        // Leading fields of SYSTEM_PROCESS_INFORMATION on 64-bit Windows.
        #[repr(C)]
        struct Process {
            next: u32,
            threads: u32,
            private_working_set: i64,
            faults: [u32; 2],
            cycles: u64,
            created: i64,
            user: i64,
            kernel: i64,
            name_bytes: u16,
            name_capacity: u16,
            name: *const u16,
            priority: i32,
            pid: usize,
        }

        loop {
            let mut size = 0u32;
            let status = unsafe {
                NtQuerySystemInformation(
                    SystemProcessInformation,
                    self.process_buffer.as_mut_ptr() as *mut c_void,
                    (self.process_buffer.len() * 8) as u32,
                    &mut size,
                )
            };
            if status == STATUS_INFO_LENGTH_MISMATCH {
                self.process_buffer.resize(size as usize / 8 + 8192, 0);
                continue;
            }
            if status.is_err() {
                return;
            }
            break;
        }

        let capacity = elapsed * 1e7 * self.state.cpu.cores.len().max(1) as f64;
        let mut times = HashMap::with_capacity(self.process_times.len());
        let mut apps: HashMap<String, App> = HashMap::new();
        let (mut processes, mut threads) = (0, 0);
        let mut cursor = self.process_buffer.as_ptr() as *const u8;
        loop {
            // The kernel keeps every entry 8-byte aligned inside the buffer.
            let p = unsafe { &*(cursor as *const Process) };
            if p.pid != 0 {
                processes += 1;
                threads += p.threads;
                let used = p.user + p.kernel;
                let key = (p.pid, p.created);
                let before = self.process_times.get(&key).copied().unwrap_or(used);
                times.insert(key, used);

                let name = if p.name.is_null() {
                    "System".to_string()
                } else {
                    let chars =
                        unsafe { std::slice::from_raw_parts(p.name, p.name_bytes as usize / 2) };
                    let name = String::from_utf16_lossy(chars);
                    match name.strip_suffix(".exe") {
                        Some(stem) => stem.to_string(),
                        None => name,
                    }
                };
                let app = apps.entry(name).or_default();
                app.count += 1;
                app.cpu += ((used - before) as f64 / capacity * 100.0) as f32;
                app.memory += p.private_working_set as u64;
                app.gpu += gpu_by_pid.get(&p.pid).copied().unwrap_or(0.0);
            }
            if p.next == 0 {
                break;
            }
            cursor = unsafe { cursor.add(p.next as usize) };
        }
        self.process_times = times;
        self.state.cpu.processes = processes;
        self.state.cpu.threads = threads;
        self.state.apps = apps
            .into_iter()
            .map(|(name, app)| App {
                name,
                gpu: app.gpu.min(100.0),
                ..app
            })
            .collect();
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.counters.query);
            for disk in &self.disks {
                let _ = CloseHandle(disk.handle);
            }
        }
    }
}

impl Counters {
    fn open() -> Self {
        let mut c = Self {
            query: PDH_HQUERY::default(),
            gpu_engine: PDH_HCOUNTER::default(),
            gpu_memory: PDH_HCOUNTER::default(),
            cpu_performance: PDH_HCOUNTER::default(),
            buffer: Vec::new(),
        };
        // English names: the plain API expects names localized to the Windows language.
        unsafe {
            PdhOpenQueryW(PCWSTR::null(), 0, &mut c.query);
            for (path, counter) in [
                (
                    w!("\\GPU Engine(*)\\Utilization Percentage"),
                    &mut c.gpu_engine,
                ),
                (
                    w!("\\GPU Adapter Memory(*)\\Dedicated Usage"),
                    &mut c.gpu_memory,
                ),
                (
                    w!("\\Processor Information(_Total)\\% Processor Performance"),
                    &mut c.cpu_performance,
                ),
            ] {
                PdhAddEnglishCounterW(c.query, path, 0, counter);
            }
        }
        c
    }

    fn value(&self, counter: PDH_HCOUNTER) -> Option<f64> {
        // PDH_FMT_NOCAP100 from pdh.h: turbo clocks report more than 100 %.
        const NO_CAP: u32 = 0x8000;
        let mut value = PDH_FMT_COUNTERVALUE::default();
        let status = unsafe {
            PdhGetFormattedCounterValue(
                counter,
                PDH_FMT(PDH_FMT_DOUBLE.0 | NO_CAP),
                None,
                &mut value,
            )
        };
        (status == 0).then(|| unsafe { value.Anonymous.doubleValue })
    }

    fn each(&mut self, counter: PDH_HCOUNTER, mut visit: impl FnMut(&str, f32)) {
        let (mut bytes, mut count) = (0u32, 0u32);
        unsafe {
            PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, None);
        }
        if bytes == 0 {
            return;
        }
        self.buffer.resize(bytes as usize / 8 + 1, 0);
        let items = self.buffer.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &mut bytes,
                &mut count,
                Some(items),
            )
        };
        if status != 0 {
            return;
        }
        for item in unsafe { std::slice::from_raw_parts(items, count as usize) } {
            if item.FmtValue.CStatus > PDH_CSTATUS_NEW_DATA {
                continue;
            }
            if let Ok(name) = unsafe { item.szName.to_string() } {
                visit(&name, unsafe { item.FmtValue.Anonymous.doubleValue } as f32);
            }
        }
    }
}

/// `luid_0x00000000_0x0001D643_phys_0...` → adapter LUID.
fn parse_luid(name: &str) -> Option<u64> {
    let mut parts = name.split("luid_0x").nth(1)?.split("_0x");
    let high = u64::from_str_radix(parts.next()?, 16).ok()?;
    let low = u64::from_str_radix(parts.next()?.get(..8)?, 16).ok()?;
    Some(high << 32 | low)
}

/// `pid_10248_luid_..._eng_3_engtype_3D` → (pid, luid, engine).
fn parse_engine(name: &str) -> Option<(usize, u64, u32)> {
    let pid = name.strip_prefix("pid_")?.split('_').next()?.parse().ok()?;
    let engine = name
        .split("_eng_")
        .nth(1)?
        .split('_')
        .next()?
        .parse()
        .ok()?;
    Some((pid, parse_luid(name)?, engine))
}

fn list_gpus() -> Vec<Gpu> {
    const NVIDIA: u32 = 0x10DE;
    let mut gpus: Vec<Gpu> = Vec::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return gpus;
    };
    let mut nvidia_count = 0;
    for i in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else {
            break;
        };
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        let luid =
            (desc.AdapterLuid.HighPart as u32 as u64) << 32 | desc.AdapterLuid.LowPart as u64;
        let name = wide(&desc.Description)
            .replace("NVIDIA GeForce ", "")
            .replace("(TM)", "")
            .replace(" Laptop GPU", "")
            .replace(" Graphics", "");
        let nvidia = (desc.VendorId == NVIDIA).then(|| {
            nvidia_count += 1;
            nvidia_count - 1
        });
        gpus.push(Gpu {
            name,
            luid,
            nvidia,
            memory_total: desc.DedicatedVideoMemory as u64,
            ..Default::default()
        });
    }
    // Discrete first, whichever adapter Windows prefers for this process.
    gpus.sort_by_key(|g| std::cmp::Reverse(g.memory_total));
    gpus
}

/// Temperature in °C and 3D engine clock in MHz, as reported to Task Manager.
fn adapter_sensors(luid: u64) -> (Option<f32>, Option<u32>) {
    let mut open = D3DKMT_OPENADAPTERFROMLUID {
        AdapterLuid: LUID {
            LowPart: luid as u32,
            HighPart: (luid >> 32) as i32,
        },
        ..Default::default()
    };
    if unsafe { D3DKMTOpenAdapterFromLuid(&mut open) }.is_err() {
        return (None, None);
    }
    let adapter: D3DKMT_ADAPTER_PERFDATA = query_adapter(open.hAdapter, KMTQAITYPE_ADAPTERPERFDATA);
    // Node 0, the default ordinal, is the 3D engine.
    let node: D3DKMT_NODE_PERFDATA = query_adapter(open.hAdapter, KMTQAITYPE_NODEPERFDATA);
    unsafe {
        let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER {
            hAdapter: open.hAdapter,
        });
    }
    (
        (adapter.Temperature > 0).then_some(adapter.Temperature as f32 / 10.0),
        (node.Frequency > 0).then_some((node.Frequency / 1_000_000) as u32),
    )
}

/// Leaves the default (all zero) in place when the driver does not answer.
fn query_adapter<T: Default>(adapter: u32, kind: KMTQUERYADAPTERINFOTYPE) -> T {
    let mut data = T::default();
    let mut query = D3DKMT_QUERYADAPTERINFO {
        hAdapter: adapter,
        Type: kind,
        pPrivateDriverData: &mut data as *mut T as *mut c_void,
        PrivateDriverDataSize: size_of::<T>() as u32,
    };
    match unsafe { D3DKMTQueryAdapterInfo(&mut query) }.is_ok() {
        true => data,
        false => T::default(),
    }
}

/// Opened without read access, which is what makes it work without admin rights.
fn open_device(path: &str) -> Option<HANDLE> {
    unsafe {
        CreateFileW(
            &HSTRING::from(path),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .ok()
}

fn ioctl<I, O: Default>(handle: HANDLE, code: u32, input: Option<&I>) -> Option<O> {
    let mut output = O::default();
    let mut returned = 0u32;
    unsafe {
        DeviceIoControl(
            handle,
            code,
            input.map(|i| i as *const I as *const c_void),
            if input.is_some() {
                size_of::<I>() as u32
            } else {
                0
            },
            Some(&mut output as *mut O as *mut c_void),
            size_of::<O>() as u32,
            Some(&mut returned),
            None,
        )
    }
    .is_ok()
    .then_some(output)
}

fn disk_model(handle: HANDLE) -> String {
    #[repr(C)]
    struct Descriptor([u8; 1024]);
    impl Default for Descriptor {
        fn default() -> Self {
            Self([0; 1024])
        }
    }
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    let Some(d) = ioctl::<_, Descriptor>(handle, IOCTL_STORAGE_QUERY_PROPERTY, Some(&query)) else {
        return String::new();
    };
    let text = |at: usize| {
        let offset = u32::from_le_bytes(d.0[at..at + 4].try_into().unwrap()) as usize;
        if offset == 0 || offset >= d.0.len() {
            return String::new();
        }
        let bytes = d.0[offset..].split(|&b| b == 0).next().unwrap_or_default();
        String::from_utf8_lossy(bytes).trim().to_string()
    };
    // VendorIdOffset and ProductIdOffset in STORAGE_DEVICE_DESCRIPTOR.
    let (vendor, product) = (text(12), text(16));
    if vendor.is_empty() || vendor == "NVMe" {
        product
    } else {
        format!("{vendor} {product}")
    }
}

fn disk_temperature(handle: HANDLE) -> Option<f32> {
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceTemperatureProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    #[repr(C)]
    #[derive(Default)]
    struct Output {
        head: STORAGE_TEMPERATURE_DATA_DESCRIPTOR,
        more_sensors: [STORAGE_TEMPERATURE_INFO; 15],
    }
    let output = ioctl::<_, Output>(handle, IOCTL_STORAGE_QUERY_PROPERTY, Some(&query))?;
    let celsius = output.head.TemperatureInfo[0].Temperature;
    (output.head.InfoCount > 0 && celsius > 0).then_some(celsius as f32)
}
