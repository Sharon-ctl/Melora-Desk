//! The application object and its hidden controller window: owns the
//! player, reacts to taskbar / theme / display changes, hotkeys and timers.
//! Everything runs on one UI thread and is event driven.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::Arc;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, SetProcessWorkingSetSize};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::bar::Bar;
use super::flyout::Flyout;
use super::http::WinHttp;
use super::taskbar::{self, TaskbarInfo};
use super::theme::Theme;
use super::util::{pcwstr, wide};
use super::wasapi;
use crate::layout::{Edge, Hit};
use crate::player::{Cmd, Player, Status};

const WM_APP_STATE: u32 = WM_APP + 1;
const WM_APP_RELAYOUT: u32 = WM_APP + 2;
const WM_APP_RAISE: u32 = WM_APP + 3;

const TIMER_RELAYOUT: usize = 1;
const TIMER_TRIM: usize = 2;
const TIMER_SAFETY: usize = 3;

const HK_PLAY: i32 = 1;
const HK_NEXT: i32 = 2;
const HK_PREV: i32 = 3;

static CTRL: AtomicIsize = AtomicIsize::new(0);
static TB_HWND: AtomicIsize = AtomicIsize::new(0);
static STATE_PENDING: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

pub struct App {
    pub ctrl: Cell<HWND>,
    pub player: Player,
    pub theme: Cell<Theme>,
    pub tb: Cell<Option<TaskbarInfo>>,
    pub bar: Bar,
    pub flyout: Flyout,
    hooks: RefCell<Vec<HWINEVENTHOOK>>,
    hooked_pid: Cell<u32>,
    last_status: RefCell<Option<Status>>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

pub fn get() -> Option<Rc<App>> {
    APP.with(|a| a.borrow().clone())
}

fn post(msg: u32) {
    let h = CTRL.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), msg, WPARAM(0), LPARAM(0));
        }
    }
}

impl App {
    pub fn act(&self, hit: Hit) {
        match hit {
            Hit::Prev => self.player.send(Cmd::Prev),
            Hit::Play => self.player.send(Cmd::Toggle),
            Hit::Next => self.player.send(Cmd::Next),
            Hit::Art => self.flyout.toggle(self),
        }
    }

    pub fn schedule_trim(&self) {
        unsafe {
            SetTimer(Some(self.ctrl.get()), TIMER_TRIM, 4000, None);
        }
    }

    fn schedule_relayout(&self) {
        unsafe {
            SetTimer(Some(self.ctrl.get()), TIMER_RELAYOUT, 80, None);
        }
    }

    pub fn relayout(&self) {
        self.theme.set(Theme::load());
        let tb = taskbar::find().and_then(taskbar::query);
        if let Some(t) = &tb {
            TB_HWND.store(t.hwnd.0 as isize, Ordering::Relaxed);
            if taskbar::explorer_pid(t.hwnd) != self.hooked_pid.get() {
                self.rehook(t.hwnd);
            }
        }
        self.tb.set(tb);
        self.bar.apply(self);
        if self.flyout.visible.get() {
            if let Some(t) = tb {
                if !t.usable {
                    self.flyout.hide(self);
                } else {
                    self.flyout.show(self);
                }
            }
        }
    }

    fn rehook(&self, tb: HWND) {
        unsafe {
            for h in self.hooks.borrow_mut().drain(..) {
                let _ = UnhookWinEvent(h);
            }
            let pid = taskbar::explorer_pid(tb);
            self.hooked_pid.set(pid);
            let mut v = self.hooks.borrow_mut();
            // Location changes of the taskbar's windows (explorer only).
            let h = SetWinEventHook(0x800B, 0x800B, None, Some(win_event), pid, 0, 0);
            if !h.0.is_null() {
                v.push(h);
            }
            // Foreground changes anywhere: Explorer re-asserts the taskbar on top.
            let h = SetWinEventHook(0x0003, 0x0003, None, Some(win_event), 0, 0, 0);
            if !h.0.is_null() {
                v.push(h);
            }
        }
    }

    fn on_state(&self) {
        STATE_PENDING.store(false, Ordering::Release);
        self.bar.redraw(self);
        self.flyout.invalidate();
        let st = self.player.snapshot().status();
        let changed = self.last_status.borrow().as_ref() != Some(&st);
        if changed {
            *self.last_status.borrow_mut() = Some(st.clone());
            if !matches!(st, Status::Playing) && !self.flyout.visible.get() {
                self.schedule_trim();
            }
        }
    }

    pub fn quit(&self) {
        unsafe {
            let _ = DestroyWindow(self.ctrl.get());
        }
    }
}

unsafe extern "system" fn win_event(_h: HWINEVENTHOOK, event: u32, hwnd: HWND, id_object: i32, _c: i32, _t: u32, _time: u32) {
    match event {
        0x800B => {
            if id_object != 0 {
                return;
            }
            let tb = TB_HWND.load(Ordering::Relaxed);
            if hwnd.0 as isize == tb || GetParent(hwnd).map(|p| p.0 as isize).unwrap_or(0) == tb {
                post(WM_APP_RELAYOUT);
            }
        }
        0x0003 => post(WM_APP_RAISE),
        _ => {}
    }
}

