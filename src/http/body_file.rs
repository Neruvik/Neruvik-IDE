//! The body of a response as a file: it is streamed to disk while it arrives, so its size is
//! not limited by memory, and it is kept next to its history entry with an extension that
//! follows its `Content-Type`.

use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

/// The most of a body that is saved. A longer one is cut here, and the response says so.
pub const SAVE_LIMIT: u64 = 1024 * 1024 * 1024;

/// How much of the start of a body stays in memory, for the scripts, the captures and the view.
pub const MEMORY_LIMIT: usize = 4 * 1024 * 1024;

/// The largest text body that `content.text` of the HAR file holds as well.
pub const HAR_TEXT_LIMIT: u64 = 256 * 1024;

/// The largest body the response view lays out whole; a larger one shows its start.
pub const FULL_VIEW_LIMIT: u64 = 256 * 1024;

/// How much of the start of a large body the view shows.
pub const PREVIEW_LIMIT: usize = 64 * 1024;

/// Where a body is written while it arrives, below the data folder.
pub const SPOOL_DIR: &str = "http/spool";

/// Where the body of a request that is not logged is kept, below the data folder.
pub const LAST_DIR: &str = "http/last";

/// The name of the file that holds the body in the folder of an exchange, without extension.
pub const STEM: &str = "response";

/// A body that was streamed to a file that is not in its place yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    pub path: PathBuf,
    /// How many bytes were written.
    pub size: u64,
    /// The body was longer than the limit and was cut.
    pub limit_hit: bool,
}

/// What the response view needs to know about the file of a body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    /// The file, relative to the project.
    pub file: PathBuf,
    pub size: u64,
    pub mime: String,
    pub kind: Kind,
    /// The view shows only the start of the body.
    pub preview_only: bool,
    /// The body was cut at [`SAVE_LIMIT`].
    pub limit_hit: bool,
}

/// What a body is, by its `Content-Type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    /// PNG, JPEG, GIF or WebP.
    Image,
    Binary,
}

/// `(media type, extension)` of the types with a name of their own.
const TYPES: &[(&str, &str)] = &[
    ("application/json", "json"),
    ("application/xml", "xml"),
    ("text/xml", "xml"),
    ("text/html", "html"),
    ("application/xhtml+xml", "html"),
    ("text/plain", "txt"),
    ("text/css", "css"),
    ("text/csv", "csv"),
    ("text/markdown", "md"),
    ("text/javascript", "js"),
    ("application/javascript", "js"),
    ("application/yaml", "yaml"),
    ("application/x-yaml", "yaml"),
    ("text/yaml", "yaml"),
    ("application/toml", "toml"),
    ("image/png", "png"),
    ("image/jpeg", "jpg"),
    ("image/gif", "gif"),
    ("image/webp", "webp"),
    ("image/svg+xml", "svg"),
    ("application/pdf", "pdf"),
    ("application/zip", "zip"),
    ("application/gzip", "gz"),
];

/// The media type of a `Content-Type` value, lower case, without its parameters.
pub fn media_type(content_type: Option<&str>) -> String {
    content_type
        .and_then(|value| value.split(';').next())
        .map_or_else(String::new, |kind| kind.trim().to_ascii_lowercase())
}

/// The extension a body is saved with: `.bin` when its type is unknown.
pub fn extension(content_type: Option<&str>) -> &'static str {
    let kind = media_type(content_type);
    if let Some((_, extension)) = TYPES.iter().find(|(known, _)| *known == kind) {
        return extension;
    }
    if kind.ends_with("+json") {
        "json"
    } else if kind.ends_with("+xml") {
        "xml"
    } else if kind.starts_with("text/") {
        "txt"
    } else {
        "bin"
    }
}

/// What a body is: an image, text, or something that is shown as a file only.
pub fn kind(content_type: Option<&str>, head: &[u8]) -> Kind {
    let media = media_type(content_type);
    if matches!(
        media.as_str(),
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    ) {
        return Kind::Image;
    }
    let text_type = media.starts_with("text/")
        || media.ends_with("json")
        || media.ends_with("xml")
        || media.ends_with("javascript")
        || media.ends_with("yaml")
        || media.ends_with("toml");
    // Without a type, or with an unknown one, the content decides.
    let unknown = media.is_empty() || media == "application/octet-stream";
    let text = text_type || (unknown && looks_like_text(head));
    if text { Kind::Text } else { Kind::Binary }
}

