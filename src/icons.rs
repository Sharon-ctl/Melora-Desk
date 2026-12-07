//! Transport icons, drawn with the software canvas so they stay crisp at
//! any DPI and any taskbar size.

use crate::canvas::{Canvas, Color};
use crate::layout::Rect;

fn pt(r: Rect, fx: f32, fy: f32) -> (f32, f32) {
    (r.x as f32 + r.w as f32 * fx, r.y as f32 + r.h as f32 * fy)
}

fn stroke(c: &mut Canvas, a: (f32, f32), b: (f32, f32), width: f32, col: Color) {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len = (dx * dx + dy * dy).sqrt().max(0.01);
    let (nx, ny) = (-dy / len * width * 0.5, dx / len * width * 0.5);
    c.fill_polygon(
        &[
            (a.0 + nx, a.1 + ny),
            (b.0 + nx, b.1 + ny),
            (b.0 - nx, b.1 - ny),
            (a.0 - nx, a.1 - ny),
        ],
        col,
    );
    c.fill_circle(a.0, a.1, width * 0.5, col);
    c.fill_circle(b.0, b.1, width * 0.5, col);
}

pub fn play(c: &mut Canvas, r: Rect, col: Color) {
    c.fill_polygon(
        &[pt(r, 0.32, 0.22), pt(r, 0.32, 0.78), pt(r, 0.78, 0.50)],
        col,
    );
}

pub fn pause(c: &mut Canvas, r: Rect, col: Color) {
    let (w, h) = (r.w as f32, r.h as f32);
    let (bw, bh) = (w * 0.16, h * 0.52);
    let y = r.y as f32 + h * 0.24;
    let rad = bw * 0.25;
    c.fill_round_rect_f(r.x as f32 + w * 0.31, y, bw, bh, rad, col);
    c.fill_round_rect_f(r.x as f32 + w * 0.53, y, bw, bh, rad, col);
}

pub fn next(c: &mut Canvas, r: Rect, col: Color) {
    c.fill_polygon(
        &[pt(r, 0.26, 0.28), pt(r, 0.26, 0.72), pt(r, 0.60, 0.50)],
        col,
    );
    let (w, h) = (r.w as f32, r.h as f32);
    c.fill_round_rect_f(
        r.x as f32 + w * 0.64,
        r.y as f32 + h * 0.28,
        w * 0.09,
        h * 0.44,
        w * 0.02,
        col,
    );
}

pub fn prev(c: &mut Canvas, r: Rect, col: Color) {
    c.fill_polygon(
        &[pt(r, 0.74, 0.28), pt(r, 0.74, 0.72), pt(r, 0.40, 0.50)],
        col,
    );
    let (w, h) = (r.w as f32, r.h as f32);
    c.fill_round_rect_f(
        r.x as f32 + w * 0.27,
        r.y as f32 + h * 0.28,
        w * 0.09,
        h * 0.44,
        w * 0.02,
        col,
    );
}

pub fn shuffle(c: &mut Canvas, r: Rect, col: Color) {
    let (w, h) = (r.w as f32, r.h as f32);
    let (x, y) = (r.x as f32, r.y as f32);
    let t = (w.min(h) * 0.095).max(1.35);
    let p = |fx, fy| (x + w * fx, y + h * fy);
    // Two distinct crossing routes with matching forward arrowheads.
    for (a, b) in [
        (p(0.17, 0.27), p(0.32, 0.27)),
        (p(0.32, 0.27), p(0.68, 0.73)),
        (p(0.68, 0.73), p(0.82, 0.73)),
        (p(0.17, 0.73), p(0.32, 0.73)),
        (p(0.32, 0.73), p(0.68, 0.27)),
        (p(0.68, 0.27), p(0.82, 0.27)),
    ] {
        stroke(c, a, b, t, col);
    }
    c.fill_polygon(&[p(0.68, 0.14), p(0.86, 0.27), p(0.68, 0.40)], col);
    c.fill_polygon(&[p(0.68, 0.60), p(0.86, 0.73), p(0.68, 0.86)], col);
}

