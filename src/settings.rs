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

/// Display style: 0 = text only, 1 = icons and text (default), 2 = icons only.
pub const TEXT: u32 = 0;
pub const ICONS_AND_TEXT: u32 = 1;
pub const ICONS: u32 = 2;

pub fn style() -> u32 { reg_dword(HKCU, KEY, "Style").filter(|v| *v <= ICONS).unwrap_or(ICONS_AND_TEXT) }
pub fn set_style(v: u32) { reg_set_dword(HKCU, KEY, "Style", v); }

/// Full scale for the power bolt: the highest CPU + GPU watts seen, never below 375 W (a typical CPU 125 W + GPU 250 W).
pub const POWER_FLOOR: u32 = 375;
pub fn power_max() -> u32 { reg_dword(HKCU, KEY, "PowerMax").unwrap_or(0).max(POWER_FLOOR) }
pub fn set_power_max(w: u32) { reg_set_dword(HKCU, KEY, "PowerMax", w); }

/// OLED mode: the stats fade out while the pointer is away from the taskbar. Off (Classic) by default.
pub fn oled() -> bool { reg_dword(HKCU, KEY, "Oled") == Some(1) }
pub fn set_oled(on: bool) { reg_set_dword(HKCU, KEY, "Oled", on as u32); }

/// Left-to-right order of the stats. Saved as "Cpu,Gpu,..."; unknown keys are dropped and missing ones added in default order.
pub const ORDER: [&str; 8] = ["Cpu", "Gpu", "Fps", "Net", "Ram", "Vram", "Power", "Batteries"];
pub fn order() -> Vec<&'static str> { parse_order(&reg_string(HKCU, KEY, "Order").unwrap_or_default()) }
pub fn parse_order(saved: &str) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = Vec::new();
    for k in saved.split(',').chain(ORDER) { if let Some(&o) = ORDER.iter().find(|o| **o == k.trim()) { if !v.contains(&o) { v.push(o); } } }
    v
}
pub fn set_order(v: &[&str]) { reg_set_string(HKCU, KEY, "Order", &v.join(",")); }

/// Gaming overlay: a pill over the game while the app in front is drawing frames. Off by default. Layout: 0 grid, 1 two-line, 2 slim.
pub const GRID: u32 = 0;
pub const TWO_LINE: u32 = 1;
pub const SLIM: u32 = 2;
pub fn overlay() -> bool { reg_dword(HKCU, KEY, "Overlay") == Some(1) }
pub fn set_overlay(on: bool) { reg_set_dword(HKCU, KEY, "Overlay", on as u32); }
pub fn overlay_layout() -> u32 { reg_dword(HKCU, KEY, "OverlayLayout").filter(|v| *v <= SLIM).unwrap_or(GRID) }
pub fn set_overlay_layout(v: u32) { reg_set_dword(HKCU, KEY, "OverlayLayout", v); }
/// Locked (click-through) unless the user unlocked it to drag it.
pub fn overlay_locked() -> bool { reg_dword(HKCU, KEY, "OverlayLocked") != Some(0) }
pub fn set_overlay_locked(on: bool) { reg_set_dword(HKCU, KEY, "OverlayLocked", on as u32); }
/// Last screen position of the overlay's top-left corner, "x,y".
pub fn overlay_pos() -> Option<(i32, i32)> {
    let v = reg_string(HKCU, KEY, "OverlayPos")?;
    let (x, y) = v.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}
pub fn set_overlay_pos(p: Option<(i32, i32)>) { reg_set_string(HKCU, KEY, "OverlayPos", &p.map_or(String::new(), |(x, y)| format!("{x},{y}"))); }
