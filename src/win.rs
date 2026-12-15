// Small helpers around the Win32 API: wide strings, registry values, processes, monitors.
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub fn w(s: &str) -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() }

pub fn from_w(b: &[u16]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf16_lossy(&b[..n])
}

pub unsafe fn from_wptr(p: *const u16) -> String {
    if p.is_null() { return String::new(); }
    let mut n = 0;
    while *p.add(n) != 0 { n += 1; }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
}

pub const HKCU: HKEY = HKEY_CURRENT_USER;
pub const HKLM: HKEY = HKEY_LOCAL_MACHINE;

pub fn reg_dword(root: HKEY, path: &str, name: &str) -> Option<u32> {
    let (mut v, mut size) = (0u32, 4u32);
    let r = unsafe { RegGetValueW(root, w(path).as_ptr(), w(name).as_ptr(), RRF_RT_REG_DWORD, null_mut(), &mut v as *mut u32 as _, &mut size) };
    (r == 0).then_some(v)
}

pub fn reg_string(root: HKEY, path: &str, name: &str) -> Option<String> {
    let (p, n) = (w(path), w(name));
    let mut size = 0u32;
    unsafe {
        if RegGetValueW(root, p.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), &mut size) != 0 { return None; }
        let mut buf = vec![0u16; size as usize / 2 + 1];
        if RegGetValueW(root, p.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ, null_mut(), buf.as_mut_ptr() as _, &mut size) != 0 { return None; }
        Some(from_w(&buf))
    }
}

pub fn reg_key_exists(root: HKEY, path: &str) -> bool {
    let mut k: HKEY = null_mut();
    unsafe {
        let ok = RegOpenKeyExW(root, w(path).as_ptr(), 0, KEY_READ, &mut k) == 0;
        if ok { RegCloseKey(k); }
        ok
    }
}

pub fn reg_set_dword(root: HKEY, path: &str, name: &str, v: u32) -> bool {
    unsafe { RegSetKeyValueW(root, w(path).as_ptr(), w(name).as_ptr(), REG_DWORD, &v as *const u32 as _, 4) == 0 }
}

pub fn reg_set_string(root: HKEY, path: &str, name: &str, v: &str) -> bool {
    let d = w(v);
    unsafe { RegSetKeyValueW(root, w(path).as_ptr(), w(name).as_ptr(), REG_SZ, d.as_ptr() as _, (d.len() * 2) as u32) == 0 }
}

pub fn reg_delete_tree(root: HKEY, path: &str) {
    unsafe {
        RegDeleteTreeW(root, w(path).as_ptr());
        RegDeleteKeyW(root, w(path).as_ptr());
    }
}

/// Held for the life of the process; another instance (any version) sees the name taken and exits.
pub struct Mutex(HANDLE);
impl Drop for Mutex { fn drop(&mut self) { unsafe { CloseHandle(self.0); } } }
pub fn single_instance(name: &str) -> Option<Mutex> {
    unsafe {
        let h = CreateMutexW(null(), 1, w(name).as_ptr());
        if h.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
            if !h.is_null() { CloseHandle(h); }
            return None;
        }
        Some(Mutex(h))
    }
}

pub fn message_box(text: &str, flags: u32) -> i32 {
    unsafe { MessageBoxW(null_mut(), w(text).as_ptr(), w("TaskbarStats").as_ptr(), flags) }
}

pub fn exe_path() -> String { std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default() }

pub fn exe_dir() -> std::path::PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default()
}

/// Runs a program hidden and waits for it; returns its exit code (or -1 if it could not start).
pub fn run_hidden(exe: &str, args: &str) -> i32 {
    let mut cmd = w(&format!("\"{exe}\" {args}"));
    unsafe {
        let si = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..std::mem::zeroed() };
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        if CreateProcessW(null(), cmd.as_mut_ptr(), null(), null(), 0, CREATE_NO_WINDOW, null(), null(), &si, &mut pi) == 0 { return -1; }
        WaitForSingleObject(pi.hProcess, INFINITE);
        let mut code = 0u32;
        GetExitCodeProcess(pi.hProcess, &mut code);
        CloseHandle(pi.hProcess);
        CloseHandle(pi.hThread);
        code as i32
    }
}

pub fn spawn(exe: &str, args: &str, dir: Option<&str>, hidden: bool) -> bool {
    let mut cmd = w(&format!("\"{exe}\" {args}"));
    let d = dir.map(w);
    unsafe {
        let si = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..std::mem::zeroed() };
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let flags = if hidden { CREATE_NO_WINDOW } else { 0 };
        let ok = CreateProcessW(null(), cmd.as_mut_ptr(), null(), null(), 0, flags, null(),
                                d.as_ref().map_or(null(), |v| v.as_ptr()), &si, &mut pi) != 0;
        if ok { CloseHandle(pi.hProcess); CloseHandle(pi.hThread); }
        ok
    }
}

/// Device name (e.g. \\.\DISPLAY2) and bounds of the monitor a window is on.
pub fn monitor_of(hwnd: HWND) -> (String, RECT, bool) {
    unsafe {
        let m = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        monitor_info(m)
    }
}

pub unsafe fn monitor_info(m: HMONITOR) -> (String, RECT, bool) {
    let mut mi: MONITORINFOEXW = std::mem::zeroed();
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(m, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO) == 0 { return (String::new(), std::mem::zeroed(), false); }
    (from_w(&mi.szDevice), mi.monitorInfo.rcMonitor, mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0)
}

/// Every connected monitor: (device name, bounds, is main display).
pub fn monitors() -> Vec<(String, RECT, bool)> {
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let v = &mut *(data as *mut Vec<(String, RECT, bool)>);
        v.push(monitor_info(m));
        1
    }
    let mut v: Vec<(String, RECT, bool)> = Vec::new();
    unsafe { EnumDisplayMonitors(null_mut(), null(), Some(cb), &mut v as *mut _ as LPARAM); }
    v
}

pub fn window_class(hwnd: HWND) -> String {
    let mut b = [0u16; 64];
    let n = unsafe { GetClassNameW(hwnd, b.as_mut_ptr(), 64) };
    String::from_utf16_lossy(&b[..n.max(0) as usize])
}

pub fn now_ms() -> u64 { unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() } }

/// A COM object's method pointer (vtable slot i), and Release (slot 2), for the few interfaces called by hand.
pub unsafe fn slot(obj: *mut std::ffi::c_void, i: usize) -> *const std::ffi::c_void { *(*(obj as *const *const *const std::ffi::c_void)).add(i) }
pub unsafe fn release(obj: *mut std::ffi::c_void) {
    if !obj.is_null() { let f: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 = std::mem::transmute(slot(obj, 2)); f(obj); }
}

/// Windows is in light mode (Settings → Personalization → Colors → Choose your mode, for Windows itself and the taskbar).
pub fn light_theme() -> bool { reg_dword(HKCU, r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "SystemUsesLightTheme") == Some(1) }

/// Windows' "Animation effects" setting.
pub fn animations_on() -> bool {
    let mut on = 1i32;
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as _, 0); }
    on != 0
}
