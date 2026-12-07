//! Transport icons, drawn with the software canvas so they stay crisp at
//! any DPI and any taskbar size.

use crate::canvas::{Canvas, Color};
use crate::layout::Rect;

fn pt(r: Rect, fx: f32, fy: f32) -> (f32, f32) {
    (r.x as f32 + r.w as f32 * fx, r.y as f32 + r.h as f32 * fy)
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
    let t = (w.min(h) * 0.09).max(1.2);
    let line = |c: &mut Canvas, x0: f32, y0: f32, x1: f32, y1: f32| {
        let len = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt().max(0.01);
        let (nx, ny) = (-(y1 - y0) / len * t / 2.0, (x1 - x0) / len * t / 2.0);
        c.fill_polygon(
            &[
                (x0 + nx, y0 + ny),
                (x1 + nx, y1 + ny),
                (x1 - nx, y1 - ny),
                (x0 - nx, y0 - ny),
            ],
            col,
        );
    };
    line(c, x + w * 0.20, y + h * 0.28, x + w * 0.79, y + h * 0.72);
    line(c, x + w * 0.20, y + h * 0.72, x + w * 0.77, y + h * 0.28);
    c.fill_polygon(
        &[
            (x + w * 0.69, y + h * 0.15),
            (x + w * 0.83, y + h * 0.28),
            (x + w * 0.68, y + h * 0.38),
        ],
        col,
    );
    c.fill_polygon(
        &[
            (x + w * 0.69, y + h * 0.62),
            (x + w * 0.83, y + h * 0.72),
            (x + w * 0.68, y + h * 0.85),
        ],
        col,
    );
}

pub fn repeat(c: &mut Canvas, r: Rect, col: Color) {
    let (w, h) = (r.w as f32, r.h as f32);
    let (x, y) = (r.x as f32, r.y as f32);
    let t = (w.min(h) * 0.09).max(1.2);
    c.fill_round_rect_f(x + w * 0.22, y + h * 0.26, w * 0.48, t, t / 2.0, col);
    c.fill_round_rect_f(x + w * 0.70, y + h * 0.27, t, h * 0.45, t / 2.0, col);
    c.fill_round_rect_f(x + w * 0.28, y + h * 0.68, w * 0.48, t, t / 2.0, col);
    c.fill_round_rect_f(x + w * 0.22, y + h * 0.28, t, h * 0.42, t / 2.0, col);
    c.fill_polygon(
        &[
            (x + w * 0.62, y + h * 0.15),
            (x + w * 0.82, y + h * 0.28),
            (x + w * 0.62, y + h * 0.41),
        ],
        col,
    );
    c.fill_polygon(
        &[
            (x + w * 0.38, y + h * 0.57),
            (x + w * 0.18, y + h * 0.70),
            (x + w * 0.38, y + h * 0.83),
        ],
        col,
    );
}

pub fn speaker(c: &mut Canvas, r: Rect, col: Color) {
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
    let t = (w.min(h) * 0.07).max(1.0);
    c.fill_round_rect_f(x + w * 0.73, y + h * 0.37, t, h * 0.26, t / 2.0, col);
    c.fill_round_rect_f(x + w * 0.82, y + h * 0.25, t, h * 0.50, t / 2.0, col);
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
