use image::{DynamicImage, ImageReader, Rgba, RgbaImage};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "usage: pixdiff <expected> <actual> [--diff <png>]";

struct Args {
    expected: PathBuf,
    actual: PathBuf,
    diff: Option<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let mut positional = Vec::new();
    let mut diff = None;
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--diff" => {
                let path = iter
                    .next()
                    .ok_or_else(|| "--diff needs a path".to_string())?;
                diff = Some(PathBuf::from(path));
            }
            "--help" | "-h" => return Err(USAGE.to_string()),
            other if other.starts_with('-') => {
                return Err(format!("unknown option {other}\n{USAGE}"));
            }
            other => positional.push(PathBuf::from(other)),
        }
    }
    if positional.len() != 2 {
        return Err(USAGE.to_string());
    }
    Ok(Args {
        expected: positional.remove(0),
        actual: positional.remove(0),
        diff,
    })
}

fn load(path: &Path) -> Result<DynamicImage, String> {
    ImageReader::open(path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?
        .with_guessed_format()
        .map_err(|e| format!("cannot identify format of {}: {e}", path.display()))?
        .decode()
        .map_err(|e| format!("cannot decode {}: {e}", path.display()))
}

struct Metrics {
    differing_pixels: u64,
    total_pixels: u64,
    bbox: Option<(u32, u32, u32, u32)>,
    max_channel_delta: u8,
}

fn compare_rgba(expected: &RgbaImage, actual: &RgbaImage) -> Metrics {
    let (width, height) = expected.dimensions();
    let expected_bytes = expected.as_raw();
    let actual_bytes = actual.as_raw();
    let mut differing_pixels = 0u64;
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut max_channel_delta = 0u8;

    for y in 0..height {
        for x in 0..width {
            let offset = ((y * width + x) * 4) as usize;
            let a = &expected_bytes[offset..offset + 4];
            let b = &actual_bytes[offset..offset + 4];
            if a == b {
                continue;
            }
            differing_pixels += 1;
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
            for channel in 0..4 {
                let delta = a[channel].abs_diff(b[channel]);
                max_channel_delta = max_channel_delta.max(delta);
            }
        }
    }

    let bbox = if differing_pixels > 0 {
        Some((min_x, min_y, max_x - min_x + 1, max_y - min_y + 1))
    } else {
        None
    };
    Metrics {
        differing_pixels,
        total_pixels: u64::from(width) * u64::from(height),
        bbox,
        max_channel_delta,
    }
}

fn write_diff_image(
    expected: &DynamicImage,
    actual: &DynamicImage,
    path: &Path,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let expected_rgba = expected.to_rgba8();
    let actual_rgba = actual.to_rgba8();
    let (ew, eh) = expected_rgba.dimensions();
    let (aw, ah) = actual_rgba.dimensions();
    let image = if (ew, eh) == (aw, ah) {
        let mut diff = RgbaImage::new(ew, eh);
        for y in 0..eh {
            for x in 0..ew {
                let left = expected_rgba.get_pixel(x, y);
                let right = actual_rgba.get_pixel(x, y);
                let pixel = if left == right {
                    Rgba([left[0] / 4, left[1] / 4, left[2] / 4, 255])
                } else {
                    Rgba([255, 0, 255, 255])
                };
                diff.put_pixel(x, y, pixel);
            }
        }
        diff
    } else {
        // Dimension mismatch: show both images side by side on a dark canvas.
        let gap = 4u32;
        let mut canvas = RgbaImage::from_pixel(ew + gap + aw, eh.max(ah), Rgba([32, 32, 32, 255]));
        image::imageops::overlay(&mut canvas, &expected_rgba, 0, 0);
        image::imageops::overlay(&mut canvas, &actual_rgba, i64::from(ew + gap), 0);
        canvas
    };
    image
        .save(path)
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn default_diff_path(actual: &Path) -> PathBuf {
    let mut name = actual
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".diff.png");
    actual.with_file_name(name)
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };

    let expected = match load(&args.expected) {
        Ok(image) => image,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(2);
        }
    };
    let actual = match load(&args.actual) {
        Ok(image) => image,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(2);
        }
    };
    let diff_path = args
        .diff
        .clone()
        .unwrap_or_else(|| default_diff_path(&args.actual));

    let (ew, eh) = (expected.width(), expected.height());
    let (aw, ah) = (actual.width(), actual.height());
    if (ew, eh) != (aw, ah) {
        eprintln!("FAIL dimension_mismatch expected={ew}x{eh} actual={aw}x{ah}");
        match write_diff_image(&expected, &actual, &diff_path) {
            Ok(()) => eprintln!("diff_image={}", diff_path.display()),
            Err(message) => eprintln!("error: {message}"),
        }
        return ExitCode::from(2);
    }

    let expected_rgba = expected.to_rgba8();
    let actual_rgba = actual.to_rgba8();
    let metrics = compare_rgba(&expected_rgba, &actual_rgba);
    if metrics.differing_pixels == 0 {
        println!(
            "PASS differing_pixels=0 total_pixels={} dimensions={ew}x{eh}",
            metrics.total_pixels
        );
        return ExitCode::SUCCESS;
    }

    let (x, y, w, h) = metrics.bbox.expect("differing pixels imply a bounding box");
    match write_diff_image(&expected, &actual, &diff_path) {
        Ok(()) => {}
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(2);
        }
    }
    eprintln!(
        "FAIL differing_pixels={} total_pixels={} bbox={x},{y},{w},{h} max_channel_delta={} diff_image={}",
        metrics.differing_pixels,
        metrics.total_pixels,
        metrics.max_channel_delta,
        diff_path.display()
    );
    ExitCode::from(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(pixels: &[[u8; 4]]) -> RgbaImage {
        RgbaImage::from_vec(2, 2, pixels.iter().flatten().copied().collect()).unwrap()
    }

    #[test]
    fn identical_images_pass_with_zero_pixels() {
        let image = rgba(&[
            [1, 2, 3, 255],
            [4, 5, 6, 255],
            [7, 8, 9, 255],
            [10, 11, 12, 0],
        ]);
        let metrics = compare_rgba(&image, &image);
        assert_eq!(metrics.differing_pixels, 0);
        assert_eq!(metrics.total_pixels, 4);
        assert!(metrics.bbox.is_none());
        assert_eq!(metrics.max_channel_delta, 0);
    }

    #[test]
    fn one_changed_pixel_reports_bbox_and_delta() {
        let expected = rgba(&[
            [1, 2, 3, 255],
            [4, 5, 6, 255],
            [7, 8, 9, 255],
            [10, 11, 12, 0],
        ]);
        let actual = rgba(&[
            [1, 2, 3, 255],
            [4, 5, 6, 255],
            [7, 8, 9, 255],
            [10, 200, 12, 0],
        ]);
        let metrics = compare_rgba(&expected, &actual);
        assert_eq!(metrics.differing_pixels, 1);
        assert_eq!(metrics.bbox, Some((1, 1, 1, 1)));
        assert_eq!(metrics.max_channel_delta, 189);
    }

    #[test]
    fn alpha_difference_counts_as_a_differing_pixel() {
        let expected = rgba(&[[1, 2, 3, 255], [0; 4], [0; 4], [0; 4]]);
        let actual = rgba(&[[1, 2, 3, 254], [0; 4], [0; 4], [0; 4]]);
        let metrics = compare_rgba(&expected, &actual);
        assert_eq!(metrics.differing_pixels, 1);
        assert_eq!(metrics.bbox, Some((0, 0, 1, 1)));
        assert_eq!(metrics.max_channel_delta, 1);
    }
}
