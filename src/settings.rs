// Per-user display choices, HKCU\Software\TaskbarStats — the same keys as the C# version, so switching between them keeps settings.
use crate::win::*;
use std::cell::RefCell;
use std::collections::HashMap;

const KEY: &str = r"Software\TaskbarStats";

thread_local! {
    static CACHE: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
    static MONITOR: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Everything is shown by default except FPS, which is opt-in (it runs a Windows trace session).
pub fn show(section: &str) -> bool {
    if let Some(v) = CACHE.with(|c| c.borrow().get(section).copied()) { return v; }
    let raw = reg_dword(HKCU, KEY, &format!("Show{section}"));
    let v = if section == "Fps" { raw == Some(1) } else { raw != Some(0) };
    CACHE.with(|c| c.borrow_mut().insert(section.to_string(), v));
    v
}

pub fn set_show(section: &str, on: bool) {
    reg_set_dword(HKCU, KEY, &format!("Show{section}"), on as u32);
    CACHE.with(|c| c.borrow_mut().insert(section.to_string(), on));
}

/// Device name of the display the bar is shown on (e.g. \\.\DISPLAY2); empty = the main display.
pub fn monitor() -> String {
    if let Some(m) = MONITOR.with(|m| m.borrow().clone()) { return m; }
    let v = reg_string(HKCU, KEY, "Monitor").unwrap_or_default();
    MONITOR.with(|m| *m.borrow_mut() = Some(v.clone()));
    v
}

pub fn set_monitor(device: &str) {
    reg_set_string(HKCU, KEY, "Monitor", device);
    MONITOR.with(|m| *m.borrow_mut() = Some(device.to_string()));
}
