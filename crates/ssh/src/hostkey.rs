//! The key of a host: its fingerprint, and the trust in exactly the key that was shown.

/// The start of a line that `ssh` writes with `LogLevel=DEBUG1` once the host has sent its key,
/// before it looks whether the key is known. An `ssh` for a host on the way does not write it.
const SENT: &str = "debug1: Server host key: ";
const ACTION: &str = "trust.";
const HASH: &str = "SHA256:";
/// How long the base64 of a SHA-256 is, without padding.
const LENGTH: usize = 43;

/// The fingerprint of the key that the host sent, as `SHA256:…`.
#[must_use]
pub fn sent(log: &str) -> Option<&str> {
    let line = log.lines().find_map(|line| line.strip_prefix(SENT))?;
    let fingerprint = line.split_whitespace().nth(1)?;
    is_fingerprint(fingerprint).then_some(fingerprint)
}

fn is_fingerprint(text: &str) -> bool {
    text.strip_prefix(HASH).is_some_and(|hash| {
        hash.len() == LENGTH
            && hash
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/'))
    })
}

/// The ID of the action that trusts the key with this fingerprint. It carries the fingerprint, so
/// that a click trusts what the person saw and not what the host sends later.
#[must_use]
pub fn trust_action(fingerprint: &str) -> String {
    let hash = fingerprint.strip_prefix(HASH).unwrap_or(fingerprint);
    format!("{ACTION}{}", hash.replace('+', "-").replace('/', "_"))
}

/// The fingerprint that an action trusts.
#[must_use]
pub fn trusted(action: &str) -> Option<String> {
    let hash = action.strip_prefix(ACTION)?;
    let fingerprint = format!("{HASH}{}", hash.replace('-', "+").replace('_', "/"));
    is_fingerprint(&fingerprint).then_some(fingerprint)
}

/// Whether `ssh` has written the key that the person confirmed to `known_hosts`.
#[must_use]
pub fn is_stored(log: &str) -> bool {
    log.lines()
        .any(|line| line.starts_with("Warning: Permanently added "))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "SHA256:WtJyx4CwSFaGLUw+12fqs0ncvOLu+05IAEvyjune/uc";

    #[test]
    fn the_fingerprint_comes_from_the_line_of_this_connection() {
        let log = format!("debug1: x\r\n{SENT}ssh-ed25519 {KEY}\r\ndebug1: y\r\n");
        assert_eq!(sent(&log), Some(KEY));
        assert_eq!(sent("Host key verification failed.\r\n"), None);
        assert_eq!(sent(&format!("{SENT}ssh-rsa MD5:aa:bb")), None);
    }

    #[test]
    fn an_action_has_the_whole_fingerprint() {
        let action = trust_action(KEY);
        assert!(action.len() <= 96 && !action.contains(['+', '/', ':']));
        assert_eq!(trusted(&action).as_deref(), Some(KEY));
        for wrong in ["fingerprint", "trust.", "trust.yes", "trust.abc def"] {
            assert_eq!(trusted(wrong), None, "{wrong}");
        }
    }
}
