//! The compact bar that sits on the taskbar: artwork + previous / play / next.
//!
//! It is a per-pixel-alpha layered popup that we park over the taskbar next
//! to the notification area. Everything outside the little button highlights
//! is transparent, so it takes on whatever the taskbar looks like (Mica,
//! acrylic, third-party skins).

use std::cell::{Cell, RefCell};
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::app::{self, App};
use super::surface::Surface;
use super::theme::Theme;
use super::util::{hi_i16, lo_i16, wide};
use crate::anim::{approach, lerp};
use crate::canvas::{Canvas, Color};
use crate::icons;
use crate::layout::{bar_layout, place_bar, scale, BarLayout, Edge, Hit, Rect};
use crate::player::{Status, View};

const CLASS: PCWSTR = w!("MeloraBar");
// WM_MOUSELEAVE is not exposed by windows 0.61's generated constants.
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_ANIM: usize = 1;

// Animated values: prev, play, next, art, enabled.
const A_PREV: usize = 0;
const A_PLAY: usize = 1;
const A_NEXT: usize = 2;
const A_ART: usize = 3;
const A_EN: usize = 4;

struct BarState {
    layout: BarLayout,
    rect: Rect,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    tracking: bool,
    surf: Option<Surface>,
    shown: bool,
    edge: Edge,
    amt: [f32; 5],
    last_frame: Option<Instant>,
}

pub struct Bar {
    pub hwnd: Cell<HWND>,
    owner: Cell<HWND>,
    st: RefCell<BarState>,
}

