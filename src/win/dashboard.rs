//! Native, low-overhead settings window. It uses the same small software
//! canvas as the player, with Win32 text rendering and no UI framework.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::app::{self, App};
use super::surface::Surface;
use super::theme::{colorref, Theme, PANEL_ALPHA};
use super::util::{hi_i16, lo_i16, wide};
use crate::canvas::{Canvas, Color};
use crate::icons;
use crate::layout::{scale, Rect};

const CLASS: PCWSTR = w!("MeloraDashboard");
const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Clone, Copy)]
struct Layout {
    w: i32,
    h: i32,
    header: Rect,
    close: Rect,
    cards: [Rect; 4],
    footer: Rect,
}

impl Layout {
    fn new(dpi: u32) -> Self {
        let s = |v| scale(v, dpi);
        let w = s(456);
        let h = s(476);
        let card_x = s(22);
        let card_w = w - 2 * card_x;
        let card_h = s(68);
        Self {
            w,
            h,
            header: Rect::new(card_x, s(24), card_w, s(56)),
            close: Rect::new(w - s(48), s(16), s(32), s(32)),
            cards: [
                Rect::new(card_x, s(98), card_w, card_h),
                Rect::new(card_x, s(174), card_w, card_h),
                Rect::new(card_x, s(250), card_w, card_h),
                Rect::new(card_x, s(326), card_w, card_h),
            ],
            footer: Rect::new(card_x, h - s(48), card_w, s(24)),
        }
    }

    fn hit(&self, x: i32, y: i32) -> Option<u8> {
        if self.close.contains(x, y) {
            Some(0)
        } else {
            self.cards
                .iter()
                .position(|r| r.contains(x, y))
                .map(|i| i as u8 + 1)
        }
    }
}

struct Fonts {
    title: HFONT,
    body: HFONT,
    small: HFONT,
}

struct State {
    dpi: u32,
    layout: Layout,
    surf: Option<Surface>,
    fonts: Option<Fonts>,
    hover: Option<u8>,
    tracking: bool,
    notice: Option<String>,
    update_available: bool,
    update_checking: bool,
}

pub struct Dashboard {
    pub hwnd: Cell<HWND>,
    state: RefCell<State>,
}

struct Text {
    value: String,
    rect: Rect,
    font: u8,
    color: Color,
    align: DRAW_TEXT_FORMAT,
}

fn font(face: &str, px: i32, weight: i32) -> HFONT {
    let face = wide(face);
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
            PCWSTR(face.as_ptr()),
        )
    }
}

impl Dashboard {
    pub fn new() -> Self {
        let dpi = 96;
        Self {
            hwnd: Cell::new(HWND::default()),
            state: RefCell::new(State {
                dpi,
                layout: Layout::new(dpi),
                surf: None,
                fonts: None,
                hover: None,
                tracking: false,
                notice: None,
                update_available: false,
                update_checking: false,
            }),
        }
    }

