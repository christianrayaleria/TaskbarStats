// Text measuring and drawing. Draws white text on black into a 32-bit bitmap, turns the coverage into per-pixel alpha in the theme
// colour, and hands it to Windows as a layered window, so text stays smooth on any taskbar background.
use crate::win::w;
use std::collections::HashMap;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindowIndirect, UPDATELAYEREDWINDOWINFO, ULW_ALPHA};

pub struct Fonts {
    pub dpi: u32, h: i32, family: Vec<u16>,
    font: HFONT, icon: HFONT, font3: HFONT, icon3: HFONT,
    lh: i32, lh3: i32, icon_h: i32, icon3_h: i32,
    pub can3: bool,
    dc: HDC,
    widths: HashMap<(String, u8), i32>,
    text: (u64, Vec<u32>), // the last drawn text layer, reused by animation frames that only move the icons
    canvas: Canvas,
    pub alpha: u8, // whole-bar opacity (OLED fade); the pixels themselves never change for it
}

/// The bar's pixels, kept between paints so an animation frame only redraws the icons: no new bitmaps, DCs or GDI+ objects.
struct Canvas { w: i32, h: i32, dc: HDC, bmp: HBITMAP, old: HGDIOBJ, bits: *mut u32, gpb: *mut gp::GpBitmap, gpg: *mut gp::GpGraphics, icons: Vec<(String, f32, f32, f32)> } // icon kind, x, width, centre y

impl Canvas {
    fn empty() -> Canvas { Canvas { w: 0, h: 0, dc: null_mut(), bmp: null_mut(), old: null_mut(), bits: null_mut(), gpb: null_mut(), gpg: null_mut(), icons: Vec::new() } }

    fn ensure(&mut self, w: i32, h: i32) {
        if (w, h) == (self.w, self.h) && !self.dc.is_null() { return; }
        unsafe {
            if !self.gpg.is_null() { gp::GdipDeleteGraphics(self.gpg); gp::GdipDisposeImage(self.gpb as _); }
            if !self.dc.is_null() { SelectObject(self.dc, self.old); DeleteObject(self.bmp); DeleteDC(self.dc); }
            *self = Canvas::empty();
            self.dc = CreateCompatibleDC(null_mut());
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB as u32, ..std::mem::zeroed() };
            let mut bits = null_mut();
            self.bmp = CreateDIBSection(self.dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            self.old = SelectObject(self.dc, self.bmp);
            self.bits = bits as *mut u32;
            SetBkMode(self.dc, TRANSPARENT as i32);
            SetTextColor(self.dc, 0x00FF_FFFF);
            self.w = w; self.h = h;
        }
    }

    /// GDI+ over the same pixels, made on first use: with the text-only style GDI+ is never loaded at all.
    fn graphics(&mut self) -> *mut gp::GpGraphics {
        unsafe {
            if self.gpg.is_null() && !self.bits.is_null() && gdiplus_ready()
                && gp::GdipCreateBitmapFromScan0(self.w, self.h, self.w * 4, gp::PARGB, self.bits as *const u8, &mut self.gpb) == 0 {
                gp::GdipGetImageGraphicsContext(self.gpb as _, &mut self.gpg);
                gp::GdipSetSmoothingMode(self.gpg, gp::SmoothingModeAntiAlias);
            }
        }
        self.gpg
    }

    fn px(&mut self) -> &mut [u32] { unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) } }

    /// Hand the pixels to Windows; `dirty` limits the update to that strip (animation frames), None = all of it.
    fn show(&self, hwnd: HWND, at: Option<POINT>, dirty: Option<RECT>, alpha: u8) {
        unsafe {
            let size = SIZE { cx: self.w, cy: self.h };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
            let info = UPDATELAYEREDWINDOWINFO {
                cbSize: std::mem::size_of::<UPDATELAYEREDWINDOWINFO>() as u32, hdcDst: null_mut(),
                pptDst: at.as_ref().map_or(null(), |p| p as *const POINT), psize: &size, hdcSrc: self.dc, pptSrc: &src,
                crKey: 0, pblend: &blend, dwFlags: ULW_ALPHA, prcDirty: dirty.as_ref().map_or(null(), |r| r as *const RECT),
            };
            UpdateLayeredWindowIndirect(hwnd, &info);
        }
    }
}

fn make(face: &[u16], px: i32) -> HFONT {
    unsafe { CreateFontW(-px, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, ANTIALIASED_QUALITY as u32, 0, face.as_ptr()) }
}

impl Fonts {
    pub fn new() -> Fonts {
        let dc = unsafe { CreateCompatibleDC(null_mut()) };
        // same font as the Windows 11 taskbar clock: the "Small" optical cut of Segoe UI Variable, if this Windows has it
        let want = w("Segoe UI Variable Small");
        let f = make(&want, 12);
        let mut face = [0u16; 64];
        let n = unsafe { let o = SelectObject(dc, f); let n = GetTextFaceW(dc, 64, face.as_mut_ptr()); SelectObject(dc, o); DeleteObject(f); n };
        let got = String::from_utf16_lossy(&face[..(n.max(1) - 1) as usize]);
        let family = if got.eq_ignore_ascii_case("Segoe UI Variable Small") { want } else { w("Segoe UI") };
        Fonts { dpi: 96, h: 0, family, font: null_mut(), icon: null_mut(), font3: null_mut(), icon3: null_mut(), lh: 0, lh3: 0, icon_h: 0, icon3_h: 0, can3: false, dc, widths: HashMap::new(), text: (0, Vec::new()), canvas: Canvas::empty(), alpha: 255 }
    }

