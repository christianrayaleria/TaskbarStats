// CPU (load, temperature, package power), memory, and the GPU (see gpu.rs). Same sources and formulas as LibreHardwareMonitor uses
// for the sensors 1.5.2 shows: "Core (Tctl/Tdie)" / "CPU Package" temperature, "Package" power, "CPU Total" load.
use crate::gpu::Gpu;
use crate::pawnio::{Module, AMD_FAMILY17, INTEL_MSR};
use std::time::Instant;
use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetSystemTimes;

#[derive(Default, Clone, Copy)]
pub struct Readings {
    pub cpu_temp: Option<f32>, pub cpu_load: Option<f32>, pub cpu_power: Option<f32>,
    pub gpu_temp: Option<f32>, pub gpu_load: Option<f32>, pub gpu_power: Option<f32>,
    pub ram_load: Option<f32>, pub ram_used: Option<f32>, pub ram_avail: Option<f32>,
    pub vram_used: Option<f32>, pub vram_total: Option<f32>, // GB
}

// AMD family 17h+ (Zen and later)
const F17H_M01H_THM_TCON_CUR_TMP: u32 = 0x0005_9800;
const F17H_TEMP_OFFSET_FLAG: u32 = 0x80000;
const AMD_MSR_PWR_UNIT: u32 = 0xC001_0299;
const AMD_MSR_PKG_ENERGY_STAT: u32 = 0xC001_029B;
// Intel
const IA32_PACKAGE_THERM_STATUS: u32 = 0x1B1;
const IA32_TEMPERATURE_TARGET: u32 = 0x1A2;
const MSR_RAPL_POWER_UNIT: u32 = 0x606;
const MSR_PKG_ENERGY_STATUS: u32 = 0x611;

enum Driver { Amd(Module), Intel(Module, f32 /* TjMax */) }

pub struct Cpu {
    driver: Option<Driver>,
    energy_unit: f64,
    last_energy: Option<(u32, Instant)>,
    last_times: Option<(u64, u64)>,
}

fn ft(f: FILETIME) -> u64 { ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64 }

impl Cpu {
    pub fn open() -> Cpu {
        use core::arch::x86_64::__cpuid;
        let v = __cpuid(0);
        let mut vendor = [0u8; 12];
        vendor[..4].copy_from_slice(&v.ebx.to_le_bytes());
        vendor[4..8].copy_from_slice(&v.edx.to_le_bytes());
        vendor[8..].copy_from_slice(&v.ecx.to_le_bytes());
        let sig = __cpuid(1).eax;
        let base = (sig >> 8) & 0xF;
        let family = if base == 0xF { base + ((sig >> 20) & 0xFF) } else { base };

        let driver = match &vendor {
            b"AuthenticAMD" if family >= 0x17 => Module::load(AMD_FAMILY17).map(Driver::Amd),
            b"GenuineIntel" => Module::load(INTEL_MSR).map(|m| {
                let tj = m.read_msr(IA32_TEMPERATURE_TARGET).map(|v| ((v >> 16) & 0xFF) as f32).filter(|t| *t > 0.0).unwrap_or(100.0);
                Driver::Intel(m, tj)
            }),
            _ => None,
        };
        // energy status unit: 1 / 2^ESU joules per increment (bits 12:8 of the power-unit MSR)
        let unit_msr = match &driver { Some(Driver::Amd(m)) => m.read_msr(AMD_MSR_PWR_UNIT), Some(Driver::Intel(m, _)) => m.read_msr(MSR_RAPL_POWER_UNIT), None => None };
        let energy_unit = unit_msr.map(|v| 0.5f64.powi(((v >> 8) & 0x1F) as i32)).unwrap_or(0.0);
        Cpu { driver, energy_unit, last_energy: None, last_times: None }
    }

    pub fn update(&mut self, r: &mut Readings) {
        // load, from the system idle / kernel / user times
        let (mut idle, mut kernel, mut user) = unsafe { std::mem::zeroed::<(FILETIME, FILETIME, FILETIME)>() };
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } != 0 {
            let (i, t) = (ft(idle), ft(kernel) + ft(user)); // kernel time includes idle time
            if let Some((pi, pt)) = self.last_times {
                if t > pt { r.cpu_load = Some((100.0 * (1.0 - (i - pi) as f64 / (t - pt) as f64)).clamp(0.0, 100.0) as f32); }
            }
            self.last_times = Some((i, t));
        }

