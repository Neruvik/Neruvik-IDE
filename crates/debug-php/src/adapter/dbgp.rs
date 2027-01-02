//! The packets of `DBGp`, the protocol of Xdebug: a length and XML one way, lines of text the
//! other.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use quick_xml::XmlVersion;
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::reader::Reader;
use std::borrow::Cow;
use std::fmt::Display;
use std::io::{self, BufRead, Read as _};

/// A packet that is longer is not read: something else than Xdebug has connected.
const LONGEST: u64 = 64 * 1024 * 1024;

/// An element of a packet, without the prefixes of names.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Element {
    pub name: String,
    attributes: Vec<(String, String)>,
    pub children: Vec<Element>,
    text: String,
}

impl Element {
    /// The element that the document consists of.
    pub(super) fn parse(document: &str) -> Option<Self> {
        let mut reader = Reader::from_str(document);
        let mut open: Vec<Self> = Vec::new();
        loop {
            let (done, text) = match reader.read_event().ok()? {
                Event::Start(tag) => {
                    open.push(Self::start(&tag));
                    continue;
                }
                Event::Empty(tag) => (Some(Self::start(&tag)), String::new()),
                Event::End(_) => (open.pop(), String::new()),
                Event::Text(text) => (None, text.xml10_content().into_owned()),
                Event::CData(text) => (None, text.xml10_content().into_owned()),
                Event::GeneralRef(reference) => (None, resolved(&reference)),
                Event::Eof => return None,
                _ => continue,
            };
            match (open.last_mut(), done) {
                (Some(parent), Some(done)) => parent.children.push(done),
                (Some(parent), None) => parent.text.push_str(&text),
                (None, Some(done)) => return Some(done),
                // The end of a line before the first element.
                (None, None) => {}
            }
        }
    }

    fn start(tag: &BytesStart<'_>) -> Self {
        let mut attributes = tag.attributes();
        let attributes = attributes.with_checks(false).flatten().map(|attribute| {
            let value = attribute.normalized_value(XmlVersion::Implicit1_0);
            let value = value.map_or_else(|_| String::new(), Cow::into_owned);
            (attribute.key.local_name().as_ref().to_owned(), value)
        });
        Self {
            name: tag.local_name().as_ref().to_owned(),
            attributes: attributes.collect(),
            ..Self::default()
        }
    }

    /// The value of an attribute, empty without it.
    pub(crate) fn attribute(&self, name: &str) -> &str {
        let mut attributes = self.attributes.iter();
        let found = attributes.find(|(key, _)| key == name);
        found.map_or("", |(_, value)| value)
    }

    pub(super) fn number(&self, name: &str) -> usize {
        self.attribute(name).parse().unwrap_or(0)
    }

    pub(crate) fn child(&self, name: &str) -> Option<&Self> {
        self.children.iter().find(|child| child.name == name)
    }

    pub(super) fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Self> {
        self.children.iter().filter(move |child| child.name == name)
    }

    /// The text, which can be encoded.
    pub(crate) fn text(&self) -> String {
        if self.attribute("encoding") != "base64" {
            return self.text.trim().to_owned();
        }
        let packed: String = self.text.split_whitespace().collect();
        let bytes = STANDARD.decode(packed).unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// A part of a property. One with bytes that XML cannot have is in an element of its own.
    pub(super) fn part(&self, name: &str) -> String {
        match self.child(name) {
            Some(part) => part.text(),
            None => self.attribute(name).to_owned(),
        }
    }

    /// Why a command failed, if it did.
    pub(super) fn error(&self) -> Option<String> {
        let error = self.child("error")?;
        let message = error.child("message").map_or_else(String::new, Self::text);
        Some(if message.is_empty() {
            error.attribute("code").to_owned()
        } else {
            message
        })
    }
}

fn resolved(reference: &BytesRef<'_>) -> String {
    if let Ok(Some(letter)) = reference.resolve_char_ref() {
        return letter.to_string();
    }
    quick_xml::escape::resolve_predefined_entity(reference)
        .unwrap_or_default()
        .to_owned()
}

/// The next packet. None at the end of the connection.
pub(super) fn read(reader: &mut impl BufRead) -> io::Result<Option<Element>> {
    Ok(packet(reader)?.map(|(element, _)| element))
}

/// The same, with the document as it came.
pub(crate) fn packet(reader: &mut impl BufRead) -> io::Result<Option<(Element, Vec<u8>)>> {
    let mut length = Vec::new();
    reader.by_ref().take(20).read_until(0, &mut length)?;
    if length.is_empty() {
        return Ok(None);
    }
    let wrong = || io::Error::new(io::ErrorKind::InvalidData, "not a packet of DBGp");
    if length.pop() != Some(0) {
        return Err(wrong());
    }
    let length = std::str::from_utf8(&length).ok();
    let length: u64 = length
        .and_then(|length| length.parse().ok())
        .filter(|length| *length <= LONGEST)
        .ok_or_else(wrong)?;
    let mut body = Vec::new();
    // With the zero at the end.
    reader.by_ref().take(length + 1).read_to_end(&mut body)?;
    if body.pop() != Some(0) {
        return Err(wrong());
    }
    let element = Element::parse(&String::from_utf8_lossy(&body)).ok_or_else(wrong)?;
    Ok(Some((element, body)))
}

pub(crate) fn encoded(text: &str) -> String {
    STANDARD.encode(text)
}

/// A command for Xdebug.
#[derive(Clone, Debug)]
pub(crate) struct Command {
    name: &'static str,
    arguments: String,
    data: Option<String>,
}

impl Command {
    pub(crate) fn new(name: &'static str) -> Self {
        Self {
            name,
            arguments: String::new(),
            data: None,
        }
    }

