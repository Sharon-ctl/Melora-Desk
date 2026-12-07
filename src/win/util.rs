//! Small helpers shared by the Windows modules.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, RECT};

use crate::layout::Rect;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn pcwstr(v: &[u16]) -> PCWSTR {
    PCWSTR(v.as_ptr())
}

pub fn rect_from(r: RECT) -> Rect {
    Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
}

pub fn lo_i16(v: isize) -> i32 {
    (v & 0xFFFF) as i16 as i32
}

pub fn hi_i16(v: isize) -> i32 {
    ((v >> 16) & 0xFFFF) as i16 as i32
}

pub fn same_hwnd(a: HWND, b: HWND) -> bool {
    a.0 == b.0
}
