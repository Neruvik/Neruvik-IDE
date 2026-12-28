//! Reviewing the agent's work one hunk at a time: what each hunk changes, why the agent
//! says it made it, and keeping or reverting it on its own.

use crate::button::ActionButton;
use crate::{App, Context, Frame, Path, PathBuf, RichText, Stroke, Ui, agent, git, pal, tools};
use serde::Deserialize;

/// One hunk of a patch, with the header of its file so it can be applied alone.
#[derive(Clone, Debug, PartialEq)]
pub struct Hunk {
    pub path: PathBuf,
    /// `diff --git`, `index`, `---` and `+++` lines of the hunk's file.
    head: Vec<String>,
    /// The `@@ … @@` line.
    pub header: String,
    pub lines: Vec<String>,
    /// The agent's explanation, once it gave one.
    pub note: Option<String>,
    pub state: State,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Open,
    Kept,
    Reverted,
}

impl Hunk {
    /// This hunk alone as a patch `git apply` takes.
    pub fn patch(&self) -> String {
        let mut text = self.head.join("\n");
        text.push('\n');
        text.push_str(&self.header);
        text.push('\n');
        for line in &self.lines {
            text.push_str(line);
            text.push('\n');
        }
        text
    }

    pub fn counts(&self) -> (usize, usize) {
        let count = |sign| {
            self.lines
                .iter()
                .filter(|line| line.starts_with(sign))
                .count()
        };
        (count('+'), count('-'))
    }
}

/// A line of a hunk by side and number: `(true, n)` is added line `n` of the new text,
/// `(false, n)` removed line `n` of the old one.
pub type LineId = (bool, usize);

impl Hunk {
    /// The lines of this hunk that `chosen` names, as hunk text for `pick_patch`. Lines that are
    /// not chosen stay as they are on the side the patch is applied to: the patch is applied
    /// forward onto the old text, or backward (`reverse`) onto the new one.
    fn pick(
        &self,
        chosen: &std::collections::HashSet<LineId>,
        reverse: bool,
    ) -> Option<(String, Vec<String>)> {
        let (mut old, mut new, section) = crate::diff_view::model::header(&self.header);
        let (old_start, new_start) = (old, new);
        let mut out: Vec<String> = Vec::new();
        let (mut old_count, mut new_count) = (0_usize, 0_usize);
        let mut changed = false;
        let mut kept = true;
        for line in &self.lines {
            let Some(sign) = line.chars().next() else {
                continue;
            };
            let text = &line[sign.len_utf8()..];
            match sign {
                ' ' => {
                    out.push(line.clone());
                    (old, new) = (old + 1, new + 1);
                    (old_count, new_count) = (old_count + 1, new_count + 1);
                    kept = true;
                }
                '+' => {
                    let picked = chosen.contains(&(true, new));
                    new += 1;
                    kept = picked || reverse;
                    if picked {
                        out.push(line.clone());
                        new_count += 1;
                        changed = true;
                    } else if reverse {
                        out.push(format!(" {text}"));
                        (old_count, new_count) = (old_count + 1, new_count + 1);
                    }
                }
                '-' => {
                    let picked = chosen.contains(&(false, old));
                    old += 1;
                    kept = picked || !reverse;
                    if picked {
                        out.push(line.clone());
                        old_count += 1;
                        changed = true;
                    } else if !reverse {
                        out.push(format!(" {text}"));
                        (old_count, new_count) = (old_count + 1, new_count + 1);
                    }
                }
                _ => {
                    if kept {
                        out.push(line.clone());
                    }
                }
            }
        }
        let header = format!("@@ -{old_start},{old_count} +{new_start},{new_count} @@ {section}");
        changed.then_some((header.trim_end().to_owned(), out))
    }
}

