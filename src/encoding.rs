//! The encodings of text files: telling them apart, and writing a file back in its own.
//!
//! Every encoding here maps the bytes it reads to exactly one text and back, so a file that is
//! saved without changes keeps its bytes.

use crate::open_problem;
use encoding_rs::{ISO_8859_2, WINDOWS_1250};
use std::path::Path;
use std::{fmt, fs};

const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];
const UTF16_LE_BOM: &[u8] = &[0xFF, 0xFE];
const UTF16_BE_BOM: &[u8] = &[0xFE, 0xFF];

/// How much of a file is looked at to recognize UTF-16 that does not say what it is.
const UTF16_SAMPLE: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Charset {
    #[default]
    Utf8,
    Utf16Le,
    Utf16Be,
    Windows1250,
    Iso8859_2,
}

/// How the text of a file is stored in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Encoding {
    charset: Charset,
    /// The file starts with a byte order mark, which is not part of its text.
    bom: bool,
}

impl fmt::Display for Encoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.charset {
            Charset::Utf8 => "UTF-8",
            Charset::Utf16Le => "UTF-16 LE",
            Charset::Utf16Be => "UTF-16 BE",
            Charset::Windows1250 => "Windows-1250",
            Charset::Iso8859_2 => "ISO-8859-2",
        })?;
        f.write_str(if self.bom { " BOM" } else { "" })
    }
}

/// A character that the encoding of a file does not have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EncodeError {
    character: char,
    encoding: Encoding,
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&t!(
            "app.error.cannot_encode",
            character = self.character,
            encoding = self.encoding
        ))
    }
}

impl std::error::Error for EncodeError {}

impl Encoding {
    const fn plain(charset: Charset) -> Self {
        Self {
            charset,
            bom: false,
        }
    }

    fn mark(self) -> &'static [u8] {
        match self.charset {
            _ if !self.bom => &[],
            Charset::Utf8 => UTF8_BOM,
            Charset::Utf16Le => UTF16_LE_BOM,
            Charset::Utf16Be => UTF16_BE_BOM,
            Charset::Windows1250 | Charset::Iso8859_2 => &[],
        }
    }

    /// The text of the bytes, or nothing when they are not text in this encoding.
    fn decode(self, bytes: &[u8]) -> Option<String> {
        let bytes = bytes.strip_prefix(self.mark())?;
        let text = match self.charset {
            Charset::Utf8 => std::str::from_utf8(bytes).ok()?.to_owned(),
            Charset::Utf16Le => decode_utf16(bytes, u16::from_le_bytes)?,
            Charset::Utf16Be => decode_utf16(bytes, u16::from_be_bytes)?,
            Charset::Windows1250 => WINDOWS_1250
                .decode_without_bom_handling_and_without_replacement(bytes)?
                .into_owned(),
            Charset::Iso8859_2 => ISO_8859_2
                .decode_without_bom_handling_and_without_replacement(bytes)?
                .into_owned(),
        };
        (!text.contains('\0')).then_some(text)
    }

    /// The bytes of a file with this text.
    ///
    /// # Errors
    ///
    /// Fails when the encoding lacks a character of the text, rather than replace it.
    pub fn encode(self, text: &str) -> Result<Vec<u8>, EncodeError> {
        let mut bytes = self.mark().to_vec();
        match self.charset {
            Charset::Utf8 => bytes.extend(text.as_bytes()),
            Charset::Utf16Le => bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes)),
            Charset::Utf16Be => bytes.extend(text.encode_utf16().flat_map(u16::to_be_bytes)),
            Charset::Windows1250 => bytes.extend(self.encode_with(WINDOWS_1250, text)?),
            Charset::Iso8859_2 => bytes.extend(self.encode_with(ISO_8859_2, text)?),
        }
        Ok(bytes)
    }

    fn encode_with(
        self,
        codec: &'static encoding_rs::Encoding,
        text: &str,
    ) -> Result<Vec<u8>, EncodeError> {
        let (bytes, _, replaced) = codec.encode(text);
        if !replaced {
            return Ok(bytes.into_owned());
        }
        let missing = text
            .chars()
            .find(|character| codec.encode(character.encode_utf8(&mut [0; 4])).2);
        Err(EncodeError {
            character: missing.unwrap_or(char::REPLACEMENT_CHARACTER),
            encoding: self,
        })
    }
}

fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> Option<String> {
    let (pairs, rest) = bytes.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    char::decode_utf16(pairs.iter().map(|pair| unit(*pair)))
        .collect::<Result<String, _>>()
        .ok()
}

/// The text of a file and the encoding it is in.
///
/// # Errors
///
/// Says whether the file is not text at all, or text in an encoding the editor does not know.
pub(crate) fn decode(bytes: &[u8]) -> Result<(String, Encoding), open_problem::Kind> {
    if let Some(known) = decode_known(bytes) {
        return known;
    }
    let charset = if has_undefined(bytes) {
        return Err(open_problem::Kind::UnknownEncoding);
    } else if looks_like_iso_8859_2(bytes) {
        Charset::Iso8859_2
    } else {
        Charset::Windows1250
    };
    let encoding = Encoding::plain(charset);
    let text = encoding
        .decode(bytes)
        .ok_or(open_problem::Kind::UnknownEncoding)?;
    Ok((text, encoding))
}

/// As [`decode`], for another version of a text whose encoding is known: where the bytes do not
/// say, they are taken to be in `expected`.
///
/// # Errors
///
/// As [`decode`].
pub(crate) fn decode_like(
    bytes: &[u8],
    expected: Encoding,
) -> Result<(String, Encoding), open_problem::Kind> {
    if let Some(known) = decode_known(bytes) {
        return known;
    }
    match expected.charset {
        Charset::Windows1250 | Charset::Iso8859_2 => expected
            .decode(bytes)
            .map(|text| (text, expected))
            .ok_or(open_problem::Kind::UnknownEncoding),
        _ => decode(bytes),
    }
}

/// The text of another version of `file`, such as one from Git, in the encoding of the file where
/// the bytes do not say.
///
/// # Errors
///
/// As [`decode`].
pub(crate) fn decode_version(
    bytes: &[u8],
    file: &Path,
) -> Result<(String, Encoding), open_problem::Kind> {
    if let Some(known) = decode_known(bytes) {
        return known;
    }
    let current = fs::read(file).ok().and_then(|bytes| decode(&bytes).ok());
    match current {
        Some((_, encoding)) => decode_like(bytes, encoding),
        None => decode(bytes),
    }
}

/// What the bytes themselves decide: everything but the encodings of one byte per character.
fn decode_known(bytes: &[u8]) -> Option<Result<(String, Encoding), open_problem::Kind>> {
    let found = |encoding: Encoding, otherwise| {
        let text = encoding.decode(bytes).ok_or(otherwise);
        Some(text.map(|text| (text, encoding)))
    };
    for charset in [Charset::Utf8, Charset::Utf16Le, Charset::Utf16Be] {
        let marked = Encoding { charset, bom: true };
        if bytes.starts_with(marked.mark()) {
            return found(marked, open_problem::Kind::Binary);
        }
    }
    if bytes.contains(&0) {
        let encoding = unmarked_utf16(bytes);
        return encoding.map_or(Some(Err(open_problem::Kind::Binary)), |encoding| {
            found(encoding, open_problem::Kind::Binary)
        });
    }
    if std::str::from_utf8(bytes).is_ok() {
        return found(Encoding::default(), open_problem::Kind::Binary);
    }
    bytes
        .iter()
        .any(|byte| is_control(*byte))
        .then_some(Err(open_problem::Kind::Binary))
}

/// The text of plain UTF-8 without a copy, or the bytes back when they are not that.
///
/// # Errors
///
/// Returns the bytes that need [`decode`].
pub(crate) fn decode_plain(bytes: Vec<u8>) -> Result<String, Vec<u8>> {
    if bytes.starts_with(UTF8_BOM) || bytes.contains(&0) {
        return Err(bytes);
    }
    String::from_utf8(bytes).map_err(std::string::FromUtf8Error::into_bytes)
}

/// Whether a file that starts with these bytes is not text.
pub(crate) fn looks_binary(head: &[u8]) -> bool {
    if [UTF8_BOM, UTF16_LE_BOM, UTF16_BE_BOM]
        .iter()
        .any(|mark| head.starts_with(mark))
    {
        return false;
    }
    if head.contains(&0) {
        return unmarked_utf16(head).is_none();
    }
    // The last character may be cut in half.
    let is_utf8 =
        std::str::from_utf8(head).map_or_else(|error| error.error_len().is_none(), |_| true);
    !is_utf8 && head.iter().any(|byte| is_control(*byte))
}