    /// Adds an option. Its value can have any characters.
    pub(super) fn with(mut self, option: char, value: impl Display) -> Self {
        let value = format!("{value}");
        let value = value.replace('\\', "\\\\").replace('"', "\\\"");
        self.arguments.push_str(&format!(" -{option} \"{value}\""));
        self
    }

    /// Adds what is not an option, such as an expression.
    pub(crate) fn data(mut self, data: &str) -> Self {
        self.data = Some(STANDARD.encode(data));
        self
    }

    /// The bytes to send, with the number that the answer repeats.
    pub(crate) fn bytes(&self, number: u32) -> Vec<u8> {
        // A zero would end the command too early.
        let arguments = self.arguments.replace('\0', "");
        let data = self.data.as_ref();
        let data = data.map_or_else(String::new, |data| format!(" -- {data}"));
        format!("{} -i {number}{arguments}{data}\0", self.name).into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_are_read_one_after_another() {
        let first = r#"<?xml version="1.0" encoding="iso-8859-1"?>
<response xmlns="urn:debugger_protocol_v1" xmlns:xdebug="https://xdebug.org/dbgp/xdebug" status="break"><xdebug:message filename="file:///a%20b.php" lineno="9"><![CDATA[a < b]]></xdebug:message></response>"#;
        let second = "<init fileuri=\"a&amp;b\"/>";
        let bytes = [first, second].map(|text| format!("{}\0{text}\0", text.len()));
        let bytes = bytes.concat();
        let mut reader = bytes.as_bytes();
        let response = read(&mut reader).expect("a packet").expect("a packet");
        assert_eq!(response.attribute("status"), "break");
        let message = response.child("message").expect("its message");
        assert_eq!((message.number("lineno"), &*message.text()), (9, "a < b"));
        let init = read(&mut reader).expect("a packet").expect("a packet");
        assert_eq!(init.attribute("fileuri"), "a&b");
        assert_eq!(read(&mut reader).expect("the end"), None);
    }

    #[test]
    fn something_else_is_not_a_packet() {
        for bytes in [
            "GET / HTTP/1.1\r\n\r\n",
            "5\0<a",
            "99999999999\0",
            "3\0abc\0",
        ] {
            assert!(read(&mut bytes.as_bytes()).is_err(), "{bytes}");
        }
    }

    #[test]
    fn a_property_has_its_name_in_an_attribute_or_an_element() {
        let plain = Element::parse(r#"<property name="a" encoding="base64">xbw=</property>"#);
        let plain = plain.expect("a property");
        assert_eq!((&*plain.part("name"), &*plain.text()), ("a", "ż"));
        let packed = r#"<property><name encoding="base64">YQ==</name></property>"#;
        let packed = Element::parse(packed).expect("a property");
        assert_eq!(packed.part("name"), "a");
    }

    #[test]
    fn values_of_options_are_quoted() {
        let command = Command::new("property_get").with('n', r#"$a["b\c"]"#);
        let command = command.with('d', 1).bytes(7);
        let expected = "property_get -i 7 -n \"$a[\\\"b\\\\c\\\"]\" -d \"1\"\0";
        assert_eq!(String::from_utf8_lossy(&command), expected);
    }
}
