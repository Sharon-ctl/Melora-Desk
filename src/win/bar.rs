//! The compact bar that sits on the taskbar: artwork + previous / play / next.
//!
//! It is a per-pixel-alpha layered popup that we park over the taskbar next
//! to the notification area. Everything outside the little button highlights
//! is transparent, so it takes on whatever the taskbar looks like (Mica,
//! acrylic, third-party skins).

use std::cell::{Cell, RefCell};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::app::{self, App};
use super::surface::Surface;
use super::theme::Theme;
use super::util::{hi_i16, lo_i16, wide};
use crate::canvas::{Canvas, Color};
use crate::icons;
use crate::layout::{bar_layout, place_bar, scale, BarLayout, Edge, Hit, Rect};
use crate::player::{Status, View};

const CLASS: PCWSTR = w!("MeloraBar");
// WM_MOUSELEAVE is not exposed by windows 0.61's generated constants.
const WM_MOUSELEAVE: u32 = 0x02A3;

struct BarState {
    layout: BarLayout,
    rect: Rect,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    tracking: bool,
    surf: Option<Surface>,
    shown: bool,
    edge: Edge,
}

pub struct Bar {
    pub hwnd: Cell<HWND>,
    st: RefCell<BarState>,
}

impl Bar {
    pub fn new() -> Bar {
        Bar {
            hwnd: Cell::new(HWND::default()),
            st: RefCell::new(BarState {
                layout: bar_layout(Edge::Bottom, 40),
                rect: Rect::default(),
                hover: None,
                pressed: None,
                tracking: false,
                surf: None,
                shown: false,
                edge: Edge::Bottom,
            }),
        }
    }