    fn line(&self, f: HFONT) -> i32 {
        unsafe {
            let o = SelectObject(self.dc, f);
            let mut tm: TEXTMETRICW = std::mem::zeroed();
            GetTextMetricsW(self.dc, &mut tm);
            SelectObject(self.dc, o);
            tm.tmHeight + tm.tmExternalLeading
        }
    }

    /// Fonts for the DPI of the monitor the bar is on and the taskbar height; true when anything changed.
    pub fn ensure(&mut self, dpi: u32, h: i32) -> bool {
        if dpi == 0 || (dpi == self.dpi && h == self.h && !self.font.is_null()) { return false; }
        self.dpi = dpi; self.h = h;
        for f in [self.font, self.icon, self.font3, self.icon3] { if !f.is_null() { unsafe { DeleteObject(f); } } }
        let scale = dpi as f32 / 96.0;
        let icons = w("Segoe Fluent Icons");
        self.font = make(&self.family, (12.0 * scale).round() as i32);
        self.icon = make(&icons, (15.0 * scale).round() as i32);
        self.lh = self.line(self.font);
        self.icon_h = self.line(self.icon);
        // compact 3-row text: the largest size (up to 11 px at 100%) whose three lines fit the taskbar height
        let mut px = (11.0 * scale).round() as i32;
        loop {
            self.font3 = make(&self.family, px);
            self.lh3 = self.line(self.font3);
            if 3 * self.lh3 <= h - (2.0 * scale) as i32 || px as f32 <= 6.0 * scale { break; }
            unsafe { DeleteObject(self.font3); }
            px -= 1;
        }
        self.can3 = px as f32 >= 8.0 * scale; // smaller than this is unreadable: stay with 2 rows
        self.icon3 = make(&icons, (px as f32 * 1.25).round() as i32);
        self.icon3_h = self.line(self.icon3);
        self.widths.clear();
        true
    }

    fn by(&self, which: u8) -> HFONT { match which { 0 => self.font, 1 => self.icon, 2 => self.font3, _ => self.icon3 } }

    pub fn width(&mut self, s: &str, which: u8) -> i32 {
        if let Some(v) = self.widths.get(&(s.to_string(), which)) { return *v; }
        if self.widths.len() > 512 { self.widths.clear(); }
        let t: Vec<u16> = s.encode_utf16().collect();
        let mut size: SIZE = unsafe { std::mem::zeroed() };
        unsafe {
            let o = SelectObject(self.dc, self.by(which));
            GetTextExtentPoint32W(self.dc, t.as_ptr(), t.len() as i32, &mut size);
            SelectObject(self.dc, o);
        }
        self.widths.insert((s.to_string(), which), size.cx);
        size.cx
    }
}

// ---------------------------------------------------------------- stat icons
/// A column whose first entry starts with ICON is drawn with that stat's icon in front of its lines (or alone, in icons-only style).
pub const ICON: char = '\u{1}';

/// What the icons show, and where each animation is. Levels are 0..1.
#[derive(Default, Clone, Copy)]
pub struct Anim {
    pub cpu: f32, pub gpu: f32, pub ram: f32, pub vram: f32, pub fps: f32 /* average, 0 = none */, pub down: f32, pub up: f32, pub power: f32,
    pub cpu_angle: f32, pub gpu_angle: f32, pub down_pos: f32, pub up_pos: f32, pub flicker: f32,
    pub liquid: bool, pub ripple: f32, // device battery icons on screen, and their liquid's ripple phase
}

/// Network icon speed: still below 1 KB/s, full speed at 100 MB/s, on a log scale in between (10 KB/s = 0.2, 1 MB/s = 0.6).
pub fn net_level(bytes_per_s: f64) -> f32 { ((bytes_per_s.max(1.0).log10() - 3.0) / 5.0).clamp(0.0, 1.0) as f32 }

/// Bolt brightness: watts as a share of the learned full scale.
pub fn power_level(watts: f32, max: u32) -> f32 { (watts / max.max(1) as f32).clamp(0.0, 1.0) }

// Animation speeds at 100% and the frame-rate rule. Frames come at most 10 a second (100 ms), so a fan turns at most 300°/s
// (30° a frame, under half the 72° between blades, so it never seems to turn backwards) and arrows move at most 44 units/s
// (4.4 a frame, under half their 11-unit spacing). Each icon asks for a frame only once it would move a visible step.
const FAN_DEG_S: f32 = 300.0;
const ARROW_UNITS_S: f32 = 44.0;
const FAN_STEP: f32 = 8.0;   // degrees
const ARROW_STEP: f32 = 3.0; // units
const MIN_MS: f32 = 100.0;
const MAX_MS: f32 = 500.0;

