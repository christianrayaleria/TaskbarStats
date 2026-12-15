// GPU temperature, load and power: AMD through ADL (the same PMLog sensors LibreHardwareMonitor reads), NVIDIA through NVML,
// anything else (Intel Arc / iGPU) load only, through the Windows "GPU Engine" performance counters.
use crate::sensors::Readings;
use crate::win::w;
use std::ffi::c_void;
use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapAlloc};

pub enum Gpu { Adl(Adl), Nvml(Nvml), Counters(Counters) }

impl Gpu {
    /// The discrete card wins: AMD or NVIDIA through their own libraries; otherwise generic counters.
    pub fn open() -> Option<Gpu> {
        Adl::open().map(Gpu::Adl).or_else(|| Nvml::open().map(Gpu::Nvml)).or_else(|| Counters::open().map(Gpu::Counters))
    }
    pub fn update(&mut self, r: &mut Readings) {
        match self { Gpu::Adl(a) => a.update(r), Gpu::Nvml(n) => n.update(r), Gpu::Counters(c) => c.update(r) }
    }
}

unsafe fn proc<T>(lib: HMODULE, name: &str) -> Option<T> {
    let n = format!("{name}\0");
    GetProcAddress(lib, n.as_ptr()).map(|f| std::mem::transmute_copy(&f))
}

// ---------------------------------------------------------------- AMD (ADL)
const ADL_MAX_PATH: usize = 256;
const ADAPTER_INFO_SIZE: usize = 8 + ADL_MAX_PATH + 16 + 2 * ADL_MAX_PATH + 8 + 3 * ADL_MAX_PATH + 4; // 1572 bytes
const PMLOG_TEMPERATURE_EDGE: usize = 8;
const PMLOG_INFO_ACTIVITY_GFX: usize = 19;
const PMLOG_ASIC_POWER: usize = 23;
const PMLOG_BOARD_POWER: usize = 73;
const FAMILY_NV3: i32 = 145; // RDNA 3: board power instead of ASIC power (as LibreHardwareMonitor does)

type AdlAlloc = unsafe extern "system" fn(i32) -> *mut c_void;
type MainCreate = unsafe extern "system" fn(AdlAlloc, i32, *mut *mut c_void) -> i32;
type NumAdapters = unsafe extern "system" fn(*mut c_void, *mut i32) -> i32;
type AdapterInfoGet = unsafe extern "system" fn(*mut c_void, *mut u8, i32) -> i32;
type PmLogGet = unsafe extern "system" fn(*mut c_void, i32, *mut PmLog) -> i32;
type GcnInfoGet = unsafe extern "system" fn(*mut c_void, i32, *mut [i32; 5]) -> i32;
type MemInfoGet = unsafe extern "system" fn(*mut c_void, i32, *mut [u8; 272]) -> i32;
type VramUsedGet = unsafe extern "system" fn(*mut c_void, i32, *mut i32) -> i32; // MB
const GB: f32 = 1024.0 * 1024.0 * 1024.0;

#[repr(C)]
pub struct PmLog { size: i32, sensors: [[i32; 2]; 256] } // [supported, value]

unsafe extern "system" fn adl_alloc(size: i32) -> *mut c_void { HeapAlloc(GetProcessHeap(), 0, size.max(0) as usize) }

pub struct Adl { ctx: *mut c_void, query: PmLogGet, adapter: i32, board_power: bool, vram_used: Option<VramUsedGet>, vram_total: f32 }

