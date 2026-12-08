//! Minimal SVG path support: parse `d` strings, flatten curves and fill them
//! with exact-area anti-aliasing. Lets us render real Material icons crisply
//! at any size without shipping an image or font.

use crate::canvas::{Canvas, Color};
use crate::layout::Rect;

#[derive(Clone, Debug, Default)]
pub struct Path {
    contours: Vec<Vec<(f32, f32)>>,
}

struct Scanner<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Scanner<'a> {
    fn skip(&mut self) {
        while self.i < self.s.len() && (self.s[self.i] == b' ' || self.s[self.i] == b',' || self.s[self.i] == b'\n' || self.s[self.i] == b'\t') {
            self.i += 1;
        }
    }

    fn peek_cmd(&mut self) -> Option<u8> {
        self.skip();
        self.s.get(self.i).copied().filter(|b| b.is_ascii_alphabetic())
    }

    fn num(&mut self) -> Option<f32> {
        self.skip();
        let start = self.i;
        let mut seen_dot = false;
        let mut seen_digit = false;
        if matches!(self.s.get(self.i), Some(b'-') | Some(b'+')) {
            self.i += 1;
        }
        while let Some(&b) = self.s.get(self.i) {
            if b.is_ascii_digit() {
                seen_digit = true;
                self.i += 1;
            } else if b == b'.' && !seen_dot {
                seen_dot = true;
                self.i += 1;
            } else {
                break;
            }
        }
        if !seen_digit {
            self.i = start;
            return None;
        }
        std::str::from_utf8(&self.s[start..self.i]).ok()?.parse().ok()
    }
}

fn cubic(out: &mut Vec<(f32, f32)>, p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), p3: (f32, f32)) {
    const N: usize = 16;
    for i in 1..=N {
        let t = i as f32 / N as f32;
        let u = 1.0 - t;
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        out.push((a * p0.0 + b * p1.0 + c * p2.0 + d * p3.0, a * p0.1 + b * p1.1 + c * p2.1 + d * p3.1));
    }
}

impl Path {
    /// Supports M L H V C S Q Z in absolute and relative form.
    pub fn parse(d: &str) -> Path {
        let mut sc = Scanner { s: d.as_bytes(), i: 0 };
        let mut contours: Vec<Vec<(f32, f32)>> = Vec::new();
        let mut cur: Vec<(f32, f32)> = Vec::new();
        let (mut x, mut y) = (0.0f32, 0.0f32);
        let (mut sx, mut sy) = (0.0f32, 0.0f32);
        let mut last_ctrl: Option<(f32, f32)> = None;
        let mut cmd = b'M';

        loop {
            if let Some(c) = sc.peek_cmd() {
                sc.i += 1;
                cmd = c;
                if cmd == b'Z' || cmd == b'z' {
                    if !cur.is_empty() {
                        contours.push(std::mem::take(&mut cur));
                    }
                    x = sx;
                    y = sy;
                    last_ctrl = None;
                    continue;
                }
            } else if sc.i >= sc.s.len() {
                break;
            }
            let rel = cmd.is_ascii_lowercase();
            let (ox, oy) = if rel { (x, y) } else { (0.0, 0.0) };
            macro_rules! n {
                () => {
                    match sc.num() {
                        Some(v) => v,
                        None => {
                            if !cur.is_empty() {
                                contours.push(std::mem::take(&mut cur));
                            }
                            return Path { contours };
                        }
                    }
                };
            }
            match cmd.to_ascii_uppercase() {
                b'M' => {
                    if !cur.is_empty() {
                        contours.push(std::mem::take(&mut cur));
                    }
                    x = ox + n!();
                    y = oy + n!();
                    sx = x;
                    sy = y;
                    cur.push((x, y));
                    last_ctrl = None;
                    cmd = if rel { b'l' } else { b'L' }; // implicit lineto
                }
                b'L' => {
                    x = ox + n!();
                    y = oy + n!();
                    cur.push((x, y));
                    last_ctrl = None;
                }
                b'H' => {
                    x = ox + n!();
                    cur.push((x, y));
                    last_ctrl = None;
                }
                b'V' => {
                    y = oy + n!();
                    cur.push((x, y));
                    last_ctrl = None;
                }
                b'C' => {
                    let p1 = (ox + n!(), oy + n!());
                    let p2 = (ox + n!(), oy + n!());
                    let p3 = (ox + n!(), oy + n!());
                    cubic(&mut cur, (x, y), p1, p2, p3);
                    last_ctrl = Some(p2);
                    x = p3.0;
                    y = p3.1;
                }
                b'S' => {
                    let p1 = match last_ctrl {
                        Some(c) => (2.0 * x - c.0, 2.0 * y - c.1),
                        None => (x, y),
                    };
                    let p2 = (ox + n!(), oy + n!());
                    let p3 = (ox + n!(), oy + n!());
                    cubic(&mut cur, (x, y), p1, p2, p3);
                    last_ctrl = Some(p2);
                    x = p3.0;
                    y = p3.1;
                }
                b'Q' => {
                    let q = (ox + n!(), oy + n!());
                    let p3 = (ox + n!(), oy + n!());
                    let p1 = (x + 2.0 / 3.0 * (q.0 - x), y + 2.0 / 3.0 * (q.1 - y));
                    let p2 = (p3.0 + 2.0 / 3.0 * (q.0 - p3.0), p3.1 + 2.0 / 3.0 * (q.1 - p3.1));
                    cubic(&mut cur, (x, y), p1, p2, p3);
                    last_ctrl = None;
                    x = p3.0;
                    y = p3.1;
                }
                _ => break, // unsupported command: stop rather than guess
            }
        }
        if !cur.is_empty() {
            contours.push(cur);
        }
        Path { contours }
    }

