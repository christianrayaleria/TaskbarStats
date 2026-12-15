// The stats bar: a layered window that sits on a taskbar, between its last app button and its tray, plus the tray icon and menu.
// Event-driven like 1.5.2: a 1 s tick for the values, WinEvent hooks for taskbar moves and focus changes, nothing faster.
use crate::batteries::{self, Shared};
use crate::fps::Fps;
use crate::net::Net;
use crate::render::{self, Fonts};
use crate::sensors::{Readings, Sensors};
use crate::{fmt, installer, layout, settings, update, win::*};
use std::cell::{Cell, RefCell};
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, SetCapture, ReleaseCapture, MOD_CONTROL, MOD_SHIFT, MOD_NOREPEAT};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
const WM_SENSORS: u32 = WM_APP + 3;
const WM_UPDATE: u32 = WM_APP + 4;
const ID_SHOW: usize = 100;
const ID_DISPLAY: usize = 200;
const ID_STARTUP: usize = 300;
const ID_EXIT: usize = 400;
const ID_UPDATE: usize = 500;
const ID_STYLE: usize = 600; // + settings::TEXT / ICONS_AND_TEXT / ICONS
const ID_MODE: usize = 700; // + 0 Classic / 1 OLED
const ID_ORDER: usize = 800; // + 2 × position (+1 = move right); ID_ORDER + 99 = reset
const HOVER_MS: u32 = 250; // OLED pointer check while settled; a few µs of work each
const LINGER_MS: u64 = 1000; // OLED: stay shown this long after the pointer leaves the taskbar

const SECTIONS: [(&str, &str); 8] = [
    ("Cpu", "CPU (temperature, usage)"), ("Gpu", "GPU (temperature, usage)"), ("Net", "Download / upload"), ("Ram", "RAM"), ("Vram", "VRAM (graphics memory)"),
    ("Fps", "FPS (average, 1% low)"), ("Power", "Power (CPU / GPU watts)"), ("Batteries", "Device batteries (mouse, keyboard, ...)"),
];

// Segoe Fluent Icons code points: keyboard, mouse, headphones, battery
fn glyph(kind: &str) -> String {
    char::from_u32(match kind { "Keyboard" => 0xE765, "Mouse" => 0xE962, "Headset" => 0xE7F6, _ => 0xE83F }).unwrap().to_string()
}

// two = 2-row lines (+ widest placeholders that keep the bar from jittering), three = 3-row lines (None = same as two),
// skip3 = hidden in 3-row mode, prio = lower is kept longer when space runs out
struct Col { prio: i32, two: Vec<String>, three: Option<Vec<String>>, skip3: bool }

struct Bar {
    hwnd: HWND, tip: HWND, tip_text: Vec<u16>, icon: HICON,
    sensors: Option<Sensors>, net: Net, fps: Fps, batteries: Arc<Shared>, scan: Sender<usize>,
    fonts: Fonts, fg: (u8, u8, u8), dirty: bool, visible: bool, drawn: (i32, i32), placed_at: (i32, i32),
    cols: Vec<Col>, shown: Vec<Vec<String>>, gap_used: i32, shown_rows: i32,
    target_bar: HWND, target_bounds: RECT,
    layout: Option<(i32, i32)>, layout_for: HWND, layout_stale: bool, scanning: bool, last_scan: u64,
    loc_hook: HWINEVENTHOOK, fg_hook: HWINEVENTHOOK, hooked_tray: HWND,
    ticks: u64, startup: bool, displays: Vec<String>,
    style: u32, power_max: u32, anim: render::Anim, motion: bool, frame_ms: u32, last_frame: u64, frames: u64,
    oled: bool, last_over: u64, last_fade: u64, fade_ms: u32,
    // gaming overlay: a second window shown instead of the bar while the app in front draws frames
    ov_hwnd: HWND, ov_fonts: Fonts, ov_on: bool, ov_layout: u32, ov_locked: bool, gaming: bool, ov_cols: Vec<Vec<String>>,
    ov_shown: bool, ov_pos: Option<(i32, i32)>, ov_drag: Option<(i32, i32)>, ov_lock_x: i32,
}

