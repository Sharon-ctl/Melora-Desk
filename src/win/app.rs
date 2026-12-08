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
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, SetProcessWorkingSetSize,
};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::bar::Bar;
use super::dashboard::Dashboard;
use super::flyout::Flyout;
use super::http::WinHttp;
use super::settings::Settings;
use super::taskbar::{self, TaskbarInfo};
use super::theme::Theme;
use super::util::{pcwstr, wide};
use super::wasapi;
use crate::layout::{Edge, Hit};
use crate::player::{Cmd, Player, Status};

const WM_APP_STATE: u32 = WM_APP + 1;
const WM_APP_RELAYOUT: u32 = WM_APP + 2;
const WM_APP_RAISE: u32 = WM_APP + 3;
pub(super) const WM_APP_UPDATE_CHECKED: u32 = WM_APP + 10;

const TIMER_RELAYOUT: usize = 1;
const TIMER_TRIM: usize = 2;
const TIMER_SAFETY: usize = 3;
const TIMER_PAUSE: usize = 4;
const TIMER_STARTUP: usize = 5;

/// A song left paused this long is dropped and the player returns to its start screen.
const PAUSE_RESET_MS: u32 = 5 * 60 * 1000;

fn version_tuple(version: &str) -> Vec<u64> {
    version
        .trim_start_matches('v')
        .split('.')
        .map(|part| part.split_once('-').map_or(part, |(number, _)| number))
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}