    pub fn contour_count(&self) -> usize {
        self.contours.len()
    }

    /// Fill the path (24x24 view box) scaled to fit `r`, centred.
    pub fn fill(&self, c: &mut Canvas, r: Rect, col: Color) {
        self.fill_box(c, r, 24.0, col);
    }

    pub fn fill_box(&self, c: &mut Canvas, r: Rect, view: f32, col: Color) {
        if r.w <= 0 || r.h <= 0 {
            return;
        }
        let s = r.w.min(r.h) as f32 / view;
        let ox = r.x as f32 + (r.w as f32 - view * s) / 2.0;
        let oy = r.y as f32 + (r.h as f32 - view * s) / 2.0;
        let contours: Vec<Vec<(f32, f32)>> = self
            .contours
            .iter()
            .map(|k| k.iter().map(|&(px, py)| (ox + px * s, oy + py * s)).collect())
            .collect();
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for k in &contours {
            for &(px, py) in k {
                x0 = x0.min(px);
                y0 = y0.min(py);
                x1 = x1.max(px);
                y1 = y1.max(py);
            }
        }
        if x0 > x1 {
            return;
        }
        let bx = (x0.floor() as i32 - 1).max(0);
        let by = (y0.floor() as i32 - 1).max(0);
        let ex = (x1.ceil() as i32 + 1).min(c.w);
        let ey = (y1.ceil() as i32 + 1).min(c.h);
        if ex <= bx || ey <= by {
            return;
        }
        let (w, h) = ((ex - bx) as usize, (ey - by) as usize);
        let stride = w + 2;
        let mut acc = vec![0.0f32; stride * h + 2];
        for k in &contours {
            let n = k.len();
            for i in 0..n {
                let a = k[i];
                let b = k[(i + 1) % n];
                line(&mut acc, stride, w as f32, h, (a.0 - bx as f32, a.1 - by as f32), (b.0 - bx as f32, b.1 - by as f32));
            }
        }
        for row in 0..h {
            let mut sum = 0.0f32;
            for col_i in 0..w {
                sum += acc[row * stride + col_i];
                let cov = sum.abs().min(1.0);
                if cov > 0.003 {
                    c.plot(bx + col_i as i32, by + row as i32, col, cov);
                }
            }
        }
    }
}

