//! Why a file could not be opened in the editor, in terms the editor can explain to a
//! person instead of a line of text in the status bar.

use std::{
    fmt, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A format that is not text, such as an archive or a document.
    Unsupported,
    /// Not text, though nothing in the name says what it is.
    Binary,
    /// Larger than the editor opens.
    TooLarge,
    /// Text in an encoding other than UTF-8.
    NotUtf8,
    /// The system refused to read it.
    Denied,
    /// It is not there any more.
    Missing,
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.title())
    }
}

impl std::error::Error for Kind {}

/// Extensions of files that are not text and that the editor does not preview.
const NOT_TEXT: &[&str] = &[
    "7z", "a", "aac", "avi", "bin", "bz2", "class", "dll", "dmg", "doc", "docx", "dylib", "eot",
    "exe", "flac", "gz", "iso", "jar", "m4a", "mkv", "mov", "mp3", "mp4", "o", "odt", "ogg", "otf",
    "pdf", "pkg", "ppt", "pptx", "psd", "rar", "so", "tar", "ttf", "wasm", "wav", "woff", "woff2",
    "xls", "xlsx", "xz", "zip",
];

impl Kind {
    pub fn title(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Unsupported => t!("problem.unsupported.title"),
            Self::Binary => t!("problem.binary.title"),
            Self::TooLarge => t!("problem.too_large.title"),
            Self::NotUtf8 => t!("problem.not_utf8.title"),
            Self::Denied => t!("problem.denied.title"),
            Self::Missing => t!("problem.missing.title"),
        }
    }

    pub fn description(self, limit: &str, size: &str) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Unsupported => t!("problem.unsupported.description"),
            Self::Binary => t!("problem.binary.description"),
            Self::TooLarge => t!("problem.too_large.description", size = size, limit = limit),
            Self::NotUtf8 => t!("problem.not_utf8.description"),
            Self::Denied => t!("problem.denied.description"),
            Self::Missing => t!("problem.missing.description"),
        }
    }

    /// A kind the file's name alone gives away, before anything is read.
    pub fn by_name(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        NOT_TEXT
            .contains(&extension.as_str())
            .then_some(Self::Unsupported)
    }

    /// What a failed read says. A kind the opening itself found travels inside the error.
    pub fn of_error(error: &io::Error) -> Option<Self> {
        if let Some(kind) = error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<Self>())
        {
            return Some(*kind);
        }
        match error.kind() {
            io::ErrorKind::NotFound => Some(Self::Missing),
            io::ErrorKind::PermissionDenied => Some(Self::Denied),
            _ => None,
        }
    }

    /// Text that is not UTF-8: a NUL byte near the start means binary data, anything else
    /// is another encoding.
    pub fn of_bytes(bytes: &[u8]) -> Self {
        if bytes.iter().take(8192).any(|byte| *byte == 0) {
            Self::Binary
        } else {
            Self::NotUtf8
        }
    }
}

/// A file the person asked for that the editor could not open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OpenProblem {
    pub path: PathBuf,
    pub kind: Kind,
    pub size: Option<u64>,
}

/// Sizes the way a person reads them: 12.4 MB, 84 KB.
pub(crate) fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_gives_away_formats_that_are_not_text() {
        assert_eq!(
            Kind::by_name(Path::new("logo.PSD")),
            Some(Kind::Unsupported)
        );
        assert_eq!(Kind::by_name(Path::new("a/b.zip")), Some(Kind::Unsupported));
        assert_eq!(Kind::by_name(Path::new("main.rs")), None);
        assert_eq!(Kind::by_name(Path::new("Makefile")), None);
    }

    #[test]
    fn read_errors_become_the_problem_a_person_can_act_on() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let error = std::fs::read(dir.path().join("gone.txt")).unwrap_err();
        assert_eq!(Kind::of_error(&error), Some(Kind::Missing));
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        assert_eq!(Kind::of_error(&denied), Some(Kind::Denied));
        assert_eq!(Kind::of_error(&io::Error::other("disk on fire")), None);
        Ok(())
    }

    #[test]
    fn bytes_that_are_not_utf8_are_binary_or_another_encoding() {
        assert_eq!(Kind::of_bytes(&[0xFF, 0, 1]), Kind::Binary);
        assert_eq!(Kind::of_bytes(&[b'z', 0xE4, b'b']), Kind::NotUtf8);
    }

    #[test]
    fn a_kind_travels_inside_an_io_error() {
        let error = io::Error::new(io::ErrorKind::InvalidData, Kind::TooLarge);
        assert_eq!(Kind::of_error(&error), Some(Kind::TooLarge));
    }

    #[test]
    fn sizes_read_like_a_file_manager_shows_them() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(84 * 1024), "84.0 KB");
        assert_eq!(human_size(13 * 1024 * 1024 + 400 * 1024), "13.4 MB");
    }
}