/// One patch of the chosen lines of the hunks of a single file, for `git apply` (or
/// `git apply -R` when `reverse`). `None` when no chosen line is in the hunks.
pub fn pick_patch(
    picked: &[(&Hunk, std::collections::HashSet<LineId>)],
    reverse: bool,
) -> Option<String> {
    let mut text = String::new();
    for (hunk, chosen) in picked {
        let Some((header, lines)) = hunk.pick(chosen, reverse) else {
            continue;
        };
        if text.is_empty() {
            text = hunk.head.join("\n");
            text.push('\n');
        }
        text.push_str(&header);
        text.push('\n');
        for line in lines {
            text.push_str(&line);
            text.push('\n');
        }
    }
    (!text.is_empty()).then_some(text)
}

/// Split a unified diff into hunks. Binary files and pure renames have none.
pub fn parse(patch: &str) -> Vec<Hunk> {
    let mut hunks: Vec<Hunk> = Vec::new();
    let mut head: Vec<String> = Vec::new();
    let mut path = PathBuf::new();
    let mut in_hunk = false;
    for line in patch.lines() {
        if line.starts_with("diff --git ") {
            head = vec![line.to_owned()];
            path = line
                .rsplit_once(" b/")
                .map_or_else(PathBuf::new, |(_, target)| PathBuf::from(target));
            in_hunk = false;
        } else if line.starts_with("@@") {
            hunks.push(Hunk {
                path: path.clone(),
                head: head.clone(),
                header: line.to_owned(),
                lines: Vec::new(),
                note: None,
                state: State::Open,
            });
            in_hunk = true;
        } else if in_hunk && line.starts_with([' ', '+', '-', '\\']) {
            if let Some(hunk) = hunks.last_mut() {
                hunk.lines.push(line.to_owned());
            }
        } else if !in_hunk {
            if let Some(target) = line.strip_prefix("+++ b/") {
                path = PathBuf::from(target);
            } else if let Some(source) = line.strip_prefix("--- a/") {
                path = PathBuf::from(source);
            }
            head.push(line.to_owned());
        }
    }
    hunks
}

const NOTE_HUNK_LINES: usize = 60;
const NOTE_LIMIT: usize = 24_000;

/// Ask the agent, in the session where it made the changes, why it made each hunk.
pub fn note_prompt(hunks: &[Hunk]) -> String {
    let mut text = String::from(&format!(
        "Describe in {} each hunk of the changes you just made: in 1-2 sentences what it changes and why. \
Do not change any files. Answer only with a JSON array: [{{\"hunk\": hunk number, \"why\": \"description\"}}].\n",
        crate::i18n::answer_language()
    ));
    for (index, hunk) in hunks.iter().enumerate() {
        let mut block = format!(
            "\nHunk {}: {} {}\n```diff\n",
            index + 1,
            hunk.path.display(),
            hunk.header
        );
        for line in hunk.lines.iter().take(NOTE_HUNK_LINES) {
            block.push_str(line);
            block.push('\n');
        }
        if hunk.lines.len() > NOTE_HUNK_LINES {
            block.push_str("…\n");
        }
        block.push_str("```\n");
        if text.len() + block.len() > NOTE_LIMIT {
            text.push_str("\n(The remaining hunks were left out.)\n");
            break;
        }
        text.push_str(&block);
    }
    text
}

#[derive(Deserialize)]
struct Note {
    hunk: usize,
    why: String,
}

/// Put the agent's answer to `note_prompt` on the hunks it describes.
pub fn take_notes(hunks: &mut [Hunk], answer: &str) -> Result<usize, String> {
    let notes: Vec<Note> = agent::extract_json(answer)?;
    let mut count = 0;
    for note in notes {
        if let Some(hunk) = note
            .hunk
            .checked_sub(1)
            .and_then(|index| hunks.get_mut(index))
        {
            hunk.note = Some(note.why.trim().to_owned());
            count += 1;
        }
    }
    Ok(count)
}

enum Click {
    Keep(usize),
    Revert(usize),
    KeepRest,
}

