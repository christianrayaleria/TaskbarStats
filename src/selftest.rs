// Development checks without a UI: --selftest, --layouttest, --fpstest <pid> <seconds> (same as 1.5.2).
use crate::{batteries, fmt, fps, layout, win::*};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW};

fn out(name: &str, lines: &[String]) { let _ = std::fs::write(exe_dir().join(name), lines.join("\r\n")); }

pub fn run() {
    let mut fails = Vec::new();
    let mut check = |ok: bool, what: &str| if !ok { fails.push(format!("FAIL: {what}")); };
    check(fmt::speed(33587.0) == "32.8 KB/s", "speed KB/s");
    check(fmt::speed(4.3 * 1_048_576.0) == "4.3 MB/s", "speed MB/s");
    check(fmt::temp(None) == "—", "missing value");
    let req = [0x11u8, 1, 0, 0x0A, 0x10, 0x04];
    check(batteries::matches(&[0x11, 1, 0, 0x0A, 6, 0, 0], &req).1.map(|p| p[0]) == Some(6), "HID++ reply");
    check(batteries::matches(&[0x11, 1, 0xFF, 0, 0x0A, 5, 0], &req) == (true, None), "HID++ error reply");
    check(!batteries::matches(&[0x11, 2, 0, 0x0A, 6, 0, 0], &req).0, "HID++ other device");
    // steady 60 fps, then 99 frames at 10 ms plus one 100 ms hitch
    let steady: Vec<f64> = (0..101).map(|i| i as f64 / 60.0).collect();
    check(fps::compute(&steady) == Some((60, 60)), "fps steady");
    let mut hitch = vec![0.0];
    for _ in 0..99 { let l = *hitch.last().unwrap(); hitch.push(l + 0.01); }
    let l = *hitch.last().unwrap(); hitch.push(l + 0.1);
    check(fps::compute(&hitch) == Some((92, 10)), "fps hitch");
    check(fps::compute(&[0.0; 5]) == None, "fps too few frames");
    out("selftest.txt", &if fails.is_empty() { vec!["ok".to_string()] } else { fails });
}

pub fn layout_test() {
    let mut bars: Vec<HWND> = Vec::new();
    unsafe {
        bars.push(FindWindowW(w("Shell_TrayWnd").as_ptr(), null()));
        let mut s: HWND = null_mut();
        loop {
            s = FindWindowExW(null_mut(), s, w("Shell_SecondaryTrayWnd").as_ptr(), null());
            if s.is_null() { break; }
            bars.push(s);
        }
    }
    let mut lines = Vec::new();
    for b in bars {
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let m = layout::measure_now(b);
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            lines.push(format!("taskbar on {}: {}  ({:.1} ms)", monitor_of(b).0,
                m.map_or("no result".into(), |(a, t)| format!("buttons end at {a}, tray starts at {t}, free {} px", t - a)), ms));
        }
    }
    out("layouttest.txt", &lines);
}

pub fn fps_test(args: &[String]) {
    let i = args.iter().position(|a| a == "--fpstest").unwrap_or(0);
    let pid: u32 = args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(0);
    let secs: u32 = args.get(i + 2).and_then(|v| v.parse().ok()).unwrap_or(10);
    let mut f = fps::Fps::new();
    f.start();
    if pid != 0 { f.force_target(pid); }
    let mut lines = Vec::new();
    for s in 1..=secs {
        std::thread::sleep(std::time::Duration::from_secs(1));
        lines.push(format!("{s}s: {}  running={} failed={}", f.read().map_or("no frames".into(), |(a, l)| format!("avg {a} / 1% low {l}")), f.running(), f.failed));
    }
    out("fpstest.txt", &lines);
}
