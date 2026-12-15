// Average FPS and 1% low of the foreground app, from the DXGI "Present" events Windows already emits (the source PresentMon uses).
// Vulkan, OpenGL and DirectX 9 don't use DXGI: for those, the graphics kernel's Present_Info event (one per frame from any API) is
// counted instead. The kernel provider can't take the process filter, so it is filtered to that one event id (~130 events/s on a
// normal desktop) and other apps' frames are dropped here.
// No trace session exists unless FPS is switched on; the provider is filtered to the foreground process, and switched off while the
// bar is hidden. Struct offsets are the x64 SDK layout (checked against the headers).
use crate::win::w;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetForegroundWindow, GetWindowThreadProcessId};

const DXGI: GUID = GUID::from_u128(0xCA11C036_0102_4A2D_A6AD_F03CFED5D3C9);
const DXGKRNL: GUID = GUID::from_u128(0x802EC45A_1E99_4B83_9920_87C98277BA9D);
const DXGKRNL_GUID_BYTES: [u8; 16] = [0x5A, 0xC4, 0x2E, 0x80, 0x99, 0x1E, 0x83, 0x4B, 0x99, 0x20, 0x87, 0xC9, 0x82, 0x77, 0xBA, 0x9D];
const KERNEL_PRESENT: u16 = 184; // Microsoft-Windows-DxgKrnl Present_Info
const KEYWORD_PRESENT: u64 = 0x800_0000;
const SESSION: &str = "TaskbarStatsFps";
const PRESENT_START: u16 = 42;
const WINDOW_SECONDS: f64 = 10.0;
const STALE_SECONDS: f64 = 2.0;
const RING: usize = 1 << 14;

#[repr(C)]
struct FilterDesc { ptr: u64, size: u32, kind: u32 }
#[repr(C)]
struct EnableParams { version: u32, enable_property: u32, control_flags: u32, source_id: GUID, filter: *const FilterDesc, filter_count: u32 }

#[link(name = "advapi32")]
extern "system" {
    fn StartTraceW(handle: *mut u64, name: *const u16, props: *mut u8) -> u32;
    fn ControlTraceW(handle: u64, name: *const u16, props: *mut u8, code: u32) -> u32;
    fn EnableTraceEx2(handle: u64, provider: *const GUID, control: u32, level: u8, any: u64, all: u64, timeout: u32, params: *const EnableParams) -> u32;
    fn OpenTraceW(logfile: *mut u8) -> u64;
    fn ProcessTrace(handles: *const u64, count: u32, start: *const u8, end: *const u8) -> u32;
    fn CloseTrace(handle: u64) -> u32;
}

struct Ring { ts: [i64; RING], head: usize, filled: usize }
// [0] = DXGI frames, [1] = kernel frames (any API)
static FRAMES: [Mutex<Ring>; 2] = [Mutex::new(Ring { ts: [0; RING], head: 0, filled: 0 }), Mutex::new(Ring { ts: [0; RING], head: 0, filled: 0 })];
static TARGET: AtomicU32 = AtomicU32::new(0);

fn clear() { for f in &FRAMES { if let Ok(mut r) = f.lock() { r.head = 0; r.filled = 0; } } }

unsafe extern "system" fn on_record(rec: *const u8) {
    let id = (rec.add(40) as *const u16).read_unaligned();
    let pid = (rec.add(12) as *const u32).read_unaligned();
    if pid != TARGET.load(Ordering::Relaxed) { return; }
    let kernel = std::slice::from_raw_parts(rec.add(24), 16) == DXGKRNL_GUID_BYTES;
    if id != if kernel { KERNEL_PRESENT } else { PRESENT_START } { return; }
    let ts = (rec.add(16) as *const i64).read_unaligned();
    if let Ok(mut r) = FRAMES[kernel as usize].lock() {
        let h = r.head;
        r.ts[h] = ts;
        r.head = (h + 1) & (RING - 1);
        if r.filled < RING { r.filled += 1; }
    }
}

