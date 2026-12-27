//! Words for a shell in another place.
//!
//! Some ways there hand one text to the login shell of the user, which can be any, and a profile
//! or a script reads text too. [`quote`] is the only place that quotes.

/// Whether every shell reads the text as one word and as it is.
fn is_plain(text: &str) -> bool {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"_-./:@+,".contains(&byte);
    !text.is_empty() && text.bytes().all(plain)
}

/// One word for a POSIX shell, zsh or fish.
///
/// Fish reads `\\` and `\'` in single quotes as one character, and the others do not. So neither
/// is ever inside the quotes: outside of them all shells agree on `\\` and `\'`.
#[must_use]
pub fn quote(text: &str) -> String {
    if is_plain(text) {
        return text.to_owned();
    }
    if text.is_empty() {
        return "''".into();
    }
    let mut quoted = String::with_capacity(text.len() + 2);
    let mut inside = false;
    for letter in text.chars() {
        let special = matches!(letter, '\'' | '\\');
        if special == inside {
            quoted.push('\'');
            inside = !inside;
        }
        if special {
            quoted.push('\\');
        }
        quoted.push(letter);
    }
    if inside {
        quoted.push('\'');
    }
    quoted
}

/// A program and its arguments as one text.
#[must_use]
pub fn line<T: AsRef<str>>(words: impl IntoIterator<Item = T>) -> String {
    let words: Vec<String> = words.into_iter().map(|word| quote(word.as_ref())).collect();
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_quoted_only_when_a_shell_would_change_it() {
        for (text, quoted) in [
            ("vendor/bin/phpunit", "vendor/bin/phpunit"),
            ("--filter", "--filter"),
            ("", "''"),
            ("a b", "'a b'"),
            ("$HOME", "'$HOME'"),
            ("it's", r"'it'\''s'"),
            (r"App\Test", r"'App'\\'Test'"),
            (r"\'", r"\\\'"),
            ("~", "'~'"),
            ("=ls", "'=ls'"),
            ("ż\n", "'ż\n'"),
        ] {
            assert_eq!(quote(text), quoted, "{text}");
        }
        assert_eq!(line(["php", "-r", "echo 1;"]), "php -r 'echo 1;'");
    }
}