impl App {
    /// Ask the agent to explain the hunks of the work it just finished.
    pub(super) fn note_work(&mut self, ctx: &Context) {
        let Some(work) = &self.work else {
            return;
        };
        if work.hunks.is_empty() {
            return;
        }
        let prompt = note_prompt(&work.hunks);
        self.start_agent(
            t!(
                "hunks.note_label",
                count = crate::i18n::plural("hunks.count", work.hunks.len())
            )
            .into_owned(),
            prompt,
            agent::Access::Read,
            agent::Purpose::Annotate,
            ctx,
        );
    }

    pub(super) fn notes_arrived(&mut self, answer: &str) {
        let Some(work) = &mut self.work else {
            return;
        };
        match take_notes(&mut work.hunks, answer) {
            Ok(0) => self.status = t!("hunks.status.no_notes").into_owned(),
            Ok(_) => {}
            Err(error) => self.status = t!("hunks.status.notes_error", error = error).into_owned(),
        }
    }

    pub(super) fn hunks_window(&mut self, ctx: &Context) {
        let Some(window) = self.tool_window(tools::Tool::Hunks) else {
            return;
        };
        let Some(work) = &self.work else {
            return;
        };
        let noting = self.agent_job.is_some()
            && self
                .agent_turns
                .last()
                .is_some_and(|turn| turn.purpose == agent::Purpose::Annotate);
        let mut click = None;
        window.show(ctx, |ui| {
            click = review_header(ui, &work.hunks, noting);
            ui.separator();
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let mut file = None;
                    for (index, hunk) in work.hunks.iter().enumerate() {
                        if file != Some(&hunk.path) {
                            file = Some(&hunk.path);
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(hunk.path.display().to_string())
                                    .monospace()
                                    .strong()
                                    .color(pal().ink),
                            );
                            ui.add_space(4.0);
                        }
                        if let Some(clicked) = hunk_card(ui, index, hunk) {
                            click = Some(clicked);
                        }
                    }
                });
        });
        match click {
            Some(Click::Keep(index)) => self.set_hunk(index, State::Kept),
            Some(Click::Revert(index)) => self.revert_hunk(index, ctx),
            Some(Click::KeepRest) => {
                if let Some(work) = &mut self.work {
                    for hunk in &mut work.hunks {
                        if hunk.state == State::Open {
                            hunk.state = State::Kept;
                        }
                    }
                }
            }
            None => {}
        }
    }

    fn set_hunk(&mut self, index: usize, state: State) {
        if let Some(hunk) = self
            .work
            .as_mut()
            .and_then(|work| work.hunks.get_mut(index))
        {
            hunk.state = state;
        }
    }

    /// Take one hunk back out of the files, leaving the rest of the agent's work.
    fn revert_hunk(&mut self, index: usize, ctx: &Context) {
        let (Some(root), Some(hunk)) = (
            self.workspace.as_ref().map(|w| w.root().to_path_buf()),
            self.work
                .as_ref()
                .and_then(|work| work.hunks.get(index))
                .cloned(),
        ) else {
            return;
        };
        if self
            .tabs
            .iter()
            .any(|tab| tab.relative == hunk.path && tab.dirty())
        {
            self.status = t!("hunks.status.unsaved", path = hunk.path.display()).into_owned();
            return;
        }
        let patch = hunk.patch();
        self.spawn_work_job(ctx, move || {
            let result = git::revert_patch(&root, &patch);
            agent::WorkJob::Hunk {
                index,
                hunk,
                result,
            }
        });
    }

    /// Record a finished revert: mark the hunk and reload the tabs it touched.
    pub(super) fn finish_revert_hunk(
        &mut self,
        index: usize,
        hunk: Hunk,
        result: Result<(), String>,
        root: Option<&Path>,
    ) {
        match (result, root) {
            (Ok(()), Some(root)) => {
                self.set_hunk(index, State::Reverted);
                let change = git::Change {
                    path: hunk.path,
                    original: None,
                    mark: 'M',
                };
                self.reload_clean_tabs(root, &[change]);
                self.git.wanted = true;
            }
            (Err(error), _) => {
                self.status = t!("hunks.status.revert_error", error = error).into_owned();
            }
            (Ok(()), None) => {}
        }
    }
}