// EVENT_TRACE_PROPERTIES + room for the logger name: real-time, QPC timestamps, tiny buffers flushed every second
fn props() -> Vec<u8> {
    let size = 120 + (SESSION.len() + 1) * 2;
    let mut p = vec![0u8; size];
    let put = |p: &mut Vec<u8>, o: usize, v: u32| p[o..o + 4].copy_from_slice(&v.to_le_bytes());
    put(&mut p, 0, size as u32);   // Wnode.BufferSize
    put(&mut p, 40, 1);            // Wnode.ClientContext = QPC
    put(&mut p, 44, 0x0002_0000);  // WNODE_FLAG_TRACED_GUID
    put(&mut p, 48, 16);           // BufferSize (KB)
    put(&mut p, 52, 2);            // MinimumBuffers
    put(&mut p, 56, 4);            // MaximumBuffers
    put(&mut p, 64, 0x100);        // EVENT_TRACE_REAL_TIME_MODE
    put(&mut p, 68, 1);            // FlushTimer (s)
    put(&mut p, 116, 120);         // LoggerNameOffset
    p
}

pub struct Fps { session: u64, trace: u64, thread: Option<std::thread::JoinHandle<()>>, name: Vec<u16>, logfile: Vec<u8>, paused: bool, shell_pid: u32, pub failed: bool }

impl Fps {
    pub fn new() -> Fps { Fps { session: 0, trace: 0, thread: None, name: w(SESSION), logfile: Vec::new(), paused: false, shell_pid: 0, failed: false } }
    pub fn running(&self) -> bool { self.session != 0 }

    pub fn start(&mut self) {
        // the session can be stopped from outside (another tool with the same name, logman): its reader thread then ends, so start over
        if self.running() && self.thread.as_ref().is_some_and(|t| t.is_finished()) { self.stop(); }
        if self.running() || self.failed { return; }
        unsafe {
            let mut p = props();
            let mut rc = StartTraceW(&mut self.session, self.name.as_ptr(), p.as_mut_ptr());
            if rc == 183 { // a session left behind by a crashed run
                ControlTraceW(0, self.name.as_ptr(), p.as_mut_ptr(), 1);
                p = props();
                rc = StartTraceW(&mut self.session, self.name.as_ptr(), p.as_mut_ptr());
            }
            if rc != 0 { self.session = 0; self.failed = true; return; }
            self.logfile = vec![0u8; 448];
            let name_ptr = self.name.as_ptr() as u64;
            self.logfile[8..16].copy_from_slice(&name_ptr.to_le_bytes());                    // LoggerName
            self.logfile[28..32].copy_from_slice(&0x1000_0100u32.to_le_bytes());             // REAL_TIME | EVENT_RECORD
            self.logfile[424..432].copy_from_slice(&(on_record as *const () as usize as u64).to_le_bytes()); // EventRecordCallback
            self.trace = OpenTraceW(self.logfile.as_mut_ptr());
            if self.trace == u64::MAX { self.trace = 0; self.stop(); self.failed = true; return; }
            let t = self.trace;
            self.thread = Some(std::thread::Builder::new().name("FpsTrace".into()).spawn(move || { ProcessTrace(&t, 1, null(), null()); }).unwrap());
        }
        clear();
        self.foreground(unsafe { GetForegroundWindow() });
    }

    pub fn stop(&mut self) {
        unsafe {
            if self.session != 0 { let mut p = props(); ControlTraceW(self.session, null(), p.as_mut_ptr(), 1); }
            if self.trace != 0 { CloseTrace(self.trace); }
        }
        self.session = 0;
        self.trace = 0;
        if let Some(t) = self.thread.take() { let _ = t.join(); }
        clear();
    }

    /// Called when the foreground window changes (the bar already listens for that).
    pub fn foreground(&mut self, hwnd: HWND) {
        if !self.running() { return; }
        let mut pid = 0u32;
        unsafe {
            if !hwnd.is_null() { GetWindowThreadProcessId(hwnd, &mut pid); }
            if self.shell_pid == 0 {
                let tray = FindWindowW(w("Shell_TrayWnd").as_ptr(), null());
                if !tray.is_null() { GetWindowThreadProcessId(tray, &mut self.shell_pid); }
            }
        }
        if pid == std::process::id() || pid == self.shell_pid { pid = 0; } // desktop, taskbar and this app aren't games
        if pid == TARGET.load(Ordering::Relaxed) { return; }
        TARGET.store(pid, Ordering::Relaxed);
        clear();
        self.apply();
    }

