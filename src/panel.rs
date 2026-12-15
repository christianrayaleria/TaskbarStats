//! Settings panel: a flyout that slides up from the tray icon, dark or light like Windows.
//! It only exists while open (created on click, destroyed when it loses focus), so it costs nothing the rest of the time.
//! Every control runs the same bar::command the old tray menu used. Its animations run on a 15 ms timer that stops as soon as everything has settled.

use crate::bar::{self, ID_DISPLAY, ID_EXIT, ID_MODE, ID_SHOW, ID_STARTUP, ID_STYLE, ID_UPDATE, SECTIONS};
use crate::render::{self, gp, Anim};
use crate::{installer, settings, win::*};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::HKEY_CURRENT_USER;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const W: f32 = 340.0; // panel width at 100 % scale; all layout is in these 96-dpi units
const PAD: f32 = 14.0;
const FRAMES: u32 = 12; // slide-in: 12 frames of 15 ms
const WM_MOUSELEAVE: u32 = 0x02A3;
const ROW0: f32 = 78.0; // reorder view: first row's top, and the distance between rows
const ROW_STEP: f32 = 39.0;
const PRESS_MS: f32 = 180.0; // a tile's soft press

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Act { Tile(usize), Reorder, Drop(u8), Opt(usize), Switch(u8), Update, Exit, Back, Row(usize), Reset, Done }
// Drop: 0 style, 1 mode, 2 overlay layout, 3 display. Switch: 0 overlay, 1 overlay lock, 2 start with Windows.

#[derive(Clone, Copy)]
enum Font { Body, Title, Caption, Small, Glyph, Big, Tiny }

enum Op {
    Box { x: f32, y: f32, w: f32, h: f32, r: f32, fill: u32, line: u32 },
    Dot { cx: f32, cy: f32, r: f32, fill: u32 },
    Icon { kind: String, cx: f32, cy: f32, fg: (u8, u8, u8) },
    Text { s: String, x: f32, y: f32, w: f32, h: f32, font: Font, col: u32, fmt: u32 },
}

#[derive(Default)]
struct Scene { items: Vec<(Act, [f32; 4])>, ops: [Vec<Op>; 2], h: f32 } // ops[1] = the dropdown list, drawn on top

struct Colors { bg: u32, line: u32, text: u32, dim: u32, tile: u32, tile_line: u32, on: u32, on_hot: u32, on_line: u32, hover: u32, accent: u32, link: u32, off: u32 }

fn colors(light: bool) -> Colors {
    if light {
        Colors { bg: 0xFFF3F3F3, line: 0xFFE0E0E0, text: 0xFF1A1A1A, dim: 0xFF6B6B6B, tile: 0xFFFBFBFB, tile_line: 0xFFDCDCDC, on: 0xFFCFE4FA, on_hot: 0xFFB9D7F7, on_line: 0xFF3B82C4, hover: 0xFFE6E6E6, accent: 0xFF005FB8, link: 0xFF005FB8, off: 0xFFB0B0B0 }
    } else {
        Colors { bg: 0xFF202024, line: 0xFF333333, text: 0xFFFFFFFF, dim: 0xFF8C8C8C, tile: 0xFF2D2D31, tile_line: 0xFF3A3A3F, on: 0xFF1F4F80, on_hot: 0xFF2A62A0, on_line: 0xFF3B82C4, hover: 0xFF36363B, accent: 0xFF2F6FB3, link: 0xFF60CDFF, off: 0xFF555555 }
    }
}

/// Blends two ARGB colours, t = 0 → a, 1 → b.
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    (0..4).map(|i| {
        let (x, y) = ((a >> (i * 8)) & 0xFF, (b >> (i * 8)) & 0xFF);
        ((x as f32 + (y as f32 - x as f32) * t).round() as u32) << (i * 8)
    }).sum()
}
fn fade(c: u32, t: f32) -> u32 { (c & 0x00FF_FFFF) | (((c >> 24) as f32 * t.clamp(0.0, 1.0)).round() as u32) << 24 }
fn mix3(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> (u8, u8, u8) {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t.clamp(0.0, 1.0)).round() as u8;
    (m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
}
/// Moves v toward t by the share k; true while it's still moving.
fn ease(v: &mut f32, t: f32, k: f32) -> bool {
    *v += (t - *v) * k;
    if (t - *v).abs() < 0.004 { *v = t; false } else { true }
}

struct Panel {
    hwnd: HWND, s: f32, light: bool, fonts: Vec<HFONT>,
    reorder: bool, order: Vec<&'static str>,
    open: Option<u8>, hover: Option<Act>, focus: Option<usize>, keys: bool,
    drag: Option<usize>, grab: f32, drag_y: f32, // dragged row, where in the row it was grabbed, pointer y
    frame: u32, y_end: i32, dir: i32, animate: bool,
    items: Vec<(Act, [f32; 4])>,
    // animated values: each eases toward its target on the 15 ms timer
    tile: HashMap<&'static str, f32>, hov: HashMap<Act, f32>, knob: [f32; 3], row_y: HashMap<&'static str, f32>,
    list: Option<u8>, list_t: f32, // the dropdown list on screen (it fades out after closing) and how visible it is
    view_t: f32, view_dir: f32, h_from: i32, h_to: i32, // main ↔ reorder: the new view slides in while the window resizes
    press: Option<(Act, u64)>, last: u64, ticking: bool,
}

thread_local! {
    static P: RefCell<Option<Panel>> = const { RefCell::new(None) };
    static CLOSED: Cell<u64> = const { Cell::new(0) };
}
fn with<R>(f: impl FnOnce(&mut Panel) -> R) -> Option<R> { P.with(|p| p.try_borrow_mut().ok()?.as_mut().map(f)) }

// stat icons on the tiles, drawn by the same code as the taskbar
fn icon_kind(key: &str) -> &'static str {
    match key { "Cpu" => "cpu", "Gpu" => "gpu", "Fps" => "fps", "Net" => "net", "Ram" => "ram", "Vram" => "vram", "Power" => "power", _ => "bat:Mouse:80" }
}
fn tile_name(key: &str) -> &'static str { if key == "Net" { "Network" } else if key == "Batteries" { "Batteries" } else { bar::short_name(key) } }

