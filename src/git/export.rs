//! Export of pending changes and single commits as diff text: to the clipboard, to a `.patch`
//! file that `git apply` takes, or to a plain `.diff` text file.

use super::{Change, Path, PathBuf, Status, git, run};
use crate::menu::{self, Item};
use crate::theme;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use std::collections::HashSet;

/// Which pending changes go into the export.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    /// Everything that differs from HEAD, staged or not.
    #[default]
    All,
    /// Only what the next commit would record.
    Staged,
    /// The files picked in the list.
    Selected,
    /// The file whose diff is open.
    Current,
}

/// Where the text goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Clipboard,
    Patch,
    Text,
}

impl Target {
    fn extension(self) -> &'static str {
        match self {
            Self::Patch => "patch",
            Self::Clipboard | Self::Text => "diff",
        }
    }
}

/// What the export menu remembers between frames.
#[derive(Debug)]
pub struct State {
    pub scope: Scope,
    pub untracked: bool,
    /// Files picked with Ctrl or Cmd and a click.
    pub selection: HashSet<PathBuf>,
    /// The footer of the menu: its inputs and the numbers they gave.
    footer: Option<(Vec<PathBuf>, Result<Totals, String>)>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            scope: Scope::All,
            untracked: true,
            selection: HashSet::new(),
            footer: None,
        }
    }
}

/// Files and lines in a patch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub files: usize,
    pub added: usize,
    pub removed: usize,
}

impl Totals {
    pub fn of(patch: &str) -> Self {
        let mut totals = Self::default();
        let mut body = false;
        for line in patch.lines() {
            if line.starts_with("diff --git ") {
                totals.files += 1;
                body = false;
            } else if line.starts_with("@@") {
                body = true;
            } else if body {
                match line.as_bytes().first() {
                    Some(b'+') => totals.added += 1,
                    Some(b'-') => totals.removed += 1,
                    _ => {}
                }
            }
        }
        totals
    }
}

/// The changes a scope covers.
pub fn pick(
    scope: Scope,
    status: &Status,
    selection: &HashSet<PathBuf>,
    current: Option<&Path>,
    untracked: bool,
) -> Vec<Change> {
    let all = || {
        let mut changes = status.staged.clone();
        for change in status.changed() {
            if !changes.iter().any(|known| known.path == change.path) {
                changes.push(change);
            }
        }
        if untracked {
            changes.extend(status.untracked());
        }
        changes
    };
    match scope {
        Scope::All => all(),
        Scope::Staged => status.staged.clone(),
        Scope::Selected => pick(Scope::All, status, selection, current, true)
            .into_iter()
            .filter(|change| selection.contains(&change.path))
            .collect(),
        Scope::Current => pick(Scope::All, status, selection, current, true)
            .into_iter()
            .filter(|change| Some(change.path.as_path()) == current)
            .collect(),
    }
}

/// How many files each scope covers, for the labels of the menu.
#[derive(Clone, Copy, Debug)]
pub struct Counts {
    pub all: usize,
    pub staged: usize,
    pub selected: usize,
    pub current: bool,
}

impl Counts {
    pub fn of(state: &State, status: &Status, current: Option<&Path>) -> Self {
        let count = |scope| pick(scope, status, &state.selection, current, state.untracked).len();
        Self {
            all: count(Scope::All),
            staged: count(Scope::Staged),
            selected: count(Scope::Selected),
            current: count(Scope::Current) > 0,
        }
    }
}

const DIFF_FLAGS: [&str; 4] = ["--no-color", "--no-ext-diff", "--no-textconv", "-M"];