pub fn advance(a: &mut Anim, dt: f32, frame: u64) {
    a.cpu_angle = (a.cpu_angle + FAN_DEG_S * a.cpu * dt) % 360.0;
    a.gpu_angle = (a.gpu_angle + FAN_DEG_S * a.gpu * dt) % 360.0;
    a.down_pos = (a.down_pos + ARROW_UNITS_S * a.down * dt) % 11.0;
    a.up_pos = (a.up_pos + ARROW_UNITS_S * a.up * dt) % 11.0;
    a.flicker = 0.75 + 0.25 * ((frame.wrapping_mul(2654435761) >> 7) % 1000) as f32 / 1000.0; // cheap pseudo-random flicker
    a.ripple = (a.ripple + 4.0 * dt) % std::f32::consts::TAU;
}

/// How often to draw a frame, in ms: as rarely as still looks smooth, between 100 and 500 ms. 0 = nothing moves, no frames.
/// OLED fade: opacity moves toward `want` at a full 0..255 sweep per FADE_MS.
pub const FADE_MS: u64 = 250;
pub fn fade_step(alpha: u8, want: u8, dt_ms: u64) -> u8 {
    let step = ((dt_ms.min(FADE_MS) * 255).div_ceil(FADE_MS)) as i32;
    let (a, t) = (alpha as i32, want as i32);
    (if a < t { (a + step).min(t) } else { (a - step).max(t) }) as u8
}

/// Re-shows the last pixels at a new opacity: no redraw.
pub fn set_alpha(hwnd: HWND, f: &mut Fonts, alpha: u8) {
    f.alpha = alpha;
    if !f.canvas.dc.is_null() { f.canvas.show(hwnd, None, None, alpha); }
}

pub fn frame_ms(a: &Anim) -> u32 {
    let mut need = f32::MAX;
    for load in [a.cpu, a.gpu] { if load > 0.0 { need = need.min(1000.0 * FAN_STEP / (FAN_DEG_S * load)); } }
    for lvl in [a.down, a.up] { if lvl > 0.0 { need = need.min(1000.0 * ARROW_STEP / (ARROW_UNITS_S * lvl)); } }
    if a.power > 0.0 || a.liquid { need = need.min(250.0); } // bolt flicker / battery ripple: 4 frames a second
    if need == f32::MAX { 0 } else { need.clamp(MIN_MS, MAX_MS) as u32 }
}

fn icon_of(c: &[String]) -> Option<&str> { c.first().and_then(|s| s.strip_prefix(ICON)) }

/// Icon width in design pixels (96 dpi); every icon is 20 high. Device batteries are drawn on a 22-unit grid scaled to 20.
pub(crate) fn icon_w(kind: &str) -> f32 {
    match kind {
        "cpu" => 20.0, "gpu" => 32.0, "ram" | "vram" => 26.0, "fps" => 22.0, "lock:0" | "lock:1" => 14.0, "power" => 12.0, "net" => 16.0,
        _ => (match battery_of(kind).0 { "Mouse" => 14.0, "Keyboard" => 28.0, _ => 22.0 }) * 20.0 / 22.0,
    }
}

/// "bat:Mouse:77" -> ("Mouse", 77)
fn battery_of(kind: &str) -> (&str, i32) {
    let mut p = kind.splitn(3, ':').skip(1);
    (p.next().unwrap_or(""), p.next().and_then(|v| v.parse().ok()).unwrap_or(0))
}

/// Liquid colour for a battery level: green 100-50, light green 49-21, yellow 20-10, red 9-0.
/// Speedometer: full at 300 FPS; green from 60, yellow from 30, red below.
pub const FPS_FULL: f32 = 300.0;
pub fn fps_level(avg: f32) -> f32 { (avg / FPS_FULL).clamp(0.0, 1.0) }
pub fn fps_color(avg: f32, green: u32, amber: u32) -> u32 { if avg >= 60.0 { green } else if avg >= 30.0 { amber } else { 0xFFE2_4B4A } }

/// VRAM chip colour: green, yellow from 75%, red from 90%.
pub fn vram_color(level: f32, green: u32, amber: u32) -> u32 { if level >= 0.9 { 0xFFE2_4B4A } else if level >= 0.75 { amber } else { green } }

pub fn battery_color(pct: i32) -> u32 { match pct { 50.. => 0xFF63_9922, 21..=49 => 0xFF97_C459, 10..=20 => 0xFFEF_9F27, _ => 0xFFE2_4B4A } }

impl Fonts {
    fn px(&self, v: f32) -> i32 { (v * self.dpi as f32 / 96.0).round() as i32 }
}

