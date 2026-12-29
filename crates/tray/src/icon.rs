//! The mark drawn for the menu bar: the Terra disc opened by a T.
//!
//! It is drawn in code, on the logo's 40 unit grid, so no image file has
//! to ship with the app. It is black on transparent: macOS tints such a
//! template image to suit a light or dark menu bar. The Windows taskbar
//! does not tint, so there the mark is painted in the brand orange.

/// How many samples per pixel side, to smooth the edges.
const SAMPLES: u32 = 4;

fn inside(x: f32, y: f32) -> bool {
    let (dx, dy) = (x - 20.0, y - 20.0);
    let disc = dx * dx + dy * dy <= 16.0 * 16.0;
    let bar = (12.0..=15.5).contains(&y);
    let stem = y >= 12.0 && (x - 20.0).abs() <= 1.75;
    disc && !bar && !stem
}

/// The mark as `size` by `size` black RGBA pixels.
pub fn mark(size: u32) -> Vec<u8> {
    painted(size, [0, 0, 0])
}

/// The mark as `size` by `size` RGBA pixels in one `color`.
pub fn painted(size: u32, color: [u8; 3]) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    let scale = 40.0 / size as f32;
    for py in 0..size {
        for px in 0..size {
            let mut hits = 0;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let x = (px as f32 + (sx as f32 + 0.5) / SAMPLES as f32) * scale;
                    let y = (py as f32 + (sy as f32 + 0.5) / SAMPLES as f32) * scale;
                    if inside(x, y) {
                        hits += 1;
                    }
                }
            }
            let alpha = (hits * 255 / (SAMPLES * SAMPLES)) as u8;
            pixels.extend_from_slice(&[color[0], color[1], color[2], alpha]);
        }
    }
    pixels
}
