//! What the forge CLI is asked: the verdict with its comments, a reply, a thread that is settled.

use super::model::PullRequest;
use super::{Kept, Pending, gitlab};
use serde_json::json;
use std::collections::HashMap;

/// A call of the CLI, with what it reads from its input.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Request {
    pub args: Vec<String>,
    pub input: Option<String>,
}

impl From<Vec<String>> for Request {
    fn from(args: Vec<String>) -> Self {
        Self { args, input: None }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Verdict {
    #[default]
    Comment,
    RequestChanges,
    Approve,
}

/// The calls that send a review, one after another. The first ones are the comments, for a forge
/// that takes them one by one: `comments` says how many.
#[derive(Debug, Default)]
pub(super) struct Sending {
    pub comments: usize,
    pub requests: Vec<Request>,
    /// Fails without harm: an approval is taken back that was never given.
    pub last: Option<Request>,
}

/// The review in one request: GitHub takes all of it or nothing.
pub(super) fn to_github(pull: &PullRequest, kept: &Kept, verdict: Verdict) -> Sending {
    let event = match verdict {
        Verdict::Comment => "COMMENT",
        Verdict::RequestChanges => "REQUEST_CHANGES",
        Verdict::Approve => "APPROVE",
    };
    let comments: Vec<_> = kept
        .pending
        .iter()
        .map(|Pending { spot, body }| {
            json!({
                "path": spot.path,
                "line": spot.line,
                "side": spot.side.name(),
                "body": body,
            })
        })
        .collect();
    let mut review = json!({
        "commit_id": pull.head_ref_oid,
        "event": event,
        "comments": comments,
    });
    if !kept.body.trim().is_empty() {
        review["body"] = kept.body.trim().into();
    }
    // Through the input: an argument that begins with "@" would be read as the name of a file.
    let args = [
        "api",
        "-X",
        "POST",
        &format!("repos/{{owner}}/{{repo}}/pulls/{}/reviews", pull.number),
        "--input",
        "-",
    ];
    Sending {
        requests: vec![Request {
            args: args.map(str::to_owned).to_vec(),
            input: Some(review.to_string()),
        }],
        ..Sending::default()
    }
}

/// GitLab has no review as a whole: the comments, the text and the approval are apart.
pub(super) fn to_gitlab(
    pull: &PullRequest,
    kept: &Kept,
    verdict: Verdict,
) -> Result<Sending, String> {
    let number = pull.number;
    let mut requests: Vec<Request> = Vec::new();
    if !kept.pending.is_empty() {
        let refs = pull
            .diff_refs
            .as_ref()
            .ok_or_else(|| t!("review.error.no_diff_refs").into_owned())?;
        for Pending { spot, body } in &kept.pending {
            requests.push(gitlab::line_comment(number, refs, spot, body).into());
        }
    }
    if !kept.body.trim().is_empty() {
        requests.push(gitlab::note(number, kept.body.trim()).into());
    }
    if verdict == Verdict::Approve {
        requests.push(gitlab::approval(number, true).into());
    }
    let taken_back = verdict == Verdict::RequestChanges;
    Ok(Sending {
        comments: kept.pending.len(),
        requests,
        last: taken_back.then(|| gitlab::approval(number, false).into()),
    })
}

/// A reply goes out at once: it answers someone, and is no part of the verdict.
pub(super) fn reply(
    number: u64,
    (root, body): (u64, &str),
    discussions: Option<&HashMap<u64, String>>,
) -> Result<Request, String> {
    let Some(discussions) = discussions else {
        let args = [
            "api".to_owned(),
            "-X".into(),
            "POST".into(),
            format!("repos/{{owner}}/{{repo}}/pulls/{number}/comments/{root}/replies"),
            "-f".into(),
            format!("body={body}"),
        ];
        return Ok(args.to_vec().into());
    };
    discussions
        .get(&root)
        .map(|discussion| gitlab::reply(number, discussion, body).into())
        .ok_or_else(|| t!("review.error.no_thread").into_owned())
}

pub(super) fn settle(lab: bool, number: u64, (thread, settled): (&str, bool)) -> Request {
    if lab {
        return gitlab::resolve(number, thread, settled).into();
    }
    let mutation = if settled {
        "resolveReviewThread"
    } else {
        "unresolveReviewThread"
    };
    let args = [
        "api".to_owned(),
        "graphql".into(),
        "-f".into(),
        format!("query=mutation($id:ID!){{{mutation}(input:{{threadId:$id}}){{thread{{id}}}}}}"),
        "-f".into(),
        format!("id={thread}"),
    ];
    args.to_vec().into()
}

#[cfg(test)]
mod tests {
    use super::super::model::Side;
    use super::super::{Kept, Spot};
    use super::*;

    fn kept() -> Kept {
        let comment = |line, body: &str| Pending {
            spot: Spot {
                path: "src/a.rs".into(),
                line,
                side: Side::Right,
                ..Spot::default()
            },
            body: body.into(),
        };
        Kept {
            pending: vec![comment(3, "@team why?"), comment(9, "Test?")],
            body: " Good direction. \n".into(),
            ..Kept::default()
        }
    }

    #[test]
    fn github_gets_the_comments_with_the_verdict() {
        let pull = PullRequest {
            number: 7,
            head_ref_oid: "abc".into(),
            ..PullRequest::default()
        };
        let sending = to_github(&pull, &kept(), Verdict::RequestChanges);
        assert_eq!(sending.requests.len(), 1);
        let input = sending.requests[0].input.as_deref().unwrap_or_default();
        let sent: serde_json::Value = serde_json::from_str(input).unwrap_or_default();
        assert_eq!(sent["event"], "REQUEST_CHANGES");
        assert_eq!(sent["commit_id"], "abc");
        assert_eq!(sent["body"], "Good direction.");
        assert_eq!(sent["comments"][0]["body"], "@team why?");
        assert_eq!(sent["comments"][1]["line"], 9);
        assert_eq!(sent["comments"][1]["side"], "RIGHT");
        let bare = to_github(&pull, &Kept::default(), Verdict::Approve);
        let input = bare.requests[0].input.as_deref().unwrap_or_default();
        assert!(!input.contains("body"), "{input}");
    }

    #[test]
    fn gitlab_gets_the_comments_first_and_the_approval_last() {
        let mut pull = PullRequest {
            number: 7,
            ..PullRequest::default()
        };
        assert!(to_gitlab(&pull, &kept(), Verdict::Approve).is_err());
        pull.diff_refs = Some(("b".into(), "s".into(), "h".into()));
        let sending = to_gitlab(&pull, &kept(), Verdict::Approve).expect("the version is known");
        assert_eq!((sending.comments, sending.requests.len()), (2, 4));
        let last = sending.requests[3].args.join(" ");
        assert!(last.ends_with("/approve"), "{last}");
        let sending = to_gitlab(&pull, &kept(), Verdict::RequestChanges).expect("a version");
        assert_eq!(sending.requests.len(), 3);
        assert!(sending.last.is_some());
    }

    #[test]
    fn a_reply_on_gitlab_needs_its_discussion() {
        assert!(reply(7, (1, "Yes"), None).is_ok());
        assert!(reply(7, (1, "Yes"), Some(&HashMap::new())).is_err());
    }
}
