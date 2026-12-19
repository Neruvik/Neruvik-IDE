//! Talking to a remote: what a push sends, how a rejected push is told apart from other
//! failures, how a pull joins the remote's commits, and which client-side hooks will run.

use super::{Path, PathBuf, git};
use serde::{Deserialize, Serialize};
use std::process::Command;

/// How a pull joins the commits of the remote branch with the local ones.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PullStrategy {
    /// Create a merge commit when the branches have diverged.
    Merge,
    /// Replay the local commits on top of the remote ones.
    Rebase,
    /// Only move the branch forward; a diverged branch is an error.
    #[default]
    FastForwardOnly,
}

impl PullStrategy {
    pub const ALL: [Self; 3] = [Self::Merge, Self::Rebase, Self::FastForwardOnly];

    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Merge => t!("git.pull.merge"),
            Self::Rebase => t!("git.pull.rebase"),
            Self::FastForwardOnly => t!("git.pull.ff_only"),
        }
    }

    /// The flags that make `git pull` follow this strategy.
    pub fn flags(self) -> &'static [&'static str] {
        match self {
            Self::Merge => &["--no-rebase", "--no-edit"],
            Self::Rebase => &["--rebase"],
            Self::FastForwardOnly => &["--ff-only"],
        }
    }
}

/// What a push sends and where.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PushOptions {
    /// The remote and the branch on it, empty for the current branch's own name. `None` is a plain
    /// `git push` to the upstream.
    pub target: Option<(String, String)>,
    pub set_upstream: bool,
    pub tags: bool,
    /// Overwrite the remote branch, but only when nobody else changed it since the last fetch.
    pub force_with_lease: bool,
}

impl PushOptions {
    /// The push of the panel's buttons: to the upstream, or to `origin` the first time.
    pub fn simple(has_upstream: bool) -> Self {
        Self {
            target: (!has_upstream).then(|| ("origin".to_owned(), String::new())),
            set_upstream: !has_upstream,
            tags: false,
            force_with_lease: false,
        }
    }

    pub fn args(&self) -> Vec<String> {
        let mut args = vec!["push".to_owned()];
        if self.set_upstream {
            args.push("-u".to_owned());
        }
        if self.tags {
            args.push("--tags".to_owned());
        }
        if self.force_with_lease {
            args.push("--force-with-lease".to_owned());
        }
        if let Some((remote, branch)) = &self.target {
            args.push(remote.clone());
            args.push(if branch.is_empty() {
                "HEAD".to_owned()
            } else {
                format!("HEAD:refs/heads/{branch}")
            });
        }
        args
    }
}

/// Why git refused a push that reached the remote.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rejection {
    /// The remote branch has commits the local branch lacks.
    Behind,
    /// `--force-with-lease` found that the remote branch moved since it was last fetched.
    Stale,
}

/// A failed push, told apart so the dialog can offer the way out.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Failure {
    Rejected { reason: Rejection, detail: String },
    Other(String),
}

pub fn classify(message: &str) -> Failure {
    let line = message
        .lines()
        .find(|line| line.contains("[rejected]"))
        .map(str::trim);
    match line {
        Some(line) if line.contains("stale info") => Failure::Rejected {
            reason: Rejection::Stale,
            detail: line.to_owned(),
        },
        Some(line) if line.contains("fetch first") || line.contains("non-fast-forward") => {
            Failure::Rejected {
                reason: Rejection::Behind,
                detail: line.to_owned(),
            }
        }
        _ => Failure::Other(message.trim().to_owned()),
    }
}

/// Run a git command that talks to a remote and return what it printed (hooks included).
/// Prompts are off: a push that needs a password fails instead of hanging.
pub fn run_logged(root: &Path, args: &[String]) -> Result<String, String> {
    let mut command: Command = git(root);
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes")
        .args(args);
    run_command_logged(command)
}

/// Run `command` and return its stderr and stdout, or the same text as the error when it fails.
pub fn run_command_logged(mut command: Command) -> Result<String, String> {
    let output = command
        .output()
        .map_err(|error| t!("git.error.spawn", error = error).into_owned())?;
    let mut text = String::from_utf8_lossy(&output.stderr).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stdout));
    let text = text.trim().to_owned();
    if output.status.success() {
        Ok(text)
    } else if text.is_empty() {
        Err(t!("git.error.failed", status = output.status).into_owned())
    } else {
        Err(text)
    }
}

pub fn push_with(root: &Path, options: &PushOptions) -> Result<String, String> {
    run_logged(root, &options.args())
}