        let (temp, energy) = match &self.driver {
            Some(Driver::Amd(m)) => {
                // CUR_TEMP [31:21] in 0.125 °C steps; bit 19 set = reported 49 °C high
                let t = m.read_smn(F17H_M01H_THM_TCON_CUR_TMP).map(|raw| {
                    let mut t = (raw >> 21) as f32 * 0.125;
                    if raw & F17H_TEMP_OFFSET_FLAG != 0 { t -= 49.0; }
                    t
                });
                (t, m.read_msr(AMD_MSR_PKG_ENERGY_STAT).map(|v| v as u32))
            }
            Some(Driver::Intel(m, tj)) => {
                // digital readout [22:16] = degrees below TjMax; bit 31 = reading valid
                let t = m.read_msr(IA32_PACKAGE_THERM_STATUS).filter(|v| v & 0x8000_0000 != 0).map(|v| tj - ((v >> 16) & 0x7F) as f32);
                (t, m.read_msr(MSR_PKG_ENERGY_STATUS).map(|v| v as u32))
            }
            None => (None, None),
        };
        // 0 means the driver isn't really answering (as in 1.5.2, a 0 reading counts as unavailable)
        r.cpu_temp = temp.filter(|t| *t != 0.0);
        r.cpu_power = None;
        if let Some(e) = energy {
            let now = Instant::now();
            if let Some((le, lt)) = self.last_energy {
                let dt = now.duration_since(lt).as_secs_f64();
                if dt > 0.0 {
                    let p = self.energy_unit * e.wrapping_sub(le) as f64 / dt;
                    if p > 0.0 { r.cpu_power = Some(p as f32); }
                }
            }
            self.last_energy = Some((e, now));
        }
    }
}

pub fn memory(r: &mut Readings) {
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 || m.ullTotalPhys == 0 { return; }
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let (total, avail) = (m.ullTotalPhys as f64, m.ullAvailPhys as f64);
    r.ram_load = Some((100.0 * (1.0 - avail / total)) as f32);
    r.ram_used = Some(((total - avail) / GB) as f32);
    r.ram_avail = Some((avail / GB) as f32);
}

/// Only hardware that is on screen is opened and polled (as in 1.5.2): switching a section off closes its driver handles.
pub struct Sensors {
    cpu: Option<Cpu>,
    gpu: Option<Gpu>,
    gpu_tried: bool,
    cpu_on: bool, gpu_on: bool, mem_on: bool,
    gpu_tick: u32,
    pub readings: Readings,
}
unsafe impl Send for Sensors {}

impl Sensors {
    /// Opens what is wanted now; meant to run off the UI thread (driver and GPU library start-up take a while).
    pub fn open(cpu: bool, gpu: bool, mem: bool) -> Sensors {
        let mut s = Sensors { cpu: None, gpu: None, gpu_tried: false, cpu_on: false, gpu_on: false, mem_on: false, gpu_tick: 0, readings: Readings::default() };
        s.configure(cpu, gpu, mem);
        s
    }

    pub fn configure(&mut self, cpu: bool, gpu: bool, mem: bool) {
        if cpu != self.cpu_on { self.cpu = if cpu { Some(Cpu::open()) } else { None }; self.cpu_on = cpu; }
        if gpu != self.gpu_on {
            self.gpu = if gpu { self.gpu_tried = true; Gpu::open() } else { None };
            self.gpu_on = gpu;
        }
        self.mem_on = mem;
        if !cpu { self.readings.cpu_temp = None; self.readings.cpu_load = None; self.readings.cpu_power = None; }
        if !gpu { self.readings.gpu_temp = None; self.readings.gpu_load = None; self.readings.gpu_power = None; self.readings.vram_used = None; self.readings.vram_total = None; }
        if !mem { self.readings.ram_load = None; self.readings.ram_used = None; self.readings.ram_avail = None; }
    }

    pub fn update(&mut self) {
        if let Some(c) = &mut self.cpu { c.update(&mut self.readings); }
        if self.mem_on { memory(&mut self.readings); }
        // the GPU driver query is the costliest read, so the GPU refreshes every other second (as in 1.5.2)
        if let Some(g) = &mut self.gpu {
            if self.gpu_tick % 2 == 0 { g.update(&mut self.readings); }
            self.gpu_tick = self.gpu_tick.wrapping_add(1);
        }
        let _ = self.gpu_tried;
    }
}
