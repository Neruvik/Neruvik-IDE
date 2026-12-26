//! Finds paths with a line in a row of output.
//!
//! The number tells where a path ends, but nothing tells where it starts when it has spaces. So
//! every place where one could start is tried, the farthest first, and `resolve` decides.

use std::ops::Range;

/// How far back a path can start.
const LONGEST: usize = 1024;
/// How many starts of absolute paths, and of relative ones, are tried for one number.
const MOST_ABSOLUTE: usize = 16;
const MOST_RELATIVE: usize = 8;
/// More links in one row than anyone reads.
const MOST_LINKS: usize = 32;

/// A file of the project that a row of output names.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Link {
    /// Where it is in the row, with the number.
    pub range: Range<usize>,
    /// Its path in the project, with `/`.
    pub file: String,
    /// From 1, as programs print it.
    pub line: usize,
    /// From 1.
    pub column: usize,
}

/// A line, and maybe a column, after a path.
struct Mark {
    line: usize,
    column: usize,
    end: usize,
}

/// The links of a row. `resolve` gives the path in the project of a printed path, when there is
/// such a file.
pub(crate) fn links(row: &str, resolve: &dyn Fn(&str) -> Option<String>) -> Vec<Link> {
    let urls = urls(row);
    let mut links: Vec<Link> = Vec::new();
    let mut from = 0;
    let mut at = 0;
    while let Some(next) = row[at..].find([':', '(', ' ', ',']) {
        let end = at + next;
        at = end + 1;
        let spaced = row[..end].ends_with(|c: char| c.is_whitespace());
        let Some(mark) = mark(row, end).filter(|_| end > from && !spaced) else {
            continue;
        };
        let candidates = candidates(row, from..end);
        let found = candidates.into_iter().find_map(|path| {
            let own_url = urls
                .iter()
                .any(|(url, file)| *file && url.start == path.start);
            let crosses =
                |(url, _): &(Range<usize>, bool)| path.start < url.end && url.start < path.end;
            if !own_url && urls.iter().any(crosses) {
                return None;
            }
            let text = &row[path.clone()];
            let file = if own_url {
                resolve(&file_url(text)?)
            } else {
                named(text).then(|| resolve(text))?
            }?;
            Some((path.start, file))
        });
        if let Some((start, file)) = found {
            links.push(Link {
                range: start..mark.end,
                file,
                line: mark.line,
                column: mark.column,
            });
            from = mark.end;
            at = mark.end;
            if links.len() == MOST_LINKS {
                break;
            }
        }
    }
    links
}

/// Reads what follows a path that ends at `at`: `:3`, `:3:14`, `:line 3`, `(3)`, `(3,14)`,
/// ` on line 3`, ` at line 3`, ` line 3` or `, line 3`.
fn mark(row: &str, at: usize) -> Option<Mark> {
    let rest = &row[at..];
    let word = [":line ", " on line ", " at line ", " line ", ", line "]
        .into_iter()
        .find_map(|word| rest.strip_prefix(word));
    let (line, column, rest) = if let Some(rest) = word {
        let (line, rest) = number(rest)?;
        (line, None, rest)
    } else if let Some(rest) = rest.strip_prefix('(') {
        let (line, rest) = number(rest)?;
        let column = rest
            .strip_prefix([',', ':'])
            .and_then(|rest| number(rest.trim_start_matches(' ')));
        let (column, rest) = column.map_or((None, rest), |(column, rest)| (Some(column), rest));
        // `copy (2).txt` and `f(2)(3)` go on after it.
        let rest = rest.strip_prefix(')')?;
        let goes_on = rest.starts_with(|c: char| c.is_alphanumeric() || "(_/\\".contains(c));
        let extension = rest.strip_prefix('.');
        if goes_on || extension.is_some_and(|rest| rest.starts_with(char::is_alphanumeric)) {
            return None;
        }
        (line, column, rest)
    } else {
        let (line, rest) = number(rest.strip_prefix(':')?)?;
        let column = rest.strip_prefix(':').and_then(number);
        let column = column.filter(|(_, rest)| ends(rest));
        match column {
            Some((column, rest)) => (line, Some(column), rest),
            None => (line, None, rest),
        }
    };
    (line > 0 && ends(rest)).then(|| Mark {
        line,
        column: column.unwrap_or(1).max(1),
        end: row.len() - rest.len(),
    })
}

/// Whether a number is not a part of a word or of a version.
fn ends(rest: &str) -> bool {
    let goes_on = |c: char| c.is_alphanumeric() || c == '_';
    !rest.starts_with(goes_on)
        && !rest
            .strip_prefix('.')
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
}

fn number(text: &str) -> Option<(usize, &str)> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let number = text[..digits].parse().ok().filter(|_| digits < 10)?;
    Some((number, &text[digits..]))
}

