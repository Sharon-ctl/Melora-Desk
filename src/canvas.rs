//! A small anti-aliased software renderer.
//!
//! Melora draws its own little UI (rounded artwork, transport icons,
//! progress bar) straight into a pixel buffer. That keeps the app free of
//! GPU/UI frameworks (a big part of the RAM budget) and gives exact control
//! over alpha, which the layered taskbar window needs.
//!
//! Pixels are premultiplied BGRA packed as `0xAARRGGBB` (what GDI and
//! `UpdateLayeredWindow` expect on little-endian machines).

use crate::layout::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    /// Mix toward `other` by `t` (0..=1), keeping alpha of `self`.
    pub fn mix(self, other: Color, t: f32) -> Color {
        let l = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Color::rgba(l(self.r, other.r), l(self.g, other.g), l(self.b, other.b), self.a)
    }

    /// Premultiplied pixel value.
    pub fn pack(self) -> u32 {
        let a = self.a as u32;
        let p = |c: u8| (c as u32 * a + 127) / 255;
        (a << 24) | (p(self.r) << 16) | (p(self.g) << 8) | p(self.b)
    }
}

/// An opaque picture, premultiplied BGRA.
#[derive(Clone, Debug, Default)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

impl Image {
    pub fn bytes(&self) -> usize {
        self.px.len() * 4
    }

    /// Bilinear sample at continuous position (x, y) in pixel units.
    fn sample(&self, x: f32, y: f32) -> (f32, f32, f32) {
        let x = (x - 0.5).clamp(0.0, (self.w - 1) as f32);
        let y = (y - 0.5).clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let at = |xx: usize, yy: usize| {
            let p = self.px[yy * self.w + xx];
            (((p >> 16) & 255) as f32, ((p >> 8) & 255) as f32, (p & 255) as f32)
        };
        let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
        let mix = |p: f32, q: f32, r: f32, s: f32| {
            let top = p + (q - p) * fx;
            let bot = r + (s - r) * fx;
            top + (bot - top) * fy
        };
        (mix(a.0, b.0, c.0, d.0), mix(a.1, b.1, c.1, d.1), mix(a.2, b.2, c.2, d.2))
    }
}

pub struct Canvas<'a> {
    px: &'a mut [u32],
    pub w: i32,
    pub h: i32,
}

#[inline]
fn blend(dst: &mut u32, src: Color, coverage: f32) {
    let a = (src.a as f32 * coverage).round().clamp(0.0, 255.0) as u32;
    if a == 0 {
        return;
    }
    let sr = src.r as u32 * a / 255;
    let sg = src.g as u32 * a / 255;
    let sb = src.b as u32 * a / 255;
    let d = *dst;
    let inv = 255 - a;
    let or = sr + ((d >> 16) & 255) * inv / 255;
    let og = sg + ((d >> 8) & 255) * inv / 255;
    let ob = sb + (d & 255) * inv / 255;
    let oa = a + (d >> 24) * inv / 255;
    *dst = (oa.min(255) << 24) | (or.min(255) << 16) | (og.min(255) << 8) | ob.min(255);
}