const STYLES: [u32; 3] = [settings::ICONS_AND_TEXT, settings::ICONS, settings::TEXT];
const LAYOUTS: [u32; 3] = [settings::GRID, settings::TWO_LINE, settings::SLIM];

/// Options and the current choice of a dropdown.
fn options(id: u8) -> (Vec<String>, usize) {
    let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match id {
        0 => (own(&["Icons and text", "Icons only", "Text only"]), STYLES.iter().position(|v| *v == settings::style()).unwrap_or(0)),
        1 => (own(&["Classic", "OLED"]), settings::oled() as usize),
        2 => (own(&["Grid", "Two-line", "Slim"]), LAYOUTS.iter().position(|v| *v == settings::overlay_layout()).unwrap_or(0)),
        _ => {
            let cur = settings::monitor();
            let mut o = vec!["Main display".to_string()];
            let mut at = 0;
            for (i, (dev, r, _)) in monitors().into_iter().enumerate() {
                o.push(format!("Display {} ({}×{})", dev.trim_start_matches(r"\\.\DISPLAY"), r.right - r.left, r.bottom - r.top));
                if dev == cur { at = i + 1; }
            }
            (o, at)
        }
    }
}

fn run(id: u8, i: usize) {
    bar::command(match id {
        0 => ID_STYLE + STYLES[i] as usize,
        1 => ID_MODE + i,
        2 => ID_MODE + 10 + LAYOUTS[i] as usize,
        _ => ID_DISPLAY + i,
    });
}

fn knob_targets() -> [f32; 3] {
    [settings::overlay() as u8 as f32, settings::overlay_locked() as u8 as f32, (installer::is_installed_copy() && bar::startup()) as u8 as f32]
}

impl Scene {
    fn item(&mut self, a: Act, x: f32, y: f32, w: f32, h: f32) { self.items.push((a, [x, y, w, h])); }
    fn text(&mut self, layer: usize, s: &str, x: f32, y: f32, w: f32, h: f32, font: Font, col: u32, fmt: u32) {
        self.ops[layer].push(Op::Text { s: s.into(), x, y, w, h, font, col, fmt });
    }
    fn bx(&mut self, layer: usize, x: f32, y: f32, w: f32, h: f32, r: f32, fill: u32, line: u32) { self.ops[layer].push(Op::Box { x, y, w, h, r, fill, line }); }
    fn sep(&mut self, y: f32, c: &Colors) { self.bx(0, 0.0, y, W, 1.0, 0.0, c.line, 0); }
}

const LEFT: u32 = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
const RIGHT: u32 = DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX;
const CENTER: u32 = DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX;

impl Panel {
    fn hot(&self, a: Act) -> bool { self.hover == Some(a) || (self.keys && self.focus.and_then(|f| self.items.get(f)).map(|i| i.0) == Some(a)) }
    fn hv(&self, a: Act) -> f32 { *self.hov.get(&a).unwrap_or(&0.0) }

    /// 1 → 0.94 → 1 over PRESS_MS after a click on this item.
    fn squeeze(&self, a: Act) -> f32 {
        match self.press {
            Some((p, t0)) if p == a => {
                let t = ((now_ms() - t0) as f32 / PRESS_MS).min(1.0);
                1.0 - 0.06 * (t * std::f32::consts::PI).sin()
            }
            _ => 1.0,
        }
    }