/// Where a path that ends at the end of the range can be, the longest one first.
fn candidates(row: &str, range: Range<usize>) -> Vec<Range<usize>> {
    let from = row.ceil_char_boundary(range.start.max(range.end.saturating_sub(LONGEST)));
    let text = &row[from..range.end];
    // What is in quotes is the path.
    if let Some(quote) = text.chars().next_back().filter(|c| "\"'`”’»".contains(*c)) {
        let end = range.end - quote.len_utf8();
        let opening = match quote {
            '”' => ['„', '“'],
            '’' => ['‘', '‚'],
            '»' => ['«', '«'],
            same => [same, same],
        };
        let start = row[from..end].rfind(opening);
        return start
            .map(|at| {
                let first = row[from + at..].chars().next().map_or(0, char::len_utf8);
                from + at + first..end
            })
            .into_iter()
            .collect();
    }
    let mut before = row[..from]
        .chars()
        .next_back()
        .filter(|_| from > range.start);
    let (mut absolute, mut relative) = (Vec::new(), Vec::new());
    for (at, c) in text.char_indices() {
        let start = from + at;
        let starts = before.is_none_or(|before| parts(before) && !in_drive(row, start));
        before = Some(c);
        if !starts || c.is_whitespace() {
            continue;
        }
        let path = &row[start..range.end];
        if path.starts_with("file://") || crate::run_targets::paths::is_absolute(path) {
            absolute.push(start);
        } else {
            relative.push(start);
        }
    }
    absolute.truncate(MOST_ABSOLUTE);
    let mut starts = absolute;
    starts.extend(relative.iter().rev().take(MOST_RELATIVE));
    starts.sort_unstable();
    starts.into_iter().map(|start| start..range.end).collect()
}

/// Whether a path can start after this character.
fn parts(c: char) -> bool {
    c.is_whitespace() || "\"'`([{<>=:,;|@#".contains(c) || !c.is_ascii() && !c.is_alphanumeric()
}

/// Whether this is the separator after a drive, as in `C:\work`: the path starts before it.
fn in_drive(row: &str, at: usize) -> bool {
    let before = &row.as_bytes()[..at];
    let [rest @ .., letter, b':'] = before else {
        return false;
    };
    letter.is_ascii_alphabetic()
        && !rest.last().is_some_and(u8::is_ascii_alphanumeric)
        && matches!(row.as_bytes().get(at), Some(b'/' | b'\\'))
}

/// Whether the end of the name has a letter: neither `12` nor `at 12` in `at 12:30` is a file.
fn named(path: &str) -> bool {
    let name = path.rsplit(['/', '\\', ' ']).next().unwrap_or_default();
    name.chars().any(char::is_alphabetic)
}

/// The addresses in a row, and whether each is one of a file.
fn urls(row: &str) -> Vec<(Range<usize>, bool)> {
    row.match_indices("://")
        .map(|(at, _)| {
            let scheme = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
            let start = row[..at].trim_end_matches(scheme).len();
            let end = row[at..]
                .find(|c: char| c.is_whitespace() || "\"'<>`".contains(c))
                .map_or(row.len(), |length| at + length);
            (start..end, &row[start..at] == "file")
        })
        .collect()
}