/// UTF-16 without a byte order mark: about every other byte is zero, on one side only.
fn unmarked_utf16(bytes: &[u8]) -> Option<Encoding> {
    let sample = &bytes[..bytes.len().min(UTF16_SAMPLE)];
    let (pairs, _) = sample.as_chunks::<2>();
    let zeros = |side: usize| pairs.iter().filter(|pair| pair[side] == 0).count();
    let mostly = |zeros: usize| zeros * 2 >= pairs.len();
    let (charset, letters) = match (zeros(0), zeros(1)) {
        (0, high) if mostly(high) => (Charset::Utf16Le, 0),
        (high, 0) if mostly(high) => (Charset::Utf16Be, 1),
        _ => return None,
    };
    // Small numbers in a binary file have zeros too, but no text has their control characters.
    let binary = pairs
        .iter()
        .any(|pair| pair[1 - letters] == 0 && is_control(pair[letters]));
    (!binary).then_some(Encoding::plain(charset))
}

/// Control characters that text files do not have. Tabs, line ends, form feeds and the escape
/// of terminal colors are common in them.
fn is_control(byte: u8) -> bool {
    byte < 0x20 && !matches!(byte, b'\t' | b'\n' | b'\r' | 0x08 | 0x0C | 0x1B)
}

/// Bytes that mean nothing in Windows-1250, while in ISO-8859-2 they are control characters.
fn has_undefined(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .any(|byte| matches!(byte, 0x81 | 0x83 | 0x88 | 0x90 | 0x98))
}

/// Tells ISO-8859-2 from Windows-1250. They share most letters, and differ in bytes such as
/// those of `ą`, `ś`, `ź`, `š` and `ž`.
fn looks_like_iso_8859_2(bytes: &[u8]) -> bool {
    // Letters and quotes in Windows-1250, control characters in ISO-8859-2.
    if bytes.iter().any(|byte| matches!(byte, 0x80..=0x9F)) {
        return false;
    }
    let is_letter = |byte: Option<&u8>| {
        byte.is_some_and(|byte| byte.is_ascii_alphabetic() || matches!(byte, 0xC0..))
    };
    let (mut iso, mut windows) = (0_usize, 0_usize);
    let (mut czech, mut polish) = (0_usize, 0_usize);
    let mut same = 0_usize;
    for (at, byte) in bytes.iter().enumerate() {
        match byte {
            // ł, ż and ę against č, ě, ř and ů: the same in both encodings.
            0xB3 | 0xBF | 0xEA => polish += 1,
            0xE8 | 0xEC | 0xF8 | 0xF9 => czech += 1,
            _ => {}
        }
        let in_word = is_letter(at.checked_sub(1).and_then(|before| bytes.get(before)))
            || is_letter(bytes.get(at + 1));
        match byte {
            // Ą Ś Š Ť Ź Ž, ą ľ ś ť ź: signs in Windows-1250, or a capital Ľ for ź.
            0xA1 | 0xA6 | 0xA9 | 0xAB | 0xAC | 0xAE | 0xB1 | 0xB5 | 0xB6 | 0xBB | 0xBC => {
                if in_word {
                    iso += 1;
                } else {
                    windows += 1;
                }
            }
            // ž against ľ: Slovak in Windows-1250 would have the letters looked for above.
            0xBE if in_word => {
                iso += 1;
                czech += 1;
            }
            // Ą against Ľ.
            0xA5 if in_word => windows += 1,
            // ą against š.
            0xB9 if in_word => same += 1,
            _ => {}
        }
    }
    if czech > polish {
        iso += same;
    } else {
        windows += same;
    }
    iso > windows
}

#[cfg(test)]
mod tests {
    use super::*;

    const POLISH: &str = "Zażółć gęślą jaźń\nPójdźże, kiń tę chmurność w głąb flaszy\n";
    const CZECH: &str = "Příliš žluťoučký kůň úpěl ďábelské ódy\n";

    fn encoding(charset: Charset, bom: bool) -> Encoding {
        Encoding { charset, bom }
    }

