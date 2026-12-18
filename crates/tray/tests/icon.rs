//! The menu bar mark: the Terra disc cut by a T.

use terramold_tray::icon::mark;

fn alpha(pixels: &[u8], size: u32, x: f32, y: f32) -> u8 {
    // Coordinates on the mark's 40 unit grid.
    let px = (x / 40.0 * size as f32) as u32;
    let py = (y / 40.0 * size as f32) as u32;
    pixels[((py * size + px) * 4 + 3) as usize]
}

#[test]
fn the_mark_is_a_disc_opened_by_a_t() {
    let size = 64;
    let pixels = mark(size);
    assert_eq!(pixels.len(), (size * size * 4) as usize);
    assert_eq!(alpha(&pixels, size, 20.0, 8.0), 255, "disc above the bar");
    assert_eq!(
        alpha(&pixels, size, 12.0, 28.0),
        255,
        "disc beside the stem"
    );
    assert_eq!(alpha(&pixels, size, 20.0, 13.75), 0, "the bar is cut");
    assert_eq!(alpha(&pixels, size, 20.0, 30.0), 0, "the stem is cut");
    assert_eq!(alpha(&pixels, size, 1.0, 1.0), 0, "outside the disc");
}

#[test]
fn the_mark_is_black_so_the_menu_bar_can_tint_it() {
    let pixels = mark(32);
    assert!(
        pixels
            .chunks(4)
            .all(|p| p[0] == 0 && p[1] == 0 && p[2] == 0)
    );
}