/// The path that `file:///…` names.
fn file_url(url: &str) -> Option<String> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let path = percent_encoding::percent_decode_str(rest)
        .decode_utf8()
        .ok()?;
    Some(match path.strip_prefix('/') {
        Some(drive) if drive.as_bytes().get(1) == Some(&b':') => drive.to_owned(),
        Some(_) => path.into_owned(),
        // Another computer.
        None => format!(r"\\{path}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Files as they are printed.
    fn found(row: &str, files: &[&str]) -> Vec<(String, String, usize, usize)> {
        let resolve = |path: &str| files.contains(&path).then(|| path.to_owned());
        links(row, &resolve)
            .into_iter()
            .map(|link| {
                let text = row[link.range].to_owned();
                (text, link.file, link.line, link.column)
            })
            .collect()
    }

    #[test]
    fn every_way_to_write_a_line_is_read() {
        let files = [
            "/app/src/a.php",
            "/app/Zażółć gęślą/a b.php",
            "src/main.rs",
            "Makefile",
            r"C:\Work\My Shop\a.cs",
            "/app/kopia (2)/a.php",
        ];
        for (row, text, line, column) in [
            ("  --> src/main.rs:3:14", "src/main.rs:3:14", 3, 14),
            ("src/main.rs:3: error: 12:30", "src/main.rs:3", 3, 1),
            ("at (src/main.rs:3)", "src/main.rs:3", 3, 1),
            ("src/main.rs(3): error", "src/main.rs(3)", 3, 1),
            ("src/main.rs(3,14): error", "src/main.rs(3,14)", 3, 14),
            ("src/main.rs(3, 14)", "src/main.rs(3, 14)", 3, 14),
            ("make: *** [Makefile:2: all] Error 1", "Makefile:2", 2, 1),
            (
                "PHP Fatal error:  Uncaught Exception: x in /app/src/a.php:7",
                "/app/src/a.php:7",
                7,
                1,
            ),
            (
                "Warning: y in /app/src/a.php on line 12",
                "/app/src/a.php on line 12",
                12,
                1,
            ),
            ("#0 /app/src/a.php(12): f()", "/app/src/a.php(12)", 12, 1),
            ("/app/src/a.php line 9.", "/app/src/a.php line 9", 9, 1),
            (
                "  File \"/app/src/a.php\", line 9, in f",
                "/app/src/a.php\", line 9",
                9,
                1,
            ),
            ("in \"/app/src/a.php\":9", "/app/src/a.php\":9", 9, 1),
            (
                "„/app/src/a.php” on line 9",
                "/app/src/a.php” on line 9",
                9,
                1,
            ),
            (
                "   at F() in /app/src/a.php:line 9",
                "/app/src/a.php:line 9",
                9,
                1,
            ),
            (
                "błąd w /app/Zażółć gęślą/a b.php:4:2 tutaj",
                "/app/Zażółć gęślą/a b.php:4:2",
                4,
                2,
            ),
            (
                r"C:\Work\My Shop\a.cs(3,14): error",
                r"C:\Work\My Shop\a.cs(3,14)",
                3,
                14,
            ),
            ("/app/kopia (2)/a.php:3", "/app/kopia (2)/a.php:3", 3, 1),
            ("path=/app/src/a.php:3", "/app/src/a.php:3", 3, 1),
            ("fn@/app/src/a.php:3:1", "/app/src/a.php:3:1", 3, 1),
        ] {
            let found = found(row, &files);
            assert_eq!(found.len(), 1, "{row}: {found:?}");
            let (printed, _, l, c) = &found[0];
            assert_eq!((printed.as_str(), *l, *c), (text, line, column), "{row}");
        }
    }

    #[test]
    fn several_links_of_a_row_and_the_longest_name_are_found() {
        let found = found("a.rs:1, b c.rs:2 and c.rs(3)", &["a.rs", "c.rs", "b c.rs"]);
        let texts: Vec<_> = found.iter().map(|link| link.0.as_str()).collect();
        assert_eq!(texts, ["a.rs:1", "b c.rs:2", "c.rs(3)"]);
    }

    #[test]
    fn addresses_of_files_are_read() {
        let files = ["/app/a b.php", "C:/w/a.php", r"\\host/s/a.php"];
        for (row, file) in [
            ("file:///app/a%20b.php:3", "/app/a b.php"),
            ("at file://localhost/app/a%20b.php:3:1", "/app/a b.php"),
            ("(file:///C:/w/a.php:3)", "C:/w/a.php"),
            ("file://host/s/a.php:3", r"\\host/s/a.php"),
        ] {
            let found = found(row, &files);
            assert_eq!(found.len(), 1, "{row}");
            assert_eq!(found[0].1, file, "{row}");
        }
    }

    #[test]
    fn times_versions_addresses_and_numbers_are_no_links() {
        // Every path would be there: only what is asked about counts.
        let any = |path: &str| Some(path.to_owned());
        for row in [
            "12:30",
            "at 12:30:15",
            "2026-12-26 12:30:15",
            "1.2.3:4",
            "a.rs:3x a.rs:1.5 a.rs:0",
            "http://localhost:8080/src/a.js:12:3",
            "https://example.com/a.php:3",
            "a.rs :3",
            "a.rs:",
            ":3",
            "(3)",
            "a.rs:12345678901",
        ] {
            assert_eq!(links(row, &any), [], "{row}");
        }
        // A drive that nothing covers is not a path of POSIX.
        assert_eq!(found("C:/app/a.php:3", &["/app/a.php"]), []);
        assert_eq!(found("/other/src/a.php:3", &["src/a.php", "a.php"]), []);
    }

    #[test]
    fn odd_rows_end_soon() {
        let asked = std::cell::Cell::new(0_usize);
        let none = |_: &str| {
            asked.set(asked.get() + 1);
            None
        };
        for row in [
            format!("{}a:3", "/ ".repeat(2048)),
            "a:3 ".repeat(1024),
            format!("{}x:1", "ż ( [ \" ' file:// :// ".repeat(200)),
            "\"a.rs\"".into(),
            "”:3 «»:3 ' ':3 \":3".into(),
        ] {
            assert_eq!(links(&row, &none), []);
        }
        assert!(asked.get() < 40_000, "{}", asked.get());
        let row = "a:3 ".repeat(1024);
        let any = |path: &str| Some(path.to_owned());
        assert_eq!(links(&row, &any).len(), MOST_LINKS);
    }
}