    #[test]
    fn every_encoding_is_recognized_and_written_back_byte_for_byte() {
        for (encoding, name) in [
            (encoding(Charset::Utf8, false), "UTF-8"),
            (encoding(Charset::Utf8, true), "UTF-8 BOM"),
            (encoding(Charset::Utf16Le, true), "UTF-16 LE BOM"),
            (encoding(Charset::Utf16Be, true), "UTF-16 BE BOM"),
            (encoding(Charset::Utf16Le, false), "UTF-16 LE"),
            (encoding(Charset::Utf16Be, false), "UTF-16 BE"),
            (encoding(Charset::Windows1250, false), "Windows-1250"),
            (encoding(Charset::Iso8859_2, false), "ISO-8859-2"),
        ] {
            for text in [POLISH, CZECH] {
                let bytes = encoding.encode(text).expect("characters it has");
                let decoded = decode(&bytes);
                assert_eq!(decoded, Ok((text.to_owned(), encoding)), "{name}");
                assert_eq!(encoding.to_string(), name);
            }
        }
    }

    #[test]
    fn bytes_of_one_byte_encodings_survive_whatever_they_are() {
        let bytes: Vec<u8> = (1..=u8::MAX).collect();
        for charset in [Charset::Windows1250, Charset::Iso8859_2] {
            let encoding = Encoding::plain(charset);
            let text = encoding.decode(&bytes).expect("every byte has a character");
            assert_eq!(encoding.encode(&text).as_deref(), Ok(bytes.as_slice()));
        }
    }

    #[test]
    fn signs_beside_words_are_not_taken_for_letters() {
        // "10 € © 2026 Łódź" has a euro sign; "© 2026 Żółw" tells by the sign alone.
        for text in ["10 € © 2026 Łódź", "© 2026 Żółw", "mają"] {
            let windows = Encoding::plain(Charset::Windows1250);
            let bytes = windows.encode(text).expect("characters it has");
            assert_eq!(decode(&bytes), Ok((text.to_owned(), windows)));
        }
    }

    #[test]
    fn a_character_the_encoding_lacks_is_refused() {
        for charset in [Charset::Windows1250, Charset::Iso8859_2] {
            let error = Encoding::plain(charset).encode("ąж🦀").expect_err("no ж");
            assert_eq!(error.character, 'ж');
        }
        let marked = encoding(Charset::Utf16Le, true);
        assert!(marked.encode("ж🦀").is_ok());
    }

    #[test]
    fn binary_data_and_unknown_encodings_do_not_pass_for_text() {
        use open_problem::Kind;
        let numbers: Vec<u8> = (0..100_u16).flat_map(u16::to_le_bytes).collect();
        for (bytes, kind) in [
            (&b"\x7FELF\x02\x01\x00\x00"[..], Kind::Binary),
            (&numbers, Kind::Binary),
            (b"\x01\x02\xFF\xFE\x03", Kind::Binary),
            // Half a character, and half of a surrogate pair.
            (b"\xFF\xFEa\x00b", Kind::Binary),
            (b"\xFF\xFE\x00\xD8", Kind::Binary),
            // "日本" in Shift JIS and "Привет" with a byte Windows-1250 does not have.
            (b"\x93\xFA\x96\x7B\x81\x42", Kind::UnknownEncoding),
        ] {
            assert_eq!(decode(bytes), Err(kind), "{bytes:?}");
            let marked = bytes.starts_with(UTF16_LE_BOM);
            assert_eq!(looks_binary(bytes), kind == Kind::Binary && !marked);
        }
    }

    #[test]
    fn another_version_is_read_in_the_encoding_of_the_file() {
        let iso = Encoding::plain(Charset::Iso8859_2);
        // On its own, "š" in ISO-8859-2 reads as "ą" in Windows-1250.
        let bytes = iso.encode("myš").expect("characters it has");
        assert_eq!(decode(&bytes).map(|(text, _)| text), Ok("myą".to_owned()));
        assert_eq!(decode_like(&bytes, iso), Ok(("myš".to_owned(), iso)));
        assert_eq!(
            decode_like("myš".as_bytes(), iso),
            Ok(("myš".to_owned(), Encoding::default()))
        );
    }

    #[test]
    fn an_empty_file_is_utf8() {
        assert_eq!(decode(b""), Ok((String::new(), Encoding::default())));
    }
}