impl Bar {
    pub fn new() -> Bar {
        Bar {
            hwnd: Cell::new(HWND::default()),
            owner: Cell::new(HWND::default()),
            st: RefCell::new(BarState {
                layout: bar_layout(Edge::Bottom, 40),
                rect: Rect::default(),
                hover: None,
                pressed: None,
                tracking: false,
                surf: None,
                shown: false,
                edge: Edge::Bottom,
                amt: [0.0; 5],
                last_frame: None,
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
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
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
                if self.owner.get() != t.hwnd {
                    unsafe {
                        // Follow Explorer's taskbar z-order instead of floating
                        // globally above application windows.
                        let _ = SetWindowLongPtrW(
                            hwnd,
                            GWLP_HWNDPARENT,
                            t.hwnd.0 as isize,
                        );
                    }
                    self.owner.set(t.hwnd);
                }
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
                        // Raise within its current z-order band. The taskbar is
                        // the owner, so Windows keeps this popup above it.
                        // Inserting after the owner would put the player under
                        // Explorer's taskbar and block all interaction.
                        Some(HWND_TOP),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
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
            s.last_frame = None;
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

        // Ease hover highlights and the enabled/greyed-out state.
        let has_track = view.track.is_some();
        let targets = [
            (hover == Some(Hit::Prev) && has_track) as u8 as f32,
            (hover == Some(Hit::Play) && has_track) as u8 as f32,
            (hover == Some(Hit::Next) && has_track) as u8 as f32,
            (hover == Some(Hit::Art)) as u8 as f32,
            has_track as u8 as f32,
        ];
        let now = Instant::now();
        let first = s.last_frame.is_none();
        let dt = s.last_frame.map_or(0.0, |t| now.duration_since(t).as_secs_f32().min(0.05));
        s.last_frame = Some(now);
        let mut moving = false;
        for i in 0..5 {
            if first {
                s.amt[i] = targets[i];
            } else {
                let mut v = s.amt[i];
                moving |= approach(&mut v, targets[i], dt, if i == A_EN { 0.14 } else { 0.07 });
                s.amt[i] = v;
            }
        }
        let amt = s.amt;
        unsafe {
            if moving {
                SetTimer(Some(hwnd), TIMER_ANIM, 16, None);
            } else {
                let _ = KillTimer(Some(hwnd), TIMER_ANIM);
            }
        }
        let Some(surf) = s.surf.as_mut() else { return };
        {
            let mut c = Canvas::new(surf.pixels(), w, h);
            draw(&mut c, &layout, &view, &theme, pressed, &amt);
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

fn draw(c: &mut Canvas, l: &BarLayout, v: &View, theme: &Theme, pressed: Option<Hit>, amt: &[f32; 5]) {
    // Alpha 1 keeps the whole bar hit-testable while staying invisible.
    c.clear(Color::rgba(0, 0, 0, 1));
    let en = amt[A_EN];
    let has_track = v.track.is_some();

    // Rounded, bordered container so the player reads as one control.
    let inset = (l.art.x * 2 / 5).max(1);
    let boxr = Rect::new(inset, inset, l.w - 2 * inset, l.h - 2 * inset);
    let rad = boxr.w.min(boxr.h) as f32 * 0.26;
    let hover_any = amt[A_PREV].max(amt[A_PLAY]).max(amt[A_NEXT]).max(amt[A_ART]);
    let fill = theme.container();
    c.fill_round_rect(boxr, rad, fill.with_alpha((fill.a as f32 * (1.0 + 0.8 * hover_any)) as u8));
    let bw = (l.h as f32 / 44.0).max(1.0);
    let border = theme.container_border();
    c.stroke_round_rect(boxr, rad, bw, border.with_alpha((border.a as f32 * (0.85 + 0.15 * hover_any)) as u8));

    // Artwork, or the Melora logo when nothing is loaded.
    let art_radius = l.art.w as f32 * 0.2;
    match &v.art {
        Some(img) => c.draw_image(img, l.art, art_radius),
        None => icons::logo(c, l.art, theme.accent_ui()),
    }
    if amt[A_ART] > 0.01 || pressed == Some(Hit::Art) {
        let a = if pressed == Some(Hit::Art) { 52.0 } else { 36.0 * amt[A_ART] };
        c.fill_round_rect(l.art, art_radius, Color::rgba(255, 255, 255, a as u8));
    }

    // Transport: greyed out until a song is loaded.
    let ink = theme.icon().with_alpha(lerp(80.0, 255.0, en) as u8);
    for (r, hit, i) in [(l.prev, Hit::Prev, A_PREV), (l.next, Hit::Next, A_NEXT)] {
        if pressed == Some(hit) && has_track {
            c.fill_round_rect(r, r.w as f32 / 2.0, theme.pressed());
        } else if amt[i] > 0.01 {
            let hv = theme.hover();
            c.fill_round_rect(r, r.w as f32 / 2.0, hv.with_alpha((hv.a as f32 * amt[i]) as u8));
        }
    }
    icons::prev(c, l.prev, ink);
    let base = theme.track().mix(theme.accent_ui(), en);
    let play_bg = if pressed == Some(Hit::Play) && has_track {
        base.mix(theme.fg(), 0.18)
    } else {
        base.mix(theme.fg(), 0.1 * amt[A_PLAY])
    };
    let grow = if pressed == Some(Hit::Play) && has_track { 0.94 } else { 1.0 + 0.04 * amt[A_PLAY] };
    let (pcx, pcy) = (l.play.x as f32 + l.play.w as f32 / 2.0, l.play.y as f32 + l.play.h as f32 / 2.0);
    c.fill_circle(pcx, pcy, l.play.w as f32 / 2.0 * grow, play_bg);
    let glyph = Color::rgb(255, 255, 255).with_alpha(lerp(150.0, 255.0, en) as u8);
    match v.status() {
        Status::Playing => icons::pause(c, l.play, glyph),
        Status::Loading => icons::pause(c, l.play, glyph.with_alpha(150)),
        _ => icons::play(c, l.play, glyph),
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
        WM_TIMER => {
            if wparam.0 == TIMER_ANIM {
                bar.redraw(&app);
            }
            LRESULT(0)
        }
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
