//! Asking Windows where the taskbar and its notification area are.
//! Works for any edge, size and DPI because we only read geometry.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::util::rect_from;
use crate::layout::{Edge, Rect};

#[derive(Clone, Copy)]
pub struct TaskbarInfo {
    pub hwnd: HWND,
    pub rect: Rect,
    pub edge: Edge,
    pub tray: Option<Rect>,
    pub work: Rect,
    pub dpi: u32,
    /// False when the taskbar is hidden, auto-hidden or a game is full screen.
    pub usable: bool,
}

pub fn find() -> Option<HWND> {
    unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok() }
}

pub fn explorer_pid(tb: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(tb, Some(&mut pid));
    }
    pid
}

fn infer_edge(rc: Rect, mon: Rect) -> Edge {
    if rc.w >= rc.h {
        if (rc.y - mon.y).abs() < (mon.bottom() - rc.bottom()).abs() {
            Edge::Top
        } else {
            Edge::Bottom
        }
    } else if (rc.x - mon.x).abs() < (mon.right() - rc.right()).abs() {
        Edge::Left
    } else {
        Edge::Right
    }
}

fn fullscreen_busy() -> bool {
    unsafe {
        match SHQueryUserNotificationState() {
            // BUSY, RUNNING_D3D_FULL_SCREEN, PRESENTATION_MODE
            Ok(s) => matches!(s.0, 2..=4),
            Err(_) => false,
        }
    }
}

pub fn query(tb: HWND) -> Option<TaskbarInfo> {
    unsafe {
        let mut rc = RECT::default();
        GetWindowRect(tb, &mut rc).ok()?;
        let rect = rect_from(rc);

        let hmon = MonitorFromWindow(tb, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mon, work) = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            (rect_from(mi.rcMonitor), rect_from(mi.rcWork))
        } else {
            (rect, rect)
        };

        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: tb,
            ..Default::default()
        };
        let edge = if SHAppBarMessage(ABM_GETTASKBARPOS, &mut abd) != 0 {
            match abd.uEdge {
                0 => Edge::Left,
                1 => Edge::Top,
                2 => Edge::Right,
                _ => Edge::Bottom,
            }
        } else {
            infer_edge(rect, mon)
        };

        let tray = FindWindowExW(Some(tb), None, w!("TrayNotifyWnd"), PCWSTR::null())
            .ok()
            .and_then(|t| {
                let mut r = RECT::default();
                GetWindowRect(t, &mut r).ok()?;
                let r = rect_from(r);
                let inside = r.w > 0 && r.h > 0 && r.x >= rect.x - 1 && r.y >= rect.y - 1 && r.right() <= rect.right() + 1 && r.bottom() <= rect.bottom() + 1;
                inside.then_some(r)
            });

        let dpi = GetDpiForWindow(tb).max(96);
        let thickness = if edge.vertical() { rect.w } else { rect.h };
        let usable = IsWindowVisible(tb).as_bool() && thickness >= 16 && !fullscreen_busy();

        Some(TaskbarInfo {
            hwnd: tb,
            rect,
            edge,
            tray,
            work,
            dpi,
            usable,
        })
    }
}
