// Text measuring and drawing. Draws white text on black into a 32-bit bitmap, turns the coverage into per-pixel alpha in the theme
// colour, and hands it to Windows as a layered window, so text stays smooth on any taskbar background (as 1.5.2 does with GDI+).
use crate::win::w;
use std::collections::HashMap;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

pub struct Fonts {
    pub dpi: u32, h: i32, family: Vec<u16>,
    font: HFONT, icon: HFONT, font3: HFONT, icon3: HFONT,
    lh: i32, lh3: i32, icon_h: i32, icon3_h: i32,
    pub can3: bool,
    dc: HDC,
    widths: HashMap<(String, u8), i32>,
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
        Fonts { dpi: 96, h: 0, family, font: null_mut(), icon: null_mut(), font3: null_mut(), icon3: null_mut(), lh: 0, lh3: 0, icon_h: 0, icon3_h: 0, can3: false, dc, widths: HashMap::new() }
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

/// Column = [icon, %] for a battery, [line1, line2, widest1, widest2] for 2 rows, [l1, l2, l3, widest1, widest2, widest3] for 3 rows.
pub fn width(f: &mut Fonts, list: &[Vec<String>], gap: i32, rows: i32) -> i32 {
    let (t, i) = if rows == 3 { (2, 3) } else { (0, 1) };
    let mut x = 4;
    for c in list {
        if c.len() == 2 { x += f.width(&c[0], i) + 6 + f.width("100%", t) + gap; continue; }
        x += c.iter().map(|s| f.width(s, t)).max().unwrap_or(0) + gap;
    }
    (x - gap + 4).max(1)
}

pub fn paint(hwnd: HWND, x: i32, y: i32, wd: i32, h: i32, f: &mut Fonts, list: &[Vec<String>], gap: i32, rows: i32, fg: (u8, u8, u8)) {
    unsafe {
        let screen = GetDC(null_mut());
        let mem = CreateCompatibleDC(screen);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: wd, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB as u32, ..std::mem::zeroed() };
        let mut bits = null_mut();
        let bmp = CreateDIBSection(mem, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let old = SelectObject(mem, bmp);
        SetBkMode(mem, TRANSPARENT as i32);
        SetTextColor(mem, 0x00FF_FFFF);
        let (ft, fi, lh, ih) = if rows == 3 { (f.font3, f.icon3, f.lh3, f.icon3_h) } else { (f.font, f.icon, f.lh, f.icon_h) };
        let (tw, iw_) = if rows == 3 { (2, 3) } else { (0, 1) };
        let text = |dc: HDC, font: HFONT, s: &str, x: i32, y: i32| {
            let t: Vec<u16> = s.encode_utf16().collect();
            SelectObject(dc, font);
            TextOutW(dc, x, y, t.as_ptr(), t.len() as i32);
        };
        let mut cx = 4;
        for c in list {
            if c.len() == 2 { // battery: icon + %
                let iw = f.width(&c[0], iw_);
                text(mem, fi, &c[0], cx, (h - ih) / 2);
                text(mem, ft, &c[1], cx + iw + 6, (h - lh) / 2);
                cx += iw + 6 + f.width("100%", tw) + gap;
                continue;
            }
            let colw = c.iter().map(|s| f.width(s, tw)).max().unwrap_or(0);
            if c.len() == 6 {
                let y0 = (h - 3 * lh) / 2;
                for i in 0..3 { text(mem, ft, &c[i], cx, y0 + i as i32 * lh); }
            } else {
                text(mem, ft, &c[0], cx, h / 2 - lh);
                text(mem, ft, &c[1], cx, h / 2);
            }
            cx += colw + gap;
        }
        // coverage -> premultiplied alpha in the theme colour
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (wd * h) as usize);
        for p in px.iter_mut() {
            let a = (*p & 0xFF).max((*p >> 8) & 0xFF).max((*p >> 16) & 0xFF);
            *p = if a == 0 { 0 } else { (a << 24) | ((fg.0 as u32 * a / 255) << 16) | ((fg.1 as u32 * a / 255) << 8) | (fg.2 as u32 * a / 255) };
        }
        let pos = POINT { x, y };
        let size = SIZE { cx: wd, cy: h };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        UpdateLayeredWindow(hwnd, screen, &pos, &size, mem, &src, 0, &blend, ULW_ALPHA);
        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
        ReleaseDC(null_mut(), screen);
        let _ = null::<u8>();
    }
}
