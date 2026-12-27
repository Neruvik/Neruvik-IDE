//! The command of a run configuration that starts a program of PHP, and what its console shows.

use super::runner::{Call, Lines, Screen, Stream, program_name};

/// Where the program is among the words of a command, and what it is.
pub(super) struct Script<'c> {
    /// The words for PHP itself, such as `-d memory_limit=1G`.
    pub php: &'c [String],
    /// The path of the program.
    pub path: &'c str,
    /// The words for the program.
    pub args: &'c [String],
    /// PHP is in the command. Otherwise the program is started by itself.
    pub by_php: bool,
}

impl<'c> Script<'c> {
    /// Finds the program in `php -d a=b vendor/bin/phpunit --testdox` or `vendor/bin/phpunit`.
    pub(super) fn of(command: &'c Call) -> Option<Self> {
        let name = program_name(&command.program);
        let version = name.strip_prefix("php");
        let is_php = version.is_some_and(|version| {
            version
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.' || c == '-')
        });
        if !is_php {
            return Some(Self {
                php: &[],
                path: &command.program,
                args: &command.args,
                by_php: false,
            });
        }
        let mut at = 0;
        while let Some(word) = command.args.get(at) {
            match word.as_str() {
                // These take the next word.
                "-d" | "-c" | "-z" => at += 2,
                "-n" | "-e" | "-q" | "-C" => at += 1,
                _ if word.starts_with("-d") || word.starts_with("-c") => at += 1,
                _ if word.starts_with('-') => return None,
                _ => {
                    return Some(Self {
                        php: &command.args[..at],
                        path: word,
                        args: &command.args[at + 1..],
                        by_php: true,
                    });
                }
            }
        }
        None
    }
}

/// Leaves the reports out of the standard error, where the project and PHP write too.
#[derive(Default)]
pub(super) struct WithoutReports {
    errors: Lines,
    output: Lines,
    /// Inside of a report in XML.
    inside: bool,
    /// An empty line, which can belong to the message after it.
    empty: bool,
    /// The first line of the program was seen.
    begun: bool,
}

impl WithoutReports {
    fn line(&mut self, line: &str) -> String {
        const MESSAGE: &str = "##teamcity[";
        if self.inside {
            self.inside = line != "</testsuites>";
            return String::new();
        }
        if line.starts_with("<?xml ") {
            self.inside = true;
            return String::new();
        }
        if let Some((before, _)) = line.split_once(MESSAGE) {
            self.empty = false;
            // What a test printed can stand in front of a message.
            return if before.is_empty() {
                String::new()
            } else {
                format!("{before}\n")
            };
        }
        let start = if std::mem::take(&mut self.empty) {
            "\n"
        } else {
            ""
        };
        if line.is_empty() {
            self.empty = true;
            return start.to_owned();
        }
        format!("{start}{line}\n")
    }
}

impl Screen for WithoutReports {
    fn show(&mut self, stream: Stream, text: &str) -> String {
        if stream == Stream::Errors {
            let lines = self.errors.take(text);
            return lines.iter().map(|line| self.line(line)).collect();
        }
        if self.begun {
            return text.to_owned();
        }
        // The programs of Composer start with a line for a shell, which PHP prints when another
        // program includes them.
        let mut lines = self.output.take(text).into_iter();
        let open = self.output.open();
        if open.is_empty() || !"#!".starts_with(open) && !open.starts_with("#!") {
            self.begun = true;
        }
        let first = lines.next();
        if first.is_none() && !self.begun {
            return String::new();
        }
        self.begun = true;
        let mut shown = String::new();
        for line in first
            .into_iter()
            .filter(|line| !line.starts_with("#!"))
            .chain(lines)
        {
            shown.push_str(&line);
            shown.push('\n');
        }
        shown.push_str(&self.output.rest());
        shown
    }

    fn end(&mut self) -> String {
        let mut text = self.output.rest();
        let rest = self.errors.rest();
        if !rest.is_empty() {
            text.push_str(&self.line(&rest));
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(words: &[&str]) -> Call {
        Call::new(words[0], words[1..].iter().copied())
    }

    #[test]
    fn the_program_is_found_behind_the_options_of_php() {
        let command = call(&["php8.3", "-d", "a=b", "-n", "vendor/bin/phpunit", "-v"]);
        let script = Script::of(&command).expect("a program");
        assert_eq!(script.path, "vendor/bin/phpunit");
        assert_eq!((script.php.len(), script.args), (3, &["-v".to_owned()][..]));
        let own = call(&["vendor/bin/phpunit", "-v"]);
        let script = Script::of(&own).expect("a program");
        assert_eq!((script.path, script.by_php), ("vendor/bin/phpunit", false));
        for words in [
            &["php", "-r", "echo 1;"][..],
            &["php"],
            &["php", "-d", "a=b"],
        ] {
            assert!(Script::of(&call(words)).is_none(), "{words:?}");
        }
    }

    #[test]
    fn the_console_has_what_the_program_and_the_tests_wrote() {
        let errors = "PHP Warning: x\n\n\nsaid##teamcity[testStarted name='a']\n\n##teamcity[b]\n\
                      <?xml version=\"1.0\"?>\n<testsuites>\n<a/>\n</testsuites>\nlast\n";
        for size in [1, 7, 500] {
            let mut screen = WithoutReports::default();
            let mut shown = String::new();
            let letters: Vec<char> = errors.chars().collect();
            for piece in letters.chunks(size) {
                let piece: String = piece.iter().collect();
                shown.push_str(&screen.show(Stream::Errors, &piece));
            }
            assert_eq!(shown, "PHP Warning: x\n\nsaid\nlast\n", "{size}");
            let mut shown = String::new();
            let output: Vec<char> = "#!/usr/bin/env php\nPHPUnit\n#! kept\n..".chars().collect();
            for piece in output.chunks(size) {
                let piece: String = piece.iter().collect();
                shown.push_str(&screen.show(Stream::Output, &piece));
            }
            assert_eq!(shown, "PHPUnit\n#! kept\n..", "{size}");
        }
    }
}