/// Counts, the agent's progress on the notes, and Keep the rest.
fn review_header(ui: &mut Ui, hunks: &[Hunk], noting: bool) -> Option<Click> {
    let count = |state| hunks.iter().filter(|hunk| hunk.state == state).count();
    let open = count(State::Open);
    let mut click = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new(t!("hunks.title")).strong().size(15.0));
        ui.label(
            RichText::new(t!(
                "hunks.summary",
                count = crate::i18n::plural("hunks.count", hunks.len()),
                open = open,
                kept = count(State::Kept),
                reverted = count(State::Reverted)
            ))
            .color(pal().muted),
        );
        if noting {
            ui.spinner();
            ui.label(RichText::new(t!("hunks.noting")).color(pal().muted));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(
                    open > 0,
                    ActionButton::secondary(t!("hunks.keep_rest")).row(),
                )
                .clicked()
            {
                click = Some(Click::KeepRest);
            }
        });
    });
    click
}

const SHOWN_LINES: usize = 80;

/// One hunk: the agent's note, the lines, and Keep or Revert while it is open.
fn hunk_card(ui: &mut Ui, index: usize, hunk: &Hunk) -> Option<Click> {
    let mut click = None;
    let border = match hunk.state {
        State::Open => pal().line,
        State::Kept => pal().green,
        State::Reverted => pal().error,
    };
    Frame::new()
        .fill(pal().card)
        .corner_radius(8.0)
        .stroke(Stroke::new(1.0_f32, border))
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (added, removed) = hunk.counts();
                ui.label(
                    RichText::new(&hunk.header)
                        .monospace()
                        .size(11.5)
                        .color(pal().accent),
                );
                ui.label(RichText::new(format!("+{added}")).color(pal().green));
                ui.label(RichText::new(format!("−{removed}")).color(pal().error));
                ui.with_layout(
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| match hunk.state {
                        State::Open => {
                            if ui
                                .button(RichText::new(t!("hunks.revert")).color(pal().error))
                                .on_hover_text(t!("hunks.revert.tooltip"))
                                .clicked()
                            {
                                click = Some(Click::Revert(index));
                            }
                            if ui
                                .button(RichText::new(t!("hunks.keep")).color(pal().green))
                                .clicked()
                            {
                                click = Some(Click::Keep(index));
                            }
                        }
                        State::Kept => {
                            ui.label(RichText::new(t!("hunks.kept")).color(pal().green));
                        }
                        State::Reverted => {
                            ui.label(RichText::new(t!("hunks.reverted")).color(pal().error));
                        }
                    },
                );
            });
            if let Some(note) = &hunk.note {
                ui.add(egui::Label::new(RichText::new(note).italics()).wrap());
            }
            if hunk.state != State::Reverted {
                hunk_lines(ui, hunk);
            }
        });
    ui.add_space(6.0);
    click
}