    pub fn create(&self, hinst: HINSTANCE) {
        unsafe {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc),
                hInstance: hinst,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let title = wide("Melora");
            if let Ok(h) = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                CLASS,
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(hinst),
                None,
            ) {
                self.hwnd.set(h);
            }
        }
    }

    pub fn rect(&self) -> Rect {
        self.st.borrow().rect
    }

    pub fn is_shown(&self) -> bool {
        self.st.try_borrow().map(|s| s.shown).unwrap_or(false)
    }

    pub fn raise(&self) {
        if self.is_shown() {
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd.get(),
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }

    /// Re-read the taskbar geometry, then place and repaint.
    pub fn apply(&self, app: &App) {
        let hwnd = self.hwnd.get();
        if hwnd.0.is_null() {
            return;
        }
        let tb = app.tb.get();
        match tb {
            Some(t) if t.usable => {
                let thickness = if t.edge.vertical() {
                    t.rect.w
                } else {
                    t.rect.h
                };
                let layout = bar_layout(t.edge, thickness);
                let rect = place_bar(t.edge, t.rect, t.tray, &layout, scale(4, t.dpi));
                {
                    let mut s = self.st.borrow_mut();
                    s.layout = layout;
                    s.rect = rect;
                    s.edge = t.edge;
                }
                self.redraw(app);
                let show = {
                    let mut s = self.st.borrow_mut();
                    let was = s.shown;
                    s.shown = true;
                    !was
                };
                unsafe {
                    if show {
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    }
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            }
            _ => self.hide(),
        }
    }

    pub fn hide(&self) {
        let was = {
            let mut s = self.st.borrow_mut();
            let w = s.shown;
            s.shown = false;
            s.surf = None;
            s.hover = None;
            s.pressed = None;
            w
        };
        if was {
            unsafe {
                let _ = ShowWindow(self.hwnd.get(), SW_HIDE);
            }
        }
    }

    pub fn redraw(&self, app: &App) {
        let view = app.player.snapshot();
        let theme = app.theme.get();
        let hwnd = self.hwnd.get();
        let mut s = self.st.borrow_mut();
        let (w, h) = (s.layout.w, s.layout.h);
        if s.surf.as_ref().map_or(true, |x| x.w != w || x.h != h) {
            s.surf = Surface::new(w, h);
        }
        let layout = s.layout;
        let (hover, pressed) = (s.hover, s.pressed);
        let rect = s.rect;
        let Some(surf) = s.surf.as_mut() else { return };
        {
            let mut c = Canvas::new(surf.pixels(), w, h);
            draw(&mut c, &layout, &view, &theme, hover, pressed);
        }
        unsafe {
            let _ = GdiFlush();
            let pt = POINT {
                x: rect.x,
                y: rect.y,
            };
            let sz = SIZE { cx: w, cy: h };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: 0,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: 1,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                None,
                Some(&pt),
                Some(&sz),
                Some(surf.hdc),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }

    fn set_hover(&self, app: &App, hover: Option<Hit>) {
        let changed = {
            let mut s = self.st.borrow_mut();
            let c = s.hover != hover;
            s.hover = hover;
            c
        };
        if changed {
            self.redraw(app);
        }
    }

    fn hit_at(&self, lparam: LPARAM) -> Option<Hit> {
        let s = self.st.borrow();
        s.layout.hit(lo_i16(lparam.0), hi_i16(lparam.0))
    }
}

fn draw(
    c: &mut Canvas,
    l: &BarLayout,
    v: &View,
    theme: &Theme,
    hover: Option<Hit>,
    pressed: Option<Hit>,
) {
    // Alpha 1 keeps the whole bar hit-testable while staying invisible.
    c.clear(Color::rgba(0, 0, 0, 1));

    // Artwork.
    let radius = l.art.w as f32 * 0.2;
    match &v.art {
        Some(img) => c.draw_image(img, l.art, radius),
        None => {
            icons::logo(c, l.art, theme.accent_ui());
        }
    }
    if hover == Some(Hit::Art) || pressed == Some(Hit::Art) {
        c.fill_round_rect(l.art, radius, Color::rgba(255, 255, 255, 36));
    }

    let idle = v.track.is_none();
    let alpha = if idle { 110 } else { 255 };
    let ink = theme.icon().with_alpha(alpha);
    for (r, hit) in [(l.prev, Hit::Prev), (l.next, Hit::Next)] {
        let bg = if pressed == Some(hit) {
            Some(theme.pressed())
        } else if hover == Some(hit) {
            Some(theme.hover())
        } else {
            None
        };
        if let Some(bg) = bg {
            c.fill_round_rect(r, r.w as f32 / 2.0, bg);
        }
    }
    icons::prev(c, l.prev, ink);
    let play_bg = if pressed == Some(Hit::Play) {
        theme.accent_ui().mix(theme.fg(), 0.18)
    } else if hover == Some(Hit::Play) {
        theme.accent_ui().mix(theme.fg(), 0.1)
    } else {
        theme.accent_ui()
    };
    c.fill_round_rect(l.play, l.play.w as f32 / 2.0, play_bg);
    match v.status() {
        Status::Playing => icons::pause(c, l.play, Color::rgb(255, 255, 255)),
        Status::Loading => icons::pause(c, l.play, Color::rgba(255, 255, 255, 180)),
        _ => icons::play(c, l.play, Color::rgb(255, 255, 255)),
    }
    icons::next(c, l.next, ink);
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(app) = app::get() else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    let bar = &app.bar;
    match msg {
        WM_MOUSEACTIVATE => LRESULT(3), // MA_NOACTIVATE
        WM_MOUSEMOVE => {
            let hit = bar.hit_at(lparam);
            let start_track = {
                let mut s = bar.st.borrow_mut();
                let t = !s.tracking;
                s.tracking = true;
                t
            };
            if start_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            bar.set_hover(&app, hit);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            bar.st.borrow_mut().tracking = false;
            bar.set_hover(&app, None);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let hit = bar.hit_at(lparam);
            bar.st.borrow_mut().pressed = hit;
            let _ = SetCapture(hwnd);
            bar.redraw(&app);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            let hit = bar.hit_at(lparam);
            let pressed = {
                let mut s = bar.st.borrow_mut();
                s.pressed.take()
            };
            if let (Some(p), Some(h)) = (pressed, hit) {
                if p == h {
                    app.act(h);
                }
            }
            bar.redraw(&app);
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let edge = bar.st.borrow().edge;
            app::context_menu(&app, hwnd, edge);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
