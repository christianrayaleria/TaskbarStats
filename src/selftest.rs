// Development checks without a UI: --selftest, --layouttest, --fpstest <pid> <seconds> (same as 1.5.2).
use crate::{batteries, fmt, fps, installer, layout, render, settings, update, win::*};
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
    // update check: the setup asset is found past the release's own "name", other assets are skipped
    let json = r#"{"tag_name": "v2.1.0","name":"TaskbarStats 2.1.0","assets":[{"name":"notes.txt","digest":"sha256:00","browser_download_url":"https://x/notes.txt"},
        {"name":"TaskbarStats-Setup.exe","uploader":{"login":"a"},"digest":"sha256:8D314D386EAEC2A7618667DAC4336DD925FFDAC6DCF1F01DD2B23554CB8E3DA7","browser_download_url":"https://github.com/x/TaskbarStats-Setup.exe"}]}"#;
    check(update::parse(json) == Some(("v2.1.0".into(), "https://github.com/x/TaskbarStats-Setup.exe".into(),
        "8d314d386eaec2a7618667dac4336dd925ffdac6dcf1f01dd2b23554cb8e3da7".into())), "update parse");
    check(update::parse(&json.replace("\"digest\":\"sha256:8D", "\"x\":\"")).is_none(), "update without checksum");
    check(installer::version("2.10.0") > installer::version("2.9.9") && installer::version("2.1.0") > installer::version("2.0.0"), "version compare");
    // icon maths: network speed on a log scale, bolt against the learned max, animation steps that can't alias
    check(render::net_level(500.0) == 0.0 && (render::net_level(1_000_000.0) - 0.6).abs() < 1e-4 && render::net_level(1e9) == 1.0, "net level");
    check(render::power_level(187.5, 375) == 0.5 && render::power_level(500.0, 375) == 1.0 && render::power_level(0.0, 375) == 0.0, "power level");
    let mut a = render::Anim { cpu: 1.0, down: 1.0, ..Default::default() };
    render::advance(&mut a, 0.1, 1); // the shortest frame
    check(a.cpu_angle <= 36.0 && a.down_pos <= 5.5 && a.gpu_angle == 0.0 && a.up_pos == 0.0, "frame steps under half a blade / arrow");
    let z = render::Anim::default();
    check(render::frame_ms(&z) == 0 && render::frame_ms(&render::Anim { cpu: 1.0, ..z }) == 100
        && render::frame_ms(&render::Anim { cpu: 0.02, ..z }) == 500 && render::frame_ms(&render::Anim { power: 0.3, ..z }) == 250, "frame rate");
    check(settings::parse_order("") == settings::ORDER && settings::parse_order("Ram, Cpu,Bogus,Ram")[..3] == ["Ram", "Cpu", "Gpu"] && settings::parse_order("Ram,Cpu").len() == 8, "stat order");
    let v = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    check(crate::bar::compact(&v(&["\u{1}cpu", "CPU 54°C", "CPU 7%"])) == v(&["\u{1}cpu", "54°C  7%"])
        && crate::bar::compact(&v(&["\u{1}vram", "VRAM 37%", "5.9 / 16.0 GB"])) == v(&["\u{1}vram", "37%"])
        && crate::bar::compact(&v(&["\u{1}fps", "FPS 144", "1% 98"])) == v(&["\u{1}fps", "144  1% 98"])
        && crate::bar::compact(&v(&["\u{1}bat:Mouse:71", "71%"])) == v(&["\u{1}bat:Mouse:71", "71%"]), "overlay cells");
    check(render::fps_level(150.0) == 0.5 && render::fps_level(999.0) == 1.0 && render::fps_color(59.0, 1, 2) == 2 && render::fps_color(60.0, 1, 2) == 1 && render::fps_color(10.0, 1, 2) == 0xFFE2_4B4A, "fps gauge");
    check(render::fade_step(255, 0, 250) == 0 && render::fade_step(0, 255, 16) == 17 && render::fade_step(250, 255, 100) == 255
        && render::fade_step(10, 0, 5000) == 0 && render::fade_step(128, 128, 16) == 128, "OLED fade step");
    {
        use windows_sys::Win32::Foundation::RECT;
        let m = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let max = RECT { left: -8, top: -8, right: 1928, bottom: 1088 }; // maximized window, taskbar auto-hidden
        let caption = windows_sys::Win32::UI::WindowsAndMessaging::WS_CAPTION;
        check(crate::bar::fills_screen(&m, &m, 0) && !crate::bar::fills_screen(&max, &m, caption)
            && !crate::bar::fills_screen(&RECT { left: 0, top: 0, right: 1280, bottom: 720 }, &m, 0), "game: fills screen");
    }
    let panel = crate::panel::check();
    check(panel.is_ok(), &format!("panel animation {panel:?}"));
    check(update::sha256_hex(b"abc") == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", "sha256");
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
        lines.push(format!("{s}s: {}  running={} failed={}", f.read().map_or("no frames".into(), |(a, l)| format!("avg {a} / 1% low {l}")), f.running(), f.failed)
            + &format!("  dxgi={:?} kernel={:?}", f.read_from(0), f.read_from(1)));
    }
    out("fpstest.txt", &lines);
}
