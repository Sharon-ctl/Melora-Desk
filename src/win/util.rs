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

/// Give the current thread audio-grade scheduling: registered with the
/// Multimedia Class Scheduler ("Audio") so Windows keeps it running when
/// something demanding is hogging the CPU, plus a higher thread priority.
pub fn boost_audio_thread(highest: bool) {
    use windows::core::w;
    use windows::Win32::System::Threading::*;
    unsafe {
        let mut idx = 0u32;
        let _ = AvSetMmThreadCharacteristicsW(w!("Audio"), &mut idx);
        let _ = SetThreadPriority(
            GetCurrentThread(),
            if highest { THREAD_PRIORITY_HIGHEST } else { THREAD_PRIORITY_ABOVE_NORMAL },
        );
    }
}

/// Worker threads (decoder, download) of the audio pipeline.
pub fn boost_worker_thread() {
    boost_audio_thread(false);
}

/// Opt out of Windows' "efficiency mode" throttling, which can otherwise
/// slow a quiet background app down and cause audio dropouts under load.
pub fn disable_power_throttling() {
    use std::ffi::c_void;
    use windows::Win32::System::Threading::*;
    unsafe {
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: 1,
            ControlMask: 1, // PROCESS_POWER_THROTTLING_EXECUTION_SPEED
            StateMask: 0,   // ...turned off
        };
        let _ = SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            &state as *const _ as *const c_void,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );
    }
}
