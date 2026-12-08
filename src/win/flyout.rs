//! The flyout: big artwork, progress, transport buttons and a search box.
//! Translucent popup, software-drawn shapes + GDI text on one back buffer.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::app::{self, App};
use super::surface::Surface;
use super::theme::{colorref, Theme, PANEL_ALPHA};
use super::util::{hi_i16, lo_i16, wide};
use crate::anim::{approach, ease_out, lerp, PosSmoother};
use crate::canvas::{Canvas, Color, Image};
use crate::icons;
use crate::layout::{flyout_layout, place_flyout, scale, FlyoutLayout, Hit, Rect};
use crate::player::{Cmd, Status, View};
use crate::timeutil::format_clock;

const CLASS: PCWSTR = w!("MeloraFlyout");
const TIMER_TICK: usize = 1;
const TIMER_SEARCH: usize = 2;
const TIMER_OPEN: usize = 3;
const TIMER_OVERLAY: usize = 4;
const TIMER_ANIM: usize = 5;

// Indices into FlyState::amt (animated 0..1 values).
const A_PREV: usize = 0;
const A_PLAY: usize = 1;
const A_NEXT: usize = 2;
const A_SHUF: usize = 3;
const A_REP: usize = 4;
const A_PROG: usize = 5;
const A_EN: usize = 6;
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
    queue_open: bool,
    queue_scroll: usize,
    hover_queue_row: Option<usize>,
    hover_queue_action: Option<(usize, usize)>,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    tracking: bool,
    volume_drag: bool,
    repeat_hover: bool,
    repeat_pressed: bool,
    shuffle_hover: bool,
    shuffle_pressed: bool,
    opening: Option<Opening>,
    overlay_key: u64,
    overlay_started: Option<Instant>,
    // Smoothness state.
    t0: Instant,
    amt: [f32; 7],
    last_frame: Option<Instant>,
    full_dirty: bool,
    prog_hover: bool,
    smoother: PosSmoother,
    last_vol: f32,
    shown_art: Option<Arc<Image>>,
    prev_art: Option<Arc<Image>>,
    art_fade: Option<Instant>,
}

#[derive(Clone)]
struct Opening {
    from: (i32, i32),
    to: (i32, i32),
    started: Instant,
}

