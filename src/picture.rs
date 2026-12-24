//! Reading picture files to be shown: PNG, JPEG, GIF and `WebP`.

use egui::ColorImage;
use std::path::Path;

/// The longest side of a picture that is shown, in pixels; a larger one is scaled down.
const SIDE: u32 = 1600;

/// The picture in a file, scaled down if it is large, and its size in the file. Of a moving
/// picture this is the first frame. Decoding fails rather than take more than `memory` bytes.
///
/// # Errors
///
/// Fails when the file cannot be read, is not a picture, or needs more memory.
pub(crate) fn decode(path: &Path, memory: u64) -> Result<(ColorImage, [u32; 2]), String> {
    let mut reader = image::ImageReader::open(path)
        .and_then(image::ImageReader::with_guessed_format)
        .map_err(|error| error.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(memory);
    reader.limits(limits);
    let picture = reader.decode().map_err(|error| error.to_string())?;
    let size = [picture.width(), picture.height()];
    let picture = if size[0].max(size[1]) > SIDE {
        picture.thumbnail(SIDE, SIDE)
    } else {
        picture
    };
    let rgba = picture.to_rgba8();
    let shown = [rgba.width() as usize, rgba.height() as usize];
    Ok((
        ColorImage::from_rgba_unmultiplied(shown, rgba.as_raw()),
        size,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Frame, Rgba, RgbaImage};

    const MEMORY: u64 = 64 * 1024 * 1024;

    #[test]
    fn a_picture_is_decoded_and_scaled_down() {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("big.png");
        RgbaImage::from_pixel(2000, 1000, Rgba([10, 20, 30, 255]))
            .save(&path)
            .expect("a png");
        let (picture, size) = decode(&path, MEMORY).expect("a picture");
        assert_eq!(size, [2000, 1000]);
        assert_eq!(picture.resolution(), [1600, 800]);
        assert!(decode(&path, 1_000_000).is_err(), "it takes 8 MB");
        assert!(decode(&dir.path().join("missing.png"), MEMORY).is_err());
    }

    #[test]
    fn a_file_is_read_by_what_is_in_it() {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("logo.png");
        std::fs::write(&path, "no picture").expect("a file");
        assert!(decode(&path, MEMORY).is_err());
    }

    #[test]
    fn a_moving_picture_gives_its_first_frame() {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("demo.gif");
        let file = std::fs::File::create(&path).expect("a file");
        let mut encoder = image::codecs::gif::GifEncoder::new(file);
        for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
            let frame = Frame::new(RgbaImage::from_pixel(4, 2, Rgba(color)));
            encoder.encode_frame(frame).expect("a frame");
        }
        drop(encoder);
        let (picture, size) = decode(&path, MEMORY).expect("a picture");
        assert_eq!(size, [4, 2]);
        let [red, _, blue, _] = picture.pixels()[0].to_array();
        assert!(red > 200 && blue < 50, "{red} {blue}");
    }
}