const HK_PLAY: i32 = 1;
const HK_NEXT: i32 = 2;
const HK_PREV: i32 = 3;
const HK_MEDIA_PLAY: u32 = 0xB3;
const HK_MEDIA_NEXT: u32 = 0xB0;
const HK_MEDIA_PREV: u32 = 0xB1;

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
    pub dashboard: Dashboard,
    pub settings: Cell<Settings>,
    hotkeys_registered: Cell<bool>,
    hooks: RefCell<Vec<HWINEVENTHOOK>>,
    hooked_pid: Cell<u32>,
    startup_retries: Cell<u8>,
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
    pub fn check_for_updates(&self, install: bool) {
        self.dashboard
            .set_update_state(None, "Checking for updates…".into());
        let hwnd = self.dashboard.hwnd.get().0 as isize;
        std::thread::spawn(move || {
            let result = (|| -> Result<(usize, String), String> {
                use crate::ytm::Transport;
                let net = WinHttp::new()?;
                let response = net
                    .get(
                        "https://api.github.com/repos/Sharon-ctl/Melora-Desk/releases/latest",
                        &[
                            (
                                "User-Agent",
                                format!(
                                    "Melora-Desk/{} (+https://github.com/Sharon-ctl/Melora-Desk)",
                                    env!("CARGO_PKG_VERSION")
                                ),
                            ),
                            ("Accept", "application/vnd.github+json".into()),
                        ],
                        None,
                    )
                    .map_err(|e| e.to_string())?;
                if !(200..300).contains(&response.status) {
                    let detail = serde_json::from_slice::<serde_json::Value>(&response.body)
                        .ok()
                        .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(str::to_owned));
                    return Err(detail.map_or_else(
                        || format!("GitHub returned HTTP {}", response.status),
                        |message| format!("GitHub HTTP {}: {message}", response.status),
                    ));
                }
                let json: serde_json::Value =
                    serde_json::from_slice(&response.body).map_err(|e| e.to_string())?;
                let tag = json
                    .get("tag_name")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
                    .ok_or_else(|| "No release version found")?;
                if version_tuple(&tag) <= version_tuple(env!("CARGO_PKG_VERSION")) {
                    return Ok((
                        1,
                        format!("Melora is up to date (v{})", env!("CARGO_PKG_VERSION")),
                    ));
                }

                if !install {
                    return Ok((2, tag));
                }

                let asset_name = format!("Melora-Setup-{tag}.exe");
                let download_url = json
                    .get("assets")
                    .and_then(serde_json::Value::as_array)
                    .and_then(|assets| {
                        assets.iter().find(|asset| {
                            asset.get("name").and_then(serde_json::Value::as_str)
                                == Some(asset_name.as_str())
                        })
                    })
                    .and_then(|asset| asset.get("browser_download_url"))
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| format!("Release {tag} has no Windows installer"))?;
                if !download_url
                    .starts_with("https://github.com/Sharon-ctl/Melora-Desk/releases/download/")
                {
                    return Err("The installer link is not a Melora GitHub release".into());
                }

                let progress = Box::into_raw(Box::new(format!("Downloading {tag}…")));
                unsafe {
                    if PostMessageW(
                        Some(HWND(hwnd as *mut _)),
                        WM_APP_UPDATE_CHECKED,
                        WPARAM(5),
                        LPARAM(progress as isize),
                    )
                    .is_err()
                    {
                        drop(Box::from_raw(progress));
                    }
                }

                let installer = net
                    .get(
                        download_url,
                        &[("User-Agent", format!("Melora-Desk/{}", env!("CARGO_PKG_VERSION")))],
                        None,
                    )
                    .map_err(|e| e.to_string())?;
                if installer.status != 200 || !installer.body.starts_with(b"MZ") {
                    return Err(format!("Installer download failed (HTTP {})", installer.status));
                }
                let path = std::env::temp_dir().join("Melora-Setup-update.exe");
                std::fs::write(&path, &installer.body)
                    .map_err(|e| format!("Could not save the installer: {e}"))?;
                Ok((4, path.to_string_lossy().into_owned()))
            })();
            let (code, text) = match result {
                Ok(outcome) => outcome,
                Err(error) => (3usize, format!("Update failed: {error}")),
            };
            let boxed = Box::into_raw(Box::new(text));
            unsafe {
                if PostMessageW(
                    Some(HWND(hwnd as *mut _)),
                    WM_APP_UPDATE_CHECKED,
                    WPARAM(code),
                    LPARAM(boxed as isize),
                )
                .is_err()
                {
                    drop(Box::from_raw(boxed));
                }
            }
        });
    }
    pub fn act(&self, hit: Hit) {
        // With nothing loaded the transport buttons are greyed out and inert.
        if hit != Hit::Art && self.player.snapshot().track.is_none() {
            return;
        }
        match hit {
            Hit::Prev => self.player.send(Cmd::Prev),
            Hit::Play => self.player.send(Cmd::Toggle),
            Hit::Next => self.player.send(Cmd::Next),
            Hit::Art => self.flyout.toggle(self),
        }
    }

    pub fn startup_enabled(&self) -> bool {
        autostart_enabled()
    }

    pub fn set_startup_enabled(&self, enabled: bool) -> bool {
        let result = set_autostart(enabled);
        self.dashboard.invalidate();
        result
    }

    pub fn set_media_keys(&self, enabled: bool) -> bool {
        let ctrl = self.ctrl.get();
        if ctrl.0.is_null() {
            return false;
        }
        if enabled && !self.hotkeys_registered.get() {
            let mut registered = Vec::new();
            for (id, key) in [
                (HK_PLAY, HK_MEDIA_PLAY),
                (HK_NEXT, HK_MEDIA_NEXT),
                (HK_PREV, HK_MEDIA_PREV),
            ] {
                if unsafe { RegisterHotKey(Some(ctrl), id, HOT_KEY_MODIFIERS(0), key) }.is_err() {
                    unsafe {
                        for registered_id in registered {
                            let _ = UnregisterHotKey(Some(ctrl), registered_id);
                        }
                    }
                    return false;
                }
                registered.push(id);
            }
            self.hotkeys_registered.set(true);
        } else if !enabled && self.hotkeys_registered.get() {
            unsafe {
                for id in [HK_PLAY, HK_NEXT, HK_PREV] {
                    let _ = UnregisterHotKey(Some(ctrl), id);
                }
            }
            self.hotkeys_registered.set(false);
        }
        let mut settings = self.settings.get();
        settings.media_keys = enabled;
        settings.save();
        self.settings.set(settings);
        self.dashboard.invalidate();
        true
    }

    pub fn set_smooth_progress(&self, enabled: bool) {
        let mut settings = self.settings.get();
        settings.smooth_progress = enabled;
        settings.save();
        self.settings.set(settings);
        self.flyout.refresh_timer(self);
        self.dashboard.invalidate();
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
        self.apply_cover_accent();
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
        self.apply_cover_accent();
        self.bar.redraw(self);
        self.flyout.invalidate();
        self.flyout.refresh_timer(self);
        self.dashboard.invalidate();
        let st = self.player.snapshot().status();
        let changed = self.last_status.borrow().as_ref() != Some(&st);
        if changed {
            *self.last_status.borrow_mut() = Some(st.clone());
            unsafe {
                if matches!(st, Status::Paused) {
                    SetTimer(Some(self.ctrl.get()), TIMER_PAUSE, PAUSE_RESET_MS, None);
                } else {
                    let _ = KillTimer(Some(self.ctrl.get()), TIMER_PAUSE);
                }
            }
            if !matches!(st, Status::Playing) && !self.flyout.visible.get() {
                self.schedule_trim();
            }
        }
    }

    fn apply_cover_accent(&self) {
        let mut theme = self.theme.get();
        let accent = self
            .player
            .snapshot()
            .art_accent
            .unwrap_or_else(Theme::brand_accent);
        if theme.accent != accent {
            theme.accent = accent;
            self.theme.set(theme);
            self.dashboard.invalidate();
        }
    }

    pub fn quit(&self) {
        unsafe {
            let _ = DestroyWindow(self.ctrl.get());
        }
    }
}

unsafe extern "system" fn win_event(
    _h: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    _c: i32,
    _t: u32,
    _time: u32,
) {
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
        RegGetValueW(
            HKEY_CURRENT_USER,
            pcwstr(&sub),
            pcwstr(&name),
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        ) == ERROR_SUCCESS
    }
}

