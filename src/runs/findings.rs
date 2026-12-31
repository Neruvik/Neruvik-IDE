//! What the output of a program says besides its text: the address of a server, and the first
//! error with its place in the code.

use crate::output_links::{Link, links_in};

/// An error that names a place in the project.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Problem {
    pub message: String,
    pub link: Link,
}

/// How many lines with an error are looked at.
const MOST_ERRORS: usize = 200;
/// How far below an error its place can be.
const BELOW: usize = 3;
/// The hosts of a server on this computer.
const HOSTS: [&str; 4] = ["localhost", "127.0.0.1", "0.0.0.0", "[::1]"];

/// The first address of a server on this computer.
pub(crate) fn address(text: &str) -> Option<String> {
    text.match_indices("http").find_map(|(at, _)| {
        let rest = &text[at..];
        let host = ["http://", "https://"]
            .iter()
            .find_map(|scheme| rest.strip_prefix(scheme))?;
        let host = HOSTS.iter().find(|name| host.starts_with(**name))?;
        let end = rest.find(|c: char| c.is_whitespace() || c.is_control() || "\"'<>)".contains(c));
        // A piece of the output can end within the address.
        let url = rest[..end?].trim_end_matches(['.', ',', ';', ':']);
        let after = url.split_once(host).map(|(_, after)| after)?;
        let whole = after.is_empty() || after.starts_with([':', '/', '?', '#']);
        // Every address of the computer is one that a browser cannot open.
        whole.then(|| url.replacen("0.0.0.0", "localhost", 1))
    })
}

/// The first error in the output whose place is in the project. `resolve` gives the path in the
/// project of a printed path.
pub(crate) fn problem(text: &str, resolve: &dyn Fn(&str) -> Option<String>) -> Option<Problem> {
    let lines: Vec<&str> = text.lines().collect();
    let errors = lines.iter().enumerate().filter_map(|(at, line)| {
        let message = message(line)?;
        Some((at, message))
    });
    errors.take(MOST_ERRORS).find_map(|(at, message)| {
        let below = lines[at + 1..].iter().take(BELOW);
        // The next error has a place of its own.
        let below = below.take_while(|line| self::message(line).is_none());
        let place = below.filter(|line| line.trim_start().starts_with("-->"));
        let link = std::iter::once(&lines[at])
            .chain(place)
            .find_map(|line| links_in(line, resolve).into_iter().next())?;
        Some(Problem {
            message: message.to_owned(),
            link,
        })
    })
}

/// What an error says after the word: `unused variable: total` of `error[E1]: unused variable: total`.
fn message(line: &str) -> Option<&str> {
    let lower = line.to_ascii_lowercase();
    let at = lower.find("error")?;
    let whole_word = !lower[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_');
    let rest = &line[at + "error".len()..];
    let rest = match rest.strip_prefix('[') {
        Some(code) => code.split_once(']')?.1,
        None => rest,
    };
    let said = rest.strip_prefix(':')?.trim();
    (whole_word && !said.is_empty()).then_some(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_on_this_computer_is_found() {
        for (text, expected) in [
            (
                "Listening on http://localhost:8080\n",
                Some("http://localhost:8080"),
            ),
            (
                "see https://example.com/ or (http://127.0.0.1:3000/a?b=1).\n",
                Some("http://127.0.0.1:3000/a?b=1"),
            ),
            ("at http://0.0.0.0:80, ready", Some("http://localhost:80")),
            ("http://localhost.example.com \n", None),
            ("Listening on http://localhost:80", None),
            ("nothing", None),
        ] {
            assert_eq!(address(text).as_deref(), expected, "{text}");
        }
    }

    #[test]
    fn the_first_error_in_the_project_is_found() {
        let resolve = |path: &str| (path == "src/cart.rs").then(|| path.to_owned());
        let find = |text: &str| {
            let found = problem(text, &resolve)?;
            Some((found.message, found.link.line, found.link.column))
        };
        let expected = Some(("unused variable: total".to_owned(), 42, 9));
        for text in [
            "ok\nsrc/cart.rs:42:9: error: unused variable: total\n",
            "/lib/x.rs:1:1: error: other\nerror[E07]: unused variable: total\n  --> src/cart.rs:42:9\n",
        ] {
            assert_eq!(find(text), expected, "{text}");
        }
        for text in [
            "src/cart.rs:42:9: warning: unused\n",
            "0 errors: src/cart.rs:42:9\n",
            "error: no place\n\n\n\n  --> src/cart.rs:42:9\n",
        ] {
            assert_eq!(find(text), None, "{text}");
        }
    }
}