impl Adl {
    fn open() -> Option<Adl> {
        unsafe {
            let mut lib = LoadLibraryW(w("atiadlxx.dll").as_ptr());
            if lib.is_null() { lib = LoadLibraryW(w("atiadlxy.dll").as_ptr()); }
            if lib.is_null() { return None; }
            let create: MainCreate = proc(lib, "ADL2_Main_Control_Create")?;
            let count: NumAdapters = proc(lib, "ADL2_Adapter_NumberOfAdapters_Get")?;
            let info: AdapterInfoGet = proc(lib, "ADL2_Adapter_AdapterInfo_Get")?;
            let query: PmLogGet = proc(lib, "ADL2_New_QueryPMLogData_Get")?;
            let gcn: Option<GcnInfoGet> = proc(lib, "ADL2_GcnAsicInfo_Get");
            let mem: Option<MemInfoGet> = proc(lib, "ADL2_Adapter_MemoryInfo_Get");
            // not ADL2_Adapter_VRAMUsage_Get: it returns nonsense (423692 on an RX 7800 XT)
            let vram_used: Option<VramUsedGet> = proc(lib, "ADL2_Adapter_DedicatedVRAMUsage_Get");

            let mut ctx = std::ptr::null_mut();
            if create(adl_alloc, 1, &mut ctx) != 0 { return None; }
            let mut n = 0;
            if count(ctx, &mut n) != 0 || n <= 0 { return None; }
            let mut buf = vec![0u8; n as usize * ADAPTER_INFO_SIZE];
            if info(ctx, buf.as_mut_ptr(), buf.len() as i32) != 0 { return None; }

            // one entry per output on each card: keep one adapter per PCI bus, then the one with the most video memory
            let rd = |o: usize| i32::from_le_bytes(buf[o..o + 4].try_into().unwrap());
            let mut best: Option<(i32, i64)> = None;
            let mut seen_bus = Vec::new();
            for i in 0..n as usize {
                let o = i * ADAPTER_INFO_SIZE;
                let (index, bus, vendor) = (rd(o + 4), rd(o + 264), rd(o + 276));
                if (vendor != 1002 && vendor != 0x1002) || seen_bus.contains(&bus) { continue; }
                seen_bus.push(bus);
                let mut log: PmLog = std::mem::zeroed();
                if query(ctx, index, &mut log) != 0 || log.sensors[PMLOG_TEMPERATURE_EDGE][0] == 0 { continue; }
                let vram = mem.map(|f| { let mut m = [0u8; 272]; if f(ctx, index, &mut m) == 0 { i64::from_le_bytes(m[..8].try_into().unwrap()) } else { 0 } }).unwrap_or(0);
                if best.map_or(true, |(_, v)| vram > v) { best = Some((index, vram)); }
            }
            let (adapter, vram) = best?;
            let mut g = [0i32; 5];
            let family = gcn.map(|f| if f(ctx, adapter, &mut g) == 0 { g[3] } else { 0 }).unwrap_or(0);
            let mut log: PmLog = std::mem::zeroed();
            query(ctx, adapter, &mut log);
            let board_power = family >= FAMILY_NV3 || log.sensors[PMLOG_ASIC_POWER][0] == 0;
            Some(Adl { ctx, query, adapter, board_power, vram_used, vram_total: vram as f32 / GB })
        }
    }

    fn update(&mut self, r: &mut Readings) {
        let mut log: PmLog = unsafe { std::mem::zeroed() };
        if unsafe { (self.query)(self.ctx, self.adapter, &mut log) } != 0 { return; }
        let get = |i: usize| (log.sensors[i][0] != 0).then_some(log.sensors[i][1] as f32);
        r.gpu_temp = get(PMLOG_TEMPERATURE_EDGE).filter(|v| *v != 0.0);
        r.gpu_load = get(PMLOG_INFO_ACTIVITY_GFX);
        r.gpu_power = get(if self.board_power { PMLOG_BOARD_POWER } else { PMLOG_ASIC_POWER }).filter(|v| *v != 0.0);
        let mut mb = 0;
        if let Some(f) = self.vram_used.filter(|_| self.vram_total > 0.0) {
            if unsafe { f(self.ctx, self.adapter, &mut mb) } == 0 { r.vram_used = Some(mb as f32 / 1024.0); r.vram_total = Some(self.vram_total); }
        }
    }
}

