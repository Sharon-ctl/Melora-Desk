//! The flyout: big artwork, progress, transport buttons and a search box.
//! Opaque popup, software-drawn shapes + GDI text on one back buffer.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::app::{self, App};
use super::surface::Surface;
use super::theme::{colorref, Theme};
use super::util::{hi_i16, lo_i16, wide};
use crate::canvas::{Canvas, Color};
use crate::icons;
use crate::layout::{flyout_layout, place_flyout, scale, FlyoutLayout, Hit, Rect};
use crate::player::{Cmd, Status, View};
use crate::timeutil::format_clock;

const CLASS: PCWSTR = w!("MeloraFlyout");
const TIMER_TICK: usize = 1;
const WM_MOUSELEAVE: u32 = 0x02A3;

struct Fonts {
    title: HFONT,
    body: HFONT,
    small: HFONT,
}

struct FlyState {
    dpi: u32,
    layout: FlyoutLayout,
    surf: Option<Surface>,
    fonts: Option<Fonts>,
    brush: HBRUSH,
    drag: Option<f64>,
    hover_row: Option<usize>,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    tracking: bool,
}

pub struct Flyout {
    pub hwnd: Cell<HWND>,
    pub edit: Cell<HWND>,
    pub visible: Cell<bool>,
    hidden_at: Cell<Option<Instant>>,
    st: RefCell<FlyState>,
}

struct Text {
    s: String,
    r: Rect,
    font: u8, // 0 title, 1 body, 2 small
    col: Color,
    align: DRAW_TEXT_FORMAT,
}

fn font(face: &str, px: i32, weight: i32) -> HFONT {
    let f = wide(face);
    unsafe {
        CreateFontW(
            -px,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            PCWSTR(f.as_ptr()),
        )
    }
}

impl Flyout {
    pub fn new() -> Flyout {
        Flyout {
            hwnd: Cell::new(HWND::default()),
            edit: Cell::new(HWND::default()),
            visible: Cell::new(false),
            hidden_at: Cell::new(None),
            st: RefCell::new(FlyState {
                dpi: 96,
                layout: flyout_layout(96),
                surf: None,
                fonts: None,
                brush: HBRUSH::default(),
                drag: None,
                hover_row: None,
                hover: None,
                pressed: None,
                tracking: false,
            }),
        }
    }

