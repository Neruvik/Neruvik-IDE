//! Content-Length framing shared by the VSIX adapter and native plugins.
use serde::Serialize;
use std::io::{self, BufRead, Read, Write};

const MAX_HEADER: usize = 128;
pub const MAX_BODY: usize = 32 * 1024 * 1024;

/// EOF before a header is a clean transport close.
///
/// # Errors
/// Rejects incomplete, malformed or oversized frames before allocating their body.
pub fn read(input: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    if input.fill_buf()?.is_empty() {
        return Ok(None);
    }
    let mut header = Vec::new();
    (&mut *input)
        .take(MAX_HEADER as u64)
        .read_until(b'\n', &mut header)?;
    let length = std::str::from_utf8(&header)
        .ok()
        .and_then(|line| line.strip_suffix("\r\n"))
        .and_then(|line| line.split_once(": "))
        .filter(|(name, len)| {
            name.eq_ignore_ascii_case("Content-Length")
                && !len.is_empty()
                && len.bytes().all(|byte| byte.is_ascii_digit())
        })
        .and_then(|(_, len)| len.parse::<usize>().ok())
        .filter(|len| (1..=MAX_BODY).contains(len))
        .ok_or_else(|| invalid("invalid Content-Length"))?;
    let mut separator = [0; 2];
    input.read_exact(&mut separator)?;
    if separator != *b"\r\n" {
        return Err(invalid("invalid frame header separator"));
    }
    let mut body = vec![0; length];
    input.read_exact(&mut body)?;
    Ok(Some(body))
}

struct Body(Vec<u8>);

impl Write for Body {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > MAX_BODY - self.0.len() {
            return Err(invalid("frame body exceeds the limit"));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// # Errors
/// Rejects an oversized body without writing a partial frame to stdout.
pub fn write(output: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let mut body = Body(Vec::new());
    serde_json::to_writer(&mut body, value).map_err(|error| {
        if error.is_io() {
            invalid("frame body exceeds the limit")
        } else {
            invalid("invalid frame body")
        }
    })?;
    write_body(output, &body.0)
}

/// Writes an already serialized body using the same bounds as a native JSON message.
///
/// # Errors
/// Returns an error if the body is empty, oversized, or cannot be written.
pub fn write_body(output: &mut impl Write, body: &[u8]) -> io::Result<()> {
    if !(1..=MAX_BODY).contains(&body.len()) {
        return Err(invalid("invalid frame body length"));
    }
    write!(output, "Content-Length: {}\r\n\r\n", body.len())?;
    output.write_all(body)?;
    output.flush()
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;

    #[test]
    fn fragmented_headers_and_coalesced_multibyte_frames() -> io::Result<()> {
        let mut wire = Vec::new();
        write(&mut wire, &"żółć")?;
        write(&mut wire, &"🙂")?;
        assert!(wire.starts_with(b"Content-Length: 10\r\n\r\n"));
        let mut input = BufReader::with_capacity(1, wire.as_slice());
        assert_eq!(read(&mut input)?, Some("\"żółć\"".as_bytes().to_vec()));
        assert_eq!(read(&mut input)?, Some("\"🙂\"".as_bytes().to_vec()));
        assert_eq!(read(&mut input)?, None);
        Ok(())
    }

    #[test]
    fn rejects_invalid_lengths_headers_and_truncated_bodies() {
        for input in [
            "Content-Length: 33554433\r\n\r\n",
            "Content-Length: +2\r\n\r\n{}",
            "Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
            "Content-Length: 1\r\n\r\n",
            "Content-Length: 0\r\n\r\n",
        ] {
            assert!(read(&mut input.as_bytes()).is_err());
        }
        let oversized_header = format!("Content-Length: {}\r\n\r\n{{}}", "0".repeat(200));
        assert!(read(&mut oversized_header.as_bytes()).is_err());
    }
}