    /// Lays out and describes the whole panel: the clickable items and what to draw. Painting and hit-testing both use it.
    fn scene(&self) -> Scene {
        let c = colors(self.light);
        let mut sc = Scene::default();
        let (x0, x1) = (PAD, W - PAD);
        let fg = if self.light { (26, 26, 26) } else { (255, 255, 255) };
        // a hover background that fades in and out
        let glow = |a: Act| fade(c.hover, self.hv(a));
        if self.reorder {
            sc.item(Act::Back, 6.0, 8.0, 30.0, 28.0);
            sc.bx(0, 6.0, 8.0, 30.0, 28.0, 4.0, glow(Act::Back), 0);
            sc.text(0, "\u{E72B}", 6.0, 8.0, 30.0, 28.0, Font::Glyph, c.text, CENTER);
            sc.text(0, "Reorder stats", 40.0, 8.0, 200.0, 28.0, Font::Title, c.text, LEFT);
            sc.text(0, "Drag a row by its handle. Top to bottom here = left to right on the taskbar.", x0, 38.0, W - 2.0 * PAD, 34.0, Font::Small, c.dim, DT_LEFT | DT_WORDBREAK | DT_NOPREFIX);
            let (rx, rw, rh) = (10.0, W - 20.0, 34.0);
            // rows glide to their slots; the dragged row follows the pointer and is drawn on top
            let mut rows: Vec<(usize, &str)> = self.order.iter().copied().enumerate().collect();
            rows.sort_by_key(|(i, _)| self.drag == Some(*i));
            for (i, key) in rows {
                sc.item(Act::Row(i), rx, ROW0 + i as f32 * ROW_STEP, rw, rh);
                let y = *self.row_y.get(key).unwrap_or(&(ROW0 + i as f32 * ROW_STEP));
                let held = self.drag == Some(i);
                let h = if held { 1.0 } else { self.hv(Act::Row(i)) };
                sc.bx(0, rx, y, rw, rh, 4.0, mix(c.tile, c.hover, h), mix(c.tile_line, c.on_line, h));
                sc.text(0, "\u{22EE}\u{22EE}", rx + 6.0, y, 20.0, rh, Font::Body, c.dim, CENTER);
                sc.text(0, bar::short_name(key), rx + 32.0, y, 200.0, rh, Font::Big, c.text, LEFT);
                if !settings::show(key) { sc.text(0, "hidden", rx, y, rw - 12.0, rh, Font::Small, c.dim, RIGHT); }
            }
            let y = ROW0 + self.order.len() as f32 * ROW_STEP + 4.0;
            sc.sep(y, &c);
            let half = W / 2.0;
            for (a, x, label, col) in [(Act::Reset, 0.0, "Reset to default", c.text), (Act::Done, half, "Done", c.link)] {
                sc.item(a, x, y + 1.0, half, 40.0);
                sc.bx(0, x, y + 1.0, half, 40.0, 0.0, glow(a), 0);
                sc.text(0, label, x, y + 1.0, half, 40.0, Font::Big, col, CENTER);
            }
            sc.bx(0, half, y + 1.0, 1.0, 40.0, 0.0, c.line, 0);
            sc.h = y + 41.0;
            return sc;
        }

        sc.text(0, "TaskbarStats", x0, 0.0, 200.0, 40.0, Font::Title, c.text, LEFT);
        let mut y = 40.0;
        let caption = |sc: &mut Scene, y: &mut f32, name: &str| {
            sc.sep(*y, &c);
            sc.text(0, name, x0, *y + 8.0, 200.0, 16.0, Font::Caption, c.dim, LEFT);
            *y += 28.0;
        };

        // Stats: tiles in the taskbar's order, Reorder link
        caption(&mut sc, &mut y, "STATS");
        sc.item(Act::Reorder, x1 - 70.0, y - 22.0, 70.0, 18.0);
        sc.text(0, "Reorder", x1 - 70.0, y - 22.0, 70.0, 18.0, Font::Body, c.link, RIGHT);
        sc.bx(0, x1 - 50.0, y - 6.0, 50.0, 1.0, 0.0, fade(c.link, self.hv(Act::Reorder)), 0);
        let (tw, th) = ((W - 2.0 * PAD - 18.0) / 4.0, 48.0);
        let dim = if self.light { (150, 150, 150) } else { (120, 120, 125) };
        for (i, key) in self.order.iter().enumerate() {
            let (tx, ty) = (x0 + (i % 4) as f32 * (tw + 6.0), y + (i / 4) as f32 * (th + 6.0));
            sc.item(Act::Tile(i), tx, ty, tw, th);
            // on: 0 → 1 as the tile turns on, so its colours cross-fade; a click squeezes it softly
            let on = *self.tile.get(key).unwrap_or(&0.0);
            let h = self.hv(Act::Tile(i));
            let fill = mix(mix(c.tile, c.on, on), mix(c.hover, c.on_hot, on), h);
            let k = self.squeeze(Act::Tile(i));
            let (bw, bh) = (tw * k, th * k);
            let (bx, by) = (tx + (tw - bw) / 2.0, ty + (th - bh) / 2.0);
            sc.bx(0, bx, by, bw, bh, 4.0, fill, mix(c.tile_line, c.on_line, on));
            sc.ops[0].push(Op::Icon { kind: icon_kind(key).into(), cx: tx + tw / 2.0, cy: ty + 16.0 + (1.0 - k) * 8.0, fg: mix3(dim, fg, on) });
            sc.text(0, tile_name(key), tx, ty + 28.0, tw, 16.0, Font::Small, mix(c.dim, c.text, on), CENTER);
        }
        y += 2.0 * th + 6.0 + 10.0;

        // rows: label on the left, a dropdown or switch on the right
        let row = |sc: &mut Scene, y: &mut f32, label: &str, hint: &str, enabled: bool| {
            sc.text(0, label, x0, *y, 160.0, 30.0, Font::Body, if enabled { c.text } else { c.dim }, LEFT);
            if !hint.is_empty() { sc.text(0, hint, x0 + 56.0, *y, 110.0, 30.0, Font::Small, c.dim, LEFT); }
        };
        let dropdown = |sc: &mut Scene, y: f32, id: u8, enabled: bool| {
            let (dw, dx) = (170.0, x1 - 170.0);
            let (opts, cur) = options(id);
            if enabled { sc.item(Act::Drop(id), dx, y + 2.0, dw, 26.0); }
            let lit = if self.list == Some(id) { self.list_t.max(self.hv(Act::Drop(id))) } else { self.hv(Act::Drop(id)) };
            sc.bx(0, dx, y + 2.0, dw, 26.0, 4.0, mix(c.tile, c.hover, lit), mix(c.tile_line, c.on_line, if self.list == Some(id) { self.list_t } else { 0.0 }));
            let col = if enabled { c.text } else { c.dim };
            sc.text(0, &opts[cur], dx + 9.0, y + 2.0, dw - 30.0, 26.0, Font::Small, col, LEFT);
            sc.text(0, "\u{E70D}", dx + dw - 24.0, y + 2.0, 18.0, 26.0, Font::Tiny, col, CENTER);
        };
        let switch = |sc: &mut Scene, y: f32, id: u8, enabled: bool| {
            let (sx, sy) = (x1 - 36.0, y + 6.0);
            if enabled { sc.item(Act::Switch(id), x1 - 44.0, y + 2.0, 44.0, 26.0); }
            // the knob slides and the track colour follows it
            let t = self.knob[id as usize];
            let track = mix(c.off, c.accent, t);
            sc.bx(0, sx, sy, 36.0, 18.0, 9.0, if enabled { track } else { fade(c.off, 0.5) }, 0);
            let r = 6.0 + 1.0 * self.hv(Act::Switch(id));
            sc.ops[0].push(Op::Dot { cx: sx + 9.0 + 18.0 * t, cy: sy + 9.0, r, fill: if enabled { 0xFFFFFFFF } else { 0xA0FF_FFFF } });
        };

        let mut drop_y = [0.0f32; 4]; // where each dropdown sits, for its list
        caption(&mut sc, &mut y, "APPEARANCE");
        drop_y[0] = y;
        row(&mut sc, &mut y, "Style", "", true); dropdown(&mut sc, y, 0, true); y += 32.0;
        drop_y[1] = y;
        row(&mut sc, &mut y, "Mode", "", true); dropdown(&mut sc, y, 1, true); y += 32.0 + 6.0;

        caption(&mut sc, &mut y, "GAMING OVERLAY");
        let ov = settings::overlay();
        row(&mut sc, &mut y, "Overlay in games", "", true); switch(&mut sc, y, 0, true); y += 32.0;
        drop_y[2] = y;
        row(&mut sc, &mut y, "Layout", "", ov); dropdown(&mut sc, y, 2, ov); y += 32.0;
        row(&mut sc, &mut y, "Locked", "Ctrl+Shift+L", ov); switch(&mut sc, y, 1, ov); y += 32.0 + 6.0;

        caption(&mut sc, &mut y, "GENERAL");
        drop_y[3] = y;
        row(&mut sc, &mut y, "Display", "", true); dropdown(&mut sc, y, 3, true); y += 32.0;
        let installed = installer::is_installed_copy();
        row(&mut sc, &mut y, "Start with Windows", "", installed); switch(&mut sc, y, 2, installed); y += 32.0 + 6.0;

        // footer rows
        for (a, glyph, label, right) in [(Act::Update, "\u{E72C}", "Check for updates", concat!("v", env!("CARGO_PKG_VERSION"))), (Act::Exit, "\u{E7E8}", "Exit TaskbarStats", "")] {
            sc.sep(y, &c);
            sc.item(a, 0.0, y + 1.0, W, 40.0);
            sc.bx(0, 0.0, y + 1.0, W, 40.0, 0.0, glow(a), 0);
            sc.text(0, glyph, x0, y + 1.0, 18.0, 40.0, Font::Glyph, c.text, CENTER);
            sc.text(0, label, x0 + 28.0, y + 1.0, 200.0, 40.0, Font::Big, c.text, LEFT);
            if !right.is_empty() { sc.text(0, right, x0, y + 1.0, W - 2.0 * PAD, 40.0, Font::Small, c.dim, RIGHT); }
            y += 41.0;
        }
        sc.h = y;

        // the dropdown list, on top of everything; it eases in from 6 px away (the display list opens upwards: it's near the bottom)
        if let Some(id) = self.list {
            let (opts, cur) = options(id);
            let anchor = drop_y[id as usize];
            let (dw, dx) = (170.0, x1 - 170.0);
            let lh = opts.len() as f32 * 26.0 + 6.0;
            let shift = (1.0 - self.list_t) * 6.0;
            let ly = if id == 3 { anchor + 2.0 - 3.0 - lh + shift } else { anchor + 2.0 + 26.0 + 3.0 - shift };
            sc.bx(1, dx, ly, dw, lh, 4.0, if self.light { 0xFFFFFFFF } else { 0xFF2B2B2F }, if self.light { 0xFFD0D0D0 } else { 0xFF444444 });
            for (i, o) in opts.iter().enumerate() {
                let oy = ly + 3.0 + i as f32 * 26.0;
                if self.open.is_some() { sc.item(Act::Opt(i), dx + 3.0, oy, dw - 6.0, 26.0); }
                sc.bx(1, dx + 3.0, oy, dw - 6.0, 26.0, 3.0, glow(Act::Opt(i)), 0);
                if i == cur { sc.text(1, "\u{E73E}", dx + 6.0, oy, 16.0, 26.0, Font::Tiny, c.link, CENTER); }
                sc.text(1, o, dx + 26.0, oy, dw - 32.0, 26.0, Font::Small, c.text, LEFT);
            }
        }
        sc
    }

