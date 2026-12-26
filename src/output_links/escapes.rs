//! Takes the colors and other commands for a terminal out of text that comes in pieces.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum State {
    #[default]
    Text,
    /// After ESC.
    Escape,
    /// One more character belongs to it, as in `ESC ( B`.
    Last,
    /// `ESC [`, up to a letter.
    Control,
    /// `ESC ]` and the like: a text up to BEL or `ESC \`.
    Phrase,
}

/// Remembers a command that was cut between two pieces.
#[derive(Debug, Default)]
pub(crate) struct Escapes(State);

impl Escapes {
    pub(crate) fn clean(&mut self, piece: &str) -> String {
        if self.0 == State::Text && !piece.contains('\x1b') {
            return piece.to_owned();
        }
        let mut text = String::with_capacity(piece.len());
        for c in piece.chars() {
            self.0 = match (self.0, c) {
                (_, '\x1b') => State::Escape,
                // A command that never ends must not hide the lines after it.
                (_, '\n') | (State::Text, _) => {
                    text.push(c);
                    State::Text
                }
                (State::Escape, '[') | (State::Control, '\0'..='?') => State::Control,
                (State::Escape, ' '..='/') => State::Last,
                (State::Escape, ']' | 'P' | '^' | '_' | 'X') => State::Phrase,
                (State::Phrase, c) if c != '\x07' => State::Phrase,
                _ => State::Text,
            };
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_for_a_terminal_go_also_when_they_are_cut() {
        let text = "\x1b[1;31mError\x1b[0m in \x1b]8;;file:///app/a.php\x1b\\src/\x1b[36ma.php\x1b[m:3\x1b]0;title\x07 ok\x1b(B\nżółw\n";
        let plain = "Error in src/a.php:3 ok\nżółw\n";
        assert_eq!(Escapes::default().clean(text), plain);
        for size in 1..7 {
            let mut escapes = Escapes::default();
            let letters: Vec<char> = text.chars().collect();
            let cleaned: String = letters
                .chunks(size)
                .map(|piece| escapes.clean(&piece.iter().collect::<String>()))
                .collect();
            assert_eq!(cleaned, plain, "{size}");
        }
    }

    #[test]
    fn a_command_without_an_end_hides_only_its_line() {
        assert_eq!(Escapes::default().clean("a\x1b]8;;x\nb"), "a\nb");
    }
}