pub struct Flyout {
    pub hwnd: Cell<HWND>,
    pub edit: Cell<HWND>,
    pub visible: Cell<bool>,
    update_checked: Cell<bool>,
    suppress_edit_change: Cell<bool>,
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
            update_checked: Cell::new(false),
            suppress_edit_change: Cell::new(false),
            hidden_at: Cell::new(None),
            st: RefCell::new(FlyState {
                dpi: 96,
                layout: flyout_layout(96, false),
                surf: None,
                fonts: None,
                brush: HBRUSH::default(),
                drag: None,
                hover_row: None,
                queue_open: false,
                queue_scroll: 0,
                hover_queue_row: None,
                hover_queue_action: None,
                hover: None,
                pressed: None,
                tracking: false,
                volume_drag: false,
                repeat_hover: false,
                repeat_pressed: false,
                shuffle_hover: false,
                shuffle_pressed: false,
                opening: None,
                overlay_key: 0,
                overlay_started: None,
                t0: Instant::now(),
                amt: [0.0; 7],
                last_frame: None,
                full_dirty: true,
                prog_hover: false,
                smoother: PosSmoother::default(),
                last_vol: 0.8,
                shown_art: None,
                prev_art: None,
                art_fade: None,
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
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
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
            let _ = SetLayeredWindowAttributes(h, COLORREF(0), PANEL_ALPHA, LWA_ALPHA);
            // Rounded corners on Windows 11 (ignored elsewhere).
            let round: i32 = 2;
            let _ = DwmSetWindowAttribute(
                h,
                windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(33),
                &round as *const i32 as *const c_void,
                4,
            );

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
                SendMessageW(
                    e,
                    0x1501,
                    Some(WPARAM(1)),
                    Some(LPARAM(cue.as_ptr() as isize)),
                ); // EM_SETCUEBANNER
            }
        }
    }

    /// (Re)build everything that depends on DPI or theme.
    fn prepare(&self, dpi: u32, theme: &Theme, update_available: bool) {
        let mut s = self.st.borrow_mut();
        let dpi_changed = s.dpi != dpi || s.fonts.is_none();
        s.dpi = dpi;
        s.layout = flyout_layout(dpi, update_available);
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
                SendMessageW(
                    e,
                    WM_SETFONT,
                    Some(WPARAM(f.body.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
            let _ = SetWindowPos(
                e,
                None,
                l.search.x + scale(14, dpi),
                l.search.y + (l.search.h - eh) / 2,
                (l.queue_button.x - scale(8, dpi) - (l.search.x + scale(14, dpi))).max(scale(40, dpi)),
                eh,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    pub fn toggle(&self, app: &App) {
        if self.visible.get() {
            self.hide(app);
        } else if self
            .hidden_at
            .get()
            .map_or(true, |t| t.elapsed().as_millis() > 250)
        {
            self.show(app);
        }
    }

    pub fn show(&self, app: &App) {
        if !self.update_checked.replace(true) {
            app.check_for_updates(false);
        }
        let Some(tb) = app.tb.get() else { return };
        let already_visible = self.visible.get();
        let theme = app.theme.get();
        self.prepare(tb.dpi, &theme, app.dashboard.update_notice().is_some());
        let l = self.st.borrow().layout;
        let (x, y) = place_flyout(
            tb.edge,
            tb.rect,
            app.bar.rect(),
            tb.work,
            (l.w, l.h),
            scale(8, tb.dpi),
        );
        let hwnd = self.hwnd.get();
        let (from_x, from_y) = if already_visible {
            (x, y)
        } else {
            match tb.edge {
                crate::layout::Edge::Bottom => (x, y + scale(16, tb.dpi)),
                crate::layout::Edge::Top => (x, y - scale(16, tb.dpi)),
                crate::layout::Edge::Left => (x - scale(16, tb.dpi), y),
                crate::layout::Edge::Right => (x + scale(16, tb.dpi), y),
            }
        };
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                from_x,
                from_y,
                l.w,
                l.h,
                SWP_SHOWWINDOW,
            );
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(self.edit.get()));
        }
        self.visible.set(true);
        if !already_visible {
            self.st.borrow_mut().opening = Some(Opening {
                from: (from_x, from_y),
                to: (x, y),
                started: Instant::now(),
            });
            unsafe {
                SetTimer(Some(hwnd), TIMER_OPEN, 8, None);
            }
        }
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
            let _ = KillTimer(Some(hwnd), TIMER_OPEN);
            let _ = KillTimer(Some(hwnd), TIMER_OVERLAY);
            let _ = KillTimer(Some(hwnd), TIMER_ANIM);
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        {
            let mut s = self.st.borrow_mut();
            s.surf = None; // give the back buffer back
            s.drag = None;
            s.pressed = None;
            s.opening = None;
            s.overlay_started = None;
            s.last_frame = None;
            s.art_fade = None;
            s.prev_art = None;
            s.prog_hover = false;
            s.full_dirty = true;
        }
        app.schedule_trim();
    }

    fn tick_ms(app: &App) -> u32 {
        if app.settings.get().smooth_progress {
            16
        } else {
            500
        }
    }

    pub fn refresh_timer(&self, app: &App) {
        if self.visible.get() {
            let running = matches!(
                app.player.snapshot().status(),
                Status::Playing | Status::Loading
            );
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

    /// Repaint everything.
    pub fn invalidate(&self) {
        if self.visible.get() {
            if let Ok(mut s) = self.st.try_borrow_mut() {
                s.full_dirty = true;
            }
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd.get()), None, false);
            }
        }
    }

    fn progress_region(l: &FlyoutLayout, dpi: u32) -> Rect {
        let top = l.progress.y - scale(14, dpi);
        Rect::new(1, top, l.w - 2, l.time_l.bottom() + scale(3, dpi) - top)
    }

    /// Repaint only the progress bar and the two time labels (the 60 fps path).
    pub fn invalidate_progress(&self) {
        if !self.visible.get() {
            return;
        }
        let (l, dpi) = match self.st.try_borrow() {
            Ok(s) => (s.layout, s.dpi),
            Err(_) => return,
        };
        let r = Self::progress_region(&l, dpi);
        let rc = RECT {
            left: r.x,
            top: r.y,
            right: r.right(),
            bottom: r.bottom(),
        };
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd.get()), Some(&rc), false);
        }
    }

    /// Commit a seek: keep showing the target until the decoder arrives.
    fn commit_seek(&self, app: &App, secs: f64) {
        {
            let mut s = self.st.borrow_mut();
            let now = s.t0.elapsed().as_secs_f64();
            s.smoother.seek(secs, now);
        }
        app.player.send(Cmd::Seek(secs));
    }

    pub fn clear_search_box(&self) {
        self.suppress_edit_change.set(true);
        unsafe {
            let _ = SetWindowTextW(self.edit.get(), w!(""));
        }
        self.suppress_edit_change.set(false);
    }

    pub fn search_text(&self) -> String {
        let mut buf = [0u16; 256];
        let n = unsafe { GetWindowTextW(self.edit.get(), &mut buf) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
            .trim()
            .to_owned()
    }

    pub fn close_queue(&self) -> bool {
        let mut state = self.st.borrow_mut();
        if !state.queue_open {
            return false;
        }
        state.queue_open = false;
        state.queue_scroll = 0;
        drop(state);
        self.invalidate();
        true
    }

    fn overlay_active(&self, v: &View) -> bool {
        let query = self.search_text();
        let results_match = query.eq_ignore_ascii_case(&v.search_query);
        results_match && (v.searching || !v.results.is_empty() || v.search_error.is_some())
    }

    pub fn overlay(&self, app: &App) -> bool {
        self.overlay_active(&app.player.snapshot())
    }

    fn draw_texts(hdc: HDC, fonts: (HFONT, HFONT, HFONT), texts: &[Text]) {
        unsafe {
            SetBkMode(hdc, TRANSPARENT);
            for t in texts {
                let f = match t.font {
                    0 => fonts.0,
                    1 => fonts.1,
                    _ => fonts.2,
                };
                SelectObject(hdc, HGDIOBJ(f.0));
                SetTextColor(hdc, colorref(t.col));
                let mut rc = RECT {
                    left: t.r.x,
                    top: t.r.y,
                    right: t.r.right(),
                    bottom: t.r.bottom(),
                };
                let mut buf: Vec<u16> = t.s.encode_utf16().collect();
                if buf.is_empty() {
                    continue;
                }
                DrawTextW(
                    hdc,
                    &mut buf,
                    &mut rc,
                    t.align | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
            }
        }
    }

    /// Progress bar + time labels. Shared by the full and the 60 fps paths.
    #[allow(clippy::too_many_arguments)]
    fn draw_progress(
        c: &mut Canvas,
        texts: &mut Vec<Text>,
        theme: &Theme,
        l: &FlyoutLayout,
        dpi: u32,
        frac: f64,
        shown_secs: f64,
        dur: f64,
        has_track: bool,
        hover_amt: f32,
        en: f32,
        dragging: bool,
    ) {
        let sc = |v| scale(v, dpi);
        let p = l.progress;
        let th = p.h as f32 + sc(2) as f32 * hover_amt;
        let cy = p.y as f32 + p.h as f32 / 2.0;
        let y = cy - th / 2.0;
        c.fill_round_rect_f(
            p.x as f32,
            y,
            p.w as f32,
            th,
            th / 2.0,
            theme.track().with_alpha(lerp(110.0, 255.0, en) as u8),
        );
        let fw = p.w as f32 * frac as f32;
        if fw > 0.4 {
            c.fill_round_rect_f(
                p.x as f32,
                y,
                fw,
                th,
                th / 2.0,
                theme.accent_ui().with_alpha(lerp(120.0, 255.0, en) as u8),
            );
        }
        let knob = sc(6) as f32 * if dragging { 1.15 } else { hover_amt };
        if knob > 0.6 && has_track {
            c.fill_circle(p.x as f32 + fw, cy, knob, theme.fg());
        }
        let left = if has_track {
            format_clock(shown_secs.max(0.0) as u32)
        } else {
            "0:00".into()
        };
        let right = if dur > 0.0 {
            format_clock(dur as u32)
        } else {
            "-:--".into()
        };
        let sub = theme.sub().with_alpha(lerp(130.0, 255.0, en) as u8);
        texts.push(Text {
            s: left,
            r: l.time_l,
            font: 2,
            col: sub,
            align: DT_LEFT | DT_VCENTER,
        });
        texts.push(Text {
            s: right,
            r: l.time_r,
            font: 2,
            col: sub,
            align: DT_RIGHT | DT_VCENTER,
        });
    }

    fn paint(&self, app: &App, hdc: HDC, dirty: Rect) {
        let theme = app.theme.get();
        let view = app.player.snapshot();
        let query = self.search_text();
        let results_match = query.eq_ignore_ascii_case(&view.search_query);
        let engine_pos = app.player.position();
        let volume = app.player.engine.shared.volume();
        let mut overlay_hasher = std::collections::hash_map::DefaultHasher::new();
        view.searching.hash(&mut overlay_hasher);
        view.search_query.hash(&mut overlay_hasher);
        for track in &view.results {
            track.id.hash(&mut overlay_hasher);
        }
        if let Some(error) = &view.search_error {
            error.hash(&mut overlay_hasher);
        }
        let overlay_key = overlay_hasher.finish();
        let overlay_shown = self.overlay_active(&view);
        let mut s = self.st.borrow_mut();
        if s.overlay_key != overlay_key {
            s.overlay_key = overlay_key;
            s.overlay_started = Some(Instant::now());
            if self.visible.get() {
                unsafe {
                    SetTimer(Some(self.hwnd.get()), TIMER_OVERLAY, 15, None);
                }
            }
        }
        let overlay_progress = s.overlay_started.map_or(1.0, |start| {
            ((start.elapsed().as_millis() as f32 / 150.0).clamp(0.0, 1.0)).powf(0.72)
        });
        let l = s.layout;
        let dpi = s.dpi;
        let sc = |v| scale(v, dpi);
        let upcoming_count = view.queue.len().saturating_sub(view.queue_index + 1);
        s.queue_scroll = s.queue_scroll.min(upcoming_count.saturating_sub(l.max_queue_rows()));
        let now_i = Instant::now();
        let now = s.t0.elapsed().as_secs_f64();

        // ---- animation state
        let has_track = view.track.is_some();
        let status = view.status();
        let playing = matches!(status, Status::Playing);
        let drag = s.drag;
        let hover = s.hover;
        let pressed = s.pressed;
        let queue_open = s.queue_open;
        let queue_scroll = s.queue_scroll;
        let hover_queue_row = s.hover_queue_row;
        let hover_queue_action = s.hover_queue_action;
        let targets = [
            (hover == Some(Hit::Prev) && has_track) as u8 as f32,
            (hover == Some(Hit::Play) && has_track) as u8 as f32,
            (hover == Some(Hit::Next) && has_track) as u8 as f32,
            (s.shuffle_hover && has_track) as u8 as f32,
            (s.repeat_hover && has_track) as u8 as f32,
            ((s.prog_hover || drag.is_some()) && has_track) as u8 as f32,
            has_track as u8 as f32,
        ];
        let dt = s
            .last_frame
            .map_or(0.0, |t| now_i.duration_since(t).as_secs_f32().min(0.05));
        let first_frame = s.last_frame.is_none();
        s.last_frame = Some(now_i);
        let mut moving = false;
        for i in 0..7 {
            if first_frame {
                s.amt[i] = targets[i];
            } else {
                let tau = if i == A_EN { 0.14 } else { 0.07 };
                let mut v = s.amt[i];
                moving |= approach(&mut v, targets[i], dt, tau);
                s.amt[i] = v;
            }
        }
        // Artwork cross-fade (cover <-> cover, cover <-> logo).
        let same_art = match (&s.shown_art, &view.art) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same_art && !first_frame {
            s.prev_art = s.shown_art.take();
            s.art_fade = Some(now_i);
        }
        s.shown_art = view.art.clone();
        let art_t = match s.art_fade {
            Some(t) => {
                let x = t.elapsed().as_secs_f32() / 0.28;
                if x >= 1.0 {
                    s.art_fade = None;
                    s.prev_art = None;
                    1.0
                } else {
                    moving = true;
                    ease_out(x)
                }
            }
            None => 1.0,
        };
        let amt = s.amt;
        let en = amt[A_EN];
        let queue_shown = queue_open && !overlay_shown;

        // ---- position / progress
        let dur = view.duration;
        let pos = s.smoother.display(engine_pos, playing, now);
        let frac = match drag {
            Some(f) => f,
            None if dur > 0.0 => (pos / dur).clamp(0.0, 1.0),
            None => 0.0,
        };
        let shown_secs = if drag.is_some() { frac * dur } else { pos };

        if s.surf.as_ref().map_or(true, |x| x.w != l.w || x.h != l.h) {
            s.surf = Surface::new(l.w, l.h);
            s.full_dirty = true;
        }
        let region = Self::progress_region(&l, dpi);
        let inside = dirty.x >= region.x
            && dirty.y >= region.y
            && dirty.right() <= region.right()
            && dirty.bottom() <= region.bottom();
        let partial = !s.full_dirty && inside && !moving && s.overlay_started.is_none();

        let repeat_pressed = s.repeat_pressed;
        let shuffle_pressed = s.shuffle_pressed;
        let hover_row = s.hover_row;
        let fonts = match &s.fonts {
            Some(f) => (f.title, f.body, f.small),
            None => return,
        };
        let prev_art = s.prev_art.clone();
        let Some(surf) = s.surf.as_mut() else { return };
        let mut texts: Vec<Text> = Vec::new();

        if partial {
            {
                let mut c = Canvas::new(surf.pixels(), l.w, l.h);
                c.fill_rect(region, theme.bg());
                Self::draw_progress(
                    &mut c, &mut texts, &theme, &l, dpi, frac, shown_secs, dur, has_track,
                    amt[A_PROG], en, drag.is_some(),
                );
            }
            unsafe {
                let _ = GdiFlush();
            }
            Self::draw_texts(surf.hdc, fonts, &texts);
            surf.blit_rect_to(hdc, region);
        } else {
            {
                let mut c = Canvas::new(surf.pixels(), l.w, l.h);
                c.clear(theme.bg());
                let b = theme.border();
                c.fill_rect(Rect::new(0, 0, l.w, 1), b);
                c.fill_rect(Rect::new(0, l.h - 1, l.w, 1), b);
                c.fill_rect(Rect::new(0, 0, 1, l.h), b);
                c.fill_rect(Rect::new(l.w - 1, 0, 1, l.h), b);

                let radius = sc(12) as f32;
                let shown = overlay_shown;

                if shown {
                    c.fill_round_rect(l.art, radius, theme.field());
                    if view.searching && results_match {
                        texts.push(Text {
                            s: "Searching…".into(),
                            r: l.art,
                            font: 1,
                            col: theme.sub(),
                            align: DT_CENTER | DT_VCENTER,
                        });
                    } else if results_match {
                        if let Some(e) = &view.search_error {
                            texts.push(Text {
                                s: e.clone(),
                                r: l.art.inflate(-sc(12), -sc(12)),
                                font: 1,
                                col: theme.sub(),
                                align: DT_CENTER | DT_VCENTER,
                            });
                        }
                    }
                    let results = if results_match { &view.results[..] } else { &[] };
                    for (i, t) in results.iter().take(l.max_rows()).enumerate() {
                        let row = l
                            .result_row(i)
                            .offset(0, ((1.0 - overlay_progress) * sc(5) as f32) as i32);
                        if hover_row == Some(i) {
                            c.fill_round_rect(
                                row.inflate(-sc(4), -sc(2)),
                                sc(8) as f32,
                                theme.track().with_alpha(140),
                            );
                        }
                        let th = Rect::new(row.x + sc(8), row.y + (row.h - sc(32)) / 2, sc(32), sc(32));
                        if let Some(Some(img)) = view.result_art.get(i) {
                            c.draw_image(img, th, sc(6) as f32);
                        } else {
                            icons::logo(&mut c, th, theme.accent_ui());
                        }
                        let tx = row.x + sc(50);
                        let tw = row.w - sc(58);
                        texts.push(Text {
                            s: t.title.clone(),
                            r: Rect::new(tx, row.y + sc(5), tw, sc(21)),
                            font: 1,
                            col: theme.sub().mix(theme.fg(), overlay_progress),
                            align: DT_LEFT | DT_VCENTER,
                        });
                        texts.push(Text {
                            s: t.artist.clone(),
                            r: Rect::new(tx, row.y + sc(26), tw, sc(18)),
                            font: 2,
                            col: theme.sub().mix(theme.fg(), overlay_progress * 0.75),
                            align: DT_LEFT | DT_VCENTER,
                        });
                    }
                } else if queue_shown {
                    // Queue has its own rounded container inside the flyout.
                    c.fill_round_rect(l.art, radius, theme.field());
                    let upcoming = view.queue.len().saturating_sub(view.queue_index + 1);
                    texts.push(Text {
                        s: "Up next".into(),
                        r: Rect::new(l.art.x + sc(10), l.art.y + sc(2), sc(140), sc(21)),
                        font: 1,
                        col: theme.fg(),
                        align: DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                    });
                    texts.push(Text {
                        s: format!("{upcoming} tracks"),
                        r: Rect::new(l.art.right() - sc(100), l.art.y + sc(2), sc(88), sc(21)),
                        font: 2,
                        col: theme.sub(),
                        align: DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
                    });
                    let current = view.track.as_ref().map_or_else(
                        || "Nothing is playing".to_owned(),
                        |track| format!("Now playing · {}", track.title),
                    );
                    texts.push(Text {
                        s: current,
                        r: Rect::new(l.art.x + sc(10), l.art.y + sc(23), l.art.w - sc(20), sc(22)),
                        font: 2,
                        col: theme.sub(),
                        align: DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    });
                    let end = (queue_scroll + l.max_queue_rows()).min(upcoming);
                    for relative in queue_scroll..end {
                        let visible = relative - queue_scroll;
                        let row = l.queue_row(visible);
                        let queue_pos = view.queue_index + 1 + relative;
                        if hover_queue_row == Some(visible) {
                            c.fill_round_rect(row.inflate(-sc(1), -sc(2)), sc(7) as f32, theme.track());
                        }
                        let track = &view.queue[queue_pos];
                        let thumbnail = Rect::new(row.x + sc(4), row.y + (row.h - sc(32)) / 2, sc(32), sc(32));
                        if let Some(Some(image)) = view.queue_art.get(&track.id) {
                            c.draw_image(image, thumbnail, sc(6) as f32);
                        } else {
                            c.fill_round_rect(thumbnail, sc(6) as f32, theme.track());
                            icons::note(&mut c, thumbnail.inflate(-sc(7), -sc(7)), theme.sub());
                        }
                        texts.push(Text {
                            s: track.title.clone(),
                            r: Rect::new(row.x + sc(42), row.y + sc(3), row.w - sc(126), sc(21)),
                            font: 2,
                            col: theme.fg(),
                            align: DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                        });
                        texts.push(Text {
                            s: track.artist.clone(),
                            r: Rect::new(row.x + sc(42), row.y + sc(23), row.w - sc(126), sc(19)),
                            font: 2,
                            col: theme.sub(),
                            align: DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                        });
                        for action in 0..3 {
                            let r = l.queue_action(visible, action);
                            let fill = if hover_queue_action == Some((visible, action)) {
                                theme.hover()
                            } else {
                                theme.bg()
                            };
                            c.fill_round_rect(r, sc(6) as f32, fill);
                            let label = match action {
                                0 => "↑",
                                1 => "↓",
                                _ => "×",
                            };
                            texts.push(Text {
                                s: label.into(),
                                r,
                                font: 1,
                                col: if action == 0 && relative == 0 { theme.sub() } else { theme.fg() },
                                align: DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                            });
                        }
                    }
                    if upcoming == 0 {
                        texts.push(Text {
                            s: if view.track.is_some() { "Nothing queued yet" } else { "Play a track to start a queue" }.into(),
                            r: Rect::new(l.art.x + sc(12), l.art.y + sc(52), l.art.w - sc(24), sc(40)),
                            font: 2,
                            col: theme.sub(),
                            align: DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                        });
                    }
                } else {
                    // Cover art, or the Melora logo when nothing is loaded.
                    let draw_art = |c: &mut Canvas, a: &Option<Arc<Image>>, alpha: f32| match a {
                        Some(img) => c.draw_image_alpha(img, l.art, radius, alpha),
                        None => icons::logo_alpha(c, l.art, alpha),
                    };
                    if art_t < 1.0 {
                        draw_art(&mut c, &prev_art, 1.0);
                        draw_art(&mut c, &view.art, art_t);
                    } else {
                        draw_art(&mut c, &view.art, 1.0);
                    }
                }

                // Title / artist / status.
                let (title, sub, sub_col) = match (&view.track, &status) {
                    (_, Status::Error(e)) => (
                        view.track
                            .as_ref()
                            .map_or("Melora".to_owned(), |t| t.title.clone()),
                        e.clone(),
                        Color::rgb(235, 90, 90),
                    ),
                    (Some(t), Status::Loading) => (t.title.clone(), "Loading…".to_owned(), theme.sub()),
                    (Some(t), Status::Playing) if view.buffering => (t.title.clone(), "Buffering…".to_owned(), theme.sub()),
                    (Some(t), _) => (t.title.clone(), t.artist.clone(), theme.sub()),
                    (None, _) => (
                        "Melora".to_owned(),
                        "Search for a song below".to_owned(),
                        theme.sub(),
                    ),
                };
                texts.push(Text {
                    s: title,
                    r: l.title,
                    font: 0,
                    col: theme.fg(),
                    align: DT_LEFT | DT_VCENTER,
                });
                texts.push(Text {
                    s: sub,
                    r: l.artist,
                    font: 2,
                    col: sub_col,
                    align: DT_LEFT | DT_VCENTER,
                });

                Self::draw_progress(
                    &mut c, &mut texts, &theme, &l, dpi, frac, shown_secs, dur, has_track,
                    amt[A_PROG], en, drag.is_some(),
                );

                // Transport. Greyed out (and inert) until something is loaded.
                let ink = theme.fg().with_alpha(lerp(85.0, 255.0, en) as u8);
                let circle = |c: &mut Canvas, r: Rect, col: Color| {
                    c.fill_circle(
                        r.x as f32 + r.w as f32 / 2.0,
                        r.y as f32 + r.h as f32 / 2.0,
                        r.w as f32 / 2.0,
                        col,
                    )
                };
                let fade = |col: Color, a: f32| col.with_alpha((col.a as f32 * a) as u8);
                for (r, hit, i) in [(l.prev, Hit::Prev, A_PREV), (l.next, Hit::Next, A_NEXT)] {
                    if pressed == Some(hit) && has_track {
                        circle(&mut c, r, theme.pressed());
                    } else if amt[i] > 0.01 {
                        circle(&mut c, r, fade(theme.hover(), amt[i]));
                    }
                }
                icons::prev(&mut c, l.prev, ink);
                icons::next(&mut c, l.next, ink);
                for (r, active, i, down) in [
                    (l.shuffle, view.shuffle, A_SHUF, shuffle_pressed),
                    (l.repeat, view.repeat, A_REP, repeat_pressed),
                ] {
                    if down {
                        circle(&mut c, r, theme.pressed());
                    } else if active && has_track {
                        circle(&mut c, r, theme.accent_ui().with_alpha(48));
                    } else if amt[i] > 0.01 {
                        circle(&mut c, r, fade(theme.hover(), amt[i]));
                    }
                }
                let on = theme.accent_ui();
                icons::shuffle(&mut c, l.shuffle, if view.shuffle && has_track { on } else { ink });
                icons::repeat(&mut c, l.repeat, if view.repeat && has_track { on } else { ink });

                let r = l.play;
                let base = theme.track().mix(theme.accent_ui(), en);
                let play_color = if pressed == Some(Hit::Play) && has_track {
                    base.mix(theme.fg(), 0.18)
                } else {
                    base.mix(theme.fg(), 0.1 * amt[A_PLAY])
                };
                let grow = if pressed == Some(Hit::Play) && has_track { 0.94 } else { 1.0 + 0.03 * amt[A_PLAY] };
                c.fill_circle(
                    r.x as f32 + r.w as f32 / 2.0,
                    r.y as f32 + r.h as f32 / 2.0,
                    r.w as f32 / 2.0 * grow,
                    play_color,
                );
                let glyph = Color::rgb(255, 255, 255).with_alpha(lerp(150.0, 255.0, en) as u8);
                match status {
                    Status::Playing | Status::Loading => icons::pause(&mut c, r, glyph),
                    _ => icons::play(&mut c, r, glyph),
                }

                // Search field backdrop (the EDIT sits on top).
                c.fill_round_rect(l.search, l.search.h as f32 / 2.0, theme.field());
                let queue_button_color = if queue_open { theme.accent_ui() } else { theme.track() };
                c.fill_round_rect(l.queue_button, l.queue_button.h as f32 / 2.0, queue_button_color);
                let upcoming = view.queue.len().saturating_sub(view.queue_index + 1);
                texts.push(Text {
                    s: format!("Queue {upcoming}"),
                    r: l.queue_button,
                    font: 2,
                    col: if queue_open { Color::rgb(255, 255, 255) } else { theme.fg() },
                    align: DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                });
                if let Some(version) = app.dashboard.update_notice() {
                    c.fill_round_rect(l.update, sc(9) as f32, theme.field());
                    c.fill_round_rect(l.update_button, sc(7) as f32, theme.accent_ui());
                    texts.push(Text {
                        s: format!("Update v{version} available"),
                        r: Rect::new(l.update.x + sc(10), l.update.y, l.update.w - sc(92), l.update.h),
                        font: 2,
                        col: theme.fg(),
                        align: DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    });
                    texts.push(Text {
                        s: "Update".into(),
                        r: l.update_button,
                        font: 2,
                        col: Color::rgb(255, 255, 255),
                        align: DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    });
                }

                // Volume: speaker glyph (click to mute) + slider.
                icons::volume(
                    &mut c,
                    Rect::new(l.volume.x - sc(26), l.volume.y - sc(3), sc(20), sc(20)),
                    volume,
                    theme.sub(),
                );
                c.fill_round_rect(
                    Rect::new(l.volume.x, l.volume.y + sc(6), l.volume.w, sc(3)),
                    sc(2) as f32,
                    theme.track(),
                );
                let fill = l.volume.w as f32 * volume;
                if fill > 0.5 {
                    c.fill_round_rect_f(
                        l.volume.x as f32,
                        (l.volume.y + sc(6)) as f32,
                        fill,
                        sc(3) as f32,
                        sc(2) as f32,
                        theme.accent_ui(),
                    );
                }
                c.fill_circle(
                    l.volume.x as f32 + fill,
                    (l.volume.y + sc(7)) as f32 + 0.5,
                    sc(5) as f32,
                    theme.fg(),
                );
            }
            unsafe {
                let _ = GdiFlush();
            }
            Self::draw_texts(surf.hdc, fonts, &texts);
            surf.blit_to(hdc);
        }
        s.full_dirty = false;
        let keep_ticking = moving;
        drop(s);
        unsafe {
            if keep_ticking {
                SetTimer(Some(self.hwnd.get()), TIMER_ANIM, 16, None);
            } else {
                let _ = KillTimer(Some(self.hwnd.get()), TIMER_ANIM);
            }
        }
    }

    fn row_at(&self, app: &App, x: i32, y: i32) -> Option<usize> {
        let v = app.player.snapshot();
        let l = self.st.borrow().layout;
        let query = self.search_text();
        let count = if query.eq_ignore_ascii_case(&v.search_query) {
            v.results.len()
        } else {
            0
        };
        (0..count.min(l.max_rows())).find(|&i| l.result_row(i).contains(x, y))
    }

    fn queue_row_at(&self, app: &App, x: i32, y: i32) -> Option<usize> {
        let view = app.player.snapshot();
        let s = self.st.borrow();
        if !s.queue_open || self.overlay_active(&view) {
            return None;
        }
        let upcoming = view.queue.len().saturating_sub(view.queue_index + 1);
        let scroll = s.queue_scroll.min(upcoming.saturating_sub(s.layout.max_queue_rows()));
        let shown = upcoming.saturating_sub(scroll).min(s.layout.max_queue_rows());
        (0..shown).find(|&i| s.layout.queue_row(i).contains(x, y))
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
            let rc = ps.rcPaint;
            let dirty = Rect::new(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top);
            fly.paint(&app, hdc, dirty);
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
                fly.invalidate_progress();
            } else if wparam.0 == TIMER_ANIM {
                fly.invalidate();
            } else if wparam.0 == TIMER_SEARCH {
                let _ = KillTimer(Some(hwnd), TIMER_SEARCH);
                app.player.send(Cmd::Search(fly.search_text()));
            } else if wparam.0 == TIMER_OPEN {
                let opening = fly.st.borrow().opening.clone();
                if let Some(a) = opening {
                    let t = (a.started.elapsed().as_secs_f32() / 0.22).clamp(0.0, 1.0);
                    let eased = 1.0 - (1.0 - t).powi(4);
                    let x = a.from.0 + ((a.to.0 - a.from.0) as f32 * eased) as i32;
                    let y = a.from.1 + ((a.to.1 - a.from.1) as f32 * eased) as i32;
                    let l = fly.st.borrow().layout;
                    let _ = SetWindowPos(hwnd, None, x, y, l.w, l.h, SWP_NOZORDER | SWP_NOACTIVATE);
                    if t >= 1.0 {
                        fly.st.borrow_mut().opening = None;
                        let _ = KillTimer(Some(hwnd), TIMER_OPEN);
                    }
                } else {
                    let _ = KillTimer(Some(hwnd), TIMER_OPEN);
                }
            } else if wparam.0 == TIMER_OVERLAY {
                let done = fly
                    .st
                    .borrow()
                    .overlay_started
                    .map_or(true, |t| t.elapsed().as_millis() >= 150);
                if done {
                    fly.st.borrow_mut().overlay_started = None;
                    let _ = KillTimer(Some(hwnd), TIMER_OVERLAY);
                } else {
                    fly.invalidate();
                }
            }
            LRESULT(0)
        }
        WM_COMMAND
            if ((wparam.0 >> 16) & 0xffff) == 0x0300
                && lparam.0 == fly.edit.get().0 as isize
                && !fly.suppress_edit_change.get() =>
        {
            let _ = SetTimer(Some(hwnd), TIMER_SEARCH, 240, None);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = (lo_i16(lparam.0), hi_i16(lparam.0));
            let (dragging, volume_drag) = {
                let state = fly.st.borrow();
                (state.drag.is_some(), state.volume_drag)
            };
            if dragging {
                let f = fly.st.borrow().layout.progress_fraction(x);
                fly.st.borrow_mut().drag = Some(f);
                fly.invalidate_progress();
            } else if volume_drag {
                let l = fly.st.borrow().layout;
                let f = ((x - l.volume.x) as f32 / l.volume.w.max(1) as f32).clamp(0.0, 1.0);
                app.player.engine.shared.set_volume(f);
                fly.invalidate();
            } else {
                let row = fly.row_at(&app, x, y);
                let queue_row = fly.queue_row_at(&app, x, y);
                let queue_action = queue_row.and_then(|row| {
                    let layout = fly.st.borrow().layout;
                    (0..3)
                        .find(|&action| layout.queue_action(row, action).contains(x, y))
                        .map(|action| (row, action))
                });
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
                    let repeat_hover = s.layout.repeat.contains(x, y);
                    let shuffle_hover = s.layout.shuffle.contains(x, y);
                    let prog_hover = s.layout.progress.inflate(0, scale(10, s.dpi)).contains(x, y);
                    let c = s.prog_hover != prog_hover
                        || s.hover_row != row
                        || s.hover_queue_row != queue_row
                        || s.hover_queue_action != queue_action
                        || s.hover != hit
                        || s.repeat_hover != repeat_hover
                        || s.shuffle_hover != shuffle_hover;
                    s.prog_hover = prog_hover;
                    s.hover_row = row;
                    s.hover_queue_row = queue_row;
                    s.hover_queue_action = queue_action;
                    s.hover = hit;
                    s.repeat_hover = repeat_hover;
                    s.shuffle_hover = shuffle_hover;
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
            state.hover_queue_row = None;
            state.hover_queue_action = None;
            state.repeat_hover = false;
            state.shuffle_hover = false;
            state.prog_hover = false;
            drop(state);
            fly.invalidate();
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = (lo_i16(lparam.0), hi_i16(lparam.0));
            let l = fly.st.borrow().layout;
            let dpi = fly.st.borrow().dpi;
            let overlay = fly.overlay(&app);
            let has_track = app.player.snapshot().track.is_some();
            if overlay {
                if let Some(i) = fly.row_at(&app, x, y) {
                    let view = app.player.snapshot();
                    if i < view.results.len() {
                        app.player.send(Cmd::PlayResult(i));
                    }
                    fly.clear_search_box();
                } else if l.art.contains(x, y) {
                    app.player.send(Cmd::ClearResults);
                }
            }
            let speaker = Rect::new(l.volume.x - scale(26, dpi), l.volume.y - scale(4, dpi), scale(24, dpi), scale(22, dpi));
            if speaker.contains(x, y) {
                let v = app.player.engine.shared.volume();
                let mut st = fly.st.borrow_mut();
                if v > 0.001 {
                    st.last_vol = v;
                    drop(st);
                    app.player.engine.shared.set_volume(0.0);
                } else {
                    let back = st.last_vol.max(0.25);
                    drop(st);
                    app.player.engine.shared.set_volume(back);
                }
            } else if l.volume.inflate(0, scale(8, dpi)).contains(x, y) {
                fly.st.borrow_mut().volume_drag = true;
                let f = ((x - l.volume.x) as f32 / l.volume.w.max(1) as f32).clamp(0.0, 1.0);
                app.player.engine.shared.set_volume(f);
                let _ = SetCapture(hwnd);
            } else if !has_track && (l.shuffle.contains(x, y) || l.repeat.contains(x, y) || l.progress.inflate(0, scale(9, dpi)).contains(x, y) || l.prev.contains(x, y) || l.play.contains(x, y) || l.next.contains(x, y)) {
                // Nothing loaded: transport controls are greyed out and inert.
            } else if l.shuffle.contains(x, y) {
                fly.st.borrow_mut().shuffle_pressed = true;
                let _ = SetCapture(hwnd);
            } else if l.repeat.contains(x, y) {
                fly.st.borrow_mut().repeat_pressed = true;
                let _ = SetCapture(hwnd);
            } else if l.progress.inflate(0, scale(9, dpi)).contains(x, y) {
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
            let volume_drag = std::mem::replace(&mut fly.st.borrow_mut().volume_drag, false);
            if volume_drag {
                let _ = ReleaseCapture();
                fly.invalidate();
                return LRESULT(0);
            }
            let repeat_pressed = std::mem::replace(&mut fly.st.borrow_mut().repeat_pressed, false);
            if repeat_pressed {
                let (x, y) = (lo_i16(lparam.0), hi_i16(lparam.0));
                let _ = ReleaseCapture();
                let l = fly.st.borrow().layout;
                if l.repeat.contains(x, y) {
                    app.player
                        .send(Cmd::SetRepeat(!app.player.snapshot().repeat));
                }
                fly.invalidate();
                return LRESULT(0);
            }
            let shuffle_pressed =
                std::mem::replace(&mut fly.st.borrow_mut().shuffle_pressed, false);
            if shuffle_pressed {
                let (x, y) = (lo_i16(lparam.0), hi_i16(lparam.0));
                let _ = ReleaseCapture();
                let l = fly.st.borrow().layout;
                if l.shuffle.contains(x, y) {
                    app.player
                        .send(Cmd::SetShuffle(!app.player.snapshot().shuffle));
                }
                fly.invalidate();
                return LRESULT(0);
            }
            let drag = fly.st.borrow_mut().drag.take();
            if let Some(f) = drag {
                let _ = ReleaseCapture();
                let dur = app.player.snapshot().duration;
                if dur > 0.0 {
                    fly.commit_seek(&app, f * dur);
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
                if l.update_button.contains(x, y) && app.dashboard.update_notice().is_some() {
                    app.check_for_updates(true);
                }
                if l.queue_button.contains(x, y) {
                    let open = {
                        let mut state = fly.st.borrow_mut();
                        state.queue_open = !state.queue_open;
                        state.queue_scroll = 0;
                        state.queue_open
                    };
                    if open {
                        app.player.send(Cmd::ClearResults);
                    }
                } else if fly.queue_row_at(&app, x, y).is_some() {
                    let row = fly.queue_row_at(&app, x, y).unwrap();
                    let view = app.player.snapshot();
                    let scroll = fly.st.borrow().queue_scroll;
                    let relative = scroll + row;
                    let index = view.queue_index + 1 + relative;
                    if index < view.queue.len() {
                        let action = (0..3).find(|&a| l.queue_action(row, a).contains(x, y));
                        match action {
                            Some(0) if relative > 0 => app.player.send(Cmd::QueueMove {
                                from: index,
                                to: index - 1,
                            }),
                            Some(1) if index + 1 < view.queue.len() => app.player.send(Cmd::QueueMove {
                                from: index,
                                to: index + 1,
                            }),
                            Some(2) => app.player.send(Cmd::QueueRemove(index)),
                            Some(_) => {}
                            None => app.player.send(Cmd::QueuePlay(index)),
                        }
                    }
                }
                fly.invalidate();
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16 as i16).signum();
            if delta != 0 && fly.st.borrow().queue_open {
                let view = app.player.snapshot();
                let upcoming = view.queue.len().saturating_sub(view.queue_index + 1);
                let max_scroll = upcoming.saturating_sub(fly.st.borrow().layout.max_queue_rows());
                let mut state = fly.st.borrow_mut();
                state.queue_scroll = if delta < 0 {
                    (state.queue_scroll + 1).min(max_scroll)
                } else {
                    state.queue_scroll.saturating_sub(1)
                };
                drop(state);
                fly.invalidate();
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let (x, y) = (lo_i16(lparam.0), hi_i16(lparam.0));
            if let Some(index) = fly.row_at(&app, x, y) {
                let view = app.player.snapshot();
                if let Some(track) = view.results.get(index).cloned() {
                    if let Ok(menu) = CreatePopupMenu() {
                        let _ = AppendMenuW(menu, MF_STRING, 1, w!("Play next"));
                        let _ = AppendMenuW(menu, MF_STRING, 2, w!("Add to queue"));
                        let mut point = windows::Win32::Foundation::POINT::default();
                        let _ = GetCursorPos(&mut point);
                        let choice = TrackPopupMenu(
                            menu,
                            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_WORKAREA | TPM_TOPALIGN,
                            point.x,
                            point.y,
                            Some(0),
                            hwnd,
                            None,
                        );
                        let _ = DestroyMenu(menu);
                        match choice.0 {
                            1 => app.player.send(Cmd::QueuePlayNext(track)),
                            2 => app.player.send(Cmd::QueueAdd(track)),
                            _ => {}
                        }
                    }
                }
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