    fn font(&self, f: Font) -> HFONT { self.fonts[f as usize] }

    /// Draws one layer's shapes (GDI+, anti-aliased) then its text (GDI, ClearType), shifted right by dx.
    unsafe fn draw(&self, dc: HDC, ops: &[Op], dx: f32) {
        let s = self.s;
        let mut g = null_mut();
        if render::gdiplus_ready() && gp::GdipCreateFromHDC(dc, &mut g) == 0 {
            gp::GdipSetSmoothingMode(g, gp::SmoothingModeAntiAlias);
            for op in ops {
                match op {
                    Op::Box { x, y, w, h, r, fill, line } => rounded(g, (x + dx) * s, y * s, w * s, h * s, r * s, *fill, *line, s),
                    Op::Dot { cx, cy, r, fill } => {
                        let mut b = null_mut();
                        gp::GdipCreateSolidFill(*fill, &mut b);
                        gp::GdipFillEllipse(g, b as _, (cx + dx - r) * s, (cy - r) * s, 2.0 * r * s, 2.0 * r * s);
                        gp::GdipDeleteBrush(b as _);
                    }
                    Op::Icon { kind, cx, cy, fg } => {
                        let w = render::icon_w(kind) * s;
                        let a = Anim { ram: 0.5, vram: 0.35, fps: 144.0, power: 0.6, flicker: 1.0, ..Default::default() };
                        render::draw_icons(g, s, &[(kind.clone(), ((cx + dx) * s - w / 2.0).round(), w, cy * s)], &a, *fg);
                        gp::GdipResetClip(g);
                    }
                    Op::Text { .. } => {}
                }
            }
            gp::GdipDeleteGraphics(g);
        }
        SetBkMode(dc, TRANSPARENT as _);
        for op in ops {
            if let Op::Text { s: t, x, y, w, h, font, col, fmt } = op {
                SelectObject(dc, self.font(*font));
                SetTextColor(dc, rgb(*col));
                SetTextCharacterExtra(dc, if matches!(font, Font::Caption) { (0.8 * s).round() as i32 } else { 0 });
                let mut r = RECT { left: ((x + dx) * s) as i32, top: (y * s) as i32, right: ((x + dx + w) * s) as i32, bottom: ((y + h) * s) as i32 };
                let t: Vec<u16> = t.encode_utf16().collect();
                DrawTextW(dc, t.as_ptr(), t.len() as i32, &mut r, *fmt);
            }
        }
    }

