//! System light/dark mode and accent colour.

use std::ffi::c_void;

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Graphics::Dwm::DwmGetColorizationColor;
use windows::Win32::System::Registry::*;

use super::util::{pcwstr, wide};
use crate::canvas::Color;

pub const PANEL_ALPHA: u8 = 204; // 80% opaque, 20% transparent.

#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub accent: Color,
}

fn read_dword(sub: &str, name: &str) -> Option<u32> {
    unsafe {
        let sub = wide(sub);
        let name = wide(name);
        let mut data: u32 = 0;
        let mut size = 4u32;
        let r = RegGetValueW(
            HKEY_CURRENT_USER,
            pcwstr(&sub),
            pcwstr(&name),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut c_void),
            Some(&mut size),
        );
        (r == ERROR_SUCCESS).then_some(data)
    }
}

impl Theme {
    /// Bright Melora pink from the installed icon's pink-violet gradient.
    pub fn brand_accent() -> Color {
        Color::rgb(238, 76, 142)
    }

    pub fn load() -> Theme {
        let key = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";
        // The taskbar follows the *system* theme; flyout does too.
        let light = read_dword(key, "SystemUsesLightTheme").unwrap_or(0) != 0;
        let mut argb = 0u32;
        let mut opaque = BOOL(0);
        let accent = unsafe {
            if DwmGetColorizationColor(&mut argb, &mut opaque).is_ok() {
                Color::rgb((argb >> 16) as u8, (argb >> 8) as u8, argb as u8)
            } else {
                Color::rgb(0xFA, 0x2D, 0x6C)
            }
        };
        Theme {
            dark: !light,
            accent,
        }
    }

    /// Transport icons on the taskbar.
    pub fn icon(&self) -> Color {
        if self.dark {
            Color::rgb(255, 255, 255)
        } else {
            Color::rgb(20, 20, 20)
        }
    }

    pub fn hover(&self) -> Color {
        if self.dark {
            Color::rgba(255, 255, 255, 38)
        } else {
            Color::rgba(0, 0, 0, 30)
        }
    }

    /// Fill of the rounded container the taskbar bar sits in.
    pub fn container(&self) -> Color {
        if self.dark {
            Color::rgba(255, 255, 255, 16)
        } else {
            Color::rgba(0, 0, 0, 11)
        }
    }

    pub fn container_border(&self) -> Color {
        if self.dark {
            Color::rgba(255, 255, 255, 52)
        } else {
            Color::rgba(0, 0, 0, 58)
        }
    }

    pub fn pressed(&self) -> Color {
        if self.dark {
            Color::rgba(255, 255, 255, 64)
        } else {
            Color::rgba(0, 0, 0, 52)
        }
    }

    pub fn bg(&self) -> Color {
        if self.dark {
            Color::rgb(32, 32, 34)
        } else {
            Color::rgb(245, 245, 247)
        }
    }

    pub fn field(&self) -> Color {
        if self.dark {
            Color::rgb(52, 52, 56)
        } else {
            Color::rgb(228, 228, 232)
        }
    }

    pub fn border(&self) -> Color {
        if self.dark {
            Color::rgb(64, 64, 68)
        } else {
            Color::rgb(214, 214, 218)
        }
    }

    pub fn fg(&self) -> Color {
        if self.dark {
            Color::rgb(245, 245, 247)
        } else {
            Color::rgb(24, 24, 26)
        }
    }

    pub fn sub(&self) -> Color {
        if self.dark {
            Color::rgb(160, 160, 168)
        } else {
            Color::rgb(100, 100, 108)
        }
    }

    pub fn track(&self) -> Color {
        if self.dark {
            Color::rgb(70, 70, 76)
        } else {
            Color::rgb(210, 210, 216)
        }
    }

    pub fn accent_ui(&self) -> Color {
        self.accent
    }
}

pub fn colorref(c: Color) -> windows::Win32::Foundation::COLORREF {
    windows::Win32::Foundation::COLORREF(c.r as u32 | (c.g as u32) << 8 | (c.b as u32) << 16)
}

#[allow(dead_code)]
fn _unused(_: PCWSTR) {}