fn hunk_lines(ui: &mut Ui, hunk: &Hunk) {
    ui.add_space(4.0);
    egui::ScrollArea::horizontal()
        .id_salt(("hunk", hunk.path.as_path(), hunk.header.as_str()))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for line in hunk.lines.iter().take(SHOWN_LINES) {
                let color = if line.starts_with('+') {
                    pal().green
                } else if line.starts_with('-') {
                    pal().error
                } else {
                    pal().muted
                };
                ui.add(
                    egui::Label::new(RichText::new(line).monospace().size(12.0).color(color))
                        .extend(),
                );
            }
            if hunk.lines.len() > SHOWN_LINES {
                ui.label(
                    RichText::new(crate::i18n::plural(
                        "hunks.more_lines",
                        hunk.lines.len() - SHOWN_LINES,
                    ))
                    .color(pal().muted),
                );
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    const PATCH: &str = "diff --git a/src/a.rs b/src/a.rs
index 1..2 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,3 +1,3 @@
 one
-two
+TWO
 three
@@ -10,2 +10,3 @@ fn tail()
 ten
+ten and a half
 eleven
diff --git a/new.txt b/new.txt
new file mode 100644
index 0000000..3
--- /dev/null
+++ b/new.txt
@@ -0,0 +1 @@
+hello
";

    #[test]
    fn a_patch_splits_into_hunks_that_stand_alone() {
        let hunks = parse(PATCH);
        assert_eq!(hunks.len(), 3);
        assert_eq!(hunks[0].path, Path::new("src/a.rs"));
        assert_eq!(hunks[1].header, "@@ -10,2 +10,3 @@ fn tail()");
        assert_eq!(hunks[1].counts(), (1, 0));
        assert_eq!(hunks[2].path, Path::new("new.txt"));
        let alone = hunks[1].patch();
        assert!(alone.starts_with("diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -10,2"), "{alone}");
        assert!(!alone.contains("TWO"), "{alone}");
        assert!(hunks[2].patch().contains("new file mode"));
    }

    #[test]
    fn notes_land_on_their_hunks() {
        let mut hunks = parse(PATCH);
        let answer =
            "Opis:\n[{\"hunk\": 2, \"why\": \"Dodaje wiersz.\"}, {\"hunk\": 9, \"why\": \"x\"}]";
        assert_eq!(take_notes(&mut hunks, answer), Ok(1));
        assert_eq!(hunks[1].note.as_deref(), Some("Dodaje wiersz."));
        assert!(hunks[0].note.is_none());
        let prompt = note_prompt(&hunks);
        assert!(prompt.contains("Hunk 3: new.txt @@ -0,0 +1 @@"), "{prompt}");
    }

    fn git(root: &Path, args: &[&str]) {
        let status = Command::new("git")
            .args([
                "-c",
                "user.email=neruvik@example.com",
                "-c",
                "user.name=Neruvik",
            ])
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(status.status.success(), "{status:?}");
    }

    #[test]
    fn reverting_one_hunk_keeps_the_others_even_in_a_subdirectory() {
        let repo = tempfile::tempdir().unwrap();
        git(repo.path(), &["init", "-q"]);
        // Line endings stay as written even where Git for Windows sets autocrlf.
        git(repo.path(), &["config", "core.autocrlf", "false"]);
        let root = repo.path().join("app");
        fs::create_dir(&root).unwrap();
        let original: String = (1..=30).map(|n| format!("line {n}\n")).collect();
        fs::write(root.join("f.txt"), &original).unwrap();
        git(repo.path(), &["add", "-A"]);
        git(repo.path(), &["commit", "-qm", "start"]);
        let before = git::snapshot(&root).unwrap();
        let changed = original
            .replace("line 2\n", "line two\n")
            .replace("line 28\n", "line twenty-eight\n");
        fs::write(root.join("f.txt"), &changed).unwrap();
        fs::write(root.join("new.txt"), "hello\n").unwrap();
        let after = git::snapshot(&root).unwrap();
        let hunks = parse(&git::snapshot_patch(&root, &before, &after).unwrap());
        assert_eq!(hunks.len(), 3, "{hunks:?}");
        git::revert_patch(&root, &hunks[1].patch()).unwrap();
        let text = fs::read_to_string(root.join("f.txt")).unwrap();
        assert!(
            text.contains("line two\n") && text.contains("line 28\n"),
            "{text}"
        );
        git::revert_patch(&root, &hunks[2].patch()).unwrap();
        assert!(!root.join("new.txt").exists());
    }
}