    pub fn force_target(&mut self, pid: u32) { TARGET.store(pid, Ordering::Relaxed); self.apply(); } // tests only

    pub fn set_paused(&mut self, v: bool) {
        if self.paused == v { return; }
        self.paused = v;
        self.apply();
    }

    // (Re)points the provider at the current foreground process, or switches it off
    fn apply(&mut self) {
        if !self.running() { return; }
        let target = TARGET.load(Ordering::Relaxed);
        let mut p = EnableParams { version: 2, enable_property: 0, control_flags: 0, source_id: unsafe { std::mem::zeroed() }, filter: null(), filter_count: 0 };
        unsafe {
            if target == 0 || self.paused {
                EnableTraceEx2(self.session, &DXGI, 0, 4, 0, 0, 0, &p); // EVENT_CONTROL_CODE_DISABLE_PROVIDER
                EnableTraceEx2(self.session, &DXGKRNL, 0, 4, 0, 0, 0, &p);
                return;
            }
            let pid = target;
            let desc = FilterDesc { ptr: &pid as *const u32 as u64, size: 4, kind: 0x8000_0004 }; // EVENT_FILTER_TYPE_PID
            p.filter = &desc;
            p.filter_count = 1;
            EnableTraceEx2(self.session, &DXGI, 1, 4, 0, 0, 0, &p); // ENABLE_PROVIDER (re-enabling replaces the filter)
            let ids: [u16; 3] = [1, 1, KERNEL_PRESENT]; // EVENT_FILTER_EVENT_ID: FilterIn = true, Count = 1, then the ids
            let kdesc = FilterDesc { ptr: ids.as_ptr() as u64, size: 6, kind: 0x8000_0200 }; // EVENT_FILTER_TYPE_EVENT_ID
            p.filter = &kdesc;
            EnableTraceEx2(self.session, &DXGKRNL, 1, 4, KEYWORD_PRESENT, 0, 0, &p);
        }
    }

    /// (average fps, 1% low fps) over the last 10 s of frames, or None when nothing is being presented.
    /// DXGI frames when the game sends them (DirectX 10-12, most precise), otherwise the kernel's (Vulkan, OpenGL, DirectX 9).
    pub fn read(&self) -> Option<(i32, i32)> { self.read_from(0).or_else(|| self.read_from(1)) }

    pub fn read_from(&self, ring: usize) -> Option<(i32, i32)> {
        if !self.running() { return None; }
        let copy: Vec<i64> = {
            let r = FRAMES[ring].lock().ok()?;
            if r.filled < 10 { return None; }
            let start = (r.head + RING - r.filled) & (RING - 1);
            (0..r.filled).map(|i| r.ts[(start + i) & (RING - 1)]).collect()
        };
        let (mut freq, mut now) = (0i64, 0i64);
        unsafe { QueryPerformanceFrequency(&mut freq); QueryPerformanceCounter(&mut now); }
        let f = freq as f64;
        let last = *copy.last()?;
        if (now - last) as f64 / f > STALE_SECONDS { return None; } // game stopped presenting (paused, alt-tabbed)
        let first = copy.iter().position(|&t| (last - t) as f64 / f <= WINDOW_SECONDS).unwrap_or(0);
        let t: Vec<f64> = copy[first..].iter().map(|&v| v as f64 / f).collect();
        compute(&t)
    }
}

impl Drop for Fps { fn drop(&mut self) { self.stop(); } }

/// Pure maths on frame timestamps (seconds). 1% low = average fps of the slowest 1% of frames.
pub fn compute(t: &[f64]) -> Option<(i32, i32)> {
    if t.len() < 10 { return None; }
    let span = t[t.len() - 1] - t[0];
    if span <= 0.0 { return None; }
    let mut d: Vec<f64> = t.windows(2).map(|p| p[1] - p[0]).collect();
    d.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let k = ((d.len() as f64 * 0.01).ceil() as usize).max(1);
    let worst: f64 = d[d.len() - k..].iter().sum();
    let low = if worst > 0.0 { (k as f64 / worst).round() as i32 } else { 0 };
    Some(((d.len() as f64 / span).round() as i32, low))
}

#[allow(dead_code)]
fn _unused() { let _ = null_mut::<u8>(); }
