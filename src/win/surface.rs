//! A 32-bit top-down DIB section with a memory DC: the pixel buffer our
//! software canvas draws into and GDI can also draw text onto.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::*;

pub struct Surface {
    pub hdc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    pub w: i32,
    pub h: i32,
}

impl Surface {
    pub fn new(w: i32, h: i32) -> Option<Surface> {
        if w <= 0 || h <= 0 {
            return None;
        }
        unsafe {
            let screen = GetDC(None);
            let hdc = CreateCompatibleDC(Some(screen));
            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w;
            bmi.bmiHeader.biHeight = -h;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = 0;
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(screen), &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
            ReleaseDC(None, screen);
            let bmp = match bmp {
                Ok(b) if !bits.is_null() => b,
                _ => {
                    let _ = DeleteDC(hdc);
                    return None;
                }
            };
            let old = SelectObject(hdc, HGDIOBJ(bmp.0));
            Some(Surface {
                hdc,
                bmp,
                old,
                bits: bits as *mut u32,
                w,
                h,
            })
        }
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }

    /// Copy the whole surface to a window DC.
    pub fn blit_to(&self, dst: HDC) {
        unsafe {
            let _ = GdiFlush();
            let _ = BitBlt(dst, 0, 0, self.w, self.h, Some(self.hdc), 0, 0, SRCCOPY);
        }
    }
}

impl Surface {
    /// Copy only `r` (surface coordinates) to a window DC at the same position.
    pub fn blit_rect_to(&self, dst: HDC, r: crate::layout::Rect) {
        let x = r.x.max(0);
        let y = r.y.max(0);
        let w = (r.right().min(self.w) - x).max(0);
        let h = (r.bottom().min(self.h) - y).max(0);
        if w == 0 || h == 0 {
            return;
        }
        unsafe {
            let _ = GdiFlush();
            let _ = BitBlt(dst, x, y, w, h, Some(self.hdc), x, y, SRCCOPY);
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.hdc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bmp.0));
            let _ = DeleteDC(self.hdc);
        }
    }
}

#[allow(dead_code)]
pub fn none_hwnd() -> Option<HWND> {
    None
}
