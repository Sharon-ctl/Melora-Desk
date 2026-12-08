//! Transport icons, drawn with the software canvas so they stay crisp at
//! any DPI and any taskbar size.

use crate::canvas::{Canvas, Color};
use crate::layout::Rect;

fn pt(r: Rect, fx: f32, fy: f32) -> (f32, f32) {
    (r.x as f32 + r.w as f32 * fx, r.y as f32 + r.h as f32 * fy)
}

use std::sync::OnceLock;

use crate::svgpath::Path;

macro_rules! material {
    ($file:literal) => {
        include_str!(concat!("../assets/icons/", $file, ".svg"))
    };
}

/// Google Material Icons (Rounded, Apache-2.0) - see assets/icons/LICENSE.txt.
#[derive(Clone, Copy)]
enum Glyph {
    Play,
    Pause,
    Next,
    Prev,
    Shuffle,
    Repeat,
    VolUp,
    VolDown,
    VolMute,
    VolOff,
}

const GLYPH_COUNT: usize = 10;

fn source(g: Glyph) -> &'static str {
    match g {
        Glyph::Play => material!("play_arrow"),
        Glyph::Pause => material!("pause"),
        Glyph::Next => material!("skip_next"),
        Glyph::Prev => material!("skip_previous"),
        Glyph::Shuffle => material!("shuffle"),
        Glyph::Repeat => material!("repeat"),
        Glyph::VolUp => material!("volume_up"),
        Glyph::VolDown => material!("volume_down"),
        Glyph::VolMute => material!("volume_mute"),
        Glyph::VolOff => material!("volume_off"),
    }
}

fn path_data(svg: &str) -> &str {
    let a = svg.find(" d=\"").map(|i| i + 4).unwrap_or(0);
    let b = svg[a..].find('"').map(|i| a + i).unwrap_or(svg.len());
    &svg[a..b]
}

fn glyph(g: Glyph) -> &'static Path {
    static CACHE: OnceLock<Vec<Path>> = OnceLock::new();
    let all = CACHE.get_or_init(|| {
        use Glyph::*;
        [Play, Pause, Next, Prev, Shuffle, Repeat, VolUp, VolDown, VolMute, VolOff]
            .iter()
            .map(|&g| Path::parse(path_data(source(g))))
            .collect()
    });
    &all[g as usize]
}

fn draw(c: &mut Canvas, r: Rect, g: Glyph, col: Color) {
    glyph(g).fill(c, r, col);
}

pub fn play(c: &mut Canvas, r: Rect, col: Color) {
    draw(c, r, Glyph::Play, col);
}

pub fn pause(c: &mut Canvas, r: Rect, col: Color) {
    draw(c, r, Glyph::Pause, col);
}

pub fn next(c: &mut Canvas, r: Rect, col: Color) {
    draw(c, r, Glyph::Next, col);
}

pub fn prev(c: &mut Canvas, r: Rect, col: Color) {
    draw(c, r, Glyph::Prev, col);
}

pub fn shuffle(c: &mut Canvas, r: Rect, col: Color) {
    draw(c, r, Glyph::Shuffle, col);
}

pub fn repeat(c: &mut Canvas, r: Rect, col: Color) {
    draw(c, r, Glyph::Repeat, col);
}

/// Speaker icon for a 0..=1 volume: off / mute-ish / low / high.
pub fn volume(c: &mut Canvas, r: Rect, level: f32, col: Color) {
    let g = if level <= 0.001 {
        Glyph::VolOff
    } else if level < 0.2 {
        Glyph::VolMute
    } else if level < 0.6 {
        Glyph::VolDown
    } else {
        Glyph::VolUp
    };
    draw(c, r, g, col);
}