/// Column = [icon, %] for a battery, [line1, line2, widest1, widest2] for 2 rows, [l1, l2, l3, widest1, widest2, widest3] for 3 rows.
pub fn width(f: &mut Fonts, list: &[Vec<String>], gap: i32, rows: i32) -> i32 {
    let (t, i) = if rows == 3 { (2, 3) } else { (0, 1) };
    let mut x = 4;
    for c in list {
        if let Some(k) = icon_of(c) {
            let mut text = c[1..].iter().map(|s| f.width(s, t)).max();
            if c.len() == 2 { text = text.map(|w| w.max(f.width("100%", t))); }
            x += f.px(icon_w(k)) + text.map_or(0, |tw| f.px(5.0) + tw) + gap;
            continue;
        }
        if c.len() == 2 { x += f.width(&c[0], i) + 6 + f.width("100%", t) + gap; continue; }
        x += c.iter().map(|s| f.width(s, t)).max().unwrap_or(0) + gap;
    }
    (x - gap + 4).max(1)
}

pub fn paint(hwnd: HWND, x: i32, y: i32, wd: i32, h: i32, f: &mut Fonts, list: &[Vec<String>], gap: i32, rows: i32, fg: (u8, u8, u8), anim: &Anim) {
    f.canvas.ensure(wd, h);
    let mem = f.canvas.dc;
    unsafe {
        let (ft, fi, lh, ih) = if rows == 3 { (f.font3, f.icon3, f.lh3, f.icon3_h) } else { (f.font, f.icon, f.lh, f.icon_h) };
        let (tw, iw_) = if rows == 3 { (2, 3) } else { (0, 1) };
        f.canvas.px().fill(0);
        let text = |font: HFONT, s: &str, x: i32, y: i32| {
            let t: Vec<u16> = s.encode_utf16().collect();
            SelectObject(mem, font);
            TextOutW(mem, x, y, t.as_ptr(), t.len() as i32);
        };
        let mut cx = 4;
        let mut icons = Vec::new();
        for c in list {
            let (icon, lines) = match icon_of(c) { Some(k) => (Some(k), &c[1..]), None => (None, &c[..]) };
            if let Some(k) = icon {
                let iw = f.px(icon_w(k));
                icons.push((k.to_string(), cx as f32, iw as f32, h as f32 / 2.0));
                cx += iw;
                if lines.is_empty() { cx += gap; continue; }
                cx += f.px(5.0);
            } else if c.len() == 2 { // battery: icon + %
                let iw = f.width(&c[0], iw_);
                text(fi, &c[0], cx, (h - ih) / 2);
                text(ft, &c[1], cx + iw + 6, (h - lh) / 2);
                cx += iw + 6 + f.width("100%", tw) + gap;
                continue;
            }
            let colw = lines.iter().map(|s| f.width(s, tw)).max().unwrap_or(0);
            if lines.len() == 1 { // a device battery's %: one centred line, as wide as "100%" so the bar doesn't jitter
                text(ft, &lines[0], cx, (h - lh) / 2);
                cx += f.width("100%", tw).max(colw) + gap;
                continue;
            }
            if lines.len() == 6 { let y0 = (h - 3 * lh) / 2; for i in 0..3 { text(ft, &lines[i], cx, y0 + i as i32 * lh); } }
            else { text(ft, &lines[0], cx, h / 2 - lh); text(ft, &lines[1], cx, h / 2); }
            cx += colw + gap;
        }
        // coverage -> premultiplied alpha in the theme colour
        let px = f.canvas.px();
        for p in px.iter_mut() {
            let a = (*p & 0xFF).max((*p >> 8) & 0xFF).max((*p >> 16) & 0xFF);
            *p = if a == 0 { 0 } else { (a << 24) | ((fg.0 as u32 * a / 255) << 16) | ((fg.1 as u32 * a / 255) << 8) | (fg.2 as u32 * a / 255) };
        }
        if !icons.is_empty() {
            f.text.1.clear();
            f.text.1.extend_from_slice(px);
            let gr = f.canvas.graphics();
            draw_icons(gr, f.dpi as f32 / 96.0, &icons, anim, fg);
        }
        f.canvas.icons = icons;
        f.canvas.show(hwnd, Some(POINT { x, y }), None, f.alpha);
    }
}

