//! Why `ssh` could not connect, from what it wrote.
//!
//! It ends with 255 for every failure of its own, and only its messages tell them apart. OpenSSH
//! does not translate them, but the reasons that it takes from the system can be translated on
//! Windows. So only texts of OpenSSH are looked for.

use crate::hostkey;

/// The exit code of `ssh` when it failed itself. A program there can have the same one.
pub const FAILED: i32 = 255;
/// How much of a message is shown.
const LONGEST: usize = 300;

/// Why there is no connection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Trouble {
    /// No computer has this name.
    Name {
        host: String,
    },
    /// The computer refuses connections to the port.
    Closed {
        host: String,
        port: String,
    },
    /// The computer does not answer, or cannot be reached.
    Silent {
        host: Option<String>,
    },
    /// The key of the host is in no file with known keys.
    UnknownKey {
        fingerprint: String,
    },
    /// Another key is known for the host. `known` is the file and line that has it.
    ChangedKey {
        fingerprint: String,
        known: Option<String>,
    },
    /// The key of the host was revoked.
    RevokedKey,
    /// The host did not let the user in. `methods` are the ways that it offers.
    Refused {
        methods: Vec<String>,
    },
    /// The connection to a host on the way (`ProxyJump`, `ProxyCommand`) failed.
    OnTheWay {
        reason: String,
    },
    Other {
        reason: String,
    },
}

/// The messages in a log with `LogLevel=DEBUG1`, without the lines for debugging.
fn messages(log: &str) -> impl DoubleEndedIterator<Item = &str> + Clone {
    log.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("debug"))
}

/// The last message, which is the reason of a failure.
#[must_use]
pub fn reason(log: &str) -> String {
    let last = messages(log).next_back().unwrap_or_default();
    last[..last.floor_char_boundary(LONGEST)].to_owned()
}

/// Reads a log of `ssh` with `LogLevel=DEBUG1` that ended with [`FAILED`].
#[must_use]
pub fn read(log: &str) -> Trouble {
    let has = |text: &str| messages(log).any(|line| line.contains(text));
    let find = |text: &str| messages(log).find(|line| line.contains(text));
    let after = |text: &str| {
        find(text).and_then(|line| {
            line.split_once(text)
                .map(|(_, rest)| rest.trim_end_matches('.'))
        })
    };
    let fingerprint = hostkey::sent(log).map(str::to_owned);
    // Without a key of the host, what follows is about one on the way.
    if let Some(fingerprint) = fingerprint {
        if has("REVOKED HOST KEY DETECTED") {
            return Trouble::RevokedKey;
        }
        if has("REMOTE HOST IDENTIFICATION HAS CHANGED")
            || has("has changed and you have requested")
        {
            let offending = messages(log)
                .filter(|line| line.starts_with("Offending "))
                .find_map(|line| line.split_once(" key in "));
            let known = offending.map(|(_, place)| place.to_owned());
            return Trouble::ChangedKey { fingerprint, known };
        }
        if has("host key is known for") || has("Host key verification failed") {
            return Trouble::UnknownKey { fingerprint };
        }
        if let Some(methods) = after("Permission denied (") {
            let methods = methods.trim_end_matches(')').split(',').map(str::to_owned);
            return Trouble::Refused {
                methods: methods.collect(),
            };
        }
        if has("Too many authentication failures") {
            return Trouble::Refused {
                methods: Vec::new(),
            };
        }
    } else if let Some(line) =
        find("Host key verification failed").or_else(|| find("Permission denied ("))
    {
        return Trouble::OnTheWay {
            reason: line.to_owned(),
        };
    }
    if let Some(rest) = after("Could not resolve hostname ") {
        let host = rest.split_once(": ").map_or(rest, |(host, _)| host);
        return Trouble::Name { host: host.into() };
    }
    if let Some(rest) = after("connect to host ") {
        let mut words = rest.split_whitespace();
        let host = words.next().unwrap_or_default().to_owned();
        let port = words.nth(1).unwrap_or_default().trim_end_matches(':');
        if rest.ends_with("Connection refused") {
            let port = port.to_owned();
            return Trouble::Closed { host, port };
        }
        return Trouble::Silent { host: Some(host) };
    }
    if has("timed out") || has("not responding") {
        return Trouble::Silent { host: None };
    }
    Trouble::Other {
        reason: reason(log),
    }
}

/// Texts at the end of the errors when a connection was lost while a program ran on `host`, the
/// name that `ssh` uses.
#[must_use]
pub fn lost(host: &str) -> Vec<String> {
    vec![
        format!("Connection to {host} closed by remote host"),
        format!("Timeout, server {host} not responding"),
        format!("Read from remote host {host}"),
        "client_loop: send disconnect".into(),
        "client_loop: ssh_packet_write_poll".into(),
    ]
}