    unsafe fn paint(&mut self, hdc: HDC) {
        let sc = self.scene();
        self.items = sc.items;
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(self.hwnd, &mut rc);
        let (w, h) = (rc.right, rc.bottom);
        let bg = CreateSolidBrush(rgb(colors(self.light).bg));
        // frame = what goes on screen; work = a scratch layer that's faded onto it
        let frame = CreateCompatibleDC(hdc);
        let fb = CreateCompatibleBitmap(hdc, w, h);
        let of = SelectObject(frame, fb);
        let work = CreateCompatibleDC(hdc);
        let wb = CreateCompatibleBitmap(hdc, w, h);
        let ow = SelectObject(work, wb);
        FillRect(frame, &rc, bg);
        let blend = |a: f32| {
            if a >= 0.999 { BitBlt(frame, 0, 0, w, h, work, 0, 0, SRCCOPY); }
            else if a > 0.001 { AlphaBlend(frame, 0, 0, w, h, work, 0, 0, w, h, BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: (a * 255.0).round() as u8, AlphaFormat: 0 }); }
        };
        // the view: slides in from the side and fades in when switching between main and reorder
        FillRect(work, &rc, bg);
        let e = 1.0 - (1.0 - self.view_t).powi(2);
        self.draw(work, &sc.ops[0], (1.0 - e) * 24.0 * self.view_dir);
        blend(e);
        // the dropdown list fades in on top
        if !sc.ops[1].is_empty() {
            BitBlt(work, 0, 0, w, h, frame, 0, 0, SRCCOPY);
            self.draw(work, &sc.ops[1], 0.0);
            blend(self.list_t);
        }
        BitBlt(hdc, 0, 0, w, h, frame, 0, 0, SRCCOPY);
        SelectObject(work, ow); DeleteObject(wb); DeleteDC(work);
        SelectObject(frame, of); DeleteObject(fb); DeleteDC(frame);
        DeleteObject(bg);
    }

    fn hit(&self, lp: LPARAM) -> Option<(usize, Act)> {
        let (x, y) = ((lp & 0xFFFF) as i16 as f32 / self.s, ((lp >> 16) & 0xFFFF) as i16 as f32 / self.s);
        // the open list is listed last and sits on top, so search from the end
        self.items.iter().enumerate().rev().find(|(_, (_, r))| x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3]).map(|(i, (a, _))| (i, *a))
    }

    fn redraw(&self) { unsafe { InvalidateRect(self.hwnd, null(), 0); } }

    /// Starts the animation timer (it stops itself once everything has settled).
    fn kick(&mut self) {
        self.redraw();
        if !self.ticking { self.ticking = true; self.last = now_ms(); unsafe { SetTimer(self.hwnd, 2, 15, None); } }
    }

    /// One animation step; false once nothing is moving.
    fn step(&mut self) -> bool {
        let now = now_ms();
        let dt = now.saturating_sub(self.last).clamp(1, 50) as f32;
        self.last = now;
        let k = if self.animate { 1.0 - (-dt / 45.0).exp() } else { 1.0 }; // settles in about 150 ms
        let mut moving = false;
        for key in settings::ORDER { moving |= ease(self.tile.entry(key).or_insert(0.0), settings::show(key) as u8 as f32, k); }
        for (a, _) in &self.items { self.hov.entry(*a).or_insert(0.0); }
        let acts: Vec<Act> = self.hov.keys().copied().collect();
        for a in acts { let t = self.hot(a) as u8 as f32; moving |= ease(self.hov.get_mut(&a).unwrap(), t, k); }
        let kt = knob_targets();
        for i in 0..3 { moving |= ease(&mut self.knob[i], kt[i], k); }
        if self.open.is_some() { self.list = self.open; }
        moving |= ease(&mut self.list_t, self.open.is_some() as u8 as f32, k);
        if self.open.is_none() && self.list_t == 0.0 { self.list = None; }
        for (i, key) in self.order.iter().enumerate() {
            let y = self.row_y.entry(key).or_insert(ROW0 + i as f32 * ROW_STEP);
            if self.drag == Some(i) { *y = self.drag_y - self.grab; } else { moving |= ease(y, ROW0 + i as f32 * ROW_STEP, k); }
        }
        if self.view_t < 1.0 {
            moving |= ease(&mut self.view_t, 1.0, k * 0.8);
            let e = 1.0 - (1.0 - self.view_t).powi(2);
            let h = self.h_from + ((self.h_to - self.h_from) as f32 * e).round() as i32;
            unsafe {
                let mut r: RECT = std::mem::zeroed();
                GetWindowRect(self.hwnd, &mut r);
                let top = if self.dir > 0 { r.bottom - h } else { r.top };
                if self.dir > 0 { self.y_end = top; }
                SetWindowPos(self.hwnd, null_mut(), r.left, top, r.right - r.left, h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        if let Some((_, t0)) = self.press { if (now - t0) as f32 > PRESS_MS { self.press = None; } else { moving = true; } }
        self.redraw();
        moving
    }

    /// Switches between the main view and the reorder view.
    fn show_view(&mut self, reorder: bool) {
        self.reorder = reorder;
        self.open = None; self.list = None; self.list_t = 0.0;
        self.focus = None; self.hover = None; self.hov.clear();
        self.row_y.clear(); // rows start in their slots
        self.view_t = if self.animate { 0.0 } else { 1.0 };
        self.view_dir = if reorder { 1.0 } else { -1.0 };
        unsafe { let mut r: RECT = std::mem::zeroed(); GetWindowRect(self.hwnd, &mut r); self.h_from = r.bottom - r.top; }
        self.h_to = (self.scene().h * self.s).round() as i32;
        if !self.animate { self.h_from = self.h_to; self.view_t = 0.999; }
        self.kick();
    }
}

fn rgb(argb: u32) -> u32 { ((argb & 0xFF) << 16) | (argb & 0xFF00) | ((argb >> 16) & 0xFF) }

unsafe fn rounded(g: *mut gp::GpGraphics, x: f32, y: f32, w: f32, h: f32, r: f32, fill: u32, line: u32, s: f32) {
    let shape = |path: *mut gp::GpPath, x: f32, y: f32, w: f32, h: f32| {
        if r <= 0.0 { gp::GdipAddPathRectangle(path, x, y, w, h); return; }
        let d = (2.0 * r).min(w).min(h);
        gp::GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
        gp::GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
        gp::GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        gp::GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
        gp::GdipClosePathFigure(path);
    };
    let mut path = null_mut();
    gp::GdipCreatePath(gp::FillModeAlternate, &mut path);
    if fill >> 24 != 0 {
        shape(path, x, y, w, h);
        let mut b = null_mut(); gp::GdipCreateSolidFill(fill, &mut b); gp::GdipFillPath(g, b as _, path); gp::GdipDeleteBrush(b as _);
    }
    if line >> 24 != 0 {
        // inset half a pixel so the 1 px border stays crisp
        gp::GdipResetPath(path);
        shape(path, x + 0.5, y + 0.5, w - 1.0, h - 1.0);
        let mut p = null_mut();
        gp::GdipCreatePen1(line, s.max(1.0).floor(), gp::UnitPixel, &mut p);
        gp::GdipDrawPath(g, p, path);
        gp::GdipDeletePen(p);
    }
    gp::GdipDeletePath(path);
}

/// Opens the panel above the tray icon (or closes it if it's already open).
pub fn open() {
    if with(|_| ()).is_some() { close(); return; }
    if now_ms().saturating_sub(CLOSED.with(|c| c.get())) < 300 { return; } // this click is what just closed it
    unsafe {
        let hinst = GetModuleHandleW(null());
        let class = w("TaskbarStatsPanel");
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.lpszClassName = class.as_ptr();
        wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        RegisterClassW(&wc); // fails harmlessly when already registered

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let s = dx as f32 / 96.0;
        let light = reg_dword(HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "SystemUsesLightTheme") == Some(1);
        let px = |v: f32| -(v * s).round() as i32;
        let face = w("Segoe UI");
        let icons = w("Segoe Fluent Icons");
        let font = |size: f32, weight: i32, f: &[u16]| CreateFontW(px(size), 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, CLEARTYPE_QUALITY as u32, 0, f.as_ptr());
        // same order as enum Font
        let fonts = vec![font(13.0, 400, &face), font(14.0, 600, &face), font(11.0, 600, &face), font(12.5, 400, &face), font(15.0, 400, &icons), font(14.0, 400, &face), font(10.0, 400, &icons)];
        let mut on = 1i32;
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as _, 0);

        let mut p = Panel {
            hwnd: null_mut(), s, light, fonts, reorder: false, order: settings::order(),
            open: None, hover: None, focus: None, keys: false, drag: None, grab: 0.0, drag_y: 0.0,
            frame: 0, y_end: 0, dir: 1, animate: on != 0, items: Vec::new(),
            tile: settings::ORDER.iter().map(|k| (*k, settings::show(k) as u8 as f32)).collect(),
            hov: HashMap::new(), knob: knob_targets(), row_y: HashMap::new(),
            list: None, list_t: 0.0, view_t: 1.0, view_dir: 1.0, h_from: 0, h_to: 0,
            press: None, last: 0, ticking: false,
        };
        let (pw, ph) = ((W * s).round() as i32, (p.scene().h * s).round() as i32);
        let work = mi.rcWork;
        let gap = (12.0 * s) as i32;
        let x = (pt.x - pw / 2).clamp(work.left + gap, (work.right - pw - gap).max(work.left));
        // taskbar at the bottom (usual): open above it and slide up; at the top: open below it and slide down
        p.dir = if pt.y >= (work.top + work.bottom) / 2 { 1 } else { -1 };
        p.y_end = if p.dir > 0 { work.bottom - ph - gap } else { work.top + gap };
        let y = if p.animate { p.y_end + p.dir * (16.0 * s) as i32 } else { p.y_end };
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED, class.as_ptr(), w("TaskbarStats").as_ptr(), WS_POPUP, x, y, pw, ph, null_mut(), null_mut(), hinst, null());
        if hwnd.is_null() { for f in p.fonts { DeleteObject(f); } return; }
        p.hwnd = hwnd;
        // Windows 11: rounded corners, a theme-coloured border and the usual flyout shadow
        let round = 2u32; // DWMWCP_ROUND
        DwmSetWindowAttribute(hwnd, 33, &round as *const u32 as _, 4); // DWMWA_WINDOW_CORNER_PREFERENCE
        let border = rgb(colors(light).line);
        DwmSetWindowAttribute(hwnd, 34, &border as *const u32 as _, 4); // DWMWA_BORDER_COLOR
        SetLayeredWindowAttributes(hwnd, 0, if p.animate { 0 } else { 255 }, LWA_ALPHA);
        let animate = p.animate;
        P.with(|c| *c.borrow_mut() = Some(p));
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        if animate { SetTimer(hwnd, 1, 15, None); } else { done_animating(hwnd); }
    }
}