#[inline]
fn coverage(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

impl<'a> Canvas<'a> {
    pub fn new(px: &'a mut [u32], w: i32, h: i32) -> Self {
        assert!(px.len() >= (w * h) as usize, "buffer too small");
        Self { px, w, h }
    }

    /// Blend one pixel with `coverage` 0..=1 (premultiplied destination).
    pub fn plot(&mut self, x: i32, y: i32, c: Color, coverage: f32) {
        if x >= 0 && y >= 0 && x < self.w && y < self.h {
            let i = (y * self.w + x) as usize;
            blend(&mut self.px[i], c, coverage);
        }
    }

    pub fn clear(&mut self, c: Color) {
        let v = c.pack();
        let n = (self.w * self.h) as usize;
        self.px[..n].fill(v);
    }

    fn bounds(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> (i32, i32, i32, i32) {
        (
            (x0.floor() as i32 - 1).max(0),
            (y0.floor() as i32 - 1).max(0),
            (x1.ceil() as i32 + 1).min(self.w),
            (y1.ceil() as i32 + 1).min(self.h),
        )
    }

    pub fn fill_rect(&mut self, r: Rect, c: Color) {
        self.fill_round_rect(r, 0.0, c);
    }

    pub fn fill_round_rect(&mut self, r: Rect, radius: f32, c: Color) {
        self.fill_round_rect_f(r.x as f32, r.y as f32, r.w as f32, r.h as f32, radius, c);
    }

    pub fn fill_round_rect_f(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, c: Color) {
        let (hx, hy) = (w / 2.0, h / 2.0);
        let (cx, cy) = (x + hx, y + hy);
        let rad = radius.min(hx).min(hy).max(0.0);
        let (bx0, by0, bx1, by1) = self.bounds(x, y, x + w, y + h);
        for py in by0..by1 {
            for px in bx0..bx1 {
                let d = rrect_sdf(px as f32 + 0.5 - cx, py as f32 + 0.5 - cy, hx, hy, rad);
                let cov = coverage(d);
                if cov > 0.0 {
                    let i = (py * self.w + px) as usize;
                    blend(&mut self.px[i], c, cov);
                }
            }
        }
    }

    /// Outline of a rounded rectangle, `width` px thick, drawn inside `r`.
    pub fn stroke_round_rect(&mut self, r: Rect, radius: f32, width: f32, c: Color) {
        let (hx, hy) = (r.w as f32 / 2.0, r.h as f32 / 2.0);
        let (cx, cy) = (r.x as f32 + hx, r.y as f32 + hy);
        let rad = radius.min(hx).min(hy).max(0.0);
        let (bx0, by0, bx1, by1) = self.bounds(r.x as f32, r.y as f32, r.right() as f32, r.bottom() as f32);
        for py in by0..by1 {
            for px in bx0..bx1 {
                let d = rrect_sdf(px as f32 + 0.5 - cx, py as f32 + 0.5 - cy, hx, hy, rad);
                // Distance from the ring's centre line, which lies width/2 inside the edge.
                let cov = coverage((d + width / 2.0).abs() - width / 2.0);
                if cov > 0.0 {
                    let i = (py * self.w + px) as usize;
                    blend(&mut self.px[i], c, cov);
                }
            }
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, r: f32, c: Color) {
        let (bx0, by0, bx1, by1) = self.bounds(cx - r, cy - r, cx + r, cy + r);
        for py in by0..by1 {
            for px in bx0..bx1 {
                let dx = px as f32 + 0.5 - cx;
                let dy = py as f32 + 0.5 - cy;
                let cov = coverage((dx * dx + dy * dy).sqrt() - r);
                if cov > 0.0 {
                    let i = (py * self.w + px) as usize;
                    blend(&mut self.px[i], c, cov);
                }
            }
        }
    }

    /// Convex polygon.
    pub fn fill_polygon(&mut self, pts: &[(f32, f32)], c: Color) {
        if pts.len() < 3 {
            return;
        }
        // Orientation, so the edge normals always point outward.
        let area: f32 = (0..pts.len())
            .map(|i| {
                let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                a.0 * b.1 - b.0 * a.1
            })
            .sum();
        let sign = if area >= 0.0 { 1.0 } else { -1.0 };
        let edges: Vec<((f32, f32), (f32, f32))> = (0..pts.len())
            .map(|i| {
                let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                let (ex, ey) = (b.0 - a.0, b.1 - a.1);
                let len = (ex * ex + ey * ey).sqrt().max(1e-6);
                (a, (ey / len * sign, -ex / len * sign))
            })
            .collect();
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in pts {
            x0 = x0.min(p.0);
            y0 = y0.min(p.1);
            x1 = x1.max(p.0);
            y1 = y1.max(p.1);
        }
        let (bx0, by0, bx1, by1) = self.bounds(x0, y0, x1, y1);
        for py in by0..by1 {
            for px in bx0..bx1 {
                let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
                let d = edges
                    .iter()
                    .map(|(a, n)| (fx - a.0) * n.0 + (fy - a.1) * n.1)
                    .fold(f32::MIN, f32::max);
                let cov = coverage(d);
                if cov > 0.0 {
                    let i = (py * self.w + px) as usize;
                    blend(&mut self.px[i], c, cov);
                }
            }
        }
    }

    /// Draw `img` stretched into `dst` with rounded corners.
    pub fn draw_image(&mut self, img: &Image, dst: Rect, radius: f32) {
        self.draw_image_alpha(img, dst, radius, 1.0);
    }

    /// Like [`draw_image`](Self::draw_image) with an overall opacity (for cross-fades).
    pub fn draw_image_alpha(&mut self, img: &Image, dst: Rect, radius: f32, alpha: f32) {
        if img.w == 0 || img.h == 0 || dst.w <= 0 || dst.h <= 0 {
            return;
        }
        let (hx, hy) = (dst.w as f32 / 2.0, dst.h as f32 / 2.0);
        let (cx, cy) = (dst.x as f32 + hx, dst.y as f32 + hy);
        let rad = radius.min(hx).min(hy).max(0.0);
        let (sx, sy) = (img.w as f32 / dst.w as f32, img.h as f32 / dst.h as f32);
        let (bx0, by0, bx1, by1) = self.bounds(dst.x as f32, dst.y as f32, dst.right() as f32, dst.bottom() as f32);
        for py in by0..by1 {
            for px in bx0..bx1 {
                let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
                let cov = coverage(rrect_sdf(fx - cx, fy - cy, hx, hy, rad)) * alpha.clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let (r, g, b) = img.sample((fx - dst.x as f32) * sx, (fy - dst.y as f32) * sy);
                let i = (py * self.w + px) as usize;
                blend(&mut self.px[i], Color::rgb(r as u8, g as u8, b as u8), cov);
            }
        }
    }
}

/// Signed distance to a rounded box centred at the origin.
#[inline]
fn rrect_sdf(px: f32, py: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let qx = px.abs() - (hx - r);
    let qy = py.abs() - (hy - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stroke_leaves_the_inside_empty() {
        let mut b = buf(40, 40);
        let mut c = Canvas::new(&mut b, 40, 40);
        c.stroke_round_rect(Rect::new(2, 2, 36, 36), 8.0, 1.0, Color::rgb(255, 255, 255));
        assert!(b[20 * 40 + 2] >> 24 > 200, "left edge is drawn");
        assert_eq!(b[20 * 40 + 20] >> 24, 0, "centre stays empty");
        assert_eq!(b[20 * 40 + 5] >> 24, 0, "inside the ring stays empty");
    }

    #[test]
    fn image_alpha_fades() {
        let img = Image { w: 2, h: 2, px: vec![0xFFFF_FFFF; 4] };
        let mut b = buf(8, 8);
        let mut c = Canvas::new(&mut b, 8, 8);
        c.draw_image_alpha(&img, Rect::new(0, 0, 8, 8), 0.0, 0.5);
        let a = b[4 * 8 + 4] >> 24;
        assert!((120..=135).contains(&a), "alpha {a}");
    }

    fn buf(w: i32, h: i32) -> Vec<u32> {
        vec![0; (w * h) as usize]
    }

    #[test]
    fn pack_is_premultiplied() {
        assert_eq!(Color::rgb(255, 0, 0).pack(), 0xFFFF0000);
        assert_eq!(Color::rgba(255, 255, 255, 0).pack(), 0);
        let half = Color::rgba(200, 100, 0, 128).pack();
        assert_eq!(half >> 24, 128);
        assert_eq!((half >> 16) & 255, 100);
    }

    #[test]
    fn rect_fills_inside_not_outside() {
        let mut b = buf(20, 20);
        let mut c = Canvas::new(&mut b, 20, 20);
        c.fill_rect(Rect::new(5, 5, 10, 10), Color::rgb(0, 255, 0));
        assert_eq!(b[10 * 20 + 10], 0xFF00FF00);
        assert_eq!(b[2 * 20 + 2], 0);
        assert_eq!(b[17 * 20 + 17], 0);
    }

    #[test]
    fn rounded_corners_are_cut() {
        let mut b = buf(40, 40);
        let mut c = Canvas::new(&mut b, 40, 40);
        c.fill_round_rect(Rect::new(0, 0, 40, 40), 16.0, Color::rgb(255, 255, 255));
        assert_eq!(b[0], 0, "corner pixel should be transparent");
        assert_eq!(b[20 * 40 + 20], 0xFFFFFFFF);
        // Edge midpoint is fully covered.
        assert_eq!(b[20], 0xFFFFFFFF);
    }

    #[test]
    fn circle_is_antialiased() {
        let mut b = buf(30, 30);
        let mut c = Canvas::new(&mut b, 30, 30);
        c.fill_circle(15.0, 15.0, 10.5, Color::rgb(255, 255, 255));
        assert_eq!(b[15 * 30 + 15], 0xFFFFFFFF);
        let edge = b[15 * 30 + 25]; // x=25 is on the rim
        let a = edge >> 24;
        assert!(a > 0 && a < 255, "rim alpha {a}");
        assert_eq!(b[0], 0);
    }

    #[test]
    fn triangle_covers_inside_only_either_winding() {
        for pts in [
            [(2.0, 2.0), (2.0, 18.0), (18.0, 10.0)],
            [(2.0, 2.0), (18.0, 10.0), (2.0, 18.0)],
        ] {
            let mut b = buf(20, 20);
            let mut c = Canvas::new(&mut b, 20, 20);
            c.fill_polygon(&pts, Color::rgb(255, 0, 0));
            assert_eq!(b[10 * 20 + 6], 0xFFFF0000);
            assert_eq!(b[2 * 20 + 17], 0);
            assert_eq!(b[18 * 20 + 17], 0);
        }
    }

    #[test]
    fn translucent_blends_over_background() {
        let mut b = buf(4, 4);
        let mut c = Canvas::new(&mut b, 4, 4);
        c.clear(Color::rgb(0, 0, 0));
        c.fill_rect(Rect::new(0, 0, 4, 4), Color::rgba(255, 255, 255, 128));
        let p = b[5];
        assert_eq!(p >> 24, 255);
        let r = (p >> 16) & 255;
        assert!((120..136).contains(&r), "r={r}");
    }

    #[test]
    fn image_is_drawn_rounded_and_scaled() {
        let img = Image {
            w: 2,
            h: 2,
            px: vec![0xFFFF0000; 4],
        };
        let mut b = buf(20, 20);
        let mut c = Canvas::new(&mut b, 20, 20);
        c.draw_image(&img, Rect::new(0, 0, 20, 20), 8.0);
        assert_eq!(b[10 * 20 + 10], 0xFFFF0000);
        assert_eq!(b[0], 0);
    }
}
