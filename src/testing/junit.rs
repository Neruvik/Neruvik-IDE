//! Reports in the `JUnit` XML format, which `PHPUnit`, Codeception and others write.
//!
//! A report comes from a program and is not trusted: the reader knows no entities but those of
//! XML itself, opens nothing, keeps no tree, and gives what it has read when the text is cut or
//! broken.

use quick_xml::XmlVersion;
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::reader::Reader;
use std::time::Duration;

/// More text than one test can say anything useful with.
const LONGEST: usize = 256 * 1024;

/// How a test ended when it did not pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Failure,
    Error,
    Warning,
    Skipped,
}

/// One `testcase`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Entry {
    pub class: String,
    pub name: String,
    pub file: String,
    pub time: Option<Duration>,
    /// The first thing that went wrong: what it is, its `type`, and the text.
    pub problem: Option<(Kind, String, String)>,
    /// What the test printed.
    pub printed: String,
}

/// The tests of a report, and whether it was read to its end.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Report {
    pub entries: Vec<Entry>,
    pub whole: bool,
}

/// An attribute by its name; an empty text when it is missing or broken.
pub(crate) fn attribute(tag: &BytesStart<'_>, name: &str) -> String {
    let mut attributes = tag.attributes();
    attributes
        .with_checks(false)
        .flatten()
        .find(|attribute| attribute.key.as_ref() == name)
        .and_then(|attribute| {
            let value = attribute.normalized_value(XmlVersion::Implicit1_0).ok()?;
            Some(value.into_owned())
        })
        .unwrap_or_default()
}