// a layered window doesn't get rounded corners, so drop the layering once the slide-in is over
unsafe fn done_animating(hwnd: HWND) {
    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & !(WS_EX_LAYERED as isize));
    RedrawWindow(hwnd, null(), null_mut(), RDW_INVALIDATE | RDW_FRAME | RDW_UPDATENOW);
}

pub fn close() {
    let h = with(|p| p.hwnd);
    if let Some(h) = h { unsafe { DestroyWindow(h); } }
}

/// What a click or key press should do once the panel is no longer borrowed.
enum Then { Nothing, Cmd(usize), Close(Option<usize>) }

fn activate(p: &mut Panel, a: Act) -> Then {
    let t = match a {
        Act::Tile(i) => {
            p.press = Some((a, now_ms()));
            let key = p.order[i];
            SECTIONS.iter().position(|(k, _)| *k == key).map_or(Then::Nothing, |n| Then::Cmd(ID_SHOW + n))
        }
        Act::Reorder => { p.show_view(true); Then::Nothing }
        Act::Back | Act::Done => { p.show_view(false); Then::Nothing }
        Act::Reset => { p.order = settings::ORDER.to_vec(); bar::set_order(&p.order); Then::Nothing }
        Act::Drop(id) => {
            p.open = if p.open == Some(id) { None } else { Some(id) };
            if let Some(id) = p.open {
                p.list = Some(id); // a different list replaces the one fading out
                if p.keys {
                    p.items = p.scene().items;
                    let cur = options(id).1;
                    p.focus = p.items.iter().position(|(a, _)| *a == Act::Opt(cur));
                }
            }
            Then::Nothing
        }
        Act::Opt(i) => {
            let id = p.open.take().unwrap_or(0);
            p.focus = None;
            run(id, i);
            Then::Nothing
        }
        Act::Switch(0) => Then::Cmd(ID_MODE + 2),
        Act::Switch(1) => Then::Cmd(ID_MODE + 3),
        Act::Switch(_) => Then::Cmd(ID_STARTUP),
        Act::Update => Then::Close(Some(ID_UPDATE)),
        Act::Exit => Then::Close(Some(ID_EXIT)),
        Act::Row(_) => Then::Nothing,
    };
    p.kick();
    t
}