pub fn repeat(c: &mut Canvas, r: Rect, col: Color) {
    let (w, h) = (r.w as f32, r.h as f32);
    let (x, y) = (r.x as f32, r.y as f32);
    let t = (w.min(h) * 0.10).max(1.4);
    let p = |fx, fy| (x + w * fx, y + h * fy);
    // Balanced opposing arrows form a compact, recognizable repeat loop.
    stroke(c, p(0.28, 0.31), p(0.70, 0.31), t, col);
    stroke(c, p(0.70, 0.31), p(0.78, 0.40), t, col);
    stroke(c, p(0.78, 0.40), p(0.78, 0.64), t, col);
    stroke(c, p(0.72, 0.69), p(0.30, 0.69), t, col);
    stroke(c, p(0.30, 0.69), p(0.22, 0.60), t, col);
    stroke(c, p(0.22, 0.60), p(0.22, 0.36), t, col);
    c.fill_polygon(&[p(0.62, 0.17), p(0.83, 0.31), p(0.62, 0.45)], col);
    c.fill_polygon(&[p(0.38, 0.55), p(0.17, 0.69), p(0.38, 0.83)], col);
}

pub fn speaker(c: &mut Canvas, r: Rect, muted: bool, col: Color) {
    let (w, h) = (r.w as f32, r.h as f32);
    let (x, y) = (r.x as f32, r.y as f32);
    c.fill_polygon(
        &[
            (x + w * 0.13, y + h * 0.40),
            (x + w * 0.36, y + h * 0.40),
            (x + w * 0.65, y + h * 0.18),
            (x + w * 0.65, y + h * 0.82),
            (x + w * 0.36, y + h * 0.60),
            (x + w * 0.13, y + h * 0.60),
        ],
        col,
    );
    let t = (w.min(h) * 0.075).max(1.0);
    let p = |fx, fy| (x + w * fx, y + h * fy);
    if muted {
        stroke(c, p(0.72, 0.34), p(0.91, 0.66), t, col);
        stroke(c, p(0.91, 0.34), p(0.72, 0.66), t, col);
    } else {
        for (a, b) in [
            (p(0.72, 0.37), p(0.77, 0.43)),
            (p(0.77, 0.43), p(0.79, 0.50)),
            (p(0.79, 0.50), p(0.77, 0.57)),
            (p(0.77, 0.57), p(0.72, 0.63)),
            (p(0.78, 0.24), p(0.87, 0.34)),
            (p(0.87, 0.34), p(0.90, 0.50)),
            (p(0.90, 0.50), p(0.87, 0.66)),
            (p(0.87, 0.66), p(0.78, 0.76)),
        ] {
            stroke(c, a, b, t, col);
        }
    }
}

/// A music note, used as a placeholder when there is no artwork.
pub fn note(c: &mut Canvas, r: Rect, col: Color) {
    let (w, h) = (r.w as f32, r.h as f32);
    let (x, y) = (r.x as f32, r.y as f32);
    c.fill_circle(x + w * 0.40, y + h * 0.70, w * 0.13, col);
    c.fill_round_rect_f(
        x + w * 0.49,
        y + h * 0.26,
        w * 0.06,
        h * 0.45,
        w * 0.02,
        col,
    );
    c.fill_polygon(
        &[
            (x + w * 0.49, y + h * 0.26),
            (x + w * 0.70, y + h * 0.36),
            (x + w * 0.70, y + h * 0.48),
            (x + w * 0.49, y + h * 0.40),
        ],
        col,
    );
}

/// Melora mark: a note on the app's rounded accent tile.
pub fn logo(c: &mut Canvas, r: Rect, accent: Color) {
    c.fill_round_rect(r, r.w.min(r.h) as f32 * 0.24, accent);
    note(c, r.inflate(-r.w / 5, -r.h / 5), Color::rgb(255, 255, 255));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn painted(f: impl Fn(&mut Canvas, Rect, Color)) -> usize {
        let mut b = vec![0u32; 40 * 40];
        let mut c = Canvas::new(&mut b, 40, 40);
        f(&mut c, Rect::new(0, 0, 40, 40), Color::rgb(255, 255, 255));
        b.iter().filter(|p| **p != 0).count()
    }

    #[test]
    fn every_icon_draws_something_inside_its_box() {
        for n in [
            painted(play),
            painted(pause),
            painted(next),
            painted(prev),
            painted(note),
        ] {
            assert!(n > 60 && n < 1200, "painted {n} px");
        }
    }
}