/// The character of `&lt;` or `&#380;`. Others are left out.
fn reference(reference: &BytesRef<'_>) -> Option<char> {
    if let Ok(Some(character)) = reference.resolve_char_ref() {
        return Some(character);
    }
    match &**reference {
        "lt" => Some('<'),
        "gt" => Some('>'),
        "amp" => Some('&'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => None,
    }
}

/// The last document in a text that starts with `<?xml` and has this root, without characters
/// that XML does not allow.
pub(crate) fn document(text: &str, root: &str) -> Option<String> {
    let (open, close) = (format!("<{root}"), format!("</{root}>"));
    let start = text.rmatch_indices("<?xml ").find_map(|(at, _)| {
        let rest = text[at..].split_once("?>")?.1.trim_start();
        rest.strip_prefix(open.as_str())?
            .starts_with([' ', '>', '/', '\n'])
            .then_some(at)
    })?;
    let rest = &text[start..];
    // A cut report has no end.
    let end = rest.rfind(&close).map_or(rest.len(), |at| at + close.len());
    let allowed = |c: &char| matches!(c, '\t' | '\n' | '\r' | ' '..='\u{FFFD}' | '\u{10000}'..);
    Some(rest[..end].chars().filter(allowed).collect())
}

pub(crate) fn read(text: &str) -> Report {
    let mut reader = Reader::from_str(text);
    let mut report = Report::default();
    let mut entry: Option<Entry> = None;
    // The element whose text is read, and the text.
    let mut inside: Option<(bool, String)> = None;
    let mut open = 0_usize;
    loop {
        let event = match reader.read_event() {
            Ok(Event::Eof) => {
                report.whole = open == 0;
                break;
            }
            Ok(event) => event,
            Err(_) => break,
        };
        match event {
            Event::Start(tag) => {
                open += 1;
                started(&tag, &mut entry, &mut inside);
            }
            Event::Empty(tag) => {
                let name = tag.name();
                started(&tag, &mut entry, &mut inside);
                ended(name.as_ref(), &mut entry, &mut inside, &mut report);
            }
            Event::End(tag) => {
                open = open.saturating_sub(1);
                ended(tag.name().as_ref(), &mut entry, &mut inside, &mut report);
            }
            Event::Text(text) => add(&mut inside, &text.xml10_content()),
            Event::CData(text) => add(&mut inside, &text.xml10_content()),
            Event::GeneralRef(found) => {
                if let Some(character) = reference(&found) {
                    add(&mut inside, character.encode_utf8(&mut [0; 4]));
                }
            }
            _ => {}
        }
    }
    report
}

fn add(inside: &mut Option<(bool, String)>, more: &str) {
    if let Some((_, text)) = inside {
        let room = LONGEST.saturating_sub(text.len());
        text.push_str(&more[..more.floor_char_boundary(room)]);
    }
}

fn started(tag: &BytesStart<'_>, entry: &mut Option<Entry>, inside: &mut Option<(bool, String)>) {
    let kind = match tag.name().as_ref() {
        "testcase" => {
            *entry = Some(Entry {
                class: attribute(tag, "class"),
                name: attribute(tag, "name"),
                file: attribute(tag, "file"),
                time: attribute(tag, "time")
                    .parse()
                    .ok()
                    .and_then(|time: f64| Duration::try_from_secs_f64(time).ok()),
                ..Entry::default()
            });
            return;
        }
        "system-out" => {
            *inside = Some((true, String::new()));
            return;
        }
        "failure" => Kind::Failure,
        "error" => Kind::Error,
        "warning" => Kind::Warning,
        "skipped" => Kind::Skipped,
        _ => return,
    };
    if let Some(entry) = entry.as_mut().filter(|entry| entry.problem.is_none()) {
        entry.problem = Some((kind, attribute(tag, "type"), attribute(tag, "message")));
        *inside = Some((false, String::new()));
    }
}

fn ended(
    name: &str,
    entry: &mut Option<Entry>,
    inside: &mut Option<(bool, String)>,
    report: &mut Report,
) {
    match name {
        "testcase" => report.entries.extend(entry.take()),
        "system-out" | "failure" | "error" | "warning" | "skipped" => {
            let (Some((printed, text)), Some(entry)) = (inside.take(), entry) else {
                return;
            };
            if printed {
                entry.printed.push_str(&text);
            } else if let Some((_, _, said)) = &mut entry.problem
                && !text.trim().is_empty()
            {
                *said = text;
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<testsuites><testsuite name="a"><testcase name="testA" class="N\ATest" file="/app/ATest.php"/>
<testcase name="testB with data set &quot;a &lt;&#10;&#380;&quot;" class="N\ATest"><failure type="F">bad &lt;b&gt; &amp;amp; &#x17C;<![CDATA[ <c> ]]></failure><error type="E">second</error><system-out>said</system-out></testcase>
<testcase name="testC" class="N\ATest"><skipped/></testcase></testsuite></testsuites>"#;

    #[test]
    fn tests_have_their_first_problem_and_what_they_printed() {
        let report = read(REPORT);
        assert!(report.whole);
        let [a, b, c] = report.entries.as_slice() else {
            panic!("{report:?}");
        };
        assert_eq!(
            (a.name.as_str(), a.file.as_str()),
            ("testA", "/app/ATest.php")
        );
        assert_eq!(a.problem, None);
        assert_eq!(b.name, "testB with data set \"a <\nż\"");
        let text = "bad <b> &amp; ż <c> ".to_owned();
        assert_eq!(b.problem, Some((Kind::Failure, "F".into(), text)));
        assert_eq!(b.printed, "said");
        assert_eq!(c.problem.as_ref().map(|it| it.0), Some(Kind::Skipped));
    }

    #[test]
    fn a_cut_or_broken_report_gives_what_was_read() {
        for end in (0..REPORT.len()).filter(|end| REPORT.is_char_boundary(*end)) {
            let report = read(&REPORT[..end]);
            assert!(!report.whole || report.entries.is_empty(), "{end}");
        }
        let cut = &REPORT[..REPORT.find("<skipped").expect("the last test")];
        assert_eq!(read(cut).entries.len(), 2);
        for broken in [
            "<a></b>",
            "<testcase",
            "<!DOCTYPE",
            "]]>",
            "&&&",
            "<a a=b c='",
            "\u{0}",
        ] {
            read(broken);
        }
        assert!(!read(&"<a>".repeat(200_000)).whole);
    }

    #[test]
    fn entities_of_a_report_are_not_followed() {
        let report = read(
            "<!DOCTYPE x [<!ENTITY e SYSTEM \"file:///etc/passwd\"><!ENTITY b \"&e;&e;\">]>\
             <testsuites><testcase name='&e;' class='A'><failure>x&e;&b;y</failure></testcase></testsuites>",
        );
        let [entry] = report.entries.as_slice() else {
            panic!("{report:?}");
        };
        assert_eq!(entry.name, "");
        assert_eq!(entry.problem.as_ref().map(|it| it.2.as_str()), Some("xy"));
    }

    #[test]
    fn a_report_is_found_among_other_output() {
        let text = format!("<?xml version=\"1.0\"?><testsuites fake>\nPHP Notice\n{REPORT}\nBye\n");
        assert_eq!(document(&text, "testsuites").as_deref(), Some(REPORT));
        assert_eq!(document("<?xml ?><testsuitesx/>", "testsuites"), None);
        assert_eq!(document("<?xml version='1.0'", "testsuites"), None);
        let bad = "<?xml version='1.0'?>\n<testsuites>\u{FFFE}\u{1}a</testsuites>";
        assert_eq!(
            document(bad, "testsuites").as_deref(),
            Some("<?xml version='1.0'?>\n<testsuites>a</testsuites>")
        );
    }
}
