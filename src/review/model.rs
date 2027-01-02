//! Pull requests, checks, comments and diffs as the forges report them, and how their output is
//! parsed.

use super::{HashMap, Value};
use crate::badge::Tone;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Author {
    pub login: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Check {
    pub status: Option<String>,
    pub conclusion: Option<String>,
    pub state: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub author: Author,
    pub head_ref_name: String,
    pub head_ref_oid: String,
    pub base_ref_name: String,
    pub updated_at: String,
    pub is_draft: bool,
    pub review_decision: String,
    pub status_check_rollup: Vec<Check>,
    pub url: String,
    /// GitLab base, start and head commits, needed to comment on a line.
    #[serde(skip)]
    pub diff_refs: Option<(String, String, String)>,
}

/// The version of a file that a line belongs to: the one before the change, or the one after it.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Side {
    Left,
    #[default]
    Right,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Self::Left => "LEFT",
            Self::Right => "RIGHT",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct LineComment {
    pub id: u64,
    pub body: String,
    pub path: String,
    pub line: Option<u32>,
    pub side: Option<Side>,
    pub created_at: String,
    pub original_line: Option<u32>,
    pub user: Author,
    pub in_reply_to_id: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Note {
    pub author: Author,
    pub body: String,
    pub state: String,
    /// When it was written; a review says when it was submitted.
    #[serde(alias = "submittedAt")]
    pub created_at: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Conversation {
    pub comments: Vec<Note>,
    pub reviews: Vec<Note>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiffLine {
    pub text: String,
    pub path: Option<String>,
    pub old: Option<u32>,
    pub new: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ci {
    Passed,
    Failed,
    Running,
    None,
}

pub fn ci(checks: &[Check]) -> Ci {
    if checks.is_empty() {
        return Ci::None;
    }
    let value = |field: &Option<String>| field.as_deref().unwrap_or_default().to_ascii_uppercase();
    if checks.iter().any(|check| {
        matches!(
            value(&check.conclusion).as_str(),
            "FAILURE" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED" | "STARTUP_FAILURE"
        ) || matches!(value(&check.state).as_str(), "FAILURE" | "ERROR")
    }) {
        Ci::Failed
    } else if checks.iter().any(|check| {
        (check.status.is_some() && value(&check.status) != "COMPLETED")
            || matches!(value(&check.state).as_str(), "PENDING" | "EXPECTED")
    }) {
        Ci::Running
    } else {
        Ci::Passed
    }
}

impl Ci {
    pub(super) fn label(self) -> (Cow<'static, str>, Tone) {
        match self {
            Self::Passed => (t!("review.ci.passed"), Tone::Success),
            Self::Failed => (t!("review.ci.failed"), Tone::Error),
            Self::Running => (t!("review.ci.running"), Tone::Warning),
            Self::None => (t!("review.ci.none"), Tone::Neutral),
        }
    }
}

/// `2026-12-31T18:21:40Z`, also with fractions of a second and another offset, in seconds since
/// 1970.
pub(super) fn seconds(time: &str) -> Option<i64> {
    let (date, clock) = time.split_once('T')?;
    let mut date = date.splitn(3, '-').map(str::parse::<i64>);
    let (year, month, day) = (date.next()?.ok()?, date.next()?.ok()?, date.next()?.ok()?);
    let at = clock.find(['Z', '+', '-']).unwrap_or(clock.len());
    let (clock, zone) = clock.split_at(at);
    let mut clock = clock.splitn(3, ':');
    let hour = clock.next()?.parse::<i64>().ok()?;
    let minute = clock.next()?.parse::<i64>().ok()?;
    let second = clock.next()?.split('.').next()?.parse::<i64>().ok()?;
    let offset = match zone.get(..1) {
        Some(sign @ ("+" | "-")) => {
            let (hours, minutes) = zone[1..].split_once(':').unwrap_or((&zone[1..], "0"));
            let ahead = hours.parse::<i64>().ok()? * 3600 + minutes.parse::<i64>().ok()? * 60;
            if sign == "+" { ahead } else { -ahead }
        }
        _ => 0,
    };
    // The days of a year that begins in March, so that the leap day is its last.
    let year = if month > 2 { year } else { year - 1 };
    let in_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days =
        365 * year + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + in_year
            - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

/// How long ago `time` was, or nothing when it cannot be read.
pub(super) fn ago(time: &str) -> String {
    seconds(time).map_or_default(|time| crate::history::ago(time, crate::history::now()))
}

/// The verdict of a review that has one.
pub(super) fn decision(value: &str) -> Option<(Cow<'static, str>, Tone)> {
    match value {
        "APPROVED" => Some((t!("review.decision.approved"), Tone::Success)),
        "CHANGES_REQUESTED" => Some((t!("review.decision.changes_requested"), Tone::Error)),
        _ => None,
    }
}

pub fn parse_diff(text: &str) -> Vec<DiffLine> {
    let mut lines = Vec::new();
    let mut path: Option<String> = None;
    let (mut old, mut new) = (0u32, 0u32);
    let mut in_hunk = false;
    for line in text.lines() {
        let mut entry = DiffLine {
            text: line.to_owned(),
            path: None,
            old: None,
            new: None,
        };
        if line.starts_with("diff --git ") {
            in_hunk = false;
            path = None;
        } else if let Some(target) = line.strip_prefix("+++ ") {
            path = target.strip_prefix("b/").map(str::to_owned);
        } else if let Some(header) = line.strip_prefix("@@ ") {
            let mut numbers = header.split_whitespace();
            let start = |part: Option<&str>| {
                part.and_then(|part| part[1..].split(',').next()?.parse::<u32>().ok())
                    .unwrap_or(1)
            };
            old = start(numbers.next());
            new = start(numbers.next());
            in_hunk = true;
        } else if in_hunk {
            entry.path.clone_from(&path);
            match line.chars().next() {
                Some('+') => {
                    entry.new = Some(new);
                    new += 1;
                }
                Some('-') => {
                    entry.old = Some(old);
                    old += 1;
                }
                Some('\\') => entry.path = None,
                _ => {
                    entry.old = Some(old);
                    entry.new = Some(new);
                    old += 1;
                    new += 1;
                }
            }
        }
        lines.push(entry);
    }
    lines
}

pub fn comments(text: &str) -> Vec<LineComment> {
    serde_json::Deserializer::from_str(text)
        .into_iter::<Vec<LineComment>>()
        .map_while(Result::ok)
        .flatten()
        .collect()
}

pub fn threads(comments: &[LineComment]) -> Vec<(&LineComment, Vec<&LineComment>)> {
    comments
        .iter()
        .filter(|comment| comment.in_reply_to_id.is_none())
        .map(|root| {
            let replies = comments
                .iter()
                .filter(|comment| comment.in_reply_to_id == Some(root.id))
                .collect();
            (root, replies)
        })
        .collect()
}

pub fn thread_states(text: &str) -> HashMap<u64, (String, bool)> {
    let value: Value = serde_json::from_str(text).unwrap_or_default();
    value["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|thread| {
            let root = thread["comments"]["nodes"][0]["databaseId"].as_u64()?;
            let id = thread["id"].as_str()?.to_owned();
            Some((root, (id, thread["isResolved"].as_bool().unwrap_or(false))))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_collapse_to_one_status() {
        let check = |status: &str, conclusion: &str| Check {
            status: Some(status.into()),
            conclusion: (!conclusion.is_empty()).then(|| conclusion.into()),
            state: None,
        };
        assert_eq!(ci(&[]), Ci::None);
        assert_eq!(
            ci(&[check("COMPLETED", "SUCCESS"), check("COMPLETED", "SKIPPED")]),
            Ci::Passed
        );
        assert_eq!(
            ci(&[check("IN_PROGRESS", ""), check("COMPLETED", "SUCCESS")]),
            Ci::Running
        );
        assert_eq!(
            ci(&[check("IN_PROGRESS", ""), check("COMPLETED", "FAILURE")]),
            Ci::Failed
        );
        let status = Check {
            status: None,
            conclusion: None,
            state: Some("PENDING".into()),
        };
        assert_eq!(ci(&[status]), Ci::Running);
    }

    #[test]
    fn times_of_both_forges_are_read() {
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(seconds("2024-02-29T12:30:05Z"), Some(1_709_209_805));
        assert_eq!(
            seconds("2024-02-29T14:30:05.123+02:00"),
            Some(1_709_209_805)
        );
        assert_eq!(seconds("2024-02-29"), None);
        assert_eq!(seconds(""), None);
    }

    #[test]
    fn pull_requests_parse_from_gh() {
        let text = r#"[{"author":{"login":"wgorzawski"},"headRefName":"docs/plan","headRefOid":"649557f","isDraft":false,"number":2,"reviewDecision":"","statusCheckRollup":[{"__typename":"CheckRun","conclusion":"SUCCESS","status":"COMPLETED"}],"title":"Plan","url":"https://github.com/o/r/pull/2"}]"#;
        let pulls: Vec<PullRequest> = serde_json::from_str(text).unwrap();
        assert_eq!(pulls[0].number, 2);
        assert_eq!(pulls[0].head_ref_name, "docs/plan");
        assert_eq!(ci(&pulls[0].status_check_rollup), Ci::Passed);
    }

    #[test]
    fn diff_lines_carry_paths_and_numbers() {
        let diff = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -10,3 +10,4 @@ fn x()\n keep\n-old\n+new\n+more\n tail\n\\ No newline at end of file\n";
        let lines = parse_diff(diff);
        let find = |text: &str| lines.iter().find(|line| line.text == text).unwrap();
        assert_eq!(find("--- a/src/a.rs").path, None);
        assert_eq!(find(" keep").old, Some(10));
        assert_eq!(find(" keep").new, Some(10));
        assert_eq!(find("-old").old, Some(11));
        assert_eq!(find("-old").new, None);
        assert_eq!(find("+new").new, Some(11));
        assert_eq!(find("+more").new, Some(12));
        assert_eq!(find(" tail").old, Some(12));
        assert_eq!(find(" tail").new, Some(13));
        assert_eq!(find("+more").path.as_deref(), Some("src/a.rs"));
        assert_eq!(lines.last().unwrap().path, None);
    }

    #[test]
    fn paginated_comment_pages_are_joined() {
        let text = r#"[{"id":1,"body":"a ] b","path":"x.rs","line":3,"user":{"login":"u"}}][{"id":2,"body":"c","path":"x.rs","in_reply_to_id":1,"user":{"login":"v"}}]"#;
        let parsed = comments(text);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].body, "a ] b");
        assert_eq!(parsed[1].in_reply_to_id, Some(1));
    }

    #[test]
    fn thread_states_map_root_comments() {
        let text = r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[
            {"id":"PRRT_1","isResolved":true,"comments":{"nodes":[{"databaseId":11}]}},
            {"id":"PRRT_2","isResolved":false,"comments":{"nodes":[{"databaseId":12}]}}]}}}}}"#;
        let states = thread_states(text);
        assert_eq!(states[&11], ("PRRT_1".to_owned(), true));
        assert_eq!(states[&12], ("PRRT_2".to_owned(), false));
        assert!(thread_states("{}").is_empty());
    }

    #[test]
    fn replies_group_under_their_thread() {
        let comment = |id, reply| LineComment {
            id,
            in_reply_to_id: reply,
            ..LineComment::default()
        };
        let comments = [
            comment(1, None),
            comment(2, Some(1)),
            comment(3, None),
            comment(4, Some(1)),
        ];
        let threads = threads(&comments);
        assert_eq!(threads.len(), 2);
        assert_eq!(
            threads[0].1.iter().map(|c| c.id).collect::<Vec<_>>(),
            [2, 4]
        );
        assert!(threads[1].1.is_empty());
    }
}
