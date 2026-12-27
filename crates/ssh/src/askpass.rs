//! The helper that `ssh` asks instead of the person.
//!
//! Every command of the plugin names its own program as `SSH_ASKPASS`, also those that need no
//! answer: `ssh` starts another `ssh` for a host on the way, which would ask on a terminal and
//! wait forever. The helper gives a password only to the host that it is for, and never says yes to
//! a host key: it repeats the fingerprint that the person confirmed, and `ssh` compares it.

use std::ffi::OsStr;
use std::io::{self, Write};
use std::process::ExitCode;

/// Tells the program that it is the helper.
pub const ASKED: &str = "NERUVIK_SSH_ASKPASS";
/// The password.
pub const PASSWORD: &str = "NERUVIK_SSH_PASSWORD";
/// Who the password is for, as `user@host`, one on each line.
pub const LOGIN: &str = "NERUVIK_SSH_LOGIN";
/// The fingerprint of the host key that the person confirmed.
pub const FINGERPRINT: &str = "NERUVIK_SSH_FINGERPRINT";

/// Whether this process was started by `ssh` to answer a question.
#[must_use]
pub fn is_asked() -> bool {
    std::env::var_os(ASKED).is_some_and(|value| value == OsStr::new("1"))
}

/// Answers the question in the arguments. Without an answer the exit code tells `ssh` to give up.
pub fn run() -> ExitCode {
    let question = std::env::args_os().nth(1).unwrap_or_default();
    let answer = answer(&question.to_string_lossy(), |name| std::env::var(name).ok());
    let written = answer.map(|answer| writeln!(io::stdout(), "{answer}"));
    match written {
        Some(Ok(())) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

/// The start of a text, as `ssh` cuts names in its questions.
fn cut(text: &str, longest: usize) -> &str {
    &text[..text.floor_char_boundary(longest)]
}

/// Whether a question asks for the password of this login.
fn is_for(question: &str, login: &str) -> bool {
    let Some((user, host)) = login.rsplit_once('@') else {
        return false;
    };
    let short = format!("{}@{}'s password:", cut(user, 30), cut(host, 128));
    if question.starts_with(&short) {
        return true;
    }
    // The rest of this one is written by the host, and can ask for something else.
    let Some(rest) = question.strip_prefix(&format!("({login}) ")) else {
        return false;
    };
    let rest = rest.to_lowercase();
    !["code", "otp", "token", "verification", "new password"]
        .iter()
        .any(|other| rest.contains(other))
}

fn answer(question: &str, variable: impl Fn(&str) -> Option<String>) -> Option<String> {
    if let Some(fingerprint) = variable(FINGERPRINT) {
        let shown = question
            .split_whitespace()
            .any(|word| word.trim_end_matches('.') == fingerprint);
        // A host with another known key has changed it, also when the types differ.
        let new = question.contains("authenticity of host")
            && !question.contains("keys of different type are already known");
        return (shown && new).then_some(fingerprint);
    }
    let logins = variable(LOGIN)?;
    let asked = logins.lines().any(|login| is_for(question, login));
    asked.then(|| variable(PASSWORD)).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(question: &str, variables: &[(&str, &str)]) -> Option<String> {
        answer(question, |name| {
            let found = variables.iter().find(|(known, _)| *known == name);
            found.map(|(_, value)| (*value).to_owned())
        })
    }

    #[test]
    fn a_password_is_only_for_its_host() {
        let secret = [
            (PASSWORD, "s3cret"),
            (LOGIN, "deploy@build.example.com\ndeploy@build"),
        ];
        for (question, answered) in [
            ("deploy@build.example.com's password: ", true),
            ("deploy@build's password: ", true),
            ("(deploy@build.example.com) Password: ", true),
            ("(deploy@build.example.com) Hasło: ", true),
            ("(deploy@build.example.com) Verification code: ", false),
            ("deploy@jump.example.com's password: ", false),
            ("(deploy@jump.example.com) Password: ", false),
            ("root@build.example.com's password: ", false),
            ("Password: ", false),
            ("Enter passphrase for key '/home/ada/.ssh/id': ", false),
            (
                "The authenticity of host 'jump (10.0.0.1)' can't be established.",
                false,
            ),
            ("Please type 'yes', 'no' or the fingerprint: ", false),
        ] {
            let expected = answered.then(|| "s3cret".to_owned());
            assert_eq!(asked(question, &secret), expected, "{question}");
        }
        assert_eq!(asked("deploy@build's password: ", &[]), None);
    }

    #[test]
    fn a_long_name_is_cut_as_ssh_cuts_it() {
        let (user, host) = ("u".repeat(40), "h".repeat(140));
        let login = format!("{user}@{host}");
        let question = format!("{}@{}'s password: ", "u".repeat(30), "h".repeat(128));
        let secret = [(PASSWORD, "s3cret"), (LOGIN, login.as_str())];
        assert_eq!(asked(&question, &secret).as_deref(), Some("s3cret"));
    }

    #[test]
    fn only_the_confirmed_fingerprint_is_repeated() {
        let question = |fingerprint: &str| {
            format!(
                "The authenticity of host 'build (10.0.0.5)' can't be established.\n\
                 ED25519 key fingerprint is: {fingerprint}\n\
                 This key is not known by any other names.\n\
                 Are you sure you want to continue connecting (yes/no/[fingerprint])? "
            )
        };
        let shown = "SHA256:WtJyx4CwSFaGLUw+12fqs0ncvOLu+05IAEvyjune/uc";
        let trusted = [(FINGERPRINT, shown), (PASSWORD, "s3cret"), (LOGIN, "a@b")];
        assert_eq!(asked(&question(shown), &trusted).as_deref(), Some(shown));
        // Older versions end the sentence.
        let old = question(&format!("{shown}."));
        assert_eq!(asked(&old, &trusted).as_deref(), Some(shown));
        for other in ["SHA256:other", &shown[..20], &format!("{shown}x")] {
            assert_eq!(asked(&question(other), &trusted), None);
        }
        let changed = question(&format!(
            "{shown}\nBut keys of different type are already known for this host."
        ));
        assert_eq!(asked(&changed, &trusted), None);
        assert_eq!(asked("a@b's password: ", &trusted), None);
        assert_eq!(asked(&question(shown), &[(PASSWORD, "s3cret")]), None);
    }
}