    pub fn create(&self, instance: HINSTANCE) {
        unsafe {
            let class = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_DROPSHADOW,
                lpfnWndProc: Some(proc),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&class);
            let Ok(hwnd) = CreateWindowExW(
                WS_EX_APPWINDOW | WS_EX_LAYERED,
                CLASS,
                w!("Melora Settings"),
                WS_POPUP,
                0,
                0,
                10,
                10,
                None,
                None,
                Some(instance),
                None,
            ) else {
                return;
            };
            self.hwnd.set(hwnd);
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), PANEL_ALPHA, LWA_ALPHA);
            let rounded: i32 = 2;
            let _ = DwmSetWindowAttribute(
                hwnd,
                windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(33),
                &rounded as *const i32 as *const c_void,
                std::mem::size_of::<i32>() as u32,
            );
        }
    }

    pub fn show(&self, _app: &App) {
        let hwnd = self.hwnd.get();
        if hwnd.0.is_null() {
            return;
        }
        let dpi = unsafe { GetDpiForWindow(hwnd).max(96) };
        self.prepare(dpi);
        let layout = self.state.borrow().layout;
        let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        let x = (sw - layout.w) / 2;
        let y = (sh - layout.h) / 2;
        self.state.borrow_mut().notice = None;
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                x,
                y,
                layout.w,
                layout.h,
                SWP_NOZORDER | SWP_SHOWWINDOW,
            );
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    pub fn invalidate(&self) {
        let hwnd = self.hwnd.get();
        if !hwnd.0.is_null() {
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }

    pub fn set_update_state(&self, available: Option<bool>, notice: String) {
        let mut state = self.state.borrow_mut();
        if let Some(value) = available {
            state.update_available = value;
        }
        state.update_checking = notice.starts_with("Checking for updates")
            || notice.starts_with("Downloading ");
        state.notice = Some(notice);
        drop(state);
        self.invalidate();
    }

    pub fn update_notice(&self) -> Option<String> {
        let state = self.state.borrow();
        state.update_available.then(|| state.notice.clone()).flatten()
    }

    fn hide(&self, app: &App) {
        let _ = unsafe { ShowWindow(self.hwnd.get(), SW_HIDE) };
        {
            let mut state = self.state.borrow_mut();
            state.surf = None;
            state.hover = None;
        }
        app.schedule_trim();
    }

    fn prepare(&self, dpi: u32) {
        let mut state = self.state.borrow_mut();
        let dpi = dpi.max(96);
        if state.dpi != dpi || state.fonts.is_none() {
            unsafe {
                if let Some(fonts) = state.fonts.take() {
                    for f in [fonts.title, fonts.body, fonts.small] {
                        let _ = DeleteObject(HGDIOBJ(f.0));
                    }
                }
            }
            state.fonts = Some(Fonts {
                title: font("Segoe UI Semibold", scale(22, dpi), 600),
                body: font("Segoe UI Semibold", scale(14, dpi), 600),
                small: font("Segoe UI", scale(12, dpi), 400),
            });
            state.dpi = dpi;
        }
        state.layout = Layout::new(dpi);
    }

    fn paint(&self, app: &App, hdc: HDC) {
        let dpi = unsafe { GetDpiForWindow(self.hwnd.get()).max(96) };
        self.prepare(dpi);
        let theme = app.theme.get();
        let settings = app.settings.get();
        let startup = app.startup_enabled();
        let view = app.player.snapshot();
        let mut state = self.state.borrow_mut();
        let update_available = state.update_available;
        let update_checking = state.update_checking;
        let layout = state.layout;
        if state
            .surf
            .as_ref()
            .map_or(true, |s| s.w != layout.w || s.h != layout.h)
        {
            state.surf = Surface::new(layout.w, layout.h);
        }
        let fonts = match &state.fonts {
            Some(f) => (f.title, f.body, f.small),
            None => return,
        };
        let hover = state.hover;
        let notice = state.notice.clone();
        let has_notice = notice.is_some();
        let Some(surface) = state.surf.as_mut() else {
            return;
        };
        let s = |v| scale(v, dpi);
        let mut labels = Vec::with_capacity(8);

        {
            let mut c = Canvas::new(surface.pixels(), layout.w, layout.h);
            c.clear(theme.bg());
            c.fill_round_rect(
                Rect::new(s(22), s(24), s(40), s(40)),
                s(13) as f32,
                theme.accent_ui(),
            );
            icons::note(
                &mut c,
                Rect::new(s(28), s(30), s(28), s(28)),
                Color::rgb(255, 255, 255),
            );
            labels.push(Text {
                value: "Melora".into(),
                rect: Rect::new(s(74), s(22), s(280), s(30)),
                font: 0,
                color: theme.fg(),
                align: DT_LEFT | DT_VCENTER,
            });
            labels.push(Text {
                value: "Your music, one click away".into(),
                rect: Rect::new(s(74), s(50), s(320), s(20)),
                font: 2,
                color: theme.sub(),
                align: DT_LEFT | DT_VCENTER,
            });

            let close = layout.close;
            if hover == Some(0) {
                c.fill_circle(
                    (close.x + close.w / 2) as f32,
                    (close.y + close.h / 2) as f32,
                    close.w as f32 / 2.0,
                    theme.hover(),
                );
            }
            labels.push(Text {
                value: "×".into(),
                rect: close,
                font: 1,
                color: theme.sub(),
                align: DT_CENTER | DT_VCENTER,
            });

            let rows = [
                (
                    "Launch at sign-in",
                    "Start Melora when you log in",
                    startup,
                    1u8,
                ),
                (
                    "Media keys",
                    "Control playback from your keyboard",
                    settings.media_keys,
                    2u8,
                ),
                (
                    "Smooth progress",
                    "Keep the song timeline feeling fluid",
                    settings.smooth_progress,
                    3u8,
                ),
                (
                    "Check for updates",
                    "Look for the latest Melora release",
                    false,
                    4u8,
                ),
            ];
            for (i, (title, detail, enabled, hit)) in rows.into_iter().enumerate() {
                let r = layout.cards[i];
                let card = if hover == Some(hit) {
                    theme.field().mix(theme.hover(), 0.45)
                } else {
                    theme.field()
                };
                c.fill_round_rect(r, s(16) as f32, card);
                let badge = Rect::new(r.x + s(14), r.y + s(18), s(40), s(40));
                c.fill_circle(
                    (badge.x + badge.w / 2) as f32,
                    (badge.y + badge.h / 2) as f32,
                    badge.w as f32 / 2.0,
                    theme.accent_ui().with_alpha(38),
                );
                let icon_rect = badge.inflate(-s(6), -s(6));
                match hit {
                    1 => icons::note(&mut c, icon_rect, theme.accent_ui()),
                    2 => {
                        let mini = s(14);
                        icons::prev(
                            &mut c,
                            Rect::new(icon_rect.x, icon_rect.y + s(3), mini, mini),
                            theme.accent_ui(),
                        );
                        icons::next(
                            &mut c,
                            Rect::new(icon_rect.right() - mini, icon_rect.y + s(3), mini, mini),
                            theme.accent_ui(),
                        );
                    }
                    _ => {
                        let center = badge.center();
                        c.fill_round_rect(
                            Rect::new(center.0 - s(10), center.1 - s(2), s(20), s(4)),
                            s(2) as f32,
                            theme.accent_ui(),
                        );
                        c.fill_circle(
                            center.0 as f32,
                            center.1 as f32,
                            s(4) as f32,
                            theme.accent_ui(),
                        );
                    }
                }
                labels.push(Text {
                    value: title.into(),
                    rect: Rect::new(r.x + s(68), r.y + s(13), s(240), s(24)),
                    font: 1,
                    color: theme.fg(),
                    align: DT_LEFT | DT_VCENTER,
                });
                labels.push(Text {
                    value: detail.into(),
                    rect: Rect::new(r.x + s(68), r.y + s(39), s(250), s(20)),
                    font: 2,
                    color: theme.sub(),
                    align: DT_LEFT | DT_VCENTER,
                });

                let sw = Rect::new(r.right() - s(58), r.y + s(25), s(42), s(26));
                let switch = if enabled {
                    theme.accent_ui()
                } else {
                    theme.track()
                };
                if hit == 4 {
                    c.fill_round_rect(sw, s(13) as f32, theme.accent_ui());
                    labels.push(Text {
                        value: if update_checking {
                            "…".into()
                        } else if update_available {
                            "Install".into()
                        } else {
                            "Check".into()
                        },
                        rect: sw,
                        font: 2,
                        color: Color::rgb(255, 255, 255),
                        align: DT_CENTER | DT_VCENTER,
                    });
                } else {
                    c.fill_round_rect(sw, s(13) as f32, switch);
                    let knob_x = if enabled {
                        sw.right() - s(13)
                    } else {
                        sw.x + s(13)
                    };
                    c.fill_circle(
                        knob_x as f32,
                        (sw.y + sw.h / 2) as f32,
                        s(9) as f32,
                        Color::rgb(255, 255, 255),
                    );
                }
            }

            c.fill_rect(
                Rect::new(layout.footer.x, layout.footer.y - s(12), layout.footer.w, 1),
                theme.border(),
            );
            let status = match view.status() {
                crate::player::Status::Playing => "PLAYING NOW",
                crate::player::Status::Paused => "PAUSED",
                crate::player::Status::Loading => "LOADING",
                crate::player::Status::Error(_) => "NEEDS ATTENTION",
                crate::player::Status::Idle => "READY WHEN YOU ARE",
            };
            labels.push(Text {
                value: notice.unwrap_or_else(|| status.into()),
                rect: layout.footer,
                font: 2,
                color: if has_notice {
                    theme.accent_ui()
                } else {
                    theme.sub()
                },
                align: DT_LEFT | DT_VCENTER,
            });
        }

        unsafe {
            let _ = GdiFlush();
            SetBkMode(surface.hdc, TRANSPARENT);
            for label in &labels {
                let f = match label.font {
                    0 => fonts.0,
                    1 => fonts.1,
                    _ => fonts.2,
                };
                SelectObject(surface.hdc, HGDIOBJ(f.0));
                SetTextColor(surface.hdc, colorref(label.color));
                let mut rect = RECT {
                    left: label.rect.x,
                    top: label.rect.y,
                    right: label.rect.right(),
                    bottom: label.rect.bottom(),
                };
                let mut text: Vec<u16> = label.value.encode_utf16().collect();
                if !text.is_empty() {
                    DrawTextW(
                        surface.hdc,
                        &mut text,
                        &mut rect,
                        label.align | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                    );
                }
            }
        }
        surface.blit_to(hdc);
    }

    fn set_hover(&self, hit: Option<u8>) {
        let changed = {
            let mut state = self.state.borrow_mut();
            let changed = state.hover != hit;
            state.hover = hit;
            changed
        };
        if changed {
            self.invalidate();
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(app) = app::get() else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    let dashboard = &app.dashboard;
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            dashboard.paint(&app, dc);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let hit = dashboard
                .state
                .borrow()
                .layout
                .hit(lo_i16(lparam.0), hi_i16(lparam.0));
            let track = {
                let mut state = dashboard.state.borrow_mut();
                let track = !state.tracking;
                state.tracking = true;
                track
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
            dashboard.set_hover(hit);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            dashboard.state.borrow_mut().tracking = false;
            dashboard.set_hover(None);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = (lo_i16(lparam.0), hi_i16(lparam.0));
            let layout = dashboard.state.borrow().layout;
            if layout.header.contains(x, y) && !layout.close.contains(x, y) {
                let _ = ReleaseCapture();
                let _ = SendMessageW(
                    hwnd,
                    WM_NCLBUTTONDOWN,
                    Some(WPARAM(HTCAPTION as usize)),
                    Some(LPARAM(0)),
                );
            } else {
                let _ = SetCapture(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            let (x, y) = (lo_i16(lparam.0), hi_i16(lparam.0));
            let hit = dashboard.state.borrow().layout.hit(x, y);
            match hit {
                Some(0) => dashboard.hide(&app),
                Some(1) => {
                    if !app.set_startup_enabled(!app.startup_enabled()) {
                        dashboard.state.borrow_mut().notice =
                            Some("Could not update startup setting".into());
                    }
                }
                Some(2) => {
                    if !app.set_media_keys(!app.settings.get().media_keys) {
                        dashboard.state.borrow_mut().notice =
                            Some("Media keys are in use by another app".into());
                    }
                }
                Some(3) => app.set_smooth_progress(!app.settings.get().smooth_progress),
                Some(4) => {
                    let checking = dashboard.state.borrow().update_checking;
                    if !checking {
                        app.check_for_updates(true);
                    }
                }
                _ => {}
            }
            dashboard.invalidate();
            LRESULT(0)
        }
        WM_CLOSE => {
            dashboard.hide(&app);
            LRESULT(0)
        }
        super::app::WM_APP_UPDATE_CHECKED => {
            let notice = Box::from_raw(lparam.0 as *mut String);
            match wparam.0 {
                4 => {
                    let path = wide(&notice);
                    let launched = ShellExecuteW(
                        Some(hwnd),
                        w!("runas"),
                        PCWSTR(path.as_ptr()),
                        PCWSTR::null(),
                        PCWSTR::null(),
                        SW_SHOWNORMAL,
                    );
                    if launched.0 as isize > 32 {
                        app.quit();
                    } else {
                        dashboard.set_update_state(
                            Some(false),
                            "Could not start the installer. Try checking again.".into(),
                        );
                    }
                }
                5 => dashboard.set_update_state(None, *notice),
                _ => dashboard.set_update_state(Some(wparam.0 == 2), *notice),
            }
            if let Some(app) = app::get() {
                if app.flyout.visible.get() {
                    app.flyout.show(&app);
                } else {
                    app.flyout.invalidate();
                }
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = (wparam.0 & 0xFFFF) as u32;
            dashboard.prepare(dpi);
            let suggested = &*(lparam.0 as *const RECT);
            let layout = dashboard.state.borrow().layout;
            let _ = SetWindowPos(
                hwnd,
                None,
                suggested.left,
                suggested.top,
                layout.w,
                layout.h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            dashboard.invalidate();
            LRESULT(0)
        }
        WM_THEMECHANGED | WM_SETTINGCHANGE => {
            app.theme.set(Theme::load());
            dashboard.invalidate();
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