/// Texts at the end of the errors when `ssh` ended before the program could start.
#[must_use]
pub fn never_connected(user: &str, host: &str) -> Vec<String> {
    vec![
        "ssh: connect to host ".into(),
        "ssh: Could not resolve hostname ".into(),
        format!("{user}@{host}: Permission denied ("),
        "Host key verification failed.".into(),
        "kex_exchange_identification: ".into(),
        "Connection timed out during banner exchange".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "SHA256:WtJyx4CwSFaGLUw+12fqs0ncvOLu+05IAEvyjune/uc";

    /// The log of a connection that got the key of the host.
    fn reached(rest: &str) -> String {
        format!(
            "debug1: OpenSSH_10.6p2, OpenSSL 4.1.1 1 Dec 2026\r\n\
             debug1: Connecting to 127.0.0.1 [127.0.0.1] port 32773.\r\n\
             debug1: Server host key: ssh-ed25519 {KEY}\r\n{rest}"
        )
    }

    // The texts are those of OpenSSH 10.6.

    #[test]
    fn host_keys_are_told_apart() {
        let unknown = "No ED25519 host key is known for [127.0.0.1]:32773 and you have requested \
                       strict checking.\r\nHost key verification failed.\r\n";
        let fingerprint = || KEY.to_owned();
        assert_eq!(
            read(&reached(unknown)),
            Trouble::UnknownKey {
                fingerprint: fingerprint()
            }
        );
        let changed = format!(
            "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\r\n\
             @    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\r\n\
             @@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\r\n\
             IT IS POSSIBLE THAT SOMEONE IS DOING SOMETHING NASTY!\r\n\
             The fingerprint for the ED25519 key sent by the remote host is\n{KEY}.\r\n\
             Add correct host key in /home/ada/.ssh/known_hosts to get rid of this message.\r\n\
             Offending ED25519 key in /home/ada/.ssh/known_hosts:3\r\n\
             Host key for [127.0.0.1]:32773 has changed and you have requested strict checking.\r\n\
             Host key verification failed.\r\n"
        );
        assert_eq!(
            read(&reached(&changed)),
            Trouble::ChangedKey {
                fingerprint: fingerprint(),
                known: Some("/home/ada/.ssh/known_hosts:3".into()),
            }
        );
        // A key of another type is a changed one too.
        let other_type = changed.replace("Offending ED25519", "Offending RSA");
        assert!(matches!(
            read(&reached(&other_type)),
            Trouble::ChangedKey { .. }
        ));
        let revoked = "@       WARNING: REVOKED HOST KEY DETECTED!               @\r\n\
                       Host key verification failed.\r\n";
        assert_eq!(read(&reached(revoked)), Trouble::RevokedKey);
    }

    #[test]
    fn a_host_on_the_way_is_not_the_host() {
        for reason in [
            "Host key verification failed.",
            "ada@127.0.0.1: Permission denied (publickey).",
        ] {
            let log = format!(
                "debug1: Executing proxy command: exec ssh -W '[build]:22' jump\r\n{reason}\r\n\
                 Connection closed by UNKNOWN port 65535\r\n"
            );
            let reason = reason.to_owned();
            assert_eq!(read(&log), Trouble::OnTheWay { reason });
        }
    }

    #[test]
    fn a_refused_login_has_the_ways_that_the_host_offers() {
        let log = reached("ada@build: Permission denied (publickey,password).\r\n");
        let methods = vec!["publickey".into(), "password".into()];
        assert_eq!(read(&log), Trouble::Refused { methods });
        let log = reached(
            "Received disconnect from 10.0.0.5 port 22:2: Too many authentication failures\r\n\
             Disconnected from 10.0.0.5 port 22\r\n",
        );
        let methods = Vec::new();
        assert_eq!(read(&log), Trouble::Refused { methods });
    }

    #[test]
    fn hosts_that_cannot_be_reached_are_told_apart() {
        let host = || Some("10.255.255.1".to_owned());
        for (log, trouble) in [
            (
                "ssh: Could not resolve hostname nie-ma.invalid: Name or service not known\r\n",
                Trouble::Name {
                    host: "nie-ma.invalid".into(),
                },
            ),
            // The reason is in the language of Windows.
            (
                "ssh: Could not resolve hostname build: Nieznany host. \r\n",
                Trouble::Name {
                    host: "build".into(),
                },
            ),
            (
                "ssh: connect to host 127.0.0.1 port 1: Connection refused\r\n",
                Trouble::Closed {
                    host: "127.0.0.1".into(),
                    port: "1".into(),
                },
            ),
            (
                "ssh: connect to host 10.255.255.1 port 22: Connection timed out\r\n",
                Trouble::Silent { host: host() },
            ),
            (
                "ssh: connect to host 10.255.255.1 port 22: No route to host\r\n",
                Trouble::Silent { host: host() },
            ),
            (
                "Connection timed out during banner exchange\r\n\
                 Connection to 127.0.0.1 port 32773 timed out\r\n",
                Trouble::Silent { host: None },
            ),
            (
                "debug1: x\r\nUnable to negotiate with 10.0.0.5 port 22: no matching host key \
                 type found. Their offer: ssh-rsa\r\n",
                Trouble::Other {
                    reason: "Unable to negotiate with 10.0.0.5 port 22: no matching host key type \
                             found. Their offer: ssh-rsa"
                        .into(),
                },
            ),
        ] {
            assert_eq!(read(log), trouble, "{log}");
        }
    }

    #[test]
    fn a_long_reason_is_cut_between_letters() {
        assert!(reason(&"ż".repeat(400)).len() <= LONGEST);
        assert_eq!(reason("debug1: a\r\n\r\n"), "");
    }

    #[test]
    fn a_lost_connection_has_the_name_of_the_host() {
        for text in [
            "Connection to 127.0.0.1 closed by remote host.\r\n",
            "Timeout, server 127.0.0.1 not responding.\r\n",
            "client_loop: send disconnect: Broken pipe\r\n",
        ] {
            assert!(lost("127.0.0.1").iter().any(|lost| text.contains(lost)));
            assert!(
                !never_connected("ada", "127.0.0.1")
                    .iter()
                    .any(|never| text.contains(never))
            );
        }
        let other = "Connection to github.com closed by remote host.";
        assert!(!lost("127.0.0.1").iter().any(|lost| other.contains(lost)));
    }
}
