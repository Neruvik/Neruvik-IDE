//! Pictures for the agent: screenshots pasted from the clipboard or picked from disk,
//! sent to Claude Code as image blocks of the user's message.

use base64::Engine as _;
use serde_json::{Value, json};
use std::{fs, io, path::Path};

/// The API takes images up to 5 MB; pasted screenshots are scaled down to fit.
const MAX_BYTES: usize = 5 * 1024 * 1024;

/// One picture attached to the next message.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub name: String,
    media_type: &'static str,
    data: Vec<u8>,
}

/// The media type of a picture file the agent can read, by its extension.
pub fn media_type(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

impl Image {
    /// Read a picture file.
    ///
    /// # Errors
    ///
    /// Fails for a file that is not a PNG, JPEG, GIF or WebP, is larger than 5 MB, or
    /// cannot be read.
    pub fn from_file(path: &Path) -> io::Result<Self> {
        let media_type = media_type(path)
            .ok_or_else(|| io::Error::other("agent przyjmuje obrazy PNG, JPEG, GIF i WebP"))?;
        let data = fs::read(path)?;
        if data.len() > MAX_BYTES {
            return Err(io::Error::other("obraz ma ponad 5 MB"));
        }
        Ok(Self {
            name: crate::name(path),
            media_type,
            data,
        })
    }

    /// The picture on the clipboard, as PNG; `None` when the clipboard holds none.
    ///
    /// # Errors
    ///
    /// Fails when the clipboard cannot be opened or the picture cannot be encoded.
    pub fn from_clipboard() -> Result<Option<Self>, String> {
        let mut clipboard = arboard::Clipboard::new().map_err(|error| error.to_string())?;
        let Ok(picture) = clipboard.get_image() else {
            return Ok(None);
        };
        let width = u32::try_from(picture.width).map_err(|error| error.to_string())?;
        let height = u32::try_from(picture.height).map_err(|error| error.to_string())?;
        let rgba = image::RgbaImage::from_raw(width, height, picture.bytes.into_owned())
            .ok_or_else(|| t!("images.error.incomplete").into_owned())?;
        Ok(Some(Self {
            name: format!("zrzut-{width}x{height}.png"),
            media_type: "image/png",
            data: png_within_limit(rgba)?,
        }))
    }

    /// The image block of a user message.
    fn block(&self) -> Value {
        json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": self.media_type,
                "data": base64::engine::general_purpose::STANDARD.encode(&self.data),
            }
        })
    }
}

/// Encode as PNG, halving the size until it fits the API's limit.
fn png_within_limit(mut rgba: image::RgbaImage) -> Result<Vec<u8>, String> {
    loop {
        let mut data = Vec::new();
        image::ImageEncoder::write_image(
            image::codecs::png::PngEncoder::new(&mut data),
            &rgba,
            rgba.width(),
            rgba.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|error| error.to_string())?;
        if data.len() <= MAX_BYTES || rgba.width() < 64 {
            return Ok(data);
        }
        rgba = image::imageops::resize(
            &rgba,
            rgba.width() / 2,
            (rgba.height() / 2).max(1),
            image::imageops::FilterType::Triangle,
        );
    }
}

/// A user message for Claude Code's `stream-json` input: the pictures, then the text.
pub fn user_message(text: &str, images: &[Image]) -> String {
    let mut content: Vec<Value> = images.iter().map(Image::block).collect();
    content.push(json!({"type": "text", "text": text}));
    let message = json!({"type": "user", "message": {"role": "user", "content": content}});
    format!("{message}\n")
}

/// Ctrl+V on Windows while the clipboard holds only a picture: egui sees no event then,
/// so the key is read from the system.
#[cfg(windows)]
pub fn paste_pressed(ctx: &egui::Context) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    // SAFETY: GetAsyncKeyState only reads the state of the key code it is given.
    let down = unsafe { GetAsyncKeyState(i32::from(b'V')) } < 0;
    let was_down = ctx.data_mut(|data| {
        let id = egui::Id::unique("neruvik-paste-key");
        let was = data.get_temp::<bool>(id).unwrap_or(false);
        data.insert_temp(id, down);
        was
    });
    down && !was_down && ctx.input(|input| input.modifiers.command)
}

#[cfg(not(windows))]
pub fn paste_pressed(_: &egui::Context) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_go_before_the_text_of_the_message() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("Ekran.PNG");
        fs::write(&path, [1_u8, 2, 3])?;
        let image = Image::from_file(&path)?;
        let message: Value =
            serde_json::from_str(&user_message("Co tu jest?", &[image])).expect("json");
        let content = &message["message"]["content"];
        assert_eq!(content[0]["source"]["media_type"], "image/png");
        assert_eq!(content[0]["source"]["data"], "AQID");
        assert_eq!(content[1]["text"], "Co tu jest?");
        assert!(Image::from_file(&temp.path().join("notes.txt")).is_err());
        Ok(())
    }

    #[test]
    fn a_large_picture_is_scaled_down_to_the_limit() -> Result<(), String> {
        // Noise compresses badly, so the first PNG is far over the limit.
        let noise = image::RgbaImage::from_fn(1800, 1800, |x, y| {
            let value = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).to_le_bytes();
            image::Rgba([value[0], value[1], value[2], 255])
        });
        let data = png_within_limit(noise)?;
        assert!(data.len() <= MAX_BYTES);
        Ok(())
    }
}
