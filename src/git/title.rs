//! What the title bar shows of Git, and what its branch menu asks for.

use super::branches::{Branch, Job, Kind};
use super::branches_ui::Dialog;
use super::{Action, App, Context, Status, operation, panel};

/// What the branch button of the title bar shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Standing {
    /// A branch, and how far it is from the one it follows.
    Branch {
        /// None when a commit is checked out without a branch.
        name: Option<String>,
        ahead: usize,
        behind: usize,
        changed: bool,
    },
    /// Something waits to be finished.
    Stopped {
        operation: Option<operation::Kind>,
        step: Option<(usize, usize)>,
        conflicts: usize,
    },
}

impl Standing {
    fn of(status: &Status) -> Self {
        let conflicts = status.conflicts.iter().map(|file| file.count).sum();
        if status.operation.is_some() || conflicts > 0 {
            let operation = status.operation.as_ref();
            return Self::Stopped {
                operation: operation.map(|operation| operation.kind),
                step: operation.and_then(|operation| operation.step),
                conflicts,
            };
        }
        Self::Branch {
            name: status.branch.clone(),
            ahead: status.ahead,
            behind: status.behind,
            changed: status.count() > 0,
        }
    }
}

impl App {
    /// None without a repository, or before its first reading has a branch.
    pub(crate) fn git_standing(&self) -> Option<Standing> {
        if let Some(status) = &self.git.status {
            return Some(Standing::of(status));
        }
        let branch = self.workspace.as_ref()?.branch.clone()?;
        Some(Standing::Branch {
            name: Some(branch),
            ahead: 0,
            behind: 0,
            changed: false,
        })
    }

    /// The local branches with this in their names, and the remote ones once something is typed.
    pub(crate) fn branches_matching(&self, query: &str) -> Vec<&Branch> {
        let remote = !query.trim().is_empty();
        let listed = self.git.branch_tab.listing().iter();
        listed
            .filter(|branch| match branch.kind {
                Kind::Local => true,
                Kind::Remote => remote,
                Kind::Tag => false,
            })
            .filter(|branch| branch.matches(query))
            .collect()
    }

    /// Opens the push dialog.
    pub(crate) fn push_from_title(&mut self) {
        self.open_push_dialog();
    }

    pub(crate) fn pull_from_title(&mut self, ctx: &Context) {
        let strategy = self.preferences.git_pull;
        self.git_from_title(
            Action::Pull {
                strategy,
                from: None,
            },
            ctx,
        );
    }

    pub(crate) fn checkout_from_title(&mut self, name: String, kind: Kind, ctx: &Context) {
        self.git_from_title(Action::Branch(Job::Checkout { name, kind }), ctx);
    }

    /// Asks for the name of a branch that starts where the project is.
    pub(crate) fn new_branch_from_title(&mut self) {
        let branch = self.git.status.as_ref().and_then(|s| s.branch.clone());
        self.git.branch_tab.ask(Dialog::Create {
            start: branch.unwrap_or_else(|| "HEAD".to_owned()),
            name: String::new(),
        });
    }

    /// Opens the Git panel at the changes.
    pub(crate) fn show_git_changes(&mut self) {
        self.panels.show(crate::Sidebar::Git);
        self.git.tab = panel::Tab::Changes;
        self.git.wanted = true;
    }

    /// The Git panel has the place for errors, and may be hidden: it opens when this one fails.
    fn git_from_title(&mut self, action: Action, ctx: &Context) {
        self.git.error = None;
        self.git.from_title = true;
        self.run_git(action, ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::{change, git_in, init_repo};
    use std::time::{Duration, Instant};

    #[test]
    fn a_stopped_rebase_comes_before_the_branch() {
        let mut status = Status {
            branch: Some("main".into()),
            ahead: 2,
            work: vec![change("a.txt", 'M')],
            ..Status::default()
        };
        assert_eq!(
            Standing::of(&status),
            Standing::Branch {
                name: Some("main".into()),
                ahead: 2,
                behind: 0,
                changed: true
            }
        );
        status.conflicts = vec![operation::Conflicted {
            path: "a.txt".into(),
            kind: operation::Conflict::BothModified,
            count: 3,
        }];
        assert_eq!(
            Standing::of(&status),
            Standing::Stopped {
                operation: None,
                step: None,
                conflicts: 3
            }
        );
    }

    #[test]
    fn a_checkout_that_fails_opens_the_panel_with_the_error() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        init_repo(temp.path(), &["-b", "main"]);
        std::fs::write(temp.path().join("a.txt"), "one\n")?;
        git_in(temp.path(), &["add", "."]);
        git_in(temp.path(), &["commit", "-qm", "First"]);
        git_in(temp.path(), &["branch", "other"]);
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(temp.path(), &ctx);
        app.panels.hide(crate::Sidebar::Git);
        let settle = |app: &mut App| {
            let limit = Instant::now() + Duration::from_secs(20);
            while !app.git.loaded || app.git.job.is_some() || app.git.queued.is_some() {
                assert!(Instant::now() < limit, "{:?}", app.git.error);
                app.poll_git(&ctx);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        app.run_git(Action::Refresh, &ctx);
        settle(&mut app);
        assert_eq!(app.branches_matching("oth").len(), 1);
        app.checkout_from_title("other".into(), Kind::Local, &ctx);
        settle(&mut app);
        let branch = app.workspace.as_ref().and_then(|w| w.branch.clone());
        assert_eq!(branch.as_deref(), Some("other"));
        assert!(!app.panels.shows(crate::Sidebar::Git));

        app.checkout_from_title("missing".into(), Kind::Local, &ctx);
        settle(&mut app);
        assert!(app.git.error.is_some());
        assert!(app.panels.shows(crate::Sidebar::Git));
        Ok(())
    }
}