fn looks_like_text(head: &[u8]) -> bool {
    let sample = &head[..head.len().min(8192)];
    // A multi-byte character cut at the end of the sample is not an error.
    let valid = match std::str::from_utf8(sample) {
        Ok(_) => true,
        Err(error) => error.error_len().is_none(),
    };
    valid && !sample.contains(&0)
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Streams `reader` into a new file in `spool` and keeps the first `memory` bytes. At most
/// `limit` bytes are written; when more is coming, [`Stored::limit_hit`] says so.
///
/// # Errors
///
/// Fails when the folder or the file cannot be written, or the reader fails.
pub fn receive(
    mut reader: impl Read,
    spool: &Path,
    (memory, limit): (usize, u64),
) -> io::Result<(Vec<u8>, Stored)> {
    fs::create_dir_all(spool)?;
    let number = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = spool.join(format!("response-{}-{number}.part", std::process::id()));
    let mut out = BufWriter::new(File::create(&path)?);
    let mut head = Vec::new();
    let mut size = 0_u64;
    let mut limit_hit = false;
    let mut buffer = vec![0_u8; 64 * 1024];
    let result = loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break Ok(()),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => break Err(error),
        };
        let room = limit.saturating_sub(size);
        let take = usize::try_from(room).map_or(read, |room| room.min(read));
        if let Err(error) = out.write_all(&buffer[..take]) {
            break Err(error);
        }
        let kept = memory.saturating_sub(head.len()).min(take);
        head.extend_from_slice(&buffer[..kept]);
        size += take as u64;
        if take < read {
            limit_hit = true;
            break Ok(());
        }
    };
    let flushed = out.flush();
    drop(out);
    if let Err(error) = result.and(flushed) {
        let _ = fs::remove_file(&path);
        return Err(error);
    }
    Ok((
        head,
        Stored {
            path,
            size,
            limit_hit,
        },
    ))
}

/// Moves a stored body to `folder/response.<extension>`; the path it has now.
///
/// # Errors
///
/// Fails when the file can be neither moved nor copied.
pub fn place(stored: &Stored, folder: &Path, extension: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let target = folder.join(format!("{STEM}.{extension}"));
    if fs::rename(&stored.path, &target).is_err() {
        // Another file system: copy, then drop the original.
        fs::copy(&stored.path, &target)?;
        let _ = fs::remove_file(&stored.path);
    }
    Ok(target)
}

/// The first `limit` bytes of a text file, cut after a whole line and not inside a character.
///
/// # Errors
///
/// Fails when the file cannot be read.
pub fn read_start(path: &Path, limit: u64) -> io::Result<String> {
    let mut data = Vec::new();
    File::open(path)?.take(limit).read_to_end(&mut data)?;
    if let Some(line) = data.iter().rposition(|byte| *byte == b'\n') {
        data.truncate(line + 1);
    }
    Ok(String::from_utf8_lossy(&data).into_owned())
}

/// `812 B`, `4.1 KB`, `8.4 MB`, `1.2 GB`.
pub fn size_text(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    #[expect(clippy::cast_precision_loss, reason = "a size shown with one decimal")]
    let size = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if size < KB * KB {
        format!("{:.1} KB", size / KB)
    } else if size < KB * KB * KB {
        format!("{:.1} MB", size / (KB * KB))
    } else {
        format!("{:.1} GB", size / (KB * KB * KB))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extension_follows_the_content_type() {
        let of = |kind: &str| extension(Some(kind));
        assert_eq!(of("application/json; charset=utf-8"), "json");
        assert_eq!(of("application/problem+json"), "json");
        assert_eq!(of("application/atom+xml"), "xml");
        assert_eq!(of("TEXT/HTML"), "html");
        assert_eq!(of("image/jpeg"), "jpg");
        assert_eq!(of("text/x-unknown"), "txt");
        assert_eq!(of("application/x-unknown"), "bin");
        assert_eq!(extension(None), "bin");
    }

    #[test]
    fn a_body_is_text_an_image_or_a_file() {
        assert_eq!(kind(Some("application/json"), b"{}"), Kind::Text);
        assert_eq!(kind(Some("image/webp"), b"RIFF"), Kind::Image);
        assert_eq!(kind(Some("application/zip"), b"PK"), Kind::Binary);
        assert_eq!(kind(None, b"plain words"), Kind::Text);
        assert_eq!(kind(None, &[0, 1, 2]), Kind::Binary);
        assert_eq!(
            kind(Some("application/octet-stream"), "zażółć".as_bytes()),
            Kind::Text
        );
    }

    #[test]
    fn a_body_is_streamed_to_a_file_and_its_start_is_kept() {
        let spool = tempfile::tempdir().expect("a folder");
        let data: Vec<u8> = (0..100_000_u32).map(|n| (n % 251) as u8).collect();
        let (head, stored) =
            receive(data.as_slice(), spool.path(), (1000, 1 << 30)).expect("a stored body");
        assert_eq!(head, data[..1000]);
        assert_eq!((stored.size, stored.limit_hit), (100_000, false));
        assert_eq!(fs::read(&stored.path).expect("the file"), data);
        let target = tempfile::tempdir().expect("a folder");
        let placed = place(&stored, &target.path().join("entry"), "bin").expect("moved");
        assert!(placed.ends_with("entry/response.bin"));
        assert!(!stored.path.exists());
        assert_eq!(fs::read(placed).expect("the file"), data);
    }

    #[test]
    fn a_body_over_the_limit_is_cut_and_says_so() {
        let spool = tempfile::tempdir().expect("a folder");
        let data = vec![7_u8; 10_000];
        let (_, stored) = receive(data.as_slice(), spool.path(), (10, 4096)).expect("stored");
        assert_eq!((stored.size, stored.limit_hit), (4096, true));
        assert_eq!(fs::metadata(&stored.path).expect("a file").len(), 4096);
    }

    #[test]
    fn sizes_read_in_the_unit_that_fits() {
        assert_eq!(size_text(812), "812 B");
        assert_eq!(size_text(4200), "4.1 KB");
        assert_eq!(size_text(8_808_038), "8.4 MB");
        assert_eq!(size_text(1 << 30), "1.0 GB");
    }
}
