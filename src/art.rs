//! Artwork: JPEG bytes -> a small square [`Image`].

use std::io::Cursor;

use crate::canvas::{Color, Image};

/// Pick a vivid, mid-range color from a small decoded cover for UI accents.
pub fn accent(img: &Image) -> Color {
    let mut best = (0.0f32, Color::rgb(250, 45, 108));
    for p in img.px.iter().step_by((img.px.len() / 512).max(1)) {
        let r = ((p >> 16) & 255) as u8;
        let g = ((p >> 8) & 255) as u8;
        let b = (p & 255) as u8;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let luminance = (r as f32 * 0.2126 + g as f32 * 0.7152 + b as f32 * 0.0722) / 255.0;
        let saturation = (max - min) as f32 / 255.0;
        let midtone = (1.0 - (luminance - 0.52).abs() / 0.52).clamp(0.0, 1.0);
        let score = saturation * midtone;
        if score > best.0 && luminance > 0.16 && luminance < 0.88 {
            best = (score, Color::rgb(r, g, b));
        }
    }
    best.1
}

/// Decode a JPEG, take the centred square (using `crop` of the shorter side,
/// e.g. 0.75 to cut the black bars off a 16:9 video thumbnail) and
/// area-average it down to `size` x `size`.
pub fn decode_square(bytes: &[u8], size: usize, crop: f32) -> Result<Image, String> {
    let mut dec = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    let raw = dec.decode().map_err(|e| format!("bad image: {e}"))?;
    let info = dec.info().ok_or("bad image")?;
    let (w, h) = (info.width as usize, info.height as usize);
    if w == 0 || h == 0 || size == 0 {
        return Err("empty image".into());
    }
    let rgb = |x: usize, y: usize| -> (u32, u32, u32) {
        let i = y * w + x;
        match info.pixel_format {
            jpeg_decoder::PixelFormat::L8 => {
                let v = raw[i] as u32;
                (v, v, v)
            }
            jpeg_decoder::PixelFormat::RGB24 => (
                raw[i * 3] as u32,
                raw[i * 3 + 1] as u32,
                raw[i * 3 + 2] as u32,
            ),
            jpeg_decoder::PixelFormat::CMYK32 => {
                let k = raw[i * 4 + 3] as u32;
                let f = |c: u8| c as u32 * k / 255;
                (f(raw[i * 4]), f(raw[i * 4 + 1]), f(raw[i * 4 + 2]))
            }
            _ => (0, 0, 0),
        }
    };

    let side = ((w.min(h) as f32) * crop.clamp(0.1, 1.0)).max(1.0);
    let x0 = (w as f32 - side) / 2.0;
    let y0 = (h as f32 - side) / 2.0;
    let step = side / size as f32;

    let mut px = Vec::with_capacity(size * size);
    for dy in 0..size {
        let sy0 = y0 + dy as f32 * step;
        let (ya, yb) = (
            sy0.floor() as usize,
            ((sy0 + step).ceil() as usize)
                .min(h)
                .max(sy0.floor() as usize + 1),
        );
        for dx in 0..size {
            let sx0 = x0 + dx as f32 * step;
            let (xa, xb) = (
                sx0.floor() as usize,
                ((sx0 + step).ceil() as usize)
                    .min(w)
                    .max(sx0.floor() as usize + 1),
            );
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            for yy in ya.min(h - 1)..yb.min(h) {
                for xx in xa.min(w - 1)..xb.min(w) {
                    let (pr, pg, pb) = rgb(xx, yy);
                    r += pr;
                    g += pg;
                    b += pb;
                    n += 1;
                }
            }
            let n = n.max(1);
            px.push(0xFF00_0000 | ((r / n) << 16) | ((g / n) << 8) | (b / n));
        }
    }
    Ok(Image {
        w: size,
        h: size,
        px,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_and_scales_fixture() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/art.jpg"
        ))
        .unwrap();
        let img = decode_square(&bytes, 64, 1.0).unwrap();
        assert_eq!((img.w, img.h, img.px.len()), (64, 64, 64 * 64));
        // Fixture is a gradient: red grows to the right, green grows downward.
        let red = |x: usize, y: usize| (img.px[y * 64 + x] >> 16) & 255;
        let green = |x: usize, y: usize| (img.px[y * 64 + x] >> 8) & 255;
        assert!(red(60, 32) > red(3, 32) + 40);
        assert!(green(32, 60) > green(32, 3) + 40);
        assert!(img.px.iter().all(|p| p >> 24 == 0xFF));
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode_square(b"not a jpeg", 32, 1.0).is_err());
    }
}