thread_local! {
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

/// Runs `f` on the bar unless it is already in use further up the stack (a re-entrant Windows callback): then the event is dropped,
/// which is safe because the 1 s tick re-does everything anyway.
fn with<R>(f: impl FnOnce(&mut Bar) -> R) -> Option<R> {
    BAR.with(|b| b.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

pub fn run() {
    unsafe {
        let hinst = GetModuleHandleW(null());
        let icc = INITCOMMONCONTROLSEX { dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_WIN95_CLASSES };
        InitCommonControlsEx(&icc);
        let cls = w("TaskbarStatsBar");
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst, lpszClassName: cls.as_ptr(), ..std::mem::zeroed() };
        RegisterClassW(&wc);
        // WS_EX_TRANSPARENT: clicks and the pointer pass through to the taskbar (so an auto-hide taskbar stays open over the stats)
        let hwnd = CreateWindowExW(WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST, cls.as_ptr(), w("TaskbarStats").as_ptr(),
                                   WS_POPUP, 0, 0, 1, 1, null_mut(), null_mut(), hinst, null());
        TASKBAR_CREATED.with(|t| t.set(RegisterWindowMessageW(w("TaskbarCreated").as_ptr())));
        let ov_cls = w("TaskbarStatsOverlay");
        let wc = WNDCLASSW { lpfnWndProc: Some(ov_wndproc), hInstance: hinst, lpszClassName: ov_cls.as_ptr(), ..std::mem::zeroed() };
        RegisterClassW(&wc);
        // never takes focus from the game; click-through (WS_EX_TRANSPARENT) while locked
        let ov_locked = settings::overlay_locked();
        let ov_hwnd = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | if ov_locked { WS_EX_TRANSPARENT } else { 0 },
                                      ov_cls.as_ptr(), w("TaskbarStats overlay").as_ptr(), WS_POPUP, 0, 0, 1, 1, null_mut(), null_mut(), hinst, null());

        let mut icon: HICON = null_mut();
        LoadIconMetric(hinst, 1 as _, LIM_SMALL, &mut icon);
        let tip = CreateWindowExW(WS_EX_TOPMOST, TOOLTIPS_CLASSW, null(), WS_POPUP | TTS_ALWAYSTIP | TTS_NOPREFIX, CW_USEDEFAULT, CW_USEDEFAULT,
                                  CW_USEDEFAULT, CW_USEDEFAULT, hwnd, null_mut(), hinst, null());
        let mut bar = Bar {
            hwnd, tip, tip_text: w("TaskbarStats"), icon,
            sensors: None, net: Net::new(), fps: Fps::new(), batteries: batteries::start(settings::show("Batteries")), scan: layout::worker(hwnd),
            fonts: Fonts::new(), fg: (255, 255, 255), dirty: true, visible: false, drawn: (0, 0), placed_at: (i32::MIN, i32::MIN),
            cols: Vec::new(), shown: Vec::new(), gap_used: 18, shown_rows: 2,
            target_bar: null_mut(), target_bounds: std::mem::zeroed(),
            layout: None, layout_for: null_mut(), layout_stale: true, scanning: false, last_scan: 0,
            loc_hook: null_mut(), fg_hook: null_mut(), hooked_tray: null_mut(),
            ticks: 0, startup: installer::is_installed_copy() && installer::start_with_windows(), displays: Vec::new(),
            style: settings::style(), power_max: settings::power_max(), anim: render::Anim { flicker: 1.0, ..Default::default() }, motion: true, frame_ms: 0, last_frame: 0, frames: 0,
            oled: false, last_over: 0, last_fade: 0, fade_ms: 0,
            ov_hwnd, ov_fonts: Fonts::new(), ov_on: false, ov_layout: settings::overlay_layout(), ov_locked, gaming: false, ov_cols: Vec::new(),
            ov_shown: false, ov_pos: settings::overlay_pos(), ov_drag: None, ov_lock_x: i32::MAX,
        };
        bar.add_tool();
        bar.tray(NIM_ADD);
        bar.read_theme();
        // no fast timer: the taskbar tells us when it moves (auto-hide slide, resize, new monitor) and when focus changes
        bar.fg_hook = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, null_mut(), Some(win_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        SetTimer(hwnd, 1, 1000, None);
        bar.set_oled(settings::oled());
        bar.set_overlay(settings::overlay());

        // driver and GPU-library start-up take a while: open the sensors off the UI thread so the bar appears immediately
        let (c, g, m) = (settings::show("Cpu") || settings::show("Power"), settings::show("Gpu") || settings::show("Power") || settings::show("Vram"), settings::show("Ram"));
        let h = hwnd as usize;
        std::thread::spawn(move || {
            let s = Box::new(Sensors::open(c, g, m));
            PostMessageW(h as HWND, WM_SENSORS, 0, Box::into_raw(s) as isize);
        });
        // one update check per start; a newer release installs itself (the setup closes this app and starts the new one)
        std::thread::spawn(move || {
            let Some(r) = update::check_at_startup() else { return };
            if let Err(e) = update::install(&r) {
                let text = Box::new(format!("Couldn't update to {}: {e}", r.version));
                PostMessageW(h as HWND, WM_UPDATE, 0, Box::into_raw(text) as isize);
            }
        });
        BAR.with(|b| *b.borrow_mut() = Some(bar));
        with(|b| b.tick());

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 { TranslateMessage(&msg); DispatchMessageW(&msg); }
    }
}

unsafe extern "system" fn win_event(_: HWINEVENTHOOK, ev: u32, hwnd: HWND, id_object: i32, _: i32, _: u32, _: u32) {
    with(|b| {
        if ev == EVENT_SYSTEM_FOREGROUND { b.fps.foreground(hwnd); }
        if id_object == 0 { b.layout_stale = true; b.place(); }
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => { match wp { 2 => { with(|b| b.frame()); } 3 => { with(|b| b.hover()); } _ => { with(|b| b.tick()); } } 0 }
        WM_HOTKEY => { with(|b| b.set_locked(!b.ov_locked)); 0 }
        WM_TRAY => {
            let m = (lp & 0xFFFF) as u32;
            if m == WM_RBUTTONUP || m == WM_CONTEXTMENU { menu(hwnd); }
            0
        }
        WM_UPDATE => {
            // a failed automatic update: say so quietly; "Check for updates" in the menu can retry
            let text = Box::from_raw(lp as *mut String);
            with(move |b| b.notify("TaskbarStats update failed", &text));
            0
        }
        WM_SENSORS => {
            let s = Box::from_raw(lp as *mut Sensors);
            with(move |b| { b.sensors = Some(*s); b.tick(); });
            0
        }
        layout::WM_LAYOUT => { with(|b| b.on_layout(wp as HWND, layout::unpack(lp))); 0 }
        WM_DISPLAYCHANGE => { with(|b| { b.refresh_target(); b.layout_stale = true; b.place(); }); 0 }
        WM_SETTINGCHANGE => {
            if lp != 0 && from_wptr(lp as *const u16) == "ImmersiveColorSet" { with(|b| { b.read_theme(); b.dirty = true; b.place(); }); }
            0
        }
        WM_DESTROY => {
            with(|b| b.shutdown());
            PostQuitMessage(0);
            0
        }
        _ if msg == TASKBAR_CREATED.with(|t| t.get()) && msg != 0 => {
            // explorer restarted: the tray icon is gone and the taskbar is a new window
            with(|b| { b.tray(NIM_ADD); b.refresh_target(); b.layout_stale = true; b.place(); });
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe extern "system" fn ov_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT, // clicking the overlay never takes focus from the game
        WM_SETCURSOR => { SetCursor(LoadCursorW(null_mut(), IDC_SIZEALL)); 1 }
        WM_LBUTTONDOWN => { let x = (lp & 0xFFFF) as i16 as i32; with(|b| b.ov_down(x)); 0 }
        WM_MOUSEMOVE => { with(|b| b.ov_move()); 0 }
        WM_LBUTTONUP | WM_CAPTURECHANGED => { with(|b| b.ov_up()); 0 }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn menu(hwnd: HWND) {
    // build with the bar borrowed, show it without (the menu runs its own message loop and the tick keeps running)
    let Some((m, displays)) = with(|b| unsafe { b.build_menu() }) else { return };
    let cmd = unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        let c = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(m);
        c as usize
    };
    if cmd == 0 { return; }
    if (ID_SHOW..ID_SHOW + SECTIONS.len()).contains(&cmd) {
        let key = SECTIONS[cmd - ID_SHOW].0;
        settings::set_show(key, !settings::show(key));
        with(|b| b.tick());
    } else if (ID_DISPLAY..ID_DISPLAY + 1 + displays.len()).contains(&cmd) {
        settings::set_monitor(if cmd == ID_DISPLAY { "" } else { &displays[cmd - ID_DISPLAY - 1] });
        with(|b| { b.refresh_target(); b.layout_stale = true; b.last_scan = 0; b.tick(); });
    } else if cmd == ID_STARTUP {
        let on = with(|b| !b.startup).unwrap_or(false);
        match installer::set_start_with_windows(on) {
            Ok(()) => { with(|b| b.startup = on); }
            Err(e) => { message_box(&e, MB_OK | MB_ICONERROR); }
        }
    } else if (ID_STYLE..=ID_STYLE + settings::ICONS as usize).contains(&cmd) {
        let v = (cmd - ID_STYLE) as u32;
        settings::set_style(v);
        with(|b| { b.style = v; b.tick(); });
    } else if cmd == ID_MODE || cmd == ID_MODE + 1 {
        let on = cmd == ID_MODE + 1;
        settings::set_oled(on);
        with(|b| b.set_oled(on));
    } else if cmd == ID_MODE + 2 {
        let on = !settings::overlay();
        settings::set_overlay(on);
        with(|b| { b.set_overlay(on); b.tick(); });
    } else if (ID_MODE + 10..=ID_MODE + 10 + settings::SLIM as usize).contains(&cmd) {
        let v = (cmd - ID_MODE - 10) as u32;
        settings::set_overlay_layout(v);
        with(|b| { b.ov_layout = v; b.tick(); });
    } else if cmd == ID_MODE + 3 {
        with(|b| b.set_locked(!b.ov_locked));
    } else if cmd == ID_MODE + 4 {
        settings::set_overlay_pos(None);
        with(|b| { b.ov_pos = None; b.tick(); });
    } else if cmd == ID_ORDER + 99 {
        settings::set_order(&settings::ORDER);
        with(|b| b.tick());
    } else if (ID_ORDER..ID_ORDER + 2 * settings::ORDER.len()).contains(&cmd) {
        let (i, right) = ((cmd - ID_ORDER) / 2, (cmd - ID_ORDER) % 2 == 1);
        let mut order = settings::order();
        let j = if right { i + 1 } else { i.wrapping_sub(1) };
        if j < order.len() { order.swap(i, j); settings::set_order(&order); }
        with(|b| b.tick());
    } else if cmd == ID_UPDATE {
        std::thread::spawn(update::check_by_hand);
    } else if cmd == ID_EXIT {
        unsafe { DestroyWindow(hwnd); }
    }
}

impl Bar {
    fn g(&self, v: i32) -> i32 { (v as f32 * self.fonts.dpi as f32 / 96.0).round() as i32 } // design px -> this monitor's DPI

    unsafe fn build_menu(&mut self) -> (HMENU, Vec<String>) {
        let flag = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
        let show = CreatePopupMenu();
        for (i, (key, label)) in SECTIONS.iter().enumerate() { AppendMenuW(show, MF_STRING | flag(settings::show(key)), ID_SHOW + i, w(label).as_ptr()); }
        // one entry per connected display, built each time so it is always current
        let display = CreatePopupMenu();
        let cur = settings::monitor();
        AppendMenuW(display, MF_STRING | flag(cur.is_empty()), ID_DISPLAY, w("Main display").as_ptr());
        self.displays.clear();
        for (i, (dev, r, primary)) in monitors().into_iter().enumerate() {
            let n = dev.trim_start_matches(r"\\.\DISPLAY");
            let label = format!("Display {n}: {}×{}{}", r.right - r.left, r.bottom - r.top, if primary { " (main)" } else { "" });
            AppendMenuW(display, MF_STRING | flag(cur == dev), ID_DISPLAY + 1 + i, w(&label).as_ptr());
            self.displays.push(dev);
        }
        let style = CreatePopupMenu();
        for (v, label) in [(settings::ICONS_AND_TEXT, "Icons and text"), (settings::ICONS, "Icons only"), (settings::TEXT, "Text only")] {
            AppendMenuW(style, MF_STRING | flag(self.style == v), ID_STYLE + v as usize, w(label).as_ptr());
        }
        let mode = CreatePopupMenu();
        AppendMenuW(mode, MF_STRING | flag(!self.oled), ID_MODE, w("Classic").as_ptr());
        AppendMenuW(mode, MF_STRING | flag(self.oled), ID_MODE + 1, w("OLED").as_ptr());
        AppendMenuW(mode, MF_SEPARATOR, 0, null());
        AppendMenuW(mode, MF_STRING | flag(self.ov_on), ID_MODE + 2, w("Gaming overlay").as_ptr());
        let layout = CreatePopupMenu();
        for (v, label) in [(settings::GRID, "Grid"), (settings::TWO_LINE, "Two-line"), (settings::SLIM, "Slim")] {
            AppendMenuW(layout, MF_STRING | flag(self.ov_layout == v), ID_MODE + 10 + v as usize, w(label).as_ptr());
        }
        let on = if self.ov_on { 0 } else { MF_GRAYED };
        AppendMenuW(mode, MF_POPUP | on, layout as usize, w("Overlay layout").as_ptr());
        AppendMenuW(mode, MF_STRING | on | flag(self.ov_locked), ID_MODE + 3, w("Lock overlay\tCtrl+Shift+L").as_ptr());
        AppendMenuW(mode, MF_STRING | on, ID_MODE + 4, w("Reset overlay position").as_ptr());
        // Arrange: the stats in their current order, each with Move left / Move right
        let arrange = CreatePopupMenu();
        let order = settings::order();
        for (i, key) in order.iter().enumerate() {
            let sub = CreatePopupMenu();
            AppendMenuW(sub, MF_STRING | if i == 0 { MF_GRAYED } else { 0 }, ID_ORDER + 2 * i, w("Move left").as_ptr());
            AppendMenuW(sub, MF_STRING | if i + 1 == order.len() { MF_GRAYED } else { 0 }, ID_ORDER + 2 * i + 1, w("Move right").as_ptr());
            AppendMenuW(arrange, MF_POPUP, sub as usize, w(short_name(key)).as_ptr());
        }
        AppendMenuW(arrange, MF_SEPARATOR, 0, null());
        AppendMenuW(arrange, MF_STRING, ID_ORDER + 99, w("Reset to default order").as_ptr());
        let m = CreatePopupMenu();
        AppendMenuW(m, MF_POPUP, show as usize, w("Show").as_ptr());
        AppendMenuW(m, MF_POPUP, arrange as usize, w("Arrange").as_ptr());
        AppendMenuW(m, MF_POPUP, style as usize, w("Style").as_ptr());
        AppendMenuW(m, MF_POPUP, mode as usize, w("Mode").as_ptr());
        AppendMenuW(m, MF_POPUP, display as usize, w("Display").as_ptr());
        let installed = installer::is_installed_copy();
        AppendMenuW(m, MF_STRING | flag(installed && self.startup) | if installed { 0 } else { MF_GRAYED }, ID_STARTUP, w("Start with Windows").as_ptr());
        AppendMenuW(m, MF_SEPARATOR, 0, null());
        AppendMenuW(m, MF_STRING, ID_UPDATE, w("Check for updates").as_ptr());
        AppendMenuW(m, MF_SEPARATOR, 0, null());
        AppendMenuW(m, MF_STRING, ID_EXIT, w("Exit").as_ptr());
        (m, self.displays.clone())
    }

    /// A tray notification (a toast on Windows 11).
    fn notify(&self, title: &str, text: &str) {
        unsafe {
            let mut d: NOTIFYICONDATAW = std::mem::zeroed();
            d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            d.hWnd = self.hwnd;
            d.uID = 1;
            d.uFlags = NIF_INFO;
            d.dwInfoFlags = NIIF_INFO;
            let (t, x) = (w(title), w(text));
            d.szInfoTitle[..t.len().min(64)].copy_from_slice(&t[..t.len().min(64)]);
            d.szInfo[..x.len().min(256)].copy_from_slice(&x[..x.len().min(256)]);
            Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }

    fn tray(&self, op: u32) {
        unsafe {
            let mut d: NOTIFYICONDATAW = std::mem::zeroed();
            d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            d.hWnd = self.hwnd;
            d.uID = 1;
            d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            d.uCallbackMessage = WM_TRAY;
            d.hIcon = self.icon;
            // the stats are click-through, so the tray icon's tooltip is where the battery names (and, with icons only, the values) show
            let n = self.tip_text.len().min(d.szTip.len() - 1);
            d.szTip[..n].copy_from_slice(&self.tip_text[..n]);
            Shell_NotifyIconW(op, &d);
        }
    }

    fn tool(&mut self) -> TTTOOLINFOW {
        let mut ti: TTTOOLINFOW = unsafe { std::mem::zeroed() };
        ti.cbSize = std::mem::size_of::<TTTOOLINFOW>() as u32;
        ti.uFlags = TTF_IDISHWND | TTF_SUBCLASS;
        ti.hwnd = self.hwnd;
        ti.uId = self.hwnd as usize;
        ti.lpszText = self.tip_text.as_mut_ptr();
        ti
    }

    fn add_tool(&mut self) {
        let ti = self.tool();
        unsafe {
            SendMessageW(self.tip, TTM_ADDTOOLW, 0, &ti as *const _ as LPARAM);
            SendMessageW(self.tip, TTM_SETMAXTIPWIDTH, 0, 600);
        }
    }

    fn set_tip(&mut self, text: &str) {
        let t = w(text);
        if t == self.tip_text { return; }
        self.tip_text = t;
        let ti = self.tool();
        unsafe { SendMessageW(self.tip, TTM_UPDATETIPTEXTW, 0, &ti as *const _ as LPARAM); }
        self.tray(NIM_MODIFY);
    }


    fn read_theme(&mut self) {
        let light = reg_dword(HKCU, r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "SystemUsesLightTheme") == Some(1);
        self.fg = if light { (0, 0, 0) } else { (255, 255, 255) };
    }

    fn add(&mut self, prio: i32, two: Vec<String>, three: Option<Vec<String>>, skip3: bool) { self.cols.push(Col { prio, two, three, skip3 }); }

    fn tick(&mut self) {
        if self.asleep() { return; }
        let show = settings::show;
        self.refresh_target();
        if let Some(s) = &mut self.sensors {
            s.configure(show("Cpu") || show("Power"), show("Gpu") || show("Power") || show("Vram"), show("Ram"));
            s.update();
        }
        let r = self.sensors.as_ref().map(|s| s.readings).unwrap_or_default();
        if show("Net") { self.net.update(); }
        if show("Fps") || self.ov_on { self.fps.start(); } else if self.fps.running() { self.fps.stop(); } // the overlay finds games by their frames
        let was_gaming = self.gaming;
        self.gaming = self.ov_on && self.fps.read().is_some();
        self.batteries.wanted.store(show("Batteries"), Ordering::Relaxed);
        self.update_levels(&r);
        if self.gaming { // the overlay always shows icons and text, whatever the bar's style
            self.build_columns(&r, settings::ICONS_AND_TEXT);
            // icon + its two lines (a stat's column also carries its widest-value samples after them, for sizing the bar)
            self.ov_cols = self.cols.iter().map(|c| c.two[..c.two.len().min(3)].to_vec()).collect();
        }
        self.build_columns(&r, self.style);
        if self.gaming { self.anim.liquid = self.ov_cols.iter().any(|c| c[0].contains("bat:")); }
        if was_gaming && !self.gaming {
            self.hide_overlay();
            if self.asleep() { unsafe { KillTimer(self.hwnd, 1); } } // OLED was faded out under the game: back to sleep
        }

        let bats = self.batteries.current.lock().map(|b| b.clone()).unwrap_or_default();
        let mut lines: Vec<String> = Vec::new();
        if self.style == settings::ICONS { // the icons carry no numbers, so the tooltip does
            if show("Cpu") { lines.push(format!("CPU {}, {}", fmt::temp(r.cpu_temp), fmt::pct(r.cpu_load))); }
            if show("Gpu") { lines.push(format!("GPU {}, {}", fmt::temp(r.gpu_temp), fmt::pct(r.gpu_load))); }
            if show("Net") { lines.push(format!("↓ {}   ↑ {}", fmt::speed(self.net.down), fmt::speed(self.net.up))); }
            if show("Ram") { lines.push(format!("RAM {}", fmt::pct(r.ram_load))); }
            if show("Vram") { lines.push(format!("VRAM {}", fmt::pct(vram_pct(&r)))); }
            if show("Fps") { if let Some((a, l)) = self.fps.read() { lines.push(format!("FPS {a}, 1% low {l}")); } }
            if show("Power") { lines.push(format!("CPU {}, GPU {} (bolt full at {} W)", fmt::watt(r.cpu_power), fmt::watt(r.gpu_power), self.power_max)); }
        }
        lines.extend(bats.iter().map(|b| format!("{} ({})   {}%", b.name, b.link, b.percent)));
        let mut tip = if lines.is_empty() { "TaskbarStats".to_string() } else { lines.join("\n") };
        if r.cpu_temp.is_none() && show("Cpu") { tip += "\nCPU temp / watts unavailable (PawnIO driver not loaded)"; }
        if show("Fps") && self.fps.failed { tip += "\nFPS unavailable (could not start the Windows event trace)"; }
        self.set_tip(&tip);

        self.ticks += 1;
        if self.ticks % 10 == 0 { self.read_theme(); } // backstop for the theme-change message
        if self.ticks % 30 == 0 { self.layout_stale = true; } // backstop: the event hooks catch nearly every taskbar change
        self.dirty = true;
        self.place();
    }

    fn build_columns(&mut self, r: &Readings, style: u32) {
        let show = settings::show;
        self.cols.clear();
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        // with 3 rows the watts go under temperature and usage, and RAM % under the network speeds
        let fold = show("Cpu") && show("Gpu") && show("Power");
        let fold_ram = show("Net") && show("Ram");
        self.anim.liquid = false;
        for key in settings::order() {
            match key {
                "Cpu" if show("Cpu") => {
                    let (t, l, p) = (format!("CPU {}", fmt::temp(r.cpu_temp)), format!("CPU {}", fmt::pct(r.cpu_load)), format!("CPU {}", fmt::watt(r.cpu_power)));
                    self.add(1, s(&[&t, &l, "CPU 100°C", "CPU 100%"]), fold.then(|| s(&[&t, &l, &p, "CPU 100°C", "CPU 100%", "CPU 999 W"])), false);
                }
                "Gpu" if show("Gpu") => {
                    let (t, l, p) = (format!("GPU {}", fmt::temp(r.gpu_temp)), format!("GPU {}", fmt::pct(r.gpu_load)), format!("GPU {}", fmt::watt(r.gpu_power)));
                    self.add(2, s(&[&t, &l, "GPU 100°C", "GPU 100%"]), fold.then(|| s(&[&t, &l, &p, "GPU 100°C", "GPU 100%", "GPU 999 W"])), false);
                }
                "Net" if show("Net") => {
                    let (d, u, m) = (format!("↓ {}", fmt::speed(self.net.down)), format!("↑ {}", fmt::speed(self.net.up)), format!("RAM {}", fmt::pct(r.ram_load)));
                    self.add(3, s(&[&d, &u, "↓ 999.9 KB/s", "↑ 999.9 KB/s"]), fold_ram.then(|| s(&[&d, &u, &m, "↓ 999.9 KB/s", "↑ 999.9 KB/s", "RAM 100%"])), false);
                }
                "Fps" if show("Fps") => {
                    let (a, l) = match self.fps.read() { Some((a, l)) => (format!("FPS {a}"), format!("1% {l}")), None => ("FPS —".into(), "1% —".into()) };
                    self.add(1, s(&[&a, &l, "FPS 999", "1% 999"]), None, false);
                }
                "Ram" if show("Ram") => {
                    let ram = match (r.ram_used, r.ram_avail) { (Some(u), Some(a)) => format!("{:.1} / {:.1} GB", u, u + a), _ => "—".into() };
                    self.add(4, s(&[&format!("RAM {}", fmt::pct(r.ram_load)), &ram, "RAM 100%", "99.9 / 99.9 GB"]), None, fold_ram);
                }
                "Vram" if show("Vram") => {
                    let v = match (r.vram_used, r.vram_total) { (Some(u), Some(t)) => format!("{:.1} / {:.1} GB", u, t), _ => "—".into() };
                    self.add(4, s(&[&format!("VRAM {}", fmt::pct(vram_pct(r))), &v, "VRAM 100%", "99.9 / 99.9 GB"]), None, false);
                }
                "Power" if show("Power") => {
                    self.add(5, s(&[&format!("CPU {}", fmt::watt(r.cpu_power)), &format!("GPU {}", fmt::watt(r.gpu_power)), "CPU 999 W", "GPU 999 W"]), None, fold);
                }
                "Batteries" if show("Batteries") => { // one icon + % per device that reported a battery; devices that can't report never appear
                    let bats = self.batteries.current.lock().map(|b| b.clone()).unwrap_or_default();
                    self.anim.liquid = style != settings::TEXT && !bats.is_empty();
                    for b in bats {
                        let pct = format!("{}%", b.percent);
                        // icon styles: the device's outline filled with liquid to its level; text only: the Fluent glyph as before
                        let col = match style {
                            settings::TEXT => vec![glyph(b.kind), pct],
                            settings::ICONS => vec![format!("{}bat:{}:{}", render::ICON, b.kind, b.percent)],
                            _ => vec![format!("{}bat:{}:{}", render::ICON, b.kind, b.percent), pct],
                        };
                        self.add(6, col, None, false);
                    }
                }
                _ => {}
            }
        }
        if style != settings::TEXT {
            // the stat's icon goes in front of its lines; icons-only keeps just the icon (values are in the tooltip)
            let tags = [(1, "cpu"), (2, "gpu"), (3, "net"), (4, "ram"), (5, "power")];
            for c in self.cols.iter_mut() {
                let Some(&(_, mut tag)) = tags.iter().find(|(p, _)| *p == c.prio) else { continue };
                if c.two[0].starts_with("VRAM") { tag = "vram"; } // shares RAM's priority
                if c.two[0].starts_with("FPS") { tag = "fps"; } // shares the CPU's priority
                let tag = format!("{}{tag}", render::ICON);
                if style == settings::ICONS { c.two = vec![tag]; c.three = None; c.skip3 = false; }
                else { c.two.insert(0, tag.clone()); if let Some(t) = &mut c.three { t.insert(0, tag); } }
            }
        }
    }

    // Which taskbar the bar lives on: the main one, or the one on the display chosen in the menu (main if that one is gone).
    fn refresh_target(&mut self) {
        unsafe {
            let main = FindWindowW(w("Shell_TrayWnd").as_ptr(), null());
            let want = settings::monitor();
            let mut pick = main;
            if !want.is_empty() && (main.is_null() || monitor_of(main).0 != want) {
                let mut s: HWND = null_mut();
                loop {
                    s = FindWindowExW(null_mut(), s, w("Shell_SecondaryTrayWnd").as_ptr(), null());
                    if s.is_null() { break; }
                    if monitor_of(s).0 == want { pick = s; break; }
                }
            }
            self.target_bar = pick;
            self.target_bounds = if pick.is_null() { std::mem::zeroed() } else { monitor_of(pick).1 };
        }
    }

    // (re)hook the taskbar's own thread; explorer restarting gives it a new window
    fn watch_taskbar(&mut self, tray: HWND) {
        if tray == self.hooked_tray { return; }
        unsafe {
            if !self.loc_hook.is_null() { UnhookWinEvent(self.loc_hook); }
            self.hooked_tray = tray;
            self.loc_hook = null_mut();
            if tray.is_null() { return; }
            let mut pid = 0;
            let tid = GetWindowThreadProcessId(tray, &mut pid);
            self.loc_hook = SetWinEventHook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE, null_mut(), Some(win_event), pid, tid, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        }
    }

    fn request_scan(&mut self, bar: HWND) {
        if self.scanning || now_ms().saturating_sub(self.last_scan) < 1500 { return; }
        self.scanning = true;
        self.layout_stale = false;
        self.last_scan = now_ms();
        if self.scan.send(bar as usize).is_err() { self.scanning = false; }
    }

    fn on_layout(&mut self, bar: HWND, m: Option<(i32, i32)>) {
        self.scanning = false;
        let same = self.layout_for == bar && self.layout == m;
        self.layout_for = bar;
        self.layout = m;
        if !same { self.dirty = true; self.place(); }
    }

    fn items(&self, rows: i32, which: &[usize]) -> Vec<Vec<String>> {
        which.iter().filter(|&&i| rows == 2 || !self.cols[i].skip3)
            .map(|&i| if rows == 3 { self.cols[i].three.clone().unwrap_or_else(|| self.cols[i].two.clone()) } else { self.cols[i].two.clone() })
            .collect()
    }

    // The roomiest layout that still shows everything: 2 rows at full size, then 3 compact rows, each with the gaps tightened as far
    // as needed. Only when even that doesn't fit are the least important columns dropped (from the denser layout).
    fn fit(&mut self, avail: i32) -> (Vec<Vec<String>>, i32, i32, i32) {
        let all: Vec<usize> = (0..self.cols.len()).collect();
        let modes: &[i32] = if self.fonts.can3 { &[2, 3] } else { &[2] };
        for &rows in modes {
            let list = self.items(rows, &all);
            for g in [18, 12, 8] {
                let gap = self.g(g);
                let w = render::width(&mut self.fonts, &list, gap, rows);
                if w <= avail { return (list, gap, rows, w); }
            }
        }
        let dense = if self.fonts.can3 { 3 } else { 2 };
        let mut order = all.clone();
        order.sort_by(|&a, &b| self.cols[b].prio.cmp(&self.cols[a].prio).then(b.cmp(&a)));
        let mut keep = all.clone();
        for d in order {
            keep.retain(|&k| k != d);
            if keep.is_empty() { break; }
            let list = self.items(dense, &keep);
            let gap = self.g(8);
            let w = render::width(&mut self.fonts, &list, gap, dense);
            if w <= avail { return (list, gap, dense, w); }
        }
        (Vec::new(), self.g(8), 2, 0)
    }

    /// Faded out in OLED mode: nothing is read, drawn or animated until the pointer comes back to the taskbar.
    fn asleep(&self) -> bool { self.oled && self.fonts.alpha == 0 && !self.gaming }

    fn set_oled(&mut self, on: bool) {
        self.oled = on;
        self.last_over = now_ms(); // start shown; the fade-out begins LINGER_MS after the pointer is off the taskbar
        self.fade_ms = 0;
        unsafe { if on { self.set_hover_timer(HOVER_MS); } else { KillTimer(self.hwnd, 3); SetTimer(self.hwnd, 1, 1000, None); } }
        if !on && self.fonts.alpha != 255 { render::set_alpha(self.hwnd, &mut self.fonts, 255); self.tick(); }
    }

    fn set_hover_timer(&mut self, ms: u32) {
        if ms != self.fade_ms { unsafe { SetTimer(self.hwnd, 3, ms, None); } self.fade_ms = ms; }
    }

    /// OLED: one pointer check (timer 3). Fades toward shown while the pointer is on the taskbar or left it under LINGER_MS ago.
    fn hover(&mut self) {
        if !self.oled { return; }
        if self.ov_on && self.asleep() && self.fps.read().is_some() { // a game started while faded out: the overlay takes over
            self.gaming = true;
            unsafe { SetTimer(self.hwnd, 1, 1000, None); }
            self.tick();
        }
        if self.gaming { self.set_hover_timer(HOVER_MS); return; } // the bar is hidden under the overlay anyway
        let now = now_ms();
        let mut over = false;
        unsafe {
            let mut p: POINT = std::mem::zeroed();
            let mut tb: RECT = std::mem::zeroed();
            if !self.target_bar.is_null() && GetCursorPos(&mut p) != 0 && GetWindowRect(self.target_bar, &mut tb) != 0 {
                over = p.x >= tb.left && p.x < tb.right && p.y >= tb.top && p.y < tb.bottom;
            }
        }
        if over { self.last_over = now; }
        let want = if now.saturating_sub(self.last_over) < LINGER_MS { 255 } else { 0 };
        let a = self.fonts.alpha;
        if a == want { self.set_hover_timer(HOVER_MS); return; }
        if a == 0 { // waking: fresh numbers first, then fade in
            unsafe { SetTimer(self.hwnd, 1, 1000, None); }
            self.last_fade = now;
            self.fonts.alpha = 1;
            self.tick();
            self.set_hover_timer(16);
            return;
        }
        // the first step of a fade counts one frame, not the time since the last 250 ms check (that would be a full fade at once)
        let dt = if self.fade_ms == 16 { now.saturating_sub(self.last_fade).max(1) } else { 16 };
        let next = render::fade_step(a, want, dt);
        self.last_fade = now;
        render::set_alpha(self.hwnd, &mut self.fonts, next);
        if next == 0 { // fell asleep: stop the 1 s readings, the animation and the FPS trace
            unsafe { KillTimer(self.hwnd, 1); }
            self.set_animating(false);
            self.fps.set_paused(!self.ov_on); // the overlay still needs frames to notice a game
            self.set_hover_timer(HOVER_MS);
        } else if next == want { self.set_hover_timer(HOVER_MS); } else { self.set_hover_timer(16); }
    }

    fn hide(&mut self) {
        if self.visible { unsafe { ShowWindow(self.hwnd, SW_HIDE); } self.visible = false; }
        self.set_animating(false);
    }

    /// Icon levels for this second, and the bolt's learned full scale.
    fn update_levels(&mut self, r: &Readings) {
        let a = &mut self.anim;
        a.cpu = r.cpu_load.unwrap_or(0.0) / 100.0;
        a.gpu = r.gpu_load.unwrap_or(0.0) / 100.0;
        a.ram = r.ram_load.unwrap_or(0.0) / 100.0;
        a.vram = vram_pct(r).unwrap_or(0.0) / 100.0;
        a.fps = self.fps.read().map_or(0.0, |(avg, _)| avg as f32);
        a.down = render::net_level(self.net.down);
        a.up = render::net_level(self.net.up);
        let total = r.cpu_power.unwrap_or(0.0) + r.gpu_power.unwrap_or(0.0);
        if total > self.power_max as f32 { self.power_max = total.ceil() as u32; settings::set_power_max(self.power_max); } // a new peak becomes the full scale
        a.power = render::power_level(total, self.power_max);
        if self.ticks % 10 == 0 {
            let mut on = 1i32;
            unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as _, 0); }
            self.motion = on != 0; // Windows' "Animation effects" setting: off = still icons
        }
    }

    /// Runs the frame timer at the rate the icons need right now (render::frame_ms), or stops it.
    fn set_animating(&mut self, on: bool) {
        let ms = if on { render::frame_ms(&self.anim) } else { 0 };
        if ms == self.frame_ms { return; }
        unsafe { if ms > 0 { if self.frame_ms == 0 { self.last_frame = now_ms(); } SetTimer(self.hwnd, 2, ms, None); } else { KillTimer(self.hwnd, 2); } }
        self.frame_ms = ms;
    }

    /// One animation frame: move the fans and arrows, flicker the bolt, redraw (the text layer is reused).
    fn frame(&mut self) {
        if !(if self.gaming { self.ov_shown } else { self.visible }) || self.frame_ms == 0 || self.asleep() { return; }
        let now = now_ms();
        let dt = (now.saturating_sub(self.last_frame)).min(200) as f32 / 1000.0;
        self.last_frame = now;
        self.frames += 1;
        render::advance(&mut self.anim, dt, self.frames);
        if self.gaming { render::frame(self.ov_hwnd, &mut self.ov_fonts, &self.anim, (255, 255, 255)); }
        else { render::frame(self.hwnd, &mut self.fonts, &self.anim, self.fg); }
    }

    fn set_overlay(&mut self, on: bool) {
        self.ov_on = on;
        unsafe {
            // Ctrl+Shift+L is only taken while the overlay is on (if another app holds it, the menu item still works)
            if on { RegisterHotKey(self.hwnd, 1, MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT, b'L' as u32); } else { UnregisterHotKey(self.hwnd, 1); }
        }
        if !on && self.gaming { self.gaming = false; self.hide_overlay(); }
    }

    fn set_locked(&mut self, v: bool) {
        self.ov_locked = v;
        settings::set_overlay_locked(v);
        unsafe {
            let ex = GetWindowLongPtrW(self.ov_hwnd, GWL_EXSTYLE);
            let t = WS_EX_TRANSPARENT as isize;
            SetWindowLongPtrW(self.ov_hwnd, GWL_EXSTYLE, if v { ex | t } else { ex & !t });
        }
        if self.gaming { self.place_overlay(); }
    }

    fn hide_overlay(&mut self) {
        if self.ov_shown { unsafe { ShowWindow(self.ov_hwnd, SW_HIDE); } self.ov_shown = false; }
        self.set_animating(false);
    }

    /// Default spot: top-left of the taskbar's monitor. A saved spot on a monitor that is gone falls back to it.
    fn overlay_at(&self) -> (i32, i32) {
        if let Some((x, y)) = self.ov_pos {
            if unsafe { !windows_sys::Win32::Graphics::Gdi::MonitorFromPoint(POINT { x: x + 8, y: y + 8 }, windows_sys::Win32::Graphics::Gdi::MONITOR_DEFAULTTONULL).is_null() } { return (x, y); }
        }
        (self.target_bounds.left + self.g(24), self.target_bounds.top + self.g(24))
    }

    fn place_overlay(&mut self) {
        let cells: Vec<Vec<String>> = self.ov_cols.iter().map(|c| compact(c)).collect();
        let rows: Vec<Vec<Vec<String>>> = match self.ov_layout {
            settings::TWO_LINE => vec![self.ov_cols.clone()],
            settings::SLIM => vec![cells],
            _ => cells.chunks(cells.len().div_ceil(2).max(1)).map(|r| r.to_vec()).collect(),
        };
        if rows.iter().all(|r| r.is_empty()) { self.hide_overlay(); return; }
        let (x, y) = self.overlay_at();
        unsafe {
            self.ov_fonts.ensure(GetDpiForWindow(if self.ov_shown { self.ov_hwnd } else { self.hwnd }), 40);
            let (_, _, lock_x) = render::paint_pill(self.ov_hwnd, x, y, &mut self.ov_fonts, &rows, self.ov_locked, &self.anim);
            self.ov_lock_x = lock_x;
            if !self.ov_shown { ShowWindow(self.ov_hwnd, SW_SHOWNOACTIVATE); self.ov_shown = true; }
            SetWindowPos(self.ov_hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); // above the game
        }
        self.set_animating(self.motion);
    }

    // Unlocked overlay: click the padlock to lock it, drag anywhere else to move it; the spot is saved on release.
    fn ov_down(&mut self, x: i32) {
        if self.ov_locked { return; }
        if x >= self.ov_lock_x { self.set_locked(true); return; }
        let (ox, oy) = self.overlay_at();
        let mut p: POINT = unsafe { std::mem::zeroed() };
        unsafe { GetCursorPos(&mut p); SetCapture(self.ov_hwnd); }
        self.ov_drag = Some((p.x - ox, p.y - oy));
    }

    fn ov_move(&mut self) {
        let Some((dx, dy)) = self.ov_drag else { return };
        let mut p: POINT = unsafe { std::mem::zeroed() };
        unsafe { GetCursorPos(&mut p); }
        self.ov_pos = Some((p.x - dx, p.y - dy));
        unsafe { SetWindowPos(self.ov_hwnd, null_mut(), p.x - dx, p.y - dy, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE); }
    }

    fn ov_up(&mut self) {
        if self.ov_drag.take().is_none() { return; }
        unsafe { ReleaseCapture(); }
        settings::set_overlay_pos(self.ov_pos);
    }

    fn place(&mut self) {
        unsafe {
            let mut bar = self.target_bar;
            if bar.is_null() || IsWindow(bar) == 0 { self.refresh_target(); bar = self.target_bar; }
            if bar.is_null() { return; }
            let mut tb: RECT = std::mem::zeroed();
            if GetWindowRect(bar, &mut tb) == 0 { return; }
            self.watch_taskbar(bar);
            let h = tb.bottom - tb.top;
            if self.fonts.ensure(GetDpiForWindow(bar), h) { self.dirty = true; }
            // an auto-hide taskbar parks itself almost fully below its screen
            let taskbar_hidden = tb.top >= self.target_bounds.bottom - 4;
            let fullscreen = foreground_fullscreen_on(&self.target_bounds);
            // nobody can see the numbers then, so the trace stops delivering events (unless the overlay needs them to spot a game)
            self.fps.set_paused(!self.ov_on && (taskbar_hidden || fullscreen || self.asleep()));
            if self.gaming {
                if self.visible { ShowWindow(self.hwnd, SW_HIDE); self.visible = false; }
                self.place_overlay();
                return;
            }
            if taskbar_hidden || fullscreen || self.cols.is_empty() { self.hide(); return; }
            if self.asleep() { return; } // invisible: a taskbar move is picked up on waking
            if self.layout_stale || self.layout_for != bar { self.request_scan(bar); }

            // free space = between the taskbar's last button and its tray (read via UI Automation); otherwise just left of the tray
            let (tray_left, apps_right) = match (self.layout_for == bar, self.layout) {
                (true, Some((apps, tray))) => (tray, apps),
                _ => {
                    let notify = FindWindowExW(bar, null_mut(), w("TrayNotifyWnd").as_ptr(), null());
                    let mut nr: RECT = std::mem::zeroed();
                    let left = if !notify.is_null() && GetWindowRect(notify, &mut nr) != 0 && nr.right > nr.left { nr.left } else { tb.right - self.g(300) };
                    (left, tb.left)
                }
            };
            let margin = self.g(8);
            let (list, gap, rows, w) = self.fit(tray_left - apps_right - 2 * margin);
            if list.is_empty() { self.hide(); return; }
            if !self.visible { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE); self.visible = true; }
            self.set_animating(self.style != settings::TEXT && self.motion);
            if rows != self.shown_rows || gap != self.gap_used || list != self.shown { self.dirty = true; }
            self.shown = list; self.gap_used = gap; self.shown_rows = rows;
            let (x, y) = (tray_left - w - margin, tb.top);
            if self.dirty || (w, h) != self.drawn {
                render::paint(self.hwnd, x, y, w, h, &mut self.fonts, &self.shown, gap, rows, self.fg, &self.anim);
                self.drawn = (w, h);
                self.placed_at = (x, y);
                self.dirty = false;
            }
            if (x, y) != self.placed_at {
                SetWindowPos(self.hwnd, null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER);
                self.placed_at = (x, y);
            }
            // Sit directly above the taskbar rather than at the very top: pinning to the top fights every other topmost window (a dimming
            // overlay, say) and both flicker. Only touch the z-order when something has come between us and the taskbar.
            let above = GetWindow(bar, GW_HWNDPREV);
            if above != self.hwnd {
                SetWindowPos(self.hwnd, if above.is_null() { HWND_TOPMOST } else { above }, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    fn shutdown(&mut self) {
        unsafe {
            if !self.loc_hook.is_null() { UnhookWinEvent(self.loc_hook); }
            if !self.fg_hook.is_null() { UnhookWinEvent(self.fg_hook); }
            UnregisterHotKey(self.hwnd, 1);
        }
        self.tray(NIM_DELETE); // otherwise a dead icon lingers in the tray until hovered
        self.fps.stop();
    }
}

// Fullscreen = the window in front covers the whole monitor the bar is on. (QUNS_BUSY is also reported while a fullscreen app merely
// exists in the background, so exclusive fullscreen / presentation mode only count when that window is on this monitor.)
fn foreground_fullscreen_on(b: &RECT) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() { return false; }
        if matches!(window_class(fg).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") { return false; }
        let mut r: RECT = std::mem::zeroed();
        if GetWindowRect(fg, &mut r) == 0 { return false; }
        if r.left <= b.left && r.top <= b.top && r.right >= b.right && r.bottom >= b.bottom { return true; }
        let mut q = 0;
        let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        SHQueryUserNotificationState(&mut q) == 0 && (q == 3 || q == 4) && cx >= b.left && cx < b.right && cy >= b.top && cy < b.bottom
    }
}

fn vram_pct(r: &Readings) -> Option<f32> { r.vram_used.zip(r.vram_total).filter(|(_, t)| *t > 0.0).map(|(u, t)| (100.0 * u / t).clamp(0.0, 100.0)) }

fn short_name(key: &str) -> &'static str {
    match key { "Cpu" => "CPU", "Gpu" => "GPU", "Fps" => "FPS", "Net" => "Download / upload", "Ram" => "RAM", "Vram" => "VRAM", "Power" => "Power", _ => "Device batteries" }
}

/// One line for the slim and grid overlay: labels dropped (the icon says what it is); RAM and VRAM keep just their %.
pub fn compact(c: &[String]) -> Vec<String> {
    let tag = c[0].clone();
    let lines = &c[1..];
    if tag.contains("bat:") || lines.is_empty() { return c.to_vec(); }
    let strip = |l: &str| ["CPU ", "GPU ", "FPS ", "VRAM ", "RAM "].iter().find_map(|p| l.strip_prefix(p)).unwrap_or(l).to_string();
    let keep = if tag.ends_with("ram") { 1 } else { lines.len() };
    vec![tag, lines[..keep].iter().map(|l| strip(l)).collect::<Vec<_>>().join("  ")]
}
