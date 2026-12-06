// Where the taskbar's own buttons end and its system tray begins, read through UI Automation (the Windows 11 taskbar is XAML, so its
// buttons aren't windows). One cached query per scan, on a worker thread, only when the taskbar may have changed.
// Raw COM: only the v-table slots that are called matter (IUnknown is slots 0-2).
use crate::win::from_wptr;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{channel, Sender};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{HWND, SysStringLen};
use windows_sys::Win32::System::Com::*;
use windows_sys::Win32::System::Ole::{SafeArrayAccessData, SafeArrayGetUBound, SafeArrayUnaccessData};
use windows_sys::Win32::System::Variant::VariantClear;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

const CLSID_CUIAUTOMATION: GUID = GUID::from_u128(0xFF48DBA4_60EF_4201_AA87_54103EEF594E);
const IID_IUIAUTOMATION: GUID = GUID::from_u128(0x30CBE57D_D9D0_452A_AB13_7AC5AC4825EE);
const BOUNDING_RECTANGLE: i32 = 30001;
const CLASS_NAME: i32 = 30012;
const SCOPE_DESCENDANTS: i32 = 4;

pub const WM_LAYOUT: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 2;

#[repr(C)]
struct RawVariant { vt: u16, r1: u16, r2: u16, r3: u16, val: *mut c_void, extra: usize }

unsafe fn slot(obj: *mut c_void, i: usize) -> *const c_void { *(*(obj as *const *const *const c_void)).add(i) }
unsafe fn release(obj: *mut c_void) { if !obj.is_null() { let f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(slot(obj, 2)); f(obj); } }

struct Uia { auto: *mut c_void, request: *mut c_void, cond: *mut c_void }

impl Uia {
    unsafe fn new() -> Option<Uia> {
        let mut auto = null_mut();
        if CoCreateInstance(&CLSID_CUIAUTOMATION, null_mut(), CLSCTX_INPROC_SERVER, &IID_IUIAUTOMATION, &mut auto) != 0 { return None; }
        let create_req: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 = std::mem::transmute(slot(auto, 20));
        let create_true: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 = std::mem::transmute(slot(auto, 21));
        let (mut request, mut cond) = (null_mut(), null_mut());
        if create_req(auto, &mut request) != 0 || create_true(auto, &mut cond) != 0 { release(auto); return None; }
        let add: unsafe extern "system" fn(*mut c_void, i32) -> i32 = std::mem::transmute(slot(request, 3));
        add(request, BOUNDING_RECTANGLE);
        add(request, CLASS_NAME);
        Some(Uia { auto, request, cond })
    }

    unsafe fn measure(&self, bar: HWND) -> Option<(i32, i32)> {
        let from_handle: unsafe extern "system" fn(*mut c_void, HWND, *mut *mut c_void) -> i32 = std::mem::transmute(slot(self.auto, 6));
        let mut root = null_mut();
        if from_handle(self.auto, bar, &mut root) != 0 || root.is_null() { return None; }
        let find_all: unsafe extern "system" fn(*mut c_void, i32, *mut c_void, *mut c_void, *mut *mut c_void) -> i32 = std::mem::transmute(slot(root, 8));
        let mut all = null_mut();
        let hr = find_all(root, SCOPE_DESCENDANTS, self.cond, self.request, &mut all);
        release(root);
        if hr != 0 || all.is_null() { return None; }
        let len: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 = std::mem::transmute(slot(all, 3));
        let get: unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> i32 = std::mem::transmute(slot(all, 4));
        let mut n = 0;
        len(all, &mut n);
        let (mut apps, mut tray) = (f64::MIN, f64::MAX);
        for i in 0..n {
            let mut el = null_mut();
            if get(all, i, &mut el) != 0 || el.is_null() { continue; }
            let cached: unsafe extern "system" fn(*mut c_void, i32, *mut RawVariant) -> i32 = std::mem::transmute(slot(el, 12));
            let mut cls: RawVariant = std::mem::zeroed();
            let mut rect: RawVariant = std::mem::zeroed();
            cached(el, CLASS_NAME, &mut cls);
            cached(el, BOUNDING_RECTANGLE, &mut rect);
            let name = if cls.vt == 8 && !cls.val.is_null() {
                let p = cls.val as *const u16;
                String::from_utf16_lossy(std::slice::from_raw_parts(p, SysStringLen(p) as usize))
            } else { String::new() };
            let mut r = [0f64; 4]; // left, top, width, height
            let mut ok = false;
            if rect.vt == 0x2005 && !rect.val.is_null() { // VT_ARRAY | VT_R8
                let psa = rect.val as *mut SAFEARRAY;
                let mut ub = -1;
                SafeArrayGetUBound(psa, 1, &mut ub);
                let mut data = null_mut();
                if ub >= 3 && SafeArrayAccessData(psa, &mut data) == 0 {
                    r.copy_from_slice(std::slice::from_raw_parts(data as *const f64, 4));
                    SafeArrayUnaccessData(psa);
                    ok = r[2] > 0.0;
                }
            }
            VariantClear(&mut cls as *mut RawVariant as _);
            VariantClear(&mut rect as *mut RawVariant as _);
            release(el);
            if !ok { continue; }
            if name.starts_with("SystemTray.") { tray = tray.min(r[0]); }
            else if name == "ToggleButton" || (name.starts_with("Taskbar.") && name != "Taskbar.TaskbarFrameAutomationPeer") {
                apps = apps.max(r[0] + r[2]); // Start, search, widgets, app buttons
            }
        }
        release(all);
        if apps == f64::MIN || tray == f64::MAX { return None; }
        Some((apps.ceil() as i32, tray.floor() as i32))
    }
}

impl Drop for Uia { fn drop(&mut self) { unsafe { release(self.cond); release(self.request); release(self.auto); } } }

/// One scan, synchronously, on the calling thread (used by --layouttest).
pub fn measure_now(bar: HWND) -> Option<(i32, i32)> {
    unsafe {
        CoInitializeEx(null(), COINIT_MULTITHREADED as u32);
        Uia::new()?.measure(bar)
    }
}

pub fn pack(m: Option<(i32, i32)>) -> isize {
    match m { Some((a, t)) => (((a as i64) << 32) | (t as u32 as i64)) as isize, None => i64::MIN as isize }
}
pub fn unpack(l: isize) -> Option<(i32, i32)> {
    let l = l as i64;
    (l != i64::MIN).then_some(((l >> 32) as i32, l as i32))
}

/// A worker thread that keeps one UI Automation client; send it a taskbar window, it posts WM_LAYOUT back to `notify`.
pub fn worker(notify: HWND) -> Sender<usize> {
    let (tx, rx) = channel::<usize>();
    let notify = notify as usize;
    std::thread::Builder::new().name("TaskbarScan".into()).spawn(move || unsafe {
        CoInitializeEx(null(), COINIT_MULTITHREADED as u32);
        let mut uia: Option<Uia> = None;
        while let Ok(bar) = rx.recv() {
            if uia.is_none() { uia = Uia::new(); }
            let m = uia.as_ref().and_then(|u| u.measure(bar as HWND));
            if m.is_none() { uia = None; } // explorer restarted or UIA hiccup: start clean next time
            PostMessageW(notify as HWND, WM_LAYOUT, bar, pack(m));
        }
    }).unwrap();
    tx
}

#[allow(dead_code)]
unsafe fn _keep(p: *const u16) -> String { from_wptr(p) }