/// Signed-area accumulation (as in font rasterisers).
fn line(a: &mut [f32], stride: usize, width: f32, h: usize, p0: (f32, f32), p1: (f32, f32)) {
    if p0.1 == p1.1 {
        return;
    }
    let (dir, p0, p1) = if p0.1 < p1.1 { (1.0, p0, p1) } else { (-1.0, p1, p0) };
    let dxdy = (p1.0 - p0.0) / (p1.1 - p0.1);
    let mut x = p0.0;
    let y0 = p0.1.max(0.0) as usize;
    if p0.1 < 0.0 {
        x -= p0.1 * dxdy;
    }
    let y_end = (p1.1.ceil().max(0.0) as usize).min(h);
    for y in y0..y_end {
        let ls = y * stride;
        let dy = ((y + 1) as f32).min(p1.1) - (y as f32).max(p0.1);
        let xn = x + dxdy * dy;
        let d = dy * dir;
        let (xa, xb) = if x < xn { (x, xn) } else { (xn, x) };
        let xa = xa.clamp(0.0, width);
        let xb = xb.clamp(0.0, width);
        let xaf = xa.floor();
        let xai = xaf as usize;
        let xbc = xb.ceil();
        let xbi = xbc as usize;
        if xbi <= xai + 1 {
            let xmf = 0.5 * (xa + xb) - xaf;
            a[ls + xai] += d - d * xmf;
            a[ls + xai + 1] += d * xmf;
        } else {
            let s = 1.0 / (xb - xa);
            let x0f = xa - xaf;
            let a0 = 0.5 * s * (1.0 - x0f) * (1.0 - x0f);
            let x1f = xb - xbc + 1.0;
            let am = 0.5 * s * x1f * x1f;
            a[ls + xai] += d * a0;
            if xbi == xai + 2 {
                a[ls + xai + 1] += d * (1.0 - a0 - am);
            } else {
                let a1 = s * (1.5 - x0f);
                a[ls + xai + 1] += d * (a1 - a0);
                for xi in xai + 2..xbi - 1 {
                    a[ls + xi] += d * s;
                }
                let a2 = a1 + (xbi - xai - 3) as f32 * s;
                a[ls + xbi - 1] += d * (1.0 - a2 - am);
            }
            a[ls + xbi] += d * am;
        }
        x = xn;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_numbers_without_separators() {
        let p = Path::parse("M8 6.82v10.36c0 .79.87 1.27 1.54.84l8.14-5.18z");
        assert_eq!(p.contour_count(), 1);
        let q = Path::parse("M1 1h2v2H1zM5 5h2v2H5z");
        assert_eq!(q.contour_count(), 2);
    }

    #[test]
    fn square_fills_exactly() {
        let p = Path::parse("M4 4h16v16H4z");
        let mut b = vec![0u32; 48 * 48];
        let mut c = Canvas::new(&mut b, 48, 48);
        p.fill(&mut c, Rect::new(0, 0, 48, 48), Color::rgb(255, 255, 255));
        let a = |x: usize, y: usize| b[y * 48 + x] >> 24;
        assert_eq!(a(24, 24), 255);
        assert_eq!(a(4, 24), 0);
        assert_eq!(a(43, 24), 0);
        assert!(a(8, 24) == 255 && a(39, 24) == 255 && a(40, 24) == 0);
    }

    #[test]
    fn two_subpaths_stay_separate() {
        // Pause bars: the gap between must stay empty.
        let p = Path::parse("M6 5h4v14H6zM14 5h4v14h-4z");
        let mut b = vec![0u32; 48 * 48];
        let mut c = Canvas::new(&mut b, 48, 48);
        p.fill(&mut c, Rect::new(0, 0, 48, 48), Color::rgb(255, 255, 255));
        assert_eq!(b[24 * 48 + 24] >> 24, 0);
        assert_eq!(b[24 * 48 + 16] >> 24, 255);
        assert_eq!(b[24 * 48 + 32] >> 24, 255);
    }
}