fn after(t: Then) {
    match t {
        Then::Nothing => {}
        Then::Cmd(c) => { bar::command(c); with(|p| p.kick()); }
        Then::Close(c) => { close(); if let Some(c) = c { bar::command(c); } }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            with(|p| p.paint(hdc));
            EndPaint(hwnd, &ps);
            0
        }
        WM_TIMER if wp == 2 => {
            let moving = with(|p| { let m = p.step(); if !m { p.ticking = false; } m }).unwrap_or(false);
            if !moving { KillTimer(hwnd, 2); }
            0
        }
        WM_TIMER => {
            let end = with(|p| {
                p.frame += 1;
                let t = p.frame as f32 / FRAMES as f32;
                let e = 1.0 - (1.0 - t).powi(3);
                let mut r: RECT = std::mem::zeroed();
                GetWindowRect(hwnd, &mut r);
                let y = p.y_end + (p.dir as f32 * 16.0 * p.s * (1.0 - e)).round() as i32;
                SetWindowPos(hwnd, null_mut(), r.left, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                SetLayeredWindowAttributes(hwnd, 0, (255.0 * e).round() as u8, LWA_ALPHA);
                p.frame >= FRAMES
            }).unwrap_or(true);
            if end { KillTimer(hwnd, 1); done_animating(hwnd); }
            0
        }
        WM_ACTIVATE => {
            if (wp & 0xFFFF) as u32 == WA_INACTIVE { PostMessageW(hwnd, WM_CLOSE, 0, 0); }
            0
        }
        WM_MOUSEMOVE => {
            with(|p| {
                let y = ((lp >> 16) & 0xFFFF) as i16 as f32 / p.s;
                if let Some(from) = p.drag {
                    // the row follows the pointer; the others make room as it passes their middle
                    p.drag_y = y;
                    let mid = y - p.grab + 17.0;
                    let to = (((mid - ROW0) / ROW_STEP).floor().max(0.0) as usize).min(p.order.len() - 1);
                    if to != from { let k = p.order.remove(from); p.order.insert(to, k); p.drag = Some(to); }
                    p.kick();
                    return;
                }
                let h = p.hit(lp).map(|(_, a)| a);
                if h != p.hover || p.keys { p.hover = h; p.keys = false; p.kick(); }
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                TrackMouseEvent(&mut t);
            });
            0
        }
        WM_MOUSELEAVE => { with(|p| { if p.hover.is_some() { p.hover = None; p.kick(); } }); 0 }
        WM_SETCURSOR => {
            let rows = with(|p| p.reorder && (p.drag.is_some() || matches!(p.hover, Some(Act::Row(_))))).unwrap_or(false);
            if rows { SetCursor(LoadCursorW(null_mut(), IDC_SIZENS)); 1 } else { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_LBUTTONDOWN => {
            let t = with(|p| {
                let hit = p.hit(lp).map(|(_, a)| a);
                // with a list open, a click anywhere else just closes it
                if p.open.is_some() && !matches!(hit, Some(Act::Opt(_)) | Some(Act::Drop(_))) { p.open = None; p.kick(); return Then::Nothing; }
                match hit {
                    Some(Act::Row(i)) => {
                        let y = ((lp >> 16) & 0xFFFF) as i16 as f32 / p.s;
                        p.drag = Some(i); p.drag_y = y; p.grab = y - (ROW0 + i as f32 * ROW_STEP); p.hover = None;
                        SetCapture(hwnd); p.kick(); Then::Nothing
                    }
                    Some(a) => activate(p, a),
                    None => Then::Nothing,
                }
            }).unwrap_or(Then::Nothing);
            after(t);
            0
        }
        WM_LBUTTONUP => {
            // the row settles into its slot; the taskbar takes the new order
            with(|p| { if p.drag.take().is_some() { ReleaseCapture(); bar::set_order(&p.order); p.hover = p.hit(lp).map(|(_, a)| a); p.kick(); } });
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let alt = msg == WM_SYSKEYDOWN;
            let key = wp as u16;
            let t = with(|p| {
                p.keys = true;
                p.hover = None;
                let focusable: Vec<usize> = (0..p.items.len()).filter(|&i| p.open.is_none() || matches!(p.items[i].0, Act::Opt(_))).collect();
                let step = |p: &mut Panel, d: i32| {
                    if focusable.is_empty() { return; }
                    let at = p.focus.and_then(|f| focusable.iter().position(|&i| i == f));
                    let n = focusable.len() as i32;
                    let next = match at { Some(a) => (a as i32 + d).rem_euclid(n), None => if d > 0 { 0 } else { n - 1 } };
                    p.focus = Some(focusable[next as usize]);
                    p.kick();
                };
                match key {
                    VK_ESCAPE => {
                        if p.open.take().is_some() { p.focus = None; p.kick(); }
                        else if p.reorder { return activate(p, Act::Back); }
                        else { return Then::Close(None); }
                    }
                    VK_UP | VK_DOWN if alt && p.reorder => {
                        // Alt+↑ / Alt+↓ moves the focused row
                        if let Some(Act::Row(i)) = p.focus.and_then(|f| p.items.get(f)).map(|x| x.0) {
                            let j = if key == VK_UP { i.wrapping_sub(1) } else { i + 1 };
                            if j < p.order.len() { p.order.swap(i, j); bar::set_order(&p.order); p.focus = p.items.iter().position(|x| x.0 == Act::Row(j)); p.kick(); }
                        }
                    }
                    VK_TAB => { let back = GetKeyState(VK_SHIFT as i32) < 0; step(p, if back { -1 } else { 1 }); }
                    VK_DOWN | VK_RIGHT => step(p, 1),
                    VK_UP | VK_LEFT => step(p, -1),
                    VK_RETURN | VK_SPACE => {
                        if let Some(a) = p.focus.and_then(|f| p.items.get(f)).map(|x| x.0) { return activate(p, a); }
                    }
                    _ => {}
                }
                Then::Nothing
            }).unwrap_or(Then::Nothing);
            after(t);
            if alt && key != VK_UP && key != VK_DOWN { return DefWindowProcW(hwnd, msg, wp, lp); }
            0
        }
        WM_CLOSE => { DestroyWindow(hwnd); 0 }
        WM_DESTROY => {
            if let Some(p) = P.with(|c| c.borrow_mut().take()) { for f in p.fonts { DeleteObject(f); } }
            CLOSED.with(|c| c.set(now_ms()));
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Self-test: colour blending and easing.
pub fn check() -> Result<(), String> {
    if mix(0xFF000000, 0xFFFFFFFF, 0.5) != 0xFF808080 { return Err(format!("mix {:08X}", mix(0xFF000000, 0xFFFFFFFF, 0.5))); }
    if fade(0xFF123456, 0.0) != 0x00123456 { return Err("fade".into()); }
    let mut v = 0.0;
    let mut n = 0;
    while ease(&mut v, 1.0, 1.0 - (-15.0f32 / 45.0).exp()) { n += 1; if n > 100 { return Err("ease never settles".into()); } }
    if v != 1.0 || !(10..=25).contains(&n) { return Err(format!("ease took {n} frames")); }
    Ok(())
}