// ---------------------------------------------------------------- NVIDIA (NVML)
type NvInit = unsafe extern "C" fn() -> i32;
type NvCount = unsafe extern "C" fn(*mut u32) -> i32;
type NvHandle = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
type NvTemp = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;
type NvUtil = unsafe extern "C" fn(*mut c_void, *mut [u32; 2]) -> i32;
type NvPower = unsafe extern "C" fn(*mut c_void, *mut u32) -> i32;
type NvMem = unsafe extern "C" fn(*mut c_void, *mut [u64; 3]) -> i32; // total, free, used (bytes)

pub struct Nvml { dev: *mut c_void, temp: NvTemp, util: NvUtil, power: Option<NvPower>, mem: Option<NvMem> }

impl Nvml {
    fn open() -> Option<Nvml> {
        unsafe {
            let mut lib = LoadLibraryW(w("nvml.dll").as_ptr());
            if lib.is_null() { lib = LoadLibraryW(w(r"C:\Program Files\NVIDIA Corporation\NVSMI\nvml.dll").as_ptr()); }
            if lib.is_null() { return None; }
            let init: NvInit = proc(lib, "nvmlInit_v2").or_else(|| proc(lib, "nvmlInit"))?;
            let count: NvCount = proc(lib, "nvmlDeviceGetCount_v2")?;
            let handle: NvHandle = proc(lib, "nvmlDeviceGetHandleByIndex_v2")?;
            if init() != 0 { return None; }
            let mut n = 0;
            if count(&mut n) != 0 || n == 0 { return None; }
            let mut dev = std::ptr::null_mut();
            if handle(0, &mut dev) != 0 { return None; }
            Some(Nvml { dev, temp: proc(lib, "nvmlDeviceGetTemperature")?, util: proc(lib, "nvmlDeviceGetUtilizationRates")?, power: proc(lib, "nvmlDeviceGetPowerUsage"), mem: proc(lib, "nvmlDeviceGetMemoryInfo") })
        }
    }

    fn update(&mut self, r: &mut Readings) {
        unsafe {
            let mut t = 0u32;
            r.gpu_temp = ((self.temp)(self.dev, 0, &mut t) == 0 && t != 0).then_some(t as f32);
            let mut u = [0u32; 2];
            r.gpu_load = ((self.util)(self.dev, &mut u) == 0).then_some(u[0] as f32);
            let mut mw = 0u32;
            r.gpu_power = self.power.and_then(|f| (f(self.dev, &mut mw) == 0 && mw != 0).then_some(mw as f32 / 1000.0));
            let mut m = [0u64; 3];
            if self.mem.is_some_and(|f| f(self.dev, &mut m) == 0 && m[0] > 0) { r.vram_used = Some(m[2] as f32 / GB); r.vram_total = Some(m[0] as f32 / GB); }
        }
    }
}

// ---------------------------------------------------------------- any GPU: Windows performance counters (load only)
// shortcut: no VRAM here (the counter has usage but no total); add the adapter's DXGI memory size if Intel users ask for it
use windows_sys::Win32::System::Performance::*;

pub struct Counters { query: isize, counter: isize }

impl Counters {
    fn open() -> Option<Counters> {
        unsafe {
            let mut query = 0;
            if PdhOpenQueryW(std::ptr::null(), 0, &mut query) != 0 { return None; }
            let mut counter = 0;
            if PdhAddEnglishCounterW(query, w(r"\GPU Engine(*engtype_3D)\Utilization Percentage").as_ptr(), 0, &mut counter) != 0 {
                PdhCloseQuery(query);
                return None;
            }
            PdhCollectQueryData(query);
            Some(Counters { query, counter })
        }
    }

    fn update(&mut self, r: &mut Readings) {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 { return; }
            let (mut size, mut count) = (0u32, 0u32);
            PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut());
            if size == 0 { return; }
            let mut buf = vec![0u8; size as usize];
            let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, items) != 0 { return; }
            let total: f64 = (0..count as usize).map(|i| (*items.add(i)).FmtValue.Anonymous.doubleValue).sum();
            r.gpu_load = Some(total.clamp(0.0, 100.0) as f32);
        }
    }
}

impl Drop for Counters { fn drop(&mut self) { unsafe { PdhCloseQuery(self.query); } } }
