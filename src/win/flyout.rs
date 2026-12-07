//! The flyout: big artwork, progress, transport buttons and a search box.
//! Opaque popup, software-drawn shapes + GDI text on one back buffer.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::hash::{Hash, Hasher};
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
const TIMER_SUGGEST: usize = 2;
const TIMER_OPEN: usize = 3;
const TIMER_OVERLAY: usize = 4;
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
    volume_drag: bool,
    repeat_hover: bool,
    repeat_pressed: bool,
    shuffle_hover: bool,
    shuffle_pressed: bool,
    opening: Option<Opening>,
    overlay_key: u64,
    overlay_started: Option<Instant>,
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

fn rows_empty_for_suggestions(view: &View, matches_query: bool) -> bool {
    matches_query
        && view.suggestions.is_empty()
        && view.suggestion_error.is_some()
        && !view.suggestions_loading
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
            suppress_edit_change: Cell::new(false),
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
                volume_drag: false,
                repeat_hover: false,
                repeat_pressed: false,
                shuffle_hover: false,
                shuffle_pressed: false,
                opening: None,
                overlay_key: 0,
                overlay_started: None,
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
                l.search.w - scale(28, dpi),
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
        let Some(tb) = app.tb.get() else { return };
        let already_visible = self.visible.get();
        let theme = app.theme.get();
        self.prepare(tb.dpi, &theme);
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
                crate::layout::Edge::Bottom => (x, y + scale(9, tb.dpi)),
                crate::layout::Edge::Top => (x, y - scale(9, tb.dpi)),
                crate::layout::Edge::Left => (x - scale(9, tb.dpi), y),
                crate::layout::Edge::Right => (x + scale(9, tb.dpi), y),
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
                SetTimer(Some(hwnd), TIMER_OPEN, 15, None);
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
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        {
            let mut s = self.st.borrow_mut();
            s.surf = None; // give the back buffer back
            s.drag = None;
            s.pressed = None;
            s.opening = None;
            s.overlay_started = None;
        }
        app.schedule_trim();
    }

    fn tick_ms(app: &App) -> u32 {
        if app.settings.get().smooth_progress {
            80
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

    pub fn invalidate(&self) {
        if self.visible.get() {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd.get()), None, false);
            }
        }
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

    fn overlay_active(&self, v: &View) -> bool {
        let query = self.search_text();
        let results_match = query.eq_ignore_ascii_case(&v.search_query);
        let suggestions_match = query.eq_ignore_ascii_case(&v.suggestion_query);
        (v.searching && results_match)
            || (results_match && (!v.results.is_empty() || v.search_error.is_some()))
            || (v.suggestions_loading && suggestions_match)
            || (suggestions_match && (!v.suggestions.is_empty() || v.suggestion_error.is_some()))
    }

    pub fn overlay(&self, app: &App) -> bool {
        self.overlay_active(&app.player.snapshot())
    }

    fn paint(&self, app: &App, hdc: HDC) {
        let theme = app.theme.get();
        let view = app.player.snapshot();
        let query = self.search_text();
        let suggestions_match = query.eq_ignore_ascii_case(&view.suggestion_query);
        let results_match = query.eq_ignore_ascii_case(&view.search_query);
        let pos = app.player.position();
        let mut overlay_hasher = std::collections::hash_map::DefaultHasher::new();
        view.searching.hash(&mut overlay_hasher);
        view.suggestions_loading.hash(&mut overlay_hasher);
        view.search_query.hash(&mut overlay_hasher);
        view.suggestion_query.hash(&mut overlay_hasher);
        for track in &view.results {
            track.id.hash(&mut overlay_hasher);
        }
        for suggestion in &view.suggestions {
            suggestion.hash(&mut overlay_hasher);
        }
        if let Some(error) = &view.search_error {
            error.hash(&mut overlay_hasher);
        }
        if let Some(error) = &view.suggestion_error {
            error.hash(&mut overlay_hasher);
        }
        let overlay_key = overlay_hasher.finish();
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
        if s.surf.as_ref().map_or(true, |x| x.w != l.w || x.h != l.h) {
            s.surf = Surface::new(l.w, l.h);
        }
        let dpi = s.dpi;
        let drag = s.drag;
        let hover_row = s.hover_row;
        let hover = s.hover;
        let pressed = s.pressed;
        let repeat_hover = s.repeat_hover;
        let repeat_pressed = s.repeat_pressed;
        let shuffle_hover = s.shuffle_hover;
        let shuffle_pressed = s.shuffle_pressed;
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
            let shown = self.overlay_active(&view);
            let radius = sc(12) as f32;

            if shown {
                c.fill_round_rect(l.art, radius, theme.field());
                if (view.searching && results_match)
                    || (view.suggestions_loading && suggestions_match)
                {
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
                if rows_empty_for_suggestions(&view, suggestions_match) {
                    texts.push(Text {
                        s: "Suggestions unavailable · press Enter to search".into(),
                        r: l.art.inflate(-sc(12), -sc(12)),
                        font: 2,
                        col: theme.sub(),
                        align: DT_CENTER | DT_VCENTER,
                    });
                }
                let results = if results_match {
                    &view.results[..]
                } else {
                    &[]
                };
                let suggestions = if suggestions_match {
                    &view.suggestions[..]
                } else {
                    &[]
                };
                let rows = results.len().min(l.max_rows());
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
                        c.fill_round_rect(
                            th,
                            sc(6) as f32,
                            theme.accent.mix(Color::rgb(0, 0, 0), 0.25),
                        );
                        icons::note(&mut c, th, Color::rgb(255, 255, 255));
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
                if rows == 0
                    && !(view.searching && results_match)
                    && !(view.suggestions_loading && suggestions_match)
                    && view.search_error.is_none()
                {
                    for (i, suggestion) in suggestions.iter().take(l.max_rows()).enumerate() {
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
                        texts.push(Text {
                            s: suggestion.clone(),
                            r: row.inflate(-sc(12), 0),
                            font: 1,
                            col: theme.sub().mix(theme.fg(), overlay_progress),
                            align: DT_LEFT | DT_VCENTER,
                        });
                    }
                }
            } else {
                match &view.art {
                    Some(img) => c.draw_image(img, l.art, radius),
                    None => {
                        c.fill_round_rect(l.art, radius, theme.field());
                        icons::logo(&mut c, l.art.inflate(-sc(78), -sc(78)), theme.accent_ui());
                    }
                }
            }

            // Title / artist / status.
            let (title, sub, sub_col) = match (&view.track, view.status()) {
                (_, Status::Error(e)) => (
                    view.track
                        .as_ref()
                        .map_or("Melora".to_owned(), |t| t.title.clone()),
                    e,
                    Color::rgb(235, 90, 90),
                ),
                (Some(t), Status::Loading) => (t.title.clone(), "Loading…".to_owned(), theme.sub()),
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
                c.fill_round_rect(
                    Rect::new(p.x, p.y, fw.max(p.h), p.h),
                    p.h as f32 / 2.0,
                    theme.accent_ui(),
                );
            }
            if drag.is_some() {
                c.fill_circle(
                    (p.x + fw) as f32,
                    p.y as f32 + p.h as f32 / 2.0,
                    sc(6) as f32,
                    theme.fg(),
                );
            }
            let shown_secs = (frac * dur).round().max(0.0) as u32;
            let left = if dur > 0.0 || view.track.is_some() {
                format_clock(if drag.is_some() {
                    shown_secs
                } else {
                    pos.max(0.0) as u32
                })
            } else {
                "0:00".into()
            };
            let right = if dur > 0.0 {
                format_clock(dur as u32)
            } else {
                "-:--".into()
            };
            texts.push(Text {
                s: left,
                r: l.time_l,
                font: 2,
                col: theme.sub(),
                align: DT_LEFT | DT_VCENTER,
            });
            texts.push(Text {
                s: right,
                r: l.time_r,
                font: 2,
                col: theme.sub(),
                align: DT_RIGHT | DT_VCENTER,
            });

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
                    c.fill_circle(
                        r.x as f32 + r.w as f32 / 2.0,
                        r.y as f32 + r.h as f32 / 2.0,
                        r.w as f32 / 2.0,
                        bg,
                    );
                }
            }
            icons::prev(&mut c, l.prev, ink);
            icons::next(&mut c, l.next, ink);
            for (r, active, hover, pressed) in [
                (l.shuffle, view.shuffle, shuffle_hover, shuffle_pressed),
                (l.repeat, view.repeat, repeat_hover, repeat_pressed),
            ] {
                if active || hover || pressed {
                    c.fill_circle(
                        r.x as f32 + r.w as f32 / 2.0,
                        r.y as f32 + r.h as f32 / 2.0,
                        r.w as f32 / 2.0,
                        if pressed {
                            theme.pressed()
                        } else if active {
                            theme.accent_ui().with_alpha(48)
                        } else {
                            theme.hover()
                        },
                    );
                }
            }
            icons::shuffle(
                &mut c,
                l.shuffle,
                if view.shuffle { theme.accent_ui() } else { ink },
            );
            icons::repeat(
                &mut c,
                l.repeat,
                if view.repeat { theme.accent_ui() } else { ink },
            );
            let r = l.play;
            let play_color = if pressed == Some(Hit::Play) {
                theme.accent_ui().mix(theme.fg(), 0.18)
            } else if hover == Some(Hit::Play) {
                theme.accent_ui().mix(theme.fg(), 0.1)
            } else {
                theme.accent_ui()
            };
            c.fill_circle(
                r.x as f32 + r.w as f32 / 2.0,
                r.y as f32 + r.h as f32 / 2.0,
                r.w as f32 / 2.0,
                play_color,
            );
            match view.status() {
                Status::Playing | Status::Loading => {
                    icons::pause(&mut c, r, Color::rgb(255, 255, 255))
                }
                _ => icons::play(&mut c, r, Color::rgb(255, 255, 255)),
            }

            // Search field backdrop (the EDIT sits on top).
            c.fill_round_rect(l.search, l.search.h as f32 / 2.0, theme.field());

            // A compact volume slider and repeat toggle keep secondary controls out of the main transport row.
            let volume = app.player.engine.shared.volume();
            icons::speaker(
                &mut c,
                Rect::new(l.volume.x - sc(21), l.volume.y, sc(16), sc(16)),
                theme.sub(),
            );
            c.fill_round_rect(
                Rect::new(l.volume.x, l.volume.y + sc(6), l.volume.w, sc(3)),
                sc(2) as f32,
                theme.track(),
            );
            let fill = (l.volume.w as f32 * volume) as i32;
            if fill > 0 {
                c.fill_round_rect(
                    Rect::new(l.volume.x, l.volume.y + sc(6), fill, sc(3)),
                    sc(2) as f32,
                    theme.accent_ui(),
                );
            }
            c.fill_circle(
                (l.volume.x + fill) as f32,
                (l.volume.y + sc(7)) as f32,
                sc(5) as f32,
                theme.fg(),
            );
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
                    surf.hdc,
                    &mut buf,
                    &mut rc,
                    t.align | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
            }
        }
        surf.blit_to(hdc);
    }

    fn row_at(&self, app: &App, x: i32, y: i32) -> Option<usize> {
        let v = app.player.snapshot();
        let l = self.st.borrow().layout;
        let query = self.search_text();
        let count = if query.eq_ignore_ascii_case(&v.search_query) {
            v.results.len()
        } else if query.eq_ignore_ascii_case(&v.suggestion_query) {
            v.suggestions.len()
        } else {
            0
        };
        (0..count.min(l.max_rows())).find(|&i| l.result_row(i).contains(x, y))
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
            } else if wparam.0 == TIMER_SUGGEST {
                let _ = KillTimer(Some(hwnd), TIMER_SUGGEST);
                app.player.send(Cmd::Suggest(fly.search_text()));
            } else if wparam.0 == TIMER_OPEN {
                let opening = fly.st.borrow().opening.clone();
                if let Some(a) = opening {
                    let t = (a.started.elapsed().as_millis() as f32 / 150.0).clamp(0.0, 1.0);
                    let eased = 1.0 - (1.0 - t).powi(3);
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
            let _ = SetTimer(Some(hwnd), TIMER_SUGGEST, 180, None);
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
                fly.invalidate();
            } else if volume_drag {
                let l = fly.st.borrow().layout;
                let f = ((x - l.volume.x) as f32 / l.volume.w.max(1) as f32).clamp(0.0, 1.0);
                app.player.engine.shared.set_volume(f);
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
                    let repeat_hover = s.layout.repeat.contains(x, y);
                    let shuffle_hover = s.layout.shuffle.contains(x, y);
                    let c = s.hover_row != row
                        || s.hover != hit
                        || s.repeat_hover != repeat_hover
                        || s.shuffle_hover != shuffle_hover;
                    s.hover_row = row;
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
            state.repeat_hover = false;
            state.shuffle_hover = false;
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
                    let view = app.player.snapshot();
                    if i < view.results.len() {
                        app.player.send(Cmd::PlayResult(i));
                    } else if let Some(q) = view.suggestions.get(i).cloned() {
                        app.player.send(Cmd::Search(q));
                    }
                    fly.clear_search_box();
                } else if l.art.contains(x, y) {
                    app.player.send(Cmd::ClearResults);
                }
            }
            if l.volume.inflate(0, scale(8, dpi)).contains(x, y) {
                fly.st.borrow_mut().volume_drag = true;
                let f = ((x - l.volume.x) as f32 / l.volume.w.max(1) as f32).clamp(0.0, 1.0);
                app.player.engine.shared.set_volume(f);
                let _ = SetCapture(hwnd);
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
