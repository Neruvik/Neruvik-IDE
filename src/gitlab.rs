//! Merge requests on GitLab through `glab api`, mapped onto the GitHub review model.
use crate::review::{Author, Check, Conversation, LineComment, Note, PullRequest, Side, Spot};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Forge {
    #[default]
    GitHub,
    GitLab,
}

impl Forge {
    /// GitLab when the remote's host names GitLab, GitHub otherwise.
    pub fn from_remote(url: &str) -> Self {
        let host = url
            .split_once("://")
            .map_or(url, |(_, rest)| rest)
            .split(['/', ':'])
            .next()
            .unwrap_or_default();
        let host = host.rsplit('@').next().unwrap_or(host).to_ascii_lowercase();
        if host.contains("gitlab") {
            Self::GitLab
        } else {
            Self::GitHub
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::GitLab => "GitLab",
        }
    }
}

pub const LIST: &str = "projects/:id/merge_requests?state=opened&per_page=50";
pub const PIPELINES: &str = "projects/:id/pipelines?per_page=100";

pub fn mr(iid: u64) -> String {
    format!("projects/:id/merge_requests/{iid}")
}

pub fn diffs(iid: u64) -> String {
    format!("projects/:id/merge_requests/{iid}/diffs?per_page=100")
}

/// The file diffs of a merge request as one `git diff` style text.
pub fn unified(text: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut any = false;
    for page in serde_json::Deserializer::from_str(text).into_iter::<Vec<Value>>() {
        let page = page.map_err(|error| t!("gitlab.changes.error", error = error).into_owned())?;
        for file in page {
            any = true;
            let old = file["old_path"].as_str().unwrap_or_default();
            let new = file["new_path"].as_str().unwrap_or(old);
            out.push_str(&format!("diff --git a/{old} b/{new}\n"));
            let from = if file["new_file"].as_bool().unwrap_or(false) {
                "/dev/null".to_owned()
            } else {
                format!("a/{old}")
            };
            let to = if file["deleted_file"].as_bool().unwrap_or(false) {
                "/dev/null".to_owned()
            } else {
                format!("b/{new}")
            };
            out.push_str(&format!("--- {from}\n+++ {to}\n"));
            let diff = file["diff"].as_str().unwrap_or_default();
            out.push_str(diff);
            if !diff.is_empty() && !diff.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    if !any && !text.trim().is_empty() && !text.trim_start().starts_with('[') {
        return Err(t!("gitlab.changes.unexpected").into_owned());
    }
    Ok(out)
}

pub fn discussions(iid: u64) -> String {
    format!("projects/:id/merge_requests/{iid}/discussions?per_page=100")
}

/// Open merge requests with the status of the newest pipeline for their head commit.
pub fn merge_requests(list: &str, pipelines: &str) -> Result<Vec<PullRequest>, String> {
    let list: Vec<Value> = serde_json::from_str(list)
        .map_err(|error| t!("gitlab.list.error", error = error).into_owned())?;
    let pipelines: Vec<Value> = serde_json::from_str(pipelines).unwrap_or_default();
    let mut status: HashMap<&str, &str> = HashMap::new();
    for pipeline in &pipelines {
        if let (Some(sha), Some(state)) = (pipeline["sha"].as_str(), pipeline["status"].as_str()) {
            status.entry(sha).or_insert(state);
        }
    }
    Ok(list
        .iter()
        .map(|mr| {
            let sha = mr["sha"].as_str().unwrap_or_default();
            let pipeline = mr["head_pipeline"]["status"]
                .as_str()
                .or_else(|| status.get(sha).copied());
            merge_request(mr, pipeline)
        })
        .collect())
}

pub fn merge_request(mr: &Value, pipeline: Option<&str>) -> PullRequest {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let pipeline = pipeline.or_else(|| mr["head_pipeline"]["status"].as_str());
    PullRequest {
        number: mr["iid"].as_u64().unwrap_or_default(),
        title: text(&mr["title"]),
        author: Author {
            login: text(&mr["author"]["username"]),
        },
        head_ref_name: text(&mr["source_branch"]),
        head_ref_oid: text(&mr["sha"]),
        base_ref_name: text(&mr["target_branch"]),
        updated_at: text(&mr["updated_at"]),
        is_draft: mr["draft"].as_bool().unwrap_or(false)
            || mr["work_in_progress"].as_bool().unwrap_or(false),
        review_decision: decision(mr["detailed_merge_status"].as_str().unwrap_or_default()).into(),
        status_check_rollup: pipeline.map_or_default(|state| {
            vec![Check {
                status: None,
                conclusion: None,
                state: Some(check_state(state).into()),
            }]
        }),
        url: text(&mr["web_url"]),
        diff_refs: ["base_sha", "start_sha", "head_sha"]
            .iter()
            .map(|key| mr["diff_refs"][key].as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .map(|refs| (refs[0].clone(), refs[1].clone(), refs[2].clone())),
    }
}

/// GitLab pipeline states in the vocabulary of GitHub status contexts.
fn check_state(pipeline: &str) -> &'static str {
    match pipeline {
        "success" | "skipped" | "manual" => "SUCCESS",
        "failed" | "canceled" => "FAILURE",
        _ => "PENDING",
    }
}

fn decision(status: &str) -> &'static str {
    match status {
        "not_approved" => "REVIEW_REQUIRED",
        "mergeable" => "APPROVED",
        "requested_changes" => "CHANGES_REQUESTED",
        _ => "",
    }
}

/// Line threads (as comments with replies), their resolved state and the general notes.
pub struct Discussions {
    pub comments: Vec<LineComment>,
    /// Discussion id for the first note of every thread, for replies.
    pub ids: HashMap<u64, String>,
    pub resolved: HashMap<u64, (String, bool)>,
    pub conversation: Conversation,
}

pub fn parse_discussions(text: &str) -> Discussions {
    let pages = serde_json::Deserializer::from_str(text)
        .into_iter::<Vec<Value>>()
        .map_while(Result::ok)
        .flatten();
    let mut parsed = Discussions {
        comments: Vec::new(),
        ids: HashMap::new(),
        resolved: HashMap::new(),
        conversation: Conversation::default(),
    };
    for discussion in pages {
        let notes: Vec<&Value> = discussion["notes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|note| !note["system"].as_bool().unwrap_or(false))
            .collect();
        let Some(root) = notes.first() else {
            continue;
        };
        let author = |note: &Value| Author {
            login: note["author"]["username"]
                .as_str()
                .unwrap_or_default()
                .into(),
        };
        let body = |note: &Value| note["body"].as_str().unwrap_or_default().to_owned();
        let time = |note: &Value| note["created_at"].as_str().unwrap_or_default().to_owned();
        let position = &root["position"];
        if position.is_object() {
            let root_id = root["id"].as_u64().unwrap_or_default();
            let path = position["new_path"]
                .as_str()
                .or_else(|| position["old_path"].as_str())
                .unwrap_or_default()
                .to_owned();
            let line = position["new_line"]
                .as_u64()
                .or_else(|| position["old_line"].as_u64())
                .and_then(|line| u32::try_from(line).ok());
            for (index, note) in notes.iter().enumerate() {
                parsed.comments.push(LineComment {
                    id: note["id"].as_u64().unwrap_or_default(),
                    body: body(note),
                    path: path.clone(),
                    line,
                    side: Some(if position["new_line"].is_u64() {
                        Side::Right
                    } else {
                        Side::Left
                    }),
                    created_at: time(note),
                    original_line: line,
                    user: author(note),
                    in_reply_to_id: (index > 0).then_some(root_id),
                });
            }
            let id = discussion["id"].as_str().unwrap_or_default().to_owned();
            parsed.ids.insert(root_id, id);
            if root["resolvable"].as_bool().unwrap_or(false) {
                parsed.resolved.insert(
                    root_id,
                    (
                        discussion["id"].as_str().unwrap_or_default().to_owned(),
                        root["resolved"].as_bool().unwrap_or(false),
                    ),
                );
            }
        } else {
            parsed
                .conversation
                .comments
                .extend(notes.iter().map(|note| Note {
                    author: author(note),
                    body: body(note),
                    state: String::new(),
                    created_at: time(note),
                }));
        }
    }
    parsed
}

/// `glab api` arguments that start a line thread. A line that did not change is known by its number
/// in both versions.
pub fn line_comment(
    iid: u64,
    refs: &(String, String, String),
    spot: &Spot,
    body: &str,
) -> Vec<String> {
    let (base, start, head) = refs;
    let mut args = vec![
        "api".into(),
        "-X".into(),
        "POST".into(),
        format!("projects/:id/merge_requests/{iid}/discussions"),
        "-f".into(),
        format!("body={body}"),
        "-f".into(),
        "position[position_type]=text".into(),
        "-f".into(),
        format!("position[base_sha]={base}"),
        "-f".into(),
        format!("position[start_sha]={start}"),
        "-f".into(),
        format!("position[head_sha]={head}"),
        "-f".into(),
        format!("position[new_path]={}", spot.path),
        "-f".into(),
        format!(
            "position[old_path]={}",
            spot.old_path.as_deref().unwrap_or(&spot.path)
        ),
    ];
    let (key, other) = match spot.side {
        Side::Left => ("old_line", "new_line"),
        Side::Right => ("new_line", "old_line"),
    };
    args.extend(["-F".into(), format!("position[{key}]={}", spot.line)]);
    if let Some(line) = spot.other {
        args.extend(["-F".into(), format!("position[{other}]={line}")]);
    }
    args
}

pub fn reply(iid: u64, discussion: &str, body: &str) -> Vec<String> {
    vec![
        "api".into(),
        "-X".into(),
        "POST".into(),
        format!("projects/:id/merge_requests/{iid}/discussions/{discussion}/notes"),
        "-f".into(),
        format!("body={body}"),
    ]
}

pub fn resolve(iid: u64, discussion: &str, resolved: bool) -> Vec<String> {
    vec![
        "api".into(),
        "-X".into(),
        "PUT".into(),
        format!("projects/:id/merge_requests/{iid}/discussions/{discussion}?resolved={resolved}"),
    ]
}

pub fn note(iid: u64, body: &str) -> Vec<String> {
    vec![
        "api".into(),
        "-X".into(),
        "POST".into(),
        format!("projects/:id/merge_requests/{iid}/notes"),
        "-f".into(),
        format!("body={body}"),
    ]
}

pub fn approval(iid: u64, approve: bool) -> Vec<String> {
    vec![
        "api".into(),
        "-X".into(),
        "POST".into(),
        format!(
            "projects/:id/merge_requests/{iid}/{}",
            if approve { "approve" } else { "unapprove" }
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::{Ci, ci, threads};

    #[test]
    fn forge_follows_the_remote_host() {
        for url in [
            "git@gitlab.com:group/repo.git",
            "https://gitlab.example.org/group/sub/repo.git",
            "ssh://git@GitLab.internal:2222/a/b.git",
        ] {
            assert_eq!(Forge::from_remote(url), Forge::GitLab, "{url}");
        }
        for url in [
            "git@github.com:o/r.git",
            "https://github.com/o/gitlab-mirror.git",
            "",
        ] {
            assert_eq!(Forge::from_remote(url), Forge::GitHub, "{url}");
        }
    }

    #[test]
    fn merge_requests_take_the_newest_pipeline_of_their_head() {
        let list = r#"[{"iid":7,"title":"Fix","author":{"username":"ada"},"source_branch":"fix","sha":"abc","draft":true,"detailed_merge_status":"not_approved","web_url":"https://gitlab.com/g/r/-/merge_requests/7"},
            {"iid":8,"title":"New","author":{"username":"bob"},"source_branch":"new","sha":"def","draft":false,"detailed_merge_status":"mergeable","web_url":"u"}]"#;
        let pipelines = r#"[{"sha":"abc","status":"failed"},{"sha":"abc","status":"success"},{"sha":"zzz","status":"running"}]"#;
        let mrs = merge_requests(list, pipelines).unwrap();
        assert_eq!(mrs[0].number, 7);
        assert_eq!(mrs[0].author.login, "ada");
        assert_eq!(mrs[0].head_ref_name, "fix");
        assert!(mrs[0].is_draft);
        assert_eq!(mrs[0].review_decision, "REVIEW_REQUIRED");
        assert_eq!(ci(&mrs[0].status_check_rollup), Ci::Failed);
        assert_eq!(ci(&mrs[1].status_check_rollup), Ci::None);
        assert_eq!(mrs[1].review_decision, "APPROVED");
        assert!(merge_requests("{", "[]").is_err());
        let detail: Value = serde_json::from_str(
            r#"{"iid":7,"head_pipeline":{"status":"running"},"diff_refs":{"base_sha":"b","start_sha":"s","head_sha":"h"}}"#,
        )
        .unwrap();
        let single = merge_request(&detail, None);
        assert_eq!(ci(&single.status_check_rollup), Ci::Running);
        assert_eq!(single.diff_refs, Some(("b".into(), "s".into(), "h".into())));
    }

    #[test]
    fn discussions_become_threads_and_notes() {
        let text = r#"[{"id":"d1","notes":[
              {"id":11,"body":"Why?","author":{"username":"ada"},"resolvable":true,"resolved":false,
               "position":{"new_path":"src/a.rs","old_path":"src/a.rs","new_line":4,"old_line":null}},
              {"id":12,"body":"Because","author":{"username":"bob"},"resolvable":true,"resolved":false,
               "position":{"new_path":"src/a.rs","new_line":4}}]},
            {"id":"d2","notes":[{"id":13,"body":"approved this merge request","system":true,"author":{"username":"x"}}]},
            {"id":"d3","notes":[{"id":14,"body":"Looks good","author":{"username":"cy"}}]}]
            [{"id":"d4","notes":[{"id":15,"body":"Old","author":{"username":"ada"},"resolvable":true,"resolved":true,
               "position":{"new_path":"b.rs","new_line":null,"old_line":9}}]}]"#;
        let parsed = parse_discussions(text);
        let grouped = threads(&parsed.comments);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0].0.path, "src/a.rs");
        assert_eq!(grouped[0].0.line, Some(4));
        assert_eq!(grouped[0].1[0].body, "Because");
        assert_eq!(grouped[1].0.line, Some(9));
        assert_eq!(parsed.resolved[&11], ("d1".to_owned(), false));
        assert_eq!(parsed.resolved[&15], ("d4".to_owned(), true));
        assert_eq!(parsed.ids[&11], "d1");
        assert_eq!(parsed.conversation.comments.len(), 1);
        assert_eq!(parsed.conversation.comments[0].author.login, "cy");
    }

    #[test]
    fn file_diffs_join_into_a_git_diff() {
        let text = r#"[{"old_path":"a.rs","new_path":"a.rs","diff":"@@ -1 +1 @@\n-x\n+y\n"},
            {"old_path":"n.rs","new_path":"n.rs","new_file":true,"diff":"@@ -0,0 +1 @@\n+z"}]"#;
        let joined = unified(text).unwrap();
        assert_eq!(
            joined,
            "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-x\n+y\n\
             diff --git a/n.rs b/n.rs\n--- /dev/null\n+++ b/n.rs\n@@ -0,0 +1 @@\n+z\n"
        );
        let lines = crate::review::parse_diff(&joined);
        assert!(lines.iter().any(|line| line.text == "+z"
            && line.path.as_deref() == Some("n.rs")
            && line.new == Some(1)));
        assert_eq!(unified("[]").unwrap(), "");
        assert!(unified("{\"message\":\"404\"}").is_err());
    }

    #[test]
    fn posting_arguments_use_the_diff_position() {
        let spot = |path: &str, side| Spot {
            path: path.into(),
            line: 3,
            side,
            ..Spot::default()
        };
        let refs = ("b".to_owned(), "s".to_owned(), "h".to_owned());
        let args = line_comment(7, &refs, &spot("src/a.rs", Side::Left), "hm");
        assert!(args.contains(&"projects/:id/merge_requests/7/discussions".to_owned()));
        assert!(args.contains(&"position[old_line]=3".to_owned()));
        assert!(args.contains(&"position[head_sha]=h".to_owned()));
        assert!(
            line_comment(7, &refs, &spot("a", Side::Right), "x")
                .contains(&"position[new_line]=3".to_owned())
        );
        // A line that did not change has a number in both versions, and a file its old name.
        let kept = Spot {
            old_path: Some("b".into()),
            other: Some(2),
            ..spot("a", Side::Right)
        };
        let args = line_comment(7, &refs, &kept, "x");
        assert!(args.contains(&"position[old_line]=2".to_owned()));
        assert!(args.contains(&"position[old_path]=b".to_owned()));
        assert_eq!(
            resolve(7, "d1", true)[3],
            "projects/:id/merge_requests/7/discussions/d1?resolved=true"
        );
        assert_eq!(
            approval(7, false)[3],
            "projects/:id/merge_requests/7/unapprove"
        );
    }
}