/// The patch of the given changes: tracked ones against HEAD (or the index when `staged`),
/// untracked ones as new files. Applies with `git apply`.
pub fn pending_patch(root: &Path, changes: &[Change], staged: bool) -> Result<String, String> {
    let mut patch = String::new();
    let (untracked, tracked): (Vec<_>, Vec<_>) = changes.iter().partition(|c| c.mark == 'U');
    if !tracked.is_empty() {
        let mut command = git(root);
        command.arg("diff").args(DIFF_FLAGS);
        if staged {
            command.arg("--cached");
        } else if super::has_head(root) {
            command.arg("HEAD");
        }
        command.arg("--");
        for change in &tracked {
            command.arg(&change.path);
            if let Some(original) = &change.original {
                command.arg(original);
            }
        }
        patch.push_str(&String::from_utf8_lossy(&run(command, &[])?));
    }
    for change in untracked {
        patch.push_str(&untracked_patch(root, &change.path)?);
    }
    Ok(patch)
}

/// A file git does not know yet, as a patch that creates it.
fn untracked_patch(root: &Path, path: &Path) -> Result<String, String> {
    let mut command = git(root);
    command
        .args([
            "diff",
            "--no-index",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--",
        ])
        .arg(if cfg!(windows) { "NUL" } else { "/dev/null" })
        .arg(path);
    // `--no-index` exits with 1 when the files differ.
    run(command, &[1]).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// The patch for one scope of the menu.
pub fn scope_patch(
    root: &Path,
    status: &Status,
    state: &State,
    current: Option<&Path>,
) -> Result<String, String> {
    let changes = pick(
        state.scope,
        status,
        &state.selection,
        current,
        state.untracked,
    );
    pending_patch(root, &changes, state.scope == Scope::Staged)
}

/// One commit as a mail-style patch: `git am` and `git apply` take it.
pub fn commit_patch(root: &Path, hash: &str) -> Result<String, String> {
    let mut command = git(root);
    command
        .args([
            "show",
            "--format=email",
            "--patch",
            "-M",
            "--diff-merges=first-parent",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--end-of-options",
        ])
        .arg(hash);
    run(command, &[]).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// A file name for the save dialog.
pub fn file_name(target: Target, hash: Option<&str>) -> String {
    let stem = hash.map_or_else(|| "changes".to_owned(), |h| h.chars().take(7).collect());
    format!("{stem}.{}", target.extension())
}

/// What the person asked the export menu for.
pub struct Request {
    pub target: Target,
}

impl super::App {
    /// Draw the export menu on the button's popup; returns what was asked.
    pub(super) fn export_menu(&mut self, ui: &mut egui::Ui, status: &Status) -> Option<Request> {
        let current = self.git.diff.as_ref().and_then(|d| d.path.clone());
        let counts = Counts::of(&self.git.export, status, current.as_deref());
        let totals = self.export_totals(status, current.as_deref());
        let state = &mut self.git.export;
        // The line with the totals takes all the width it can get.
        ui.set_max_width(260.0);
        menu::caption(ui, &t!("git.export.scope"));
        let current_label = current
            .as_deref()
            .and_then(Path::file_name)
            .map_or_default(|n| n.to_string_lossy().into_owned());
        for (scope, label, note, enabled) in [
            (
                Scope::All,
                t!("git.export.all"),
                counts.all.to_string(),
                counts.all > 0,
            ),
            (
                Scope::Staged,
                t!("git.export.staged"),
                counts.staged.to_string(),
                counts.staged > 0,
            ),
            (
                Scope::Selected,
                t!("git.export.selected"),
                counts.selected.to_string(),
                counts.selected > 0,
            ),
            (
                Scope::Current,
                t!("git.export.current"),
                current_label,
                counts.current,
            ),
        ] {
            let on = state.scope == scope;
            let entry = Item::new(label).note(note).one_of(on);
            if ui.add_enabled(enabled || on, entry).clicked() {
                state.scope = scope;
            }
        }
        menu::separator(ui);
        menu::option(ui, &mut state.untracked, t!("git.export.untracked"));
        menu::separator(ui);
        let empty = totals.as_ref().is_ok_and(|t| t.files == 0);
        let mut request = None;
        for (target, label, icon) in [
            (
                Target::Clipboard,
                t!("git.export.copy"),
                MenuIcon::ClipboardCopy,
            ),
            (
                Target::Patch,
                t!("git.export.save_patch"),
                MenuIcon::FileDiff,
            ),
            (Target::Text, t!("git.export.save_text"), MenuIcon::FileDiff),
        ] {
            let entry = Item::new(label).icon(icon);
            if ui.add_enabled(!empty, entry).clicked() {
                request = Some(Request { target });
                ui.close();
            }
        }
        menu::separator(ui);
        match totals {
            Ok(totals) => {
                ui.horizontal(|ui| {
                    ui.add_space(theme::menu::END);
                    ui.label(
                        egui::RichText::new(t!("git.export.files", count = totals.files))
                            .size(text::SMALL)
                            .color(theme::pal().muted),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(theme::menu::END);
                        ui.label(
                            egui::RichText::new(format!("−{}", totals.removed))
                                .monospace()
                                .size(text::SMALL)
                                .color(theme::pal().error),
                        );
                        ui.label(
                            egui::RichText::new(format!("+{}", totals.added))
                                .monospace()
                                .size(text::SMALL)
                                .color(theme::pal().green),
                        );
                    });
                });
            }
            Err(error) => {
                ui.label(
                    egui::RichText::new(error)
                        .size(text::SMALL)
                        .color(theme::pal().error),
                );
            }
        }
        request
    }

    /// Files and lines of the chosen scope; computed again only when the inputs change.
    fn export_totals(&mut self, status: &Status, current: Option<&Path>) -> Result<Totals, String> {
        let state = &self.git.export;
        let changes = pick(
            state.scope,
            status,
            &state.selection,
            current,
            state.untracked,
        );
        let mut key: Vec<PathBuf> = changes.iter().map(|c| c.path.clone()).collect();
        key.push(PathBuf::from(format!(
            "{:?}{}",
            state.scope,
            status.count()
        )));
        if let Some((known, totals)) = &self.git.export.footer
            && *known == key
        {
            return totals.clone();
        }
        let totals = match self.workspace.as_ref().map(|w| w.root().to_path_buf()) {
            Some(root) => pending_patch(&root, &changes, state.scope == Scope::Staged)
                .map(|patch| Totals::of(&patch)),
            None => Ok(Totals::default()),
        };
        self.git.export.footer = Some((key, totals.clone()));
        totals
    }

    /// Cmd or Ctrl+Shift+C copies the chosen scope while the Changes tab is shown.
    pub(super) fn export_shortcut(&mut self, ui: &egui::Ui, status: &Status, ctx: &egui::Context) {
        let shortcut = egui::KeyboardShortcut::new(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::C,
        );
        if ui.input_mut(|input| input.consume_shortcut(&shortcut)) {
            self.export_changes(status, Target::Clipboard, ctx);
        }
    }

    /// Produce the patch of the chosen scope and deliver it.
    pub(super) fn export_changes(&mut self, status: &Status, target: Target, ctx: &egui::Context) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let current = self.git.diff.as_ref().and_then(|d| d.path.clone());
        let patch = scope_patch(&root, status, &self.git.export, current.as_deref());
        self.deliver_patch(patch, target, None, ctx);
    }

    /// Export one commit.
    pub(crate) fn export_commit(&mut self, hash: &str, target: Target, ctx: &egui::Context) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let patch = commit_patch(&root, hash);
        self.deliver_patch(patch, target, Some(hash), ctx);
    }

    fn deliver_patch(
        &mut self,
        patch: Result<String, String>,
        target: Target,
        hash: Option<&str>,
        ctx: &egui::Context,
    ) {
        let patch = match patch {
            Ok(patch) if patch.trim().is_empty() => {
                self.status = t!("git.export.nothing").into_owned();
                return;
            }
            Ok(patch) => patch,
            Err(error) => {
                self.git.error = Some(error);
                return;
            }
        };
        if target == Target::Clipboard {
            ctx.copy_text(patch);
            self.status = t!("git.compare.copied").into_owned();
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .add_filter(target.extension(), &[target.extension()])
            .set_file_name(file_name(target, hash))
            .save_file()
        else {
            return;
        };
        self.status = match std::fs::write(&path, patch) {
            Ok(()) => t!("git.compare.saved", path = path.display()).into_owned(),
            Err(error) => t!("git.compare.save_failed", error = error).into_owned(),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn run_git(root: &Path, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(root)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// A repository with a staged edit, an unstaged edit and an untracked file.
    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        run_git(root, &["init", "-q", "-b", "main"]);
        run_git(root, &["config", "core.autocrlf", "false"]);
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        std::fs::write(root.join("b.txt"), "two\n").unwrap();
        run_git(root, &["add", "."]);
        run_git(root, &["commit", "-q", "-m", "first"]);
        std::fs::write(root.join("a.txt"), "one\nstaged\n").unwrap();
        run_git(root, &["add", "a.txt"]);
        std::fs::write(root.join("b.txt"), "changed\n").unwrap();
        std::fs::write(root.join("new.txt"), "fresh\n").unwrap();
        dir
    }

    fn state(scope: Scope, untracked: bool) -> State {
        State {
            scope,
            untracked,
            ..State::default()
        }
    }

    fn patch(root: &Path, state: &State, current: Option<&Path>) -> String {
        let status = crate::git::status(root).unwrap().unwrap();
        scope_patch(root, &status, state, current).unwrap()
    }

    #[test]
    fn all_changes_include_untracked_files_when_asked() {
        let dir = repo();
        let with = patch(dir.path(), &state(Scope::All, true), None);
        assert_eq!(
            Totals::of(&with),
            Totals {
                files: 3,
                added: 3,
                removed: 1
            }
        );
        let without = patch(dir.path(), &state(Scope::All, false), None);
        assert_eq!(Totals::of(&without).files, 2);
        assert!(!without.contains("new.txt"));
    }

    #[test]
    fn staged_scope_leaves_out_working_tree_edits() {
        let dir = repo();
        let staged = patch(dir.path(), &state(Scope::Staged, true), None);
        assert!(staged.contains("+staged"));
        assert!(!staged.contains("b.txt"));
        assert!(!staged.contains("new.txt"));
    }

    #[test]
    fn selected_and_current_scopes_cover_only_their_files() {
        let dir = repo();
        let mut picked = state(Scope::Selected, false);
        picked.selection = [PathBuf::from("b.txt"), PathBuf::from("new.txt")].into();
        let text = patch(dir.path(), &picked, None);
        assert_eq!(Totals::of(&text).files, 2);
        assert!(!text.contains("a.txt"));
        let current = patch(
            dir.path(),
            &state(Scope::Current, false),
            Some(Path::new("b.txt")),
        );
        assert_eq!(Totals::of(&current).files, 1);
        assert!(current.contains("+changed"));
    }

    #[test]
    fn exported_patch_applies_to_a_clean_checkout() {
        let dir = repo();
        let text = patch(dir.path(), &state(Scope::All, true), None);
        let clone = tempfile::tempdir().unwrap();
        run_git(
            clone.path(),
            &[
                "clone",
                "-q",
                "-c",
                "core.autocrlf=false",
                dir.path().to_str().unwrap(),
                ".",
            ],
        );
        std::fs::write(clone.path().join("export.patch"), text).unwrap();
        run_git(clone.path(), &["apply", "export.patch"]);
        assert_eq!(
            std::fs::read_to_string(clone.path().join("new.txt")).unwrap(),
            "fresh\n"
        );
        assert_eq!(
            std::fs::read_to_string(clone.path().join("b.txt")).unwrap(),
            "changed\n"
        );
    }

    #[test]
    fn a_commit_exports_as_a_mail_style_patch() {
        let dir = repo();
        let hash = crate::git::head(dir.path()).unwrap();
        let text = commit_patch(dir.path(), hash.trim()).unwrap();
        assert!(text.contains("Subject: [PATCH] first"));
        assert_eq!(Totals::of(&text).files, 2);
    }

    #[test]
    fn file_names_follow_the_target() {
        assert_eq!(file_name(Target::Patch, None), "changes.patch");
        assert_eq!(file_name(Target::Text, None), "changes.diff");
        assert_eq!(
            file_name(Target::Patch, Some("0123456789")),
            "0123456.patch"
        );
    }
}
