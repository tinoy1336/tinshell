//! Pixel probes shared by the slice render tests.

use cairo::ImageSurface;

/// Read one ARGB pixel as `(red, green, blue, alpha)`.
pub(crate) fn surface_pixel(surface: &ImageSurface, x: i32, y: i32) -> (u8, u8, u8, u8) {
    let stride = surface.stride();
    let mut pixel = (0, 0, 0, 0);
    surface
        .with_data(|data| {
            let offset = (y * stride + x * 4) as usize;
            pixel = (
                data[offset + 2],
                data[offset + 1],
                data[offset],
                data[offset + 3],
            );
        })
        .unwrap();
    pixel
}

/// Count byte-different ARGB pixels between two surfaces of the same size.
pub(crate) fn differing_pixels(a: &[u8], b: &[u8]) -> usize {
    a.chunks_exact(4)
        .zip(b.chunks_exact(4))
        .filter(|(left, right)| left != right)
        .count()
}