fn autostart_enabled() -> bool {
    unsafe {
        let sub = wide(RUN_KEY);
        let name = wide("Melora");
        RegGetValueW(HKEY_CURRENT_USER, pcwstr(&sub), pcwstr(&name), RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS
    }
}

fn set_autostart(on: bool) {
    unsafe {
        let sub = wide(RUN_KEY);
        let name = wide("Melora");
        if on {
            let mut buf = [0u16; 520];
            let n = GetModuleFileNameW(None, &mut buf) as usize;
            let mut path: Vec<u16> = vec![b'"' as u16];
            path.extend_from_slice(&buf[..n]);
            path.push(b'"' as u16);
            path.push(0);
            let mut key = HKEY::default();
            if RegOpenKeyExW(HKEY_CURRENT_USER, pcwstr(&sub), None, KEY_SET_VALUE, &mut key) == ERROR_SUCCESS {
                let bytes = std::slice::from_raw_parts(path.as_ptr() as *const u8, path.len() * 2);
                let _ = RegSetValueExW(key, pcwstr(&name), None, REG_SZ, Some(bytes));
                let _ = RegCloseKey(key);
            }
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, pcwstr(&sub), pcwstr(&name));
        }
    }
}

pub fn context_menu(app: &App, owner: HWND, edge: Edge) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("Open player"));
        let flags = if autostart_enabled() { MF_STRING | MF_CHECKED } else { MF_STRING };
        let _ = AppendMenuW(menu, flags, 2, w!("Start with Windows"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, 3, w!("Quit Melora"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(owner);
        let align = match edge {
            Edge::Bottom => TPM_BOTTOMALIGN,
            Edge::Right => TPM_BOTTOMALIGN | TPM_RIGHTALIGN,
            _ => TPM_TOPALIGN,
        };
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | align, pt.x, pt.y, Some(0), owner, None);
        let _ = DestroyMenu(menu);
        match cmd.0 {
            1 => app.flyout.show(app),
            2 => set_autostart(!autostart_enabled()),
            3 => app.quit(),
            _ => {}
        }
    }
}

unsafe extern "system" fn ctrl_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(app) = get() else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    if msg == TASKBAR_CREATED.load(Ordering::Relaxed) && msg != 0 {
        // Explorer restarted: its hooks died with it.
        app.hooked_pid.set(0);
        app.schedule_relayout();
        return LRESULT(0);
    }
    match msg {
        WM_APP_STATE => {
            app.on_state();
            LRESULT(0)
        }
        WM_APP_RELAYOUT | WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_THEMECHANGED | 0x031A => {
            app.schedule_relayout();
            LRESULT(0)
        }
        WM_APP_RAISE => {
            app.bar.raise();
            app.schedule_relayout();
            LRESULT(0)
        }
        WM_TIMER => {
            match wparam.0 {
                TIMER_RELAYOUT => {
                    let _ = KillTimer(Some(hwnd), TIMER_RELAYOUT);
                    app.relayout();
                }
                TIMER_SAFETY => app.relayout(),
                TIMER_TRIM => {
                    let _ = KillTimer(Some(hwnd), TIMER_TRIM);
                    let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            match wparam.0 as i32 {
                HK_PLAY => app.player.send(Cmd::Toggle),
                HK_NEXT => app.player.send(Cmd::Next),
                HK_PREV => app.player.send(Cmd::Prev),
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            for h in app.hooks.borrow_mut().drain(..) {
                let _ = UnhookWinEvent(h);
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Keys the search box needs: Enter submits, Esc closes results / flyout.
fn pre_translate(app: &App, msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN || !app.flyout.visible.get() {
        return false;
    }
    let key = msg.wParam.0 as u16;
    if key == VK_RETURN.0 && msg.hwnd == app.flyout.edit.get() {
        let q = app.flyout.search_text();
        if !q.is_empty() {
            app.player.send(Cmd::Search(q));
        }
        return true;
    }
    if key == VK_ESCAPE.0 {
        if app.flyout.overlay(app) {
            app.player.send(Cmd::ClearResults);
            app.flyout.clear_search_box();
        } else {
            app.flyout.hide(app);
        }
        return true;
    }
    false
}

pub fn run() {
    unsafe {
        // One instance only.
        let _mutex = CreateMutexW(None, true, w!("Local\\Melora.Desk.Instance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
        let hinst: HINSTANCE = GetModuleHandleW(None).map(|m| m.into()).unwrap_or_default();

        let Ok(net) = WinHttp::new() else { return };
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);

        let notify: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {
            // Coalesce bursts into one UI message.
            if !STATE_PENDING.swap(true, Ordering::AcqRel) {
                post(WM_APP_STATE);
            }
        });
        let player = Player::spawn(Arc::new(net), notify);
        let _audio = wasapi::spawn(player.engine.shared.clone());

        let app = Rc::new(App {
            ctrl: Cell::new(HWND::default()),
            player,
            theme: Cell::new(Theme::load()),
            tb: Cell::new(None),
            bar: Bar::new(),
            flyout: Flyout::new(),
            hooks: RefCell::new(Vec::new()),
            hooked_pid: Cell::new(0),
            last_status: RefCell::new(None),
        });
        APP.with(|a| *a.borrow_mut() = Some(app.clone()));

        // Hidden top-level window: message-only windows would miss the
        // broadcast "TaskbarCreated" and settings messages.
        let class = w!("MeloraController");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(ctrl_proc),
            hInstance: hinst,
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let Ok(ctrl) = CreateWindowExW(WS_EX_TOOLWINDOW, class, w!("Melora"), WS_POPUP, 0, 0, 0, 0, None, None, Some(hinst), None) else {
            return;
        };
        app.ctrl.set(ctrl);
        CTRL.store(ctrl.0 as isize, Ordering::Relaxed);

        app.bar.create(hinst);
        app.flyout.create(hinst);

        for (id, vk) in [(HK_PLAY, 0xB3u32), (HK_NEXT, 0xB0), (HK_PREV, 0xB1)] {
            let _ = RegisterHotKey(Some(ctrl), id, HOT_KEY_MODIFIERS(0), vk);
        }
        SetTimer(Some(ctrl), TIMER_SAFETY, 15_000, None);

        app.relayout();
        app.schedule_trim();

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if pre_translate(&app, &msg) {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        app.player.shutdown();
    }
}
