// Battery levels from every source that can report one; devices that can't report simply don't appear.
//  - Logitech LIGHTSPEED / Unifying / Bolt receivers over HID++ 2.0 (every paired mouse, keyboard, headset)
//  - Bluetooth devices: the % Windows already shows in Settings > Bluetooth & devices
//  - USB / 2.4 GHz devices that use the standard HID "Battery Strength" usage
// Polled on a background thread every 60 s (new or woken Logitech devices are picked up on the same 60 s pass), and skipped entirely while the batteries section is switched off.
use crate::win::{from_w, from_wptr, w};
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use windows_sys::core::GUID;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
use windows_sys::Win32::Devices::HumanInterfaceDevice::*;
use windows_sys::Win32::Devices::Properties::DEVPROPKEY;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::{CancelIo, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

#[derive(Clone, Debug)]
pub struct Battery { pub name: String, pub kind: &'static str, pub link: &'static str, pub percent: i32 }

pub struct Shared { pub current: Mutex<Vec<Battery>>, pub wanted: AtomicBool }

pub fn start(wanted: bool) -> Arc<Shared> {
    let shared = Arc::new(Shared { current: Mutex::new(Vec::new()), wanted: AtomicBool::new(wanted) });
    let s = shared.clone();
    std::thread::Builder::new().name("Batteries".into()).spawn(move || {
        let mut logitech = Logitech { devs: Vec::new() };
        loop {
            if s.wanted.load(Ordering::Relaxed) {
                let mut all = logitech.poll();
                all.extend(bluetooth());
                all.extend(hid_standard());
                if let Ok(mut c) = s.current.lock() { *c = all; }
            }
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
    }).unwrap();
    shared
}

// ---------------------------------------------------------------- HID plumbing
struct File(HANDLE, HANDLE /* event */);
impl Drop for File { fn drop(&mut self) { unsafe { CloseHandle(self.0); CloseHandle(self.1); } } }

struct HidInfo { vendor: u16, input_len: usize, output_len: usize, feature_len: usize, usage_page: u16, usage: u16 }

fn hid_paths() -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let mut guid: GUID = std::mem::zeroed();
        HidD_GetHidGuid(&mut guid);
        let set = SetupDiGetClassDevsW(&guid, null(), null_mut(), DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
        if set as isize == -1 { return out; }
        let mut i = 0;
        loop {
            let mut data: SP_DEVICE_INTERFACE_DATA = std::mem::zeroed();
            data.cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
            if SetupDiEnumDeviceInterfaces(set, null(), &guid, i, &mut data) == 0 { break; }
            i += 1;
            let mut size = 0u32;
            SetupDiGetDeviceInterfaceDetailW(set, &data, null_mut(), 0, &mut size, null_mut());
            if size == 0 { continue; }
            let mut buf = vec![0u8; size as usize + 2];
            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*detail).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(set, &data, detail, size, null_mut(), null_mut()) != 0 {
                out.push(from_wptr((*detail).DevicePath.as_ptr()));
            }
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    out
}

fn open(path: &str) -> Option<File> {
    unsafe {
        let h = CreateFileW(w(path).as_ptr(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, FILE_FLAG_OVERLAPPED, null_mut());
        if h == INVALID_HANDLE_VALUE { return None; }
        Some(File(h, CreateEventW(null(), 1, 0, null())))
    }
}

fn info(f: &File) -> Option<HidInfo> {
    unsafe {
        let mut a: HIDD_ATTRIBUTES = std::mem::zeroed();
        a.Size = std::mem::size_of::<HIDD_ATTRIBUTES>() as u32;
        if HidD_GetAttributes(f.0, &mut a) == 0 { return None; }
        let mut pp: PHIDP_PREPARSED_DATA = 0;
        if HidD_GetPreparsedData(f.0, &mut pp) == 0 { return None; }
        let mut caps: HIDP_CAPS = std::mem::zeroed();
        let ok = HidP_GetCaps(pp, &mut caps) == HIDP_STATUS_SUCCESS;
        HidD_FreePreparsedData(pp);
        ok.then(|| HidInfo { vendor: a.VendorID, input_len: caps.InputReportByteLength as usize, output_len: caps.OutputReportByteLength as usize,
                             feature_len: caps.FeatureReportByteLength as usize, usage_page: caps.UsagePage, usage: caps.Usage })
    }
}

fn wait(f: &File, ov: &mut OVERLAPPED, timeout: u32) -> Option<u32> {
    unsafe {
        if WaitForSingleObject(f.1, timeout) != WAIT_OBJECT_0 {
            CancelIo(f.0);
            let mut n = 0;
            GetOverlappedResult(f.0, ov, &mut n, 1);
            return None;
        }
        let mut n = 0;
        (GetOverlappedResult(f.0, ov, &mut n, 0) != 0).then_some(n)
    }
}

fn write(f: &File, buf: &[u8]) -> bool {
    unsafe {
        let mut ov: OVERLAPPED = std::mem::zeroed();
        ov.hEvent = f.1;
        windows_sys::Win32::System::Threading::ResetEvent(f.1);
        if WriteFile(f.0, buf.as_ptr(), buf.len() as u32, null_mut(), &mut ov) == 0 && GetLastError() != ERROR_IO_PENDING { return false; }
        wait(f, &mut ov, 1000).is_some()
    }
}

fn read(f: &File, buf: &mut [u8], timeout: u32) -> Option<usize> {
    unsafe {
        let mut ov: OVERLAPPED = std::mem::zeroed();
        ov.hEvent = f.1;
        windows_sys::Win32::System::Threading::ResetEvent(f.1);
        if ReadFile(f.0, buf.as_mut_ptr(), buf.len() as u32, null_mut(), &mut ov) == 0 && GetLastError() != ERROR_IO_PENDING { return None; }
        wait(f, &mut ov, timeout).map(|n| n as usize)
    }
}

// ---------------------------------------------------------------- Logitech HID++ 2.0
const SW_ID: u8 = 0x0A;

struct Dev { file: Rc<File>, input_len: usize, path: String, index: u8, feat: u8, feat_id: u16, name: String, kind: &'static str, last: Option<i32>, misses: u32 }
struct Logitech { devs: Vec<Dev> }

const DIRECT: u8 = 0xFF;

impl Dev {
    fn link(&self) -> &'static str {
        if self.index != DIRECT { return "2.4 GHz"; }
        let p = self.path.to_lowercase();
        if p.contains("00001812-") || p.contains("00001124-") { "Bluetooth" } else { "USB" } // HID over GATT / classic Bluetooth HID service
    }
}

/// The battery feature's index and id: UNIFIED_BATTERY (0x1004), or the older BATTERY_STATUS (0x1000). None if the device has neither.
fn battery_feature(f: &File, in_len: usize, idx: u8) -> Option<(u8, u16)> {
    let r = call(f, in_len, idx, 0, 0, &[0x10, 0x04])?; // IRoot.getFeature
    let (r, id) = if r.first() == Some(&0) { (call(f, in_len, idx, 0, 0, &[0x10, 0x00])?, 0x1000) } else { (r, 0x1004) };
    r.first().copied().filter(|&feat| feat != 0).map(|feat| (feat, id))
}

impl Logitech {
    fn poll(&mut self) -> Vec<Battery> {
        self.rescan(); // pick up newly paired / switched-on / woken devices every minute
        for d in &mut self.devs {
            // UnifiedBattery.get_status / BatteryStatus.get_level
            match call(&d.file, d.input_len, d.index, d.feat, if d.feat_id == 0x1004 { 1 } else { 0 }, &[]) {
                Some(r) => { d.last = r.first().map(|v| *v as i32); d.misses = 0; }
                None => d.misses += 1,
            }
        }
        // a sleeping device keeps its last reading; one that stays silent for 10 minutes (switched off, unpaired) drops out
        self.devs.retain(|d| d.misses < 10);
        let answering: Vec<(String, &str)> = self.devs.iter().filter(|d| d.misses == 0).map(|d| (d.name.clone(), d.kind)).collect();
        self.devs.iter()
            // the same device answering another way (cable plugged in / pulled out) replaces its silent entry at once
            .filter(|d| d.misses == 0 || !answering.contains(&(d.name.clone(), d.kind)))
            .filter_map(|d| d.last.map(|p| Battery { name: d.name.clone(), kind: d.kind, link: d.link(), percent: p }))
            .collect()
    }

    fn rescan(&mut self) {
        // known devices stay as they are (poll() drops silent ones); only the free slots are asked
        for path in hid_paths() {
            if !path.to_lowercase().contains("vid_046d") { continue; }
            let Some(f) = open(&path) else { continue };
            let Some(hi) = info(&f) else { continue };
            if hi.vendor != 0x046D || hi.output_len != 20 { continue; }
            let file = Rc::new(f);
            // A device on a cable or Bluetooth answers as index 0xFF, and also answers every receiver slot: ask it once, as 0xFF.
            // A receiver has no battery at 0xFF, so its paired devices are asked in slots 1-6.
            let direct = battery_feature(&file, hi.input_len, DIRECT);
            let slots: Vec<u8> = if direct.is_some() { vec![DIRECT] } else { (1..=6).collect() };
            for i in slots {
                if self.devs.iter().any(|d| d.path == path && d.index == i) { continue; }
                let Some((feat, id)) = (if i == DIRECT { direct } else { battery_feature(&file, hi.input_len, i) }) else { continue };
                let (name, kind) = describe(&file, hi.input_len, i);
                self.devs.push(Dev { file: file.clone(), input_len: hi.input_len, path: path.clone(), index: i, feat, feat_id: id, name, kind, last: None, misses: 0 });
            }
        }
    }
}

// DEVICE_NAME (0x0005): marketing name + type, e.g. "PRO X 2" / Mouse
fn describe(f: &File, in_len: usize, idx: u8) -> (String, &'static str) {
    let Some(fi) = call(f, in_len, idx, 0, 0, &[0x00, 0x05]).and_then(|r| r.first().copied()).filter(|v| *v != 0) else { return ("Logitech device".into(), "Device") };
    let kind = match call(f, in_len, idx, fi, 2, &[]).and_then(|r| r.first().copied()) { Some(0 | 2) => "Keyboard", Some(3..=5) => "Mouse", Some(8) => "Headset", _ => "Device" };
    let len = call(f, in_len, idx, fi, 0, &[]).and_then(|r| r.first().copied()).unwrap_or(0) as usize;
    let mut name = String::new();
    while name.len() < len {
        let Some(c) = call(f, in_len, idx, fi, 1, &[name.len() as u8]) else { break };
        let before = name.len();
        for b in c { if b == 0 || name.len() >= len { break; } name.push(b as char); }
        if name.len() == before { break; }
    }
    (if name.is_empty() { format!("Logitech {}", kind.to_lowercase()) } else { name }, kind)
}

fn call(f: &File, in_len: usize, dev: u8, feat: u8, func: u8, params: &[u8]) -> Option<Vec<u8>> {
    let mut req = [0u8; 20];
    req[0] = 0x11; req[1] = dev; req[2] = feat; req[3] = (func << 4) | SW_ID;
    req[4..4 + params.len()].copy_from_slice(params);
    if !write(f, &req) { return None; }
    let mut buf = vec![0u8; in_len.max(20)];
    let until = crate::win::now_ms() + 1500;
    while crate::win::now_ms() < until {
        let n = read(f, &mut buf, 1000)?; // a sleeping device takes several hundred ms to answer
        let (done, payload) = matches(&buf[..n], &req);
        if done { return payload; }
    }
    None
}

/// Pure response matcher: (done, payload). done + no payload = an error reply to our request.
pub fn matches(buf: &[u8], req: &[u8]) -> (bool, Option<Vec<u8>>) {
    if buf.len() < 7 || buf[1] != req[1] { return (false, None); }
    if (buf[2] == 0xFF || buf[2] == 0x8F) && buf[3] == req[2] && buf[4] == req[3] { return (true, None); }
    if buf[2] == req[2] && buf[3] == req[3] { return (true, Some(buf[4..].to_vec())); }
    (false, None)
}

// ---------------------------------------------------------------- Bluetooth (Windows already reads their battery)
const BATTERY: DEVPROPKEY = DEVPROPKEY { fmtid: GUID::from_u128(0x104EA319_6EE2_4701_BD47_8DDBF425BBE5), pid: 2 };
const FRIENDLY_NAME: DEVPROPKEY = DEVPROPKEY { fmtid: GUID::from_u128(0xA45C254E_DF1C_4EFD_8020_67D146A850E0), pid: 14 };

fn prop(inst: u32, key: &DEVPROPKEY) -> Option<Vec<u8>> {
    unsafe {
        let (mut ty, mut size) = (0u32, 0u32);
        CM_Get_DevNode_PropertyW(inst, key, &mut ty, null_mut(), &mut size, 0);
        if size == 0 { return None; }
        let mut buf = vec![0u8; size as usize];
        (CM_Get_DevNode_PropertyW(inst, key, &mut ty, buf.as_mut_ptr(), &mut size, 0) == CR_SUCCESS).then_some(buf)
    }
}

fn bluetooth() -> Vec<Battery> {
    let mut found: Vec<Battery> = Vec::new(); // one entry per name: classic BT devices expose several nodes
    for enumerator in ["BTHLE", "BTHENUM"] {
        let e = w(enumerator);
        let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
        unsafe {
            let mut len = 0u32;
            if CM_Get_Device_ID_List_SizeW(&mut len, e.as_ptr(), flags) != CR_SUCCESS || len <= 1 { continue; }
            let mut buf = vec![0u16; len as usize];
            if CM_Get_Device_ID_ListW(e.as_ptr(), buf.as_mut_ptr(), len, flags) != CR_SUCCESS { continue; }
            for id in buf.split(|c| *c == 0).filter(|s| !s.is_empty()) {
                let mut idz = id.to_vec(); idz.push(0);
                let mut inst = 0u32;
                if CM_Locate_DevNodeW(&mut inst, idz.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS { continue; }
                let Some(b) = prop(inst, &BATTERY).filter(|b| !b.is_empty()) else { continue };
                let name = prop(inst, &FRIENDLY_NAME).map(|n| from_w(&n.chunks(2).map(|c| u16::from_le_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect::<Vec<_>>())).unwrap_or_else(|| "Bluetooth device".into());
                let lower = name.to_lowercase();
                let kind = if lower.contains("key") { "Keyboard" } else if lower.contains("mouse") || lower.contains("mx ") { "Mouse" } else { "Device" };
                let bat = Battery { name: name.clone(), kind, link: "Bluetooth", percent: (b[0] as i32).min(100) };
                if let Some(x) = found.iter_mut().find(|x| x.name == name) { *x = bat; } else { found.push(bat); }
            }
        }
    }
    found
}

// ---------------------------------------------------------------- standard HID Battery Strength (usage 0x06:0x20)
fn hid_standard() -> Vec<Battery> {
    let mut out = Vec::new();
    for path in hid_paths() {
        if path.to_lowercase().contains("vid_046d") { continue; } // Logitech is read over HID++ above
        let Some(f) = open(&path) else { continue };
        let Some(hi) = info(&f) else { continue };
        if let Some(p) = unsafe { battery_strength(&f, &hi) } {
            let kind = match (hi.usage_page, hi.usage) { (1, 6) => "Keyboard", (1, 2) => "Mouse", _ => "Device" };
            let mut name = [0u16; 128];
            let n = if unsafe { HidD_GetProductString(f.0, name.as_mut_ptr() as _, 256) } != 0 { from_w(&name) } else { kind.to_string() };
            out.push(Battery { name: n, kind, link: "USB", percent: p });
        }
    }
    out
}

unsafe fn battery_strength(f: &File, hi: &HidInfo) -> Option<i32> {
    let mut pp: PHIDP_PREPARSED_DATA = 0;
    if HidD_GetPreparsedData(f.0, &mut pp) == 0 { return None; }
    let mut result = None;
    for (report_type, len) in [(HidP_Feature, hi.feature_len), (HidP_Input, hi.input_len)] {
        if len == 0 || result.is_some() { continue; }
        let mut n: u16 = 64;
        let mut caps: Vec<HIDP_VALUE_CAPS> = vec![std::mem::zeroed(); 64];
        if HidP_GetValueCaps(report_type, caps.as_mut_ptr(), &mut n, pp) != HIDP_STATUS_SUCCESS { continue; }
        for c in &caps[..n as usize] {
            let has = c.UsagePage == 0x06 && if c.IsRange != 0 { c.Anonymous.Range.UsageMin <= 0x20 && 0x20 <= c.Anonymous.Range.UsageMax } else { c.Anonymous.NotRange.Usage == 0x20 };
            if !has { continue; }
            let mut buf = vec![0u8; len];
            buf[0] = c.ReportID;
            let got = if report_type == HidP_Feature { HidD_GetFeature(f.0, buf.as_mut_ptr() as _, len as u32) != 0 }
                      else { read(f, &mut buf, 250).is_some_and(|n| n > 0 && buf[0] == c.ReportID) }; // input reports come on the device's own schedule
            if !got { continue; }
            let mut v = 0u32;
            if HidP_GetUsageValue(report_type, 0x06, c.LinkCollection, 0x20, &mut v, pp, buf.as_mut_ptr() as _, len as u32) != HIDP_STATUS_SUCCESS { continue; }
            let (min, max) = (c.LogicalMin as i64, c.LogicalMax as i64);
            if max > min { result = Some((((v as i64 - min) * 100) / (max - min)).clamp(0, 100) as i32); break; }
        }
    }
    HidD_FreePreparsedData(pp);
    result
}