    pub fn create(&self, hinst: HINSTANCE) {
        unsafe {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_DROPSHADOW,
                lpfnWndProc: Some(proc),
                hInstance: hinst,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let title = wide("Melora");
            let Ok(h) = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                CLASS,
                PCWSTR(title.as_ptr()),
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                10,
                10,
                None,
                None,
                Some(hinst),
                None,
            ) else {
                return;
            };
            self.hwnd.set(h);
            // Rounded corners on Windows 11 (ignored elsewhere).
            let round: i32 = 2;
            let _ = DwmSetWindowAttribute(h, windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(33), &round as *const i32 as *const c_void, 4);

            if let Ok(e) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                PCWSTR::null(),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(0x80), // ES_AUTOHSCROLL
                0,
                0,
                10,
                10,
                Some(h),
                None,
                Some(hinst),
                None,
            ) {
                self.edit.set(e);
                let cue = wide("Search songs");
                SendMessageW(e, 0x1501, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize))); // EM_SETCUEBANNER
            }
        }
    }

    /// (Re)build everything that depends on DPI or theme.
    fn prepare(&self, dpi: u32, theme: &Theme) {
        let mut s = self.st.borrow_mut();
        let dpi_changed = s.dpi != dpi || s.fonts.is_none();
        s.dpi = dpi;
        s.layout = flyout_layout(dpi);
        if dpi_changed {
            unsafe {
                if let Some(f) = s.fonts.take() {
                    for h in [f.title, f.body, f.small] {
                        let _ = DeleteObject(HGDIOBJ(h.0));
                    }
                }
            }
            s.fonts = Some(Fonts {
                title: font("Segoe UI Semibold", scale(17, dpi), 600),
                body: font("Segoe UI", scale(14, dpi), 400),
                small: font("Segoe UI", scale(12, dpi), 400),
            });
        }
        unsafe {
            if !s.brush.0.is_null() {
                let _ = DeleteObject(HGDIOBJ(s.brush.0));
            }
            s.brush = CreateSolidBrush(colorref(theme.field()));
            let l = s.layout;
            let eh = scale(20, dpi);
            let e = self.edit.get();
            if let Some(f) = &s.fonts {
                SendMessageW(e, WM_SETFONT, Some(WPARAM(f.body.0 as usize)), Some(LPARAM(1)));
            }
            let _ = SetWindowPos(
                e,
                None,
                l.search.x + scale(14, dpi),
                l.search.y + (l.search.h - eh) / 2,
                l.search.w - scale(28, dpi),
                eh,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    pub fn toggle(&self, app: &App) {
        if self.visible.get() {
            self.hide(app);
        } else if self.hidden_at.get().map_or(true, |t| t.elapsed().as_millis() > 250) {
            self.show(app);
        }
    }

    pub fn show(&self, app: &App) {
        let Some(tb) = app.tb.get() else { return };
        let theme = app.theme.get();
        self.prepare(tb.dpi, &theme);
        let l = self.st.borrow().layout;
        let (x, y) = place_flyout(tb.edge, tb.rect, app.bar.rect(), tb.work, (l.w, l.h), scale(8, tb.dpi));
        let hwnd = self.hwnd.get();
        unsafe {
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, l.w, l.h, SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(self.edit.get()));
        }
        self.visible.set(true);
        self.refresh_timer(app);
        self.invalidate();
    }

    pub fn hide(&self, app: &App) {
        if !self.visible.get() {
            return;
        }
        self.visible.set(false);
        self.hidden_at.set(Some(Instant::now()));
        let hwnd = self.hwnd.get();
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_TICK);
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        {
            let mut s = self.st.borrow_mut();
            s.surf = None; // give the back buffer back
            s.drag = None;
            s.pressed = None;
        }
        app.schedule_trim();
    }

    fn tick_ms(app: &App) -> u32 {
        if app.settings.get().smooth_progress { 80 } else { 500 }
    }

    pub fn refresh_timer(&self, app: &App) {
        if self.visible.get() {
            let running = matches!(app.player.snapshot().status(), Status::Playing | Status::Loading);
            unsafe {
                if running {
                    SetTimer(Some(self.hwnd.get()), TIMER_TICK, Self::tick_ms(app), None);
                } else {
                    let _ = KillTimer(Some(self.hwnd.get()), TIMER_TICK);
                }
            }
        }
        self.invalidate();
    }

    pub fn invalidate(&self) {
        if self.visible.get() {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd.get()), None, false);
            }
        }
    }

    pub fn clear_search_box(&self) {
        unsafe {
            let _ = SetWindowTextW(self.edit.get(), w!(""));
        }
    }

    pub fn search_text(&self) -> String {
        let mut buf = [0u16; 256];
        let n = unsafe { GetWindowTextW(self.edit.get(), &mut buf) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize]).trim().to_owned()
    }

    fn overlay_active(v: &View) -> bool {
        v.searching || !v.results.is_empty() || v.search_error.is_some()
    }

    pub fn overlay(&self, app: &App) -> bool {
        Self::overlay_active(&app.player.snapshot())
    }

    fn paint(&self, app: &App, hdc: HDC) {
        let theme = app.theme.get();
        let view = app.player.snapshot();
        let pos = app.player.position();
        let mut s = self.st.borrow_mut();
        let l = s.layout;
        if s.surf.as_ref().map_or(true, |x| x.w != l.w || x.h != l.h) {
            s.surf = Surface::new(l.w, l.h);
        }
        let dpi = s.dpi;
        let drag = s.drag;
        let hover_row = s.hover_row;
        let hover = s.hover;
        let pressed = s.pressed;
        let fonts = match &s.fonts {
            Some(f) => (f.title, f.body, f.small),
            None => return,
        };
        let Some(surf) = s.surf.as_mut() else { return };
        let sc = |v| scale(v, dpi);
        let mut texts: Vec<Text> = Vec::new();

        {
            let mut c = Canvas::new(surf.pixels(), l.w, l.h);
            c.clear(theme.bg());
            let b = theme.border();
            c.fill_rect(Rect::new(0, 0, l.w, 1), b);
            c.fill_rect(Rect::new(0, l.h - 1, l.w, 1), b);
            c.fill_rect(Rect::new(0, 0, 1, l.h), b);
            c.fill_rect(Rect::new(l.w - 1, 0, 1, l.h), b);

            let dur = view.duration;
            let shown = Self::overlay_active(&view);
            let radius = sc(12) as f32;

            if shown {
                c.fill_round_rect(l.art, radius, theme.field());
                if view.searching {
                    texts.push(Text {
                        s: "Searching…".into(),
                        r: l.art,
                        font: 1,
                        col: theme.sub(),
                        align: DT_CENTER | DT_VCENTER,
                    });
                } else if let Some(e) = &view.search_error {
                    texts.push(Text {
                        s: e.clone(),
                        r: l.art.inflate(-sc(12), -sc(12)),
                        font: 1,
                        col: theme.sub(),
                        align: DT_CENTER | DT_VCENTER,
                    });
                }
                for (i, t) in view.results.iter().take(l.max_rows()).enumerate() {
                    let row = l.result_row(i);
                    if hover_row == Some(i) {
                        c.fill_round_rect(row.inflate(-sc(4), -sc(2)), sc(8) as f32, theme.track().with_alpha(140));
                    }
                    let th = Rect::new(row.x + sc(8), row.y + (row.h - sc(32)) / 2, sc(32), sc(32));
                    c.fill_round_rect(th, sc(6) as f32, theme.accent.mix(Color::rgb(0, 0, 0), 0.25));
                    icons::note(&mut c, th, Color::rgb(255, 255, 255));
                    let tx = row.x + sc(50);
                    let tw = row.w - sc(58);
                    texts.push(Text {
                        s: t.title.clone(),
                        r: Rect::new(tx, row.y + sc(5), tw, sc(21)),
                        font: 1,
                        col: theme.fg(),
                        align: DT_LEFT | DT_VCENTER,
                    });
                    texts.push(Text {
                        s: t.artist.clone(),
                        r: Rect::new(tx, row.y + sc(26), tw, sc(18)),
                        font: 2,
                        col: theme.sub(),
                        align: DT_LEFT | DT_VCENTER,
                    });
                }
            } else {
                match &view.art {
                    Some(img) => c.draw_image(img, l.art, radius),
                    None => {
                        c.fill_round_rect(l.art, radius, theme.field());
                        icons::note(&mut c, l.art, theme.sub().with_alpha(150));
                    }
                }
            }

            // Title / artist / status.
            let (title, sub, sub_col) = match (&view.track, view.status()) {
                (_, Status::Error(e)) => (
                    view.track.as_ref().map_or("Melora".to_owned(), |t| t.title.clone()),
                    e,
                    Color::rgb(235, 90, 90),
                ),
                (Some(t), Status::Loading) => (t.title.clone(), "Loading…".to_owned(), theme.sub()),
                (Some(t), _) => (t.title.clone(), t.artist.clone(), theme.sub()),
                (None, _) => ("Melora".to_owned(), "Search for a song below".to_owned(), theme.sub()),
            };
            texts.push(Text { s: title, r: l.title, font: 0, col: theme.fg(), align: DT_LEFT | DT_VCENTER });
            texts.push(Text { s: sub, r: l.artist, font: 2, col: sub_col, align: DT_LEFT | DT_VCENTER });

            // Progress.
            let frac = match drag {
                Some(f) => f,
                None if dur > 0.0 => (pos / dur).clamp(0.0, 1.0),
                None => 0.0,
            };
            let p = l.progress;
            c.fill_round_rect(p, p.h as f32 / 2.0, theme.track());
            let fw = (p.w as f64 * frac) as i32;
            if fw > 0 {
                c.fill_round_rect(Rect::new(p.x, p.y, fw.max(p.h), p.h), p.h as f32 / 2.0, theme.accent_ui());
            }
            if drag.is_some() {
                c.fill_circle((p.x + fw) as f32, p.y as f32 + p.h as f32 / 2.0, sc(6) as f32, theme.fg());
            }
            let shown_secs = (frac * dur).round().max(0.0) as u32;
            let left = if dur > 0.0 || view.track.is_some() { format_clock(if drag.is_some() { shown_secs } else { pos.max(0.0) as u32 }) } else { "0:00".into() };
            let right = if dur > 0.0 { format_clock(dur as u32) } else { "-:--".into() };
            texts.push(Text { s: left, r: l.time_l, font: 2, col: theme.sub(), align: DT_LEFT | DT_VCENTER });
            texts.push(Text { s: right, r: l.time_r, font: 2, col: theme.sub(), align: DT_RIGHT | DT_VCENTER });

            // Transport.
            let ink = theme.fg();
            for (r, hit) in [(l.prev, Hit::Prev), (l.next, Hit::Next)] {
                let bg = if pressed == Some(hit) {
                    Some(theme.pressed())
                } else if hover == Some(hit) {
                    Some(theme.hover())
                } else {
                    None
                };
                if let Some(bg) = bg {
                    c.fill_circle(r.x as f32 + r.w as f32 / 2.0, r.y as f32 + r.h as f32 / 2.0, r.w as f32 / 2.0, bg);
                }
            }
            icons::prev(&mut c, l.prev, ink);
            icons::next(&mut c, l.next, ink);
            let r = l.play;
            let play_color = if pressed == Some(Hit::Play) {
                theme.accent_ui().mix(theme.fg(), 0.18)
            } else if hover == Some(Hit::Play) {
                theme.accent_ui().mix(theme.fg(), 0.1)
            } else {
                theme.accent_ui()
            };
            c.fill_circle(r.x as f32 + r.w as f32 / 2.0, r.y as f32 + r.h as f32 / 2.0, r.w as f32 / 2.0, play_color);
            match view.status() {
                Status::Playing | Status::Loading => icons::pause(&mut c, r, Color::rgb(255, 255, 255)),
                _ => icons::play(&mut c, r, Color::rgb(255, 255, 255)),
            }

            // Search field backdrop (the EDIT sits on top).
            c.fill_round_rect(l.search, l.search.h as f32 / 2.0, theme.field());
        }

        unsafe {
            let _ = GdiFlush();
            SetBkMode(surf.hdc, TRANSPARENT);
            for t in &texts {
                let f = match t.font {
                    0 => fonts.0,
                    1 => fonts.1,
                    _ => fonts.2,
                };
                SelectObject(surf.hdc, HGDIOBJ(f.0));
                SetTextColor(surf.hdc, colorref(t.col));
                let mut rc = RECT { left: t.r.x, top: t.r.y, right: t.r.right(), bottom: t.r.bottom() };
                let mut buf: Vec<u16> = t.s.encode_utf16().collect();
                if buf.is_empty() {
                    continue;
                }
                DrawTextW(surf.hdc, &mut buf, &mut rc, t.align | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS);
            }
        }
        surf.blit_to(hdc);
    }

    fn row_at(&self, app: &App, x: i32, y: i32) -> Option<usize> {
        let v = app.player.snapshot();
        let l = self.st.borrow().layout;
        (0..v.results.len().min(l.max_rows())).find(|&i| l.result_row(i).contains(x, y))
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(app) = app::get() else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    let fly = &app.flyout;
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            fly.paint(&app, hdc);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        0x0133 => {
            // WM_CTLCOLOREDIT
            let theme = app.theme.get();
            let hdc = HDC(wparam.0 as *mut c_void);
            SetTextColor(hdc, colorref(theme.fg()));
            SetBkColor(hdc, colorref(theme.field()));
            LRESULT(fly.st.borrow().brush.0 as isize)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == 0 {
                fly.hide(&app);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_TICK {
                fly.invalidate();
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = (lo_i16(lparam.0), hi_i16(lparam.0));
            let dragging = fly.st.borrow().drag.is_some();
            if dragging {
                let f = fly.st.borrow().layout.progress_fraction(x);
                fly.st.borrow_mut().drag = Some(f);
                fly.invalidate();
            } else {
                let row = fly.row_at(&app, x, y);
                let hit = {
                    let state = fly.st.borrow();
                    if state.layout.prev.contains(x, y) {
                        Some(Hit::Prev)
                    } else if state.layout.play.contains(x, y) {
                        Some(Hit::Play)
                    } else if state.layout.next.contains(x, y) {
                        Some(Hit::Next)
                    } else {
                        None
                    }
                };
                let (changed, track) = {
                    let mut s = fly.st.borrow_mut();
                    let track = !s.tracking;
                    s.tracking = true;
                    let c = s.hover_row != row || s.hover != hit;
                    s.hover_row = row;
                    s.hover = hit;
                    (c, track)
                };
                if track {
                    let mut event = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut event);
                }
                if changed {
                    fly.invalidate();
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let mut state = fly.st.borrow_mut();
            state.tracking = false;
            state.hover = None;
            state.hover_row = None;
            drop(state);
            fly.invalidate();
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = (lo_i16(lparam.0), hi_i16(lparam.0));
            let l = fly.st.borrow().layout;
            let dpi = fly.st.borrow().dpi;
            let overlay = fly.overlay(&app);
            if overlay {
                if let Some(i) = fly.row_at(&app, x, y) {
                    app.player.send(Cmd::PlayResult(i));
                    fly.clear_search_box();
                } else if l.art.contains(x, y) {
                    app.player.send(Cmd::ClearResults);
                }
            }
            if l.progress.inflate(0, scale(9, dpi)).contains(x, y) {
                let f = l.progress_fraction(x);
                fly.st.borrow_mut().drag = Some(f);
                let _ = SetCapture(hwnd);
            } else if l.prev.contains(x, y) || l.play.contains(x, y) || l.next.contains(x, y) {
                let hit = if l.prev.contains(x, y) {
                    Hit::Prev
                } else if l.play.contains(x, y) {
                    Hit::Play
                } else {
                    Hit::Next
                };
                fly.st.borrow_mut().pressed = Some(hit);
                let _ = SetCapture(hwnd);
            }
            fly.invalidate();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let drag = fly.st.borrow_mut().drag.take();
            if let Some(f) = drag {
                let _ = ReleaseCapture();
                let dur = app.player.snapshot().duration;
                if dur > 0.0 {
                    app.player.send(Cmd::Seek(f * dur));
                }
                fly.invalidate();
            } else {
                let (x, y) = (lo_i16(lparam.0), hi_i16(lparam.0));
                let pressed = fly.st.borrow_mut().pressed.take();
                let _ = ReleaseCapture();
                let l = fly.st.borrow().layout;
                if let Some(hit) = pressed.filter(|hit| match hit {
                    Hit::Prev => l.prev.contains(x, y),
                    Hit::Play => l.play.contains(x, y),
                    Hit::Next => l.next.contains(x, y),
                    Hit::Art => false,
                }) {
                    app.player.send(match hit {
                        Hit::Prev => Cmd::Prev,
                        Hit::Play => Cmd::Toggle,
                        Hit::Next => Cmd::Next,
                        Hit::Art => Cmd::ClearResults,
                    });
                }
                fly.invalidate();
            }
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// Keep `VK_*` imports used even if the key handling moves.
#[allow(dead_code)]
const _VK: VIRTUAL_KEY = VK_RETURN;
