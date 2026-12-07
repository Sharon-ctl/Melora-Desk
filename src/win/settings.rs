//! Small per-user preferences stored in HKCU. This keeps settings fast to
//! load and avoids creating a config file for a single-user desktop app.

use std::ffi::c_void;

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::*;

use super::util::{pcwstr, wide};

const KEY: &str = "Software\\Melora\\Settings";

#[derive(Clone, Copy)]
pub struct Settings {
    pub media_keys: bool,
    pub smooth_progress: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            media_keys: true,
            smooth_progress: true,
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        let defaults = Self::default();
        Self {
            media_keys: read_bool("MediaKeys", defaults.media_keys),
            smooth_progress: read_bool("SmoothProgress", defaults.smooth_progress),
        }
    }

    pub fn save(&self) {
        write_bool("MediaKeys", self.media_keys);
        write_bool("SmoothProgress", self.smooth_progress);
    }
}

fn read_bool(name: &str, fallback: bool) -> bool {
    unsafe {
        let sub = wide(KEY);
        let name = wide(name);
        let mut value = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        let result = RegGetValueW(
            HKEY_CURRENT_USER,
            pcwstr(&sub),
            pcwstr(&name),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut c_void),
            Some(&mut size),
        );
        if result == ERROR_SUCCESS {
            value != 0
        } else {
            fallback
        }
    }
}

fn write_bool(name: &str, enabled: bool) {
    unsafe {
        let sub = wide(KEY);
        let name = wide(name);
        let mut key = HKEY::default();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            pcwstr(&sub),
            None,
            windows::core::PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        ) != ERROR_SUCCESS
        {
            return;
        }
        let value = u32::from(enabled);
        let bytes = std::slice::from_raw_parts(
            &value as *const u32 as *const u8,
            std::mem::size_of::<u32>(),
        );
        let _ = RegSetValueExW(key, pcwstr(&name), None, REG_DWORD, Some(bytes));
        let _ = RegCloseKey(key);
    }
}