pub fn speaker(c: &mut Canvas, r: Rect, muted: bool, col: Color) {
    volume(c, r, if muted { 0.0 } else { 1.0 }, col);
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

/// The Melora mark, identical to the installed app icon: a pink-to-violet
/// gradient tile with a white note.
pub fn logo(c: &mut Canvas, r: Rect, _accent: Color) {
    logo_alpha(c, r, 1.0);
}

/// [`logo`] at an overall opacity, for cross-fades.
pub fn logo_alpha(c: &mut Canvas, r: Rect, alpha: f32) {
    let alpha = alpha.clamp(0.0, 1.0);
    let side = r.w.min(r.h);
    if side <= 0 {
        return;
    }
    let sf = side as f32;
    let ox = r.x as f32 + (r.w - side) as f32 / 2.0;
    let oy = r.y as f32 + (r.h - side) as f32 / 2.0;
    let rad = sf * 0.22;
    let half = sf / 2.0;
    let (x0, y0) = (ox.floor() as i32, oy.floor() as i32);
    for py in y0..=(oy + sf).ceil() as i32 {
        for px in x0..=(ox + sf).ceil() as i32 {
            let (fx, fy) = (px as f32 + 0.5 - ox, py as f32 + 0.5 - oy);
            let (qx, qy) = ((fx - half).abs() - (half - rad), (fy - half).abs() - (half - rad));
            let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - rad;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let t = ((fx + fy) / (2.0 * sf)).clamp(0.0, 1.0);
            let col = Color::rgb(
                (255.0 + (120.0 - 255.0) * t) as u8,
                (70.0 + (60.0 - 70.0) * t) as u8,
                (110.0 + (230.0 - 110.0) * t) as u8,
            );
            c.plot(px, py, col, cov * alpha);
        }
    }
    let p = |fx: f32, fy: f32| (ox + sf * fx, oy + sf * fy);
    let white = Color::rgba(255, 255, 255, (alpha * 255.0) as u8);
    // Note head: an ellipse, as in the app icon.
    let (cx, cy, rx, ry) = (0.39, 0.69, 0.11, 0.09);
    let head: Vec<(f32, f32)> = (0..40)
        .map(|i| {
            let a = i as f32 / 40.0 * std::f32::consts::TAU;
            p(cx + rx * a.cos(), cy + ry * a.sin())
        })
        .collect();
    c.fill_polygon(&head, white);
    c.fill_polygon(&[p(0.45, 0.24), p(0.51, 0.24), p(0.51, 0.70), p(0.45, 0.70)], white);
    c.fill_polygon(&[p(0.45, 0.24), p(0.72, 0.34), p(0.72, 0.46), p(0.45, 0.36)], white);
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
            painted(shuffle),
            painted(repeat),
        ] {
            assert!(n > 40 && n < 1300, "painted {n} px");
        }
    }
}

#[cfg(test)]
mod preview {
    use super::*;

    /// `cargo test --lib icons::preview -- --ignored` writes target/icons.ppm
    #[test]
    #[ignore]
    fn sheet() {
        let (w, h) = (640i32, 220i32);
        let mut b = vec![0xFF20_2022u32; (w * h) as usize];
        let mut c = Canvas::new(&mut b, w, h);
        let ink = Color::rgb(255, 255, 255);
        let fns: [fn(&mut Canvas, Rect, Color); 6] = [prev, play, pause, next, shuffle, repeat];
        for (i, f) in fns.iter().enumerate() {
            f(&mut c, Rect::new(10 + i as i32 * 100, 10, 90, 90), ink);
        }
        for (i, v) in [0.0, 0.1, 0.4, 0.9].iter().enumerate() {
            volume(&mut c, Rect::new(10 + i as i32 * 100, 110, 48, 48), *v, ink);
        }
        for (i, s) in [96, 48, 32, 20].iter().enumerate() {
            let x = 420 + [0, 100, 150, 190][i];
            logo(&mut c, Rect::new(x, 110, *s, *s), ink);
            play(&mut c, Rect::new(x, 10, *s / 2 + 8, *s / 2 + 8), ink);
        }
        let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
        for p in &b {
            out.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
        }
        std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/target/icons.ppm"), out).unwrap();
    }
}
