//! Regular expressions of PHP that name tests, for a command line.

/// How long one filter may be. Windows takes about 32 KB for a whole command line and Linux 128 KB
/// for one argument, a program in a target adds to it, and PCRE compiles 64 KB at most.
pub(super) const LONGEST: usize = 12_000;

/// The text as an expression that finds only itself. `^` is written by its code, because
/// Codeception takes the first one in an argument for a sign of its own.
pub(super) fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() * 2);
    for c in text.chars() {
        match c {
            // Not left to the quoting of command lines.
            '"' | '^' | '\0'..='\x1f' | '\x7f' => escaped.push_str(&format!("\\x{:02x}", c as u32)),
            c if c.is_ascii_alphanumeric() || !c.is_ascii() || matches!(c, '_' | ' ' | ':') => {
                escaped.push(c);
            }
            c => {
                escaped.push('\\');
                escaped.push(c);
            }
        }
    }
    escaped
}