/// The gaming overlay: cells (icon + one or two lines) in rows on a dark rounded pill, with the padlock at the end of the first row.
/// Grid columns line up across rows. Returns the size and the padlock's x range (for clicks).
pub fn paint_pill(hwnd: HWND, x: i32, y: i32, f: &mut Fonts, rows: &[Vec<Vec<String>>], locked: bool, anim: &Anim) -> (i32, i32, i32) {
    let s = f.dpi as f32 / 96.0;
    let px = |v: f32| (v * s).round() as i32;
    let (pad_x, pad_y, gap, row_gap) = (px(14.0), px(7.0), px(14.0), px(6.0));
    let two = rows.iter().flatten().any(|c| c.len() > 2 && !c[0].starts_with(&format!("{ICON}bat:")));
    let row_h = if two { 2 * f.lh } else { f.lh.max(px(20.0)) };
    let cell_w = |f: &mut Fonts, c: &Vec<String>| px(icon_w(icon_of(c).unwrap_or(""))) + px(5.0) + c[1..].iter().map(|t| f.width(t, 0)).max().unwrap_or(0);
    let ncol = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let mut col_w = vec![0; ncol];
    for r in rows { for (j, c) in r.iter().enumerate() { col_w[j] = col_w[j].max(cell_w(f, c)); } }
    let lock_w = px(14.0);
    let content_w: i32 = col_w.iter().sum::<i32>() + gap * (ncol.max(1) as i32 - 1);
    let (w, h) = (2 * pad_x + content_w + gap + lock_w, 2 * pad_y + rows.len() as i32 * row_h + (rows.len() as i32 - 1).max(0) * row_gap);
    f.canvas.ensure(w, h);
    let mem = f.canvas.dc;
    let mut icons = Vec::new();
    unsafe {
        f.canvas.px().fill(0);
        SelectObject(mem, f.font);
        for (i, r) in rows.iter().enumerate() {
            let top = pad_y + i as i32 * (row_h + row_gap);
            let mut cx = pad_x;
            for (j, c) in r.iter().enumerate() {
                let iw = px(icon_w(icon_of(c).unwrap_or("")));
                icons.push((c[0][1..].to_string(), cx as f32, iw as f32, (top + row_h / 2) as f32));
                let lines = &c[1..];
                for (k, t) in lines.iter().enumerate() {
                    let ty = if lines.len() == 1 { top + (row_h - f.lh) / 2 } else { top + k as i32 * f.lh };
                    let u: Vec<u16> = t.encode_utf16().collect();
                    TextOutW(mem, cx + iw + px(5.0), ty, u.as_ptr(), u.len() as i32);
                }
                cx += col_w[j] + gap;
            }
        }
        icons.push((format!("lock:{}", locked as u8), (w - pad_x - lock_w) as f32, lock_w as f32, (pad_y + row_h / 2) as f32));
        // text coverage -> white, then the pill (rgba 18,18,22 at 75%) underneath, with anti-aliased rounded ends
        let rad = (h as f32 / 2.0).min(18.0 * s);
        let (wf, hf) = (w as f32, h as f32);
        let bg = (0xBF_u32, 18u32, 18u32, 22u32);
        for (i, p) in f.canvas.px().iter_mut().enumerate() {
            let (xx, yy) = ((i as i32 % w) as f32 + 0.5, (i as i32 / w) as f32 + 0.5);
            let (dx, dy) = ((rad - xx).max(xx - (wf - rad)).max(0.0), (rad - yy).max(yy - (hf - rad)).max(0.0));
            let cover = (rad + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
            let a = (*p & 0xFF).max((*p >> 8) & 0xFF).max((*p >> 16) & 0xFF);
            let ba = (bg.0 as f32 * cover) as u32 * (255 - a) / 255;
            let ch = |c: u32| a + c * ba / 255;
            *p = ((a + ba) << 24) | (ch(bg.1) << 16) | (ch(bg.2) << 8) | ch(bg.3);
        }
        f.text.1.clear();
        f.text.1.extend_from_slice(f.canvas.px());
        let gr = f.canvas.graphics();
        draw_icons(gr, s, &icons, anim, (255, 255, 255));
        f.canvas.icons = icons;
        f.canvas.show(hwnd, Some(POINT { x, y }), None, 255);
    }
    (w, h, w - pad_x - lock_w - px(4.0))
}

/// An animation frame: put the text layer back under each icon, redraw the icons, and update only the strip they span.
pub fn frame(hwnd: HWND, f: &mut Fonts, anim: &Anim, fg: (u8, u8, u8)) {
    let alpha = f.alpha;
    let c = &mut f.canvas;
    if c.icons.is_empty() || f.text.1.len() != (c.w * c.h) as usize { return; }
    let (w, h) = (c.w, c.h);
    let (mut l, mut r) = (w, 0);
    for (_, x, iw, _) in &c.icons {
        // 2 px margin: anti-aliased edges reach just past the icon, and redrawing them over themselves would thicken them
        let (x0, x1) = ((*x as i32 - 2).max(0), ((*x + *iw).ceil() as i32 + 2).min(w));
        let px = unsafe { std::slice::from_raw_parts_mut(c.bits, (w * h) as usize) };
        for row in 0..h as usize { let o = row * w as usize; px[o + x0 as usize..o + x1 as usize].copy_from_slice(&f.text.1[o + x0 as usize..o + x1 as usize]); }
        l = l.min(x0); r = r.max(x1);
    }
    let gr = c.graphics();
    draw_icons(gr, f.dpi as f32 / 96.0, &c.icons, anim, fg);
    c.show(hwnd, None, Some(RECT { left: l, top: 0, right: r, bottom: h }), alpha);
}

// Icons are drawn with GDI+ straight into the premultiplied pixels, on top of the text, so they're anti-aliased and keep their colours.
pub(crate) mod gp {
    pub use windows_sys::Win32::Graphics::GdiPlus::*;
    pub const PARGB: i32 = 0x000E_200B; // PixelFormat32bppPARGB
}

/// Adds a rectangle with corner radius r (0 = square corners) to a GDI+ path.
pub(crate) unsafe fn add_round_rect(path: *mut gp::GpPath, x: f32, y: f32, w: f32, h: f32, r: f32) {
    if r <= 0.0 { gp::GdipAddPathRectangle(path, x, y, w, h); return; }
    let d = (2.0 * r).min(w).min(h);
    gp::GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    gp::GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    gp::GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    gp::GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    gp::GdipClosePathFigure(path);
}

pub(crate) fn gdiplus_ready() -> bool {
    static INIT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *INIT.get_or_init(|| unsafe {
        let input = gp::GdiplusStartupInput { GdiplusVersion: 1, DebugEventCallback: 0, SuppressBackgroundThread: 0, SuppressExternalCodecs: 0 };
        let mut token = 0usize;
        gp::GdiplusStartup(&mut token, &input, null_mut()) == 0
    })
}

struct G(*mut gp::GpGraphics);
impl G {
    fn fill(&self, argb: u32, pts: &[(f32, f32)]) {
        let p: Vec<gp::PointF> = pts.iter().map(|&(x, y)| gp::PointF { X: x, Y: y }).collect();
        unsafe { let mut b = null_mut(); gp::GdipCreateSolidFill(argb, &mut b); gp::GdipFillPolygon(self.0, b as _, p.as_ptr(), p.len() as i32, gp::FillModeAlternate); gp::GdipDeleteBrush(b as _); }
    }
    fn rect(&self, argb: u32, x: f32, y: f32, w: f32, h: f32) {
        unsafe { let mut b = null_mut(); gp::GdipCreateSolidFill(argb, &mut b); gp::GdipFillRectangle(self.0, b as _, x, y, w, h); gp::GdipDeleteBrush(b as _); }
    }
    fn dot(&self, argb: u32, cx: f32, cy: f32, r: f32) {
        unsafe { let mut b = null_mut(); gp::GdipCreateSolidFill(argb, &mut b); gp::GdipFillEllipse(self.0, b as _, cx - r, cy - r, 2.0 * r, 2.0 * r); gp::GdipDeleteBrush(b as _); }
    }
    /// Arc or line with round ends: arc = Some((start, sweep)) in degrees clockwise from 3 o'clock, around the box x, y, w, h.
    fn stroke(&self, argb: u32, width: f32, arc: Option<(f32, f32)>, x: f32, y: f32, w: f32, h: f32) {
        unsafe {
            let mut p = null_mut();
            gp::GdipCreatePen1(argb, width, gp::UnitPixel, &mut p);
            gp::GdipSetPenStartCap(p, gp::LineCapRound);
            gp::GdipSetPenEndCap(p, gp::LineCapRound);
            match arc { Some((a, sw)) => { gp::GdipDrawArc(self.0, p, x, y, w, h, a, sw); } None => { gp::GdipDrawLine(self.0, p, x, y, w, h); } }
            gp::GdipDeletePen(p);
        }
    }
    fn outline(&self, argb: u32, width: f32, ellipse: bool, x: f32, y: f32, w: f32, h: f32) {
        unsafe {
            let mut p = null_mut();
            gp::GdipCreatePen1(argb, width, gp::UnitPixel, &mut p);
            if ellipse { gp::GdipDrawEllipse(self.0, p, x, y, w, h); } else { gp::GdipDrawRectangle(self.0, p, x, y, w, h); }
            gp::GdipDeletePen(p);
        }
    }
}

/// A mouse, keyboard or headset outline filled with rippling liquid up to its battery level (colour from battery_color).
/// Drawn on a 22-unit grid, scaled to the icon height; same shapes as the approved mockup.
fn device_battery(gr: *mut gp::GpGraphics, g: &G, kind: &str, x: f32, top: f32, ih: f32, ripple: f32, solid: u32, faint: u32) {
    let (dev, pct) = battery_of(kind);
    let u = ih / 22.0;
    let at = |ux: f32, uy: f32| (x + ux * u, top + uy * u);
    // fillable shapes (rounded rects: x, y, w, h, corner radius), and the liquid's empty / full heights
    let (shapes, t, b, width): (&[(f32, f32, f32, f32, f32)], f32, f32, f32) = match dev {
        "Mouse" => (&[(1.5, 1.5, 11.0, 19.0, 5.5)], 1.5, 20.5, 14.0),
        "Keyboard" => (&[(1.0, 5.0, 26.0, 12.0, 2.0)], 5.0, 17.0, 28.0),
        "Headset" => (&[(1.6, 11.6, 5.4, 8.6, 2.7), (15.0, 11.6, 5.4, 8.6, 2.7)], 11.6, 20.2, 22.0),
        _ => (&[(1.0, 5.0, 20.0, 12.0, 2.0)], 5.0, 17.0, 22.0),
    };
    unsafe {
        let mut path = null_mut();
        gp::GdipCreatePath(gp::FillModeAlternate, &mut path);
        for &(sx, sy, sw, sh, r) in shapes {
            let (px, py) = at(sx, sy);
            add_round_rect(path, px, py, sw * u, sh * u, r * u);
        }
        let level = b - (b - t) * pct.clamp(0, 100) as f32 / 100.0;
        let amp = if pct > 0 && pct < 100 { 0.6 } else { 0.0 };
        let mut liquid: Vec<(f32, f32)> = (-1..=width as i32 + 1).map(|ux| at(ux as f32, level + (ux as f32 * 0.8 + ripple).sin() * amp)).collect();
        liquid.push(at(width + 1.0, 23.0));
        liquid.push(at(-1.0, 23.0));
        gp::GdipSetClipPath(gr, path, gp::CombineModeReplace);
        if pct > 0 { g.fill(battery_color(pct), &liquid); }
        gp::GdipResetClip(gr);
        let mut pen = null_mut();
        gp::GdipCreatePen1(solid, 1.3 * u, gp::UnitPixel, &mut pen);
        gp::GdipDrawPath(gr, pen, path);
        if dev == "Headset" { // the band stops at the top of each ear cup
            gp::GdipSetPenWidth(pen, 1.5 * u);
            let (p0, p1, p2, p3) = (at(4.3, 11.6), at(4.3, 6.4), at(7.3, 3.0), at(11.0, 3.0));
            gp::GdipDrawBezier(gr, pen, p0.0, p0.1, p1.0, p1.1, p2.0, p2.1, p3.0, p3.1);
            let (q1, q2, q3) = (at(14.7, 3.0), at(17.7, 6.4), at(17.7, 11.6));
            gp::GdipDrawBezier(gr, pen, p3.0, p3.1, q1.0, q1.1, q2.0, q2.1, q3.0, q3.1);
        }
        gp::GdipDeletePen(pen);
        gp::GdipDeletePath(path);
    }
    match dev { // details drawn over the liquid, faint
        "Mouse" => { let (a0, a1, a2) = (at(6.25, 1.5), at(6.25, 8.0), at(1.5, 8.0)); g.rect(faint, a0.0, a0.1, 0.9 * u, a1.1 - a0.1); g.rect(faint, a2.0, a2.1, 11.0 * u, 0.9 * u); }
        "Keyboard" => {
            for i in 0..5 { let p = at(4.0 + i as f32 * 4.0, 8.0); g.rect(faint, p.0, p.1, 2.4 * u, 2.0 * u); }
            let p = at(7.0, 13.0); g.rect(faint, p.0, p.1, 14.0 * u, 1.6 * u);
        }
        _ => {}
    }
}

/// A five-blade fan turned by `deg`, with its ring.
fn fan(g: &G, line: u32, solid: u32, cx: f32, cy: f32, r: f32, deg: f32) {
    g.outline(line, r * 0.12, true, cx - r, cy - r, 2.0 * r, 2.0 * r);
    let blade = [(0.0, 0.0), (0.26, -0.35), (0.24, -0.82), (0.0, -0.9), (-0.12, -0.78), (-0.2, -0.35)];
    for i in 0..5 {
        let a = (deg + i as f32 * 72.0).to_radians();
        let (s, c) = a.sin_cos();
        g.fill(solid, &blade.map(|(x, y)| (cx + (x * c - y * s) * r, cy + (x * s + y * c) * r)));
    }
    g.dot(solid, cx, cy, r * 0.2);
}

pub(crate) fn draw_icons(gr: *mut gp::GpGraphics, s: f32, icons: &[(String, f32, f32, f32)], a: &Anim, fg: (u8, u8, u8)) {
    if gr.is_null() { return; }
    let dark = fg.0 > 128; // white text = dark taskbar
    let solid = 0xFF00_0000 | (fg.0 as u32) << 16 | (fg.1 as u32) << 8 | fg.2 as u32;
    let line = (solid & 0x00FF_FFFF) | 0x9000_0000;
    let faint = (solid & 0x00FF_FFFF) | 0x4000_0000;
    let (blue, green, teal, amber) = if dark { (0xFF85_B7EB, 0xFF97_C459, 0xFF5D_CAA5, 0xFFEF_9F27) } else { (0xFF18_5FA5, 0xFF3B_6D11, 0xFF0F_6E56, 0xFFBA_7517) };
    unsafe {
        let g = G(gr);
        let ih = 20.0 * s;
        for (kind, x, w, cy) in icons {
            let (x, w, top) = (*x, *w, (*cy - ih / 2.0).round());
            match kind.as_str() {
                "lock:1" | "lock:0" => { // overlay padlock: white and shut when locked, green and open when it can be dragged
                    let (col, shut) = if kind == "lock:1" { (solid, true) } else { (green, false) };
                    g.rect(col, x + 1.5 * s, top + 9.0 * s, 11.0 * s, 8.0 * s);
                    let (ax, aw) = (x + 3.5 * s, 7.0 * s);
                    g.stroke(col, 1.6 * s, Some((180.0, if shut { 180.0 } else { 140.0 })), ax, top + 4.0 * s, aw, 8.0 * s);
                    g.stroke(col, 1.6 * s, None, ax, top + 8.0 * s, ax, top + 9.5 * s);
                    if shut { g.stroke(col, 1.6 * s, None, ax + aw, top + 8.0 * s, ax + aw, top + 9.5 * s); }
                }
                "cpu" => {
                    g.outline(line, s, false, x + 0.5 * s, top + 0.5 * s, w - s, ih - s);
                    fan(&g, line, solid, x + w / 2.0, top + ih / 2.0, 7.5 * s, a.cpu_angle);
                }
                "gpu" => {
                    let bh = 16.0 * s;
                    g.outline(line, s, false, x + 0.5 * s, top + 0.5 * s, w - s, bh);
                    g.rect((amber & 0x00FF_FFFF) | 0xC000_0000, x + 3.0 * s, top + bh + 1.5 * s, 11.0 * s, 2.0 * s);
                    fan(&g, line, solid, x + w * 0.27, top + bh / 2.0 + 0.5 * s, 6.2 * s, a.gpu_angle);
                    fan(&g, line, solid, x + w * 0.73, top + bh / 2.0 + 0.5 * s, 6.2 * s, -a.gpu_angle);
                }
                "ram" => {
                    let (bt, bh) = (top + 3.0 * s, 11.0 * s);
                    g.outline(line, s, false, x + 0.5 * s, bt, w - s, bh);
                    let lit = (a.ram * 6.0).floor() as i32; // 6 chips, each ≈ 17% of the installed RAM
                    for i in 0..6 { g.rect(if i < lit { teal } else { faint }, x + (2.5 + i as f32 * 3.6) * s, bt + 2.0 * s, 2.6 * s, bh - 4.0 * s); }
                    for i in 0..6 { // gold contacts, with the notch gap in the middle
                        let px = x + (2.5 + i as f32 * 3.6 + if i >= 3 { 1.2 } else { 0.0 }) * s;
                        g.rect((amber & 0x00FF_FFFF) | 0xC000_0000, px, bt + bh + 1.5 * s, 2.0 * s, 3.0 * s);
                    }
                }
                "fps" => { // speedometer: the arc fills and the needle turns with the average FPS
                    let (cx, cy, r) = (x + w / 2.0, top + 15.0 * s, 9.0 * s);
                    let lvl = fps_level(a.fps);
                    g.stroke(faint, 2.2 * s, Some((180.0, 180.0)), cx - r, cy - r, 2.0 * r, 2.0 * r);
                    if lvl > 0.0 { g.stroke(fps_color(a.fps, green, amber), 2.2 * s, Some((180.0, 180.0 * lvl)), cx - r, cy - r, 2.0 * r, 2.0 * r); }
                    let ang = (180.0 + 180.0 * lvl).to_radians();
                    g.stroke(solid, 1.6 * s, None, cx, cy, cx + 0.72 * r * ang.cos(), cy + 0.72 * r * ang.sin());
                    g.dot(solid, cx, cy, 1.8 * s);
                }
                "vram" => { // a graphics card with 6 memory chips along its top edge that light up with usage
                    let (ct, ch) = (top + 7.0 * s, 10.0 * s);
                    g.outline(line, s, false, x + 0.5 * s, ct, w - s, ch);
                    g.outline(line, s, false, x + w / 2.0 - 4.5 * s, ct + 2.5 * s, 9.0 * s, 5.0 * s); // the GPU core
                    g.rect((amber & 0x00FF_FFFF) | 0xC000_0000, x + 3.0 * s, ct + ch + 1.0 * s, 10.0 * s, 2.0 * s);
                    let lit = (a.vram * 6.0).floor() as i32; // 6 chips, each ≈ 17% of the card's memory
                    let col = vram_color(a.vram, green, amber);
                    for i in 0..6 { g.rect(if i < lit { col } else { faint }, x + (1.5 + i as f32 * 4.0) * s, top + 1.0 * s, 3.0 * s, 4.5 * s); }
                }
                "power" => {
                    let alpha = ((0.25 + 0.75 * a.power * a.flicker) * 255.0).round() as u32;
                    let (sx, sy) = (w / 16.0, ih / 22.0);
                    let bolt = [(9.0, 1.0), (2.0, 12.0), (7.0, 12.0), (5.0, 21.0), (14.0, 8.0), (9.0, 8.0), (11.0, 1.0)];
                    g.fill((amber & 0x00FF_FFFF) | alpha << 24, &bolt.map(|(px, py)| (x + px * sx, top + py * sy)));
                }
                k if k.starts_with("bat:") => device_battery(gr, &g, k, x, top, ih, a.ripple, solid, line),
                _ => { // net: download arrows fall on the left, upload arrows rise on the right
                    let (sx, sy) = (w / 2.0 / 12.0, ih / 22.0);
                    let down = [(4.0, 0.0), (4.0, 4.0), (1.0, 4.0), (6.0, 9.0), (11.0, 4.0), (8.0, 4.0), (8.0, 0.0)];
                    let up = [(4.0, 9.0), (4.0, 5.0), (1.0, 5.0), (6.0, 0.0), (11.0, 5.0), (8.0, 5.0), (8.0, 9.0)];
                    gp::GdipSetClipRect(gr, x, top, w, ih, gp::CombineModeReplace);
                    for k in 0..3 {
                        let dy = k as f32 * 11.0 + a.down_pos - 11.0;
                        g.fill(blue, &down.map(|(px, py)| (x + px * sx, top + (py + dy) * sy)));
                        let uy = k as f32 * 11.0 - a.up_pos;
                        g.fill(green, &up.map(|(px, py)| (x + w / 2.0 + px * sx, top + (py + uy) * sy)));
                    }
                    gp::GdipResetClip(gr);
                }
            }
        }
    }
}