fn set_autostart(on: bool) -> bool {
    unsafe {
        let sub = wide(RUN_KEY);
        let name = wide("Melora");
        if on {
            let mut buf = [0u16; 520];
            let n = GetModuleFileNameW(None, &mut buf) as usize;
            if n == 0 || n >= buf.len() {
                return false;
            }
            let mut path: Vec<u16> = vec![b'"' as u16];
            path.extend_from_slice(&buf[..n]);
            path.push(b'"' as u16);
            path.push(0);
            let mut key = HKEY::default();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                pcwstr(&sub),
                None,
                KEY_SET_VALUE,
                &mut key,
            ) == ERROR_SUCCESS
            {
                let bytes = std::slice::from_raw_parts(path.as_ptr() as *const u8, path.len() * 2);
                let result = RegSetValueExW(key, pcwstr(&name), None, REG_SZ, Some(bytes));
                let _ = RegCloseKey(key);
                result == ERROR_SUCCESS
            } else {
                false
            }
        } else {
            let result = RegDeleteKeyValueW(HKEY_CURRENT_USER, pcwstr(&sub), pcwstr(&name));
            result == ERROR_SUCCESS || result == ERROR_FILE_NOT_FOUND
        }
    }
}

pub fn context_menu(app: &App, owner: HWND, edge: Edge) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("Open player"));
        let _ = AppendMenuW(menu, MF_STRING, 2, w!("Settings..."));
        let flags = if autostart_enabled() {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        let _ = AppendMenuW(menu, flags, 3, w!("Start with Windows"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, 4, w!("Quit Melora"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // Anchor the menu to the screen side of the taskbar. Using the raw
        // cursor position puts its lower/right edge inside Explorer's band,
        // where the taskbar covers half of the menu.
        let taskbar = app.tb.get();
        if let Some(tb) = taskbar {
            match edge {
                Edge::Bottom => pt.y = tb.rect.y - 1,
                Edge::Top => pt.y = tb.rect.bottom() + 1,
                Edge::Left => pt.x = tb.rect.right() + 1,
                Edge::Right => pt.x = tb.rect.x - 1,
            }
        }
        let _ = SetForegroundWindow(owner);
        let align = match edge {
            Edge::Bottom => TPM_BOTTOMALIGN,
            Edge::Right => TPM_RIGHTALIGN | TPM_TOPALIGN,
            Edge::Left => TPM_LEFTALIGN | TPM_TOPALIGN,
            Edge::Top => TPM_TOPALIGN,
        };
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_WORKAREA | align,
            pt.x,
            pt.y,
            Some(0),
            owner,
            None,
        );
        let _ = DestroyMenu(menu);
        match cmd.0 {
            1 => app.flyout.show(app),
            2 => app.dashboard.show(app),
            3 => {
                let _ = app.set_startup_enabled(!autostart_enabled());
            }
            4 => app.quit(),
            _ => {}
        }
    }
}

unsafe extern "system" fn ctrl_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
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
        WM_APP_RELAYOUT | WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_THEMECHANGED => {
            app.schedule_relayout();
            LRESULT(0)
        }
        WM_APP_RAISE => {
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
                TIMER_STARTUP => {
                    app.relayout();
                    let retries = app.startup_retries.get().saturating_add(1);
                    app.startup_retries.set(retries);
                    if retries >= 12 {
                        let _ = KillTimer(Some(hwnd), TIMER_STARTUP);
                    }
                }
                TIMER_PAUSE => {
                    let _ = KillTimer(Some(hwnd), TIMER_PAUSE);
                    app.player.send(Cmd::ResetIfPaused);
                }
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
        if app.flyout.close_queue() {
            return true;
        } else if app.flyout.overlay(app) {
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

        super::util::disable_power_throttling();
        crate::audio::set_thread_init(super::util::boost_worker_thread);
        let Ok(net) = WinHttp::new() else { return };
        TASKBAR_CREATED.store(
            RegisterWindowMessageW(w!("TaskbarCreated")),
            Ordering::Relaxed,
        );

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
            dashboard: Dashboard::new(),
            settings: Cell::new(Settings::load()),
            hotkeys_registered: Cell::new(false),
            hooks: RefCell::new(Vec::new()),
            hooked_pid: Cell::new(0),
            startup_retries: Cell::new(0),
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
        let Ok(ctrl) = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            w!("Melora"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst),
            None,
        ) else {
            return;
        };
        app.ctrl.set(ctrl);
        CTRL.store(ctrl.0 as isize, Ordering::Relaxed);

        app.bar.create(hinst);
        app.flyout.create(hinst);
        app.dashboard.create(hinst);
        let _ = app.set_media_keys(app.settings.get().media_keys);
        SetTimer(Some(ctrl), TIMER_SAFETY, 15_000, None);

        app.relayout();
        SetTimer(Some(ctrl), TIMER_STARTUP, 250, None);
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