/// Join the remote's commits into the current branch. With `from`, that remote branch is used
/// instead of the upstream, which is what a rejected push needs.
pub fn pull_with(
    root: &Path,
    strategy: PullStrategy,
    from: Option<&(String, String)>,
) -> Result<String, String> {
    let mut args = vec!["pull".to_owned()];
    args.extend(strategy.flags().iter().map(|flag| (*flag).to_owned()));
    if let Some((remote, branch)) = from {
        args.push(remote.clone());
        args.push(branch.clone());
    }
    run_logged(root, &args)
}

/// A commit a push would send.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Outgoing {
    pub hash: String,
    pub subject: String,
    pub when: String,
}

/// The configured remotes.
pub fn remotes(root: &Path) -> Vec<String> {
    let mut command = git(root);
    command.arg("remote");
    let output = super::run(command, &[]).unwrap_or_default();
    String::from_utf8_lossy(&output)
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The commits of HEAD that `remote`'s `branch` lacks, newest first, at most 200. A branch the
/// remote does not have yet lacks every commit no branch of that remote has.
pub fn outgoing(root: &Path, remote: &str, branch: &str) -> Result<Vec<Outgoing>, String> {
    let tracking = format!("refs/remotes/{remote}/{branch}");
    let mut exists = git(root);
    exists.args(["rev-parse", "--verify", "--quiet", &tracking]);
    let known = super::run(exists, &[]).is_ok();
    let mut command = git(root);
    command.args(["log", "--max-count=200", "--format=%h%x1f%s%x1f%cr"]);
    if known {
        command.arg(format!("{tracking}..HEAD"));
    } else {
        command
            .arg("HEAD")
            .arg("--not")
            .arg(format!("--remotes={remote}"));
    }
    let output = super::run(command, &[128])?;
    Ok(String::from_utf8_lossy(&output)
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\u{1f}');
            Some(Outgoing {
                hash: parts.next()?.to_owned(),
                subject: parts.next()?.to_owned(),
                when: parts.next().unwrap_or_default().to_owned(),
            })
        })
        .collect())
}

/// The hooks among `names` that git would run: present in the hooks folder and executable.
pub fn installed_hooks(root: &Path, names: &[&str]) -> Vec<String> {
    let mut command = git(root);
    command.args(["rev-parse", "--git-path", "hooks"]);
    let Ok(output) = super::run(command, &[]) else {
        return Vec::new();
    };
    let folder = PathBuf::from(String::from_utf8_lossy(&output).trim());
    let folder = if folder.is_absolute() {
        folder
    } else {
        root.join(folder)
    };
    names
        .iter()
        .filter(|name| is_hook(&folder.join(name)))
        .map(|name| (*name).to_owned())
        .collect()
}

fn is_hook(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Hooks that run when a commit is made.
pub const COMMIT_HOOKS: [&str; 4] = [
    "pre-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_arguments_follow_the_options() {
        assert_eq!(PushOptions::simple(true).args(), ["push"]);
        assert_eq!(
            PushOptions::simple(false).args(),
            ["push", "-u", "origin", "HEAD"]
        );
        let all = PushOptions {
            target: Some(("up".into(), "topic".into())),
            set_upstream: false,
            tags: true,
            force_with_lease: true,
        };
        assert_eq!(
            all.args(),
            [
                "push",
                "--tags",
                "--force-with-lease",
                "up",
                "HEAD:refs/heads/topic"
            ]
        );
    }

    #[test]
    fn a_rejected_push_is_told_apart_from_other_failures() {
        let behind = "To /tmp/o.git\n ! [rejected]        main -> main (fetch first)\nerror: failed to push some refs";
        assert!(matches!(
            classify(behind),
            Failure::Rejected {
                reason: Rejection::Behind,
                ..
            }
        ));
        let stale = " ! [rejected]        main -> main (stale info)";
        assert!(matches!(
            classify(stale),
            Failure::Rejected {
                reason: Rejection::Stale,
                ..
            }
        ));
        let protected = " ! [remote rejected] main -> main (protected branch hook declined)";
        assert!(matches!(classify(protected), Failure::Other(_)));
        assert!(matches!(
            classify("fatal: Authentication failed"),
            Failure::Other(_)
        ));
    }

    #[test]
    fn pull_strategies_pass_their_flags() {
        assert_eq!(PullStrategy::default(), PullStrategy::FastForwardOnly);
        assert_eq!(PullStrategy::Rebase.flags(), ["--rebase"]);
        assert_eq!(PullStrategy::Merge.flags(), ["--no-rebase", "--no-edit"]);
    }
}
