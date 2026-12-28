use super::{
    App, Context, Duration, FileText, Format, Frame, Instant, Path, PathBuf, RichText, Stroke, Ui,
    agent, fs, io, pal, tools, workspace,
};
use crate::button::ActionButton;
use serde::Deserialize;

const CONTEXT: usize = 3;
const DIFF_CELLS: usize = 4_000_000;

#[derive(Debug, Deserialize)]
struct Answer {
    #[serde(default)]
    summary: String,
    files: Vec<AnswerFile>,
}

#[derive(Debug, Deserialize)]
struct AnswerFile {
    path: String,
    content: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileChange {
    pub path: PathBuf,
    pub before: Option<String>,
    pub after: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    pub request: String,
    pub summary: String,
    pub files: Vec<FileChange>,
}

pub fn prompt(request: &str) -> String {
    format!(
        "{request}\n\nPrepare a proposal for a code change, but do not change any files. \
Answer only with a JSON object of this shape: \
{{\"summary\": \"1-3 sentences in {language} on what you change and why\", \
\"files\": [{{\"path\": \"relative path\", \"content\": \"the full new content of the file\"}}]}}. \
List only the files that change, always with their whole content, not a fragment. Skip the .neruvik directory.",
        language = crate::i18n::answer_language()
    )
}

fn safe(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
        && !path.starts_with(".neruvik")
        && !path.starts_with(".git")
}

pub fn parse(root: &Path, request: &str, answer: &str) -> Result<Proposal, String> {
    let answer: Answer = agent::extract_json(answer)?;
    let mut files = Vec::new();
    for file in answer.files {
        let path = PathBuf::from(file.path.trim().trim_start_matches("./"));
        if !safe(&path) {
            return Err(
                t!("proposal.error.outside", path = path.display().to_string()).into_owned(),
            );
        }
        let before = FileText::read(&root.join(&path)).ok().map(|file| file.text);
        if before.as_deref() != Some(file.content.as_str()) {
            files.push(FileChange {
                path,
                before,
                after: file.content,
            });
        }
    }
    if files.is_empty() {
        return Err(t!("proposal.error.no_change").into_owned());
    }
    Ok(Proposal {
        request: request.to_owned(),
        summary: answer.summary.trim().to_owned(),
        files,
    })
}

impl Proposal {
    pub fn stale(&self, root: &Path) -> Vec<PathBuf> {
        self.files
            .iter()
            .filter(|file| {
                FileText::read(&root.join(&file.path))
                    .ok()
                    .map(|disk| disk.text)
                    != file.before
            })
            .map(|file| file.path.clone())
            .collect()
    }

    pub fn apply(&self, root: &Path) -> Result<(), String> {
        let stale = self.stale(root);
        if !stale.is_empty() {
            return Err(t!(
                "proposal.error.stale",
                paths = stale
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
            .into_owned());
        }
        for file in &self.files {
            let full = root.join(&file.path);
            let failed =
                |error: &dyn std::fmt::Display| format!("{}: {error}", file.path.display());
            let format = match FileText::read(&full) {
                Ok(disk) => disk.format,
                Err(error) if error.kind() == io::ErrorKind::NotFound => Format::default(),
                Err(error) => return Err(failed(&error)),
            };
            let data = format.encode(&file.after).map_err(|error| failed(&error))?;
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            workspace::write_atomic(&full, &data).map_err(|error| failed(&error))?;
        }
        Ok(())
    }

    pub fn diff(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for file in &self.files {
            let path = file.path.display();
            match &file.before {
                Some(_) => lines.push(format!("--- {path}")),
                None => lines.push(format!("--- {path} {}", t!("proposal.new_file"))),
            }
            lines.extend(unified(file.before.as_deref().unwrap_or(""), &file.after));
            lines.push(String::new());
        }
        lines
    }
}

pub(crate) enum Op<'a> {
    Same(&'a str),
    Removed(&'a str),
    Added(&'a str),
}

pub(crate) fn operations<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<Op<'a>> {
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (a, b) = (
        &old[prefix..old.len() - suffix],
        &new[prefix..new.len() - suffix],
    );
    let mut ops: Vec<Op<'_>> = old[..prefix].iter().map(|line| Op::Same(line)).collect();
    if (a.len() + 1) * (b.len() + 1) > DIFF_CELLS {
        ops.extend(a.iter().map(|line| Op::Removed(line)));
        ops.extend(b.iter().map(|line| Op::Added(line)));
    } else {
        let width = b.len() + 1;
        let mut table = vec![0u32; (a.len() + 1) * width];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                table[i * width + j] = if a[i] == b[j] {
                    table[(i + 1) * width + j + 1] + 1
                } else {
                    table[(i + 1) * width + j].max(table[i * width + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < a.len() || j < b.len() {
            if i < a.len() && j < b.len() && a[i] == b[j] {
                ops.push(Op::Same(a[i]));
                i += 1;
                j += 1;
            } else if i < a.len()
                && (j == b.len() || table[(i + 1) * width + j] >= table[i * width + j + 1])
            {
                ops.push(Op::Removed(a[i]));
                i += 1;
            } else {
                ops.push(Op::Added(b[j]));
                j += 1;
            }
        }
    }
    ops.extend(old[old.len() - suffix..].iter().map(|line| Op::Same(line)));
    ops
}

pub fn unified(old: &str, new: &str) -> Vec<String> {
    let old: Vec<&str> = old.lines().collect();
    let new: Vec<&str> = new.lines().collect();
    let ops = operations(&old, &new);
    let changed: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter(|(_, op)| !matches!(op, Op::Same(_)))
        .map(|(index, _)| index)
        .collect();
    let mut lines = Vec::new();
    let mut index = 0;
    while index < changed.len() {
        let start = changed[index].saturating_sub(CONTEXT);
        let mut end = changed[index];
        while index < changed.len() && changed[index] <= end + 2 * CONTEXT {
            end = changed[index];
            index += 1;
        }
        let end = (end + CONTEXT + 1).min(ops.len());
        let (mut old_line, mut new_line) = (1, 1);
        for op in &ops[..start] {
            match op {
                Op::Same(_) => {
                    old_line += 1;
                    new_line += 1;
                }
                Op::Removed(_) => old_line += 1,
                Op::Added(_) => new_line += 1,
            }
        }
        let hunk = &ops[start..end];
        let old_count = hunk.iter().filter(|op| !matches!(op, Op::Added(_))).count();
        let new_count = hunk
            .iter()
            .filter(|op| !matches!(op, Op::Removed(_)))
            .count();
        lines.push(format!(
            "@@ -{old_line},{old_count} +{new_line},{new_count} @@"
        ));
        for op in hunk {
            lines.push(match op {
                Op::Same(line) => format!(" {line}"),
                Op::Removed(line) => format!("-{line}"),
                Op::Added(line) => format!("+{line}"),
            });
        }
    }
    lines
}

impl App {
    pub(super) fn show_proposal(&mut self, proposal: Proposal) {
        self.proposal = Some(proposal);
        self.proposal_stale.clear();
        self.proposal_checked = Some(Instant::now());
        self.proposal_open = true;
        self.show_tool(tools::Tool::Proposal);
    }

    fn check_proposal(&mut self) {
        if self
            .proposal_checked
            .is_some_and(|checked| checked.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        self.proposal_checked = Some(Instant::now());
        if let (Some(proposal), Some(workspace)) = (&self.proposal, &self.workspace) {
            self.proposal_stale = proposal.stale(workspace.root());
        }
    }

    pub(super) fn proposal_card(&mut self, ui: &mut Ui, ctx: &Context) {
        self.check_proposal();
        let Some(proposal) = &self.proposal else {
            return;
        };
        let mut action = None;
        Frame::new()
            .fill(pal().card)
            .corner_radius(10.0)
            .stroke(Stroke::new(1.0_f32, pal().active))
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.label(
                    RichText::new(t!("proposal.card.title"))
                        .strong()
                        .color(pal().accent),
                );
                if !proposal.summary.is_empty() {
                    ui.add(egui::Label::new(&proposal.summary).wrap());
                }
                ui.add_space(4.0);
                for file in &proposal.files {
                    let diff = unified(file.before.as_deref().unwrap_or(""), &file.after);
                    let added = diff.iter().filter(|line| line.starts_with('+')).count();
                    let removed = diff.iter().filter(|line| line.starts_with('-')).count();
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(file.path.display().to_string())
                                .monospace()
                                .size(12.0),
                        );
                        ui.label(
                            RichText::new(format!("+{added}"))
                                .color(pal().green)
                                .size(12.0),
                        );
                        ui.label(
                            RichText::new(format!("−{removed}"))
                                .color(pal().error)
                                .size(12.0),
                        );
                    });
                }
                if !self.proposal_stale.is_empty() {
                    ui.label(
                        RichText::new(t!("proposal.card.stale"))
                            .color(pal().amber)
                            .size(12.0),
                    );
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(ActionButton::secondary(t!("proposal.card.show")).row())
                        .clicked()
                    {
                        action = Some(Card::Show);
                    }
                    if self.proposal_stale.is_empty() {
                        if ui
                            .add(ActionButton::primary(t!("proposal.apply")).row())
                            .clicked()
                        {
                            action = Some(Card::Apply);
                        }
                    } else if ui
                        .add_enabled(
                            self.agent_job.is_none(),
                            ActionButton::secondary(t!("proposal.card.again")).row(),
                        )
                        .clicked()
                    {
                        action = Some(Card::Again);
                    }
                    if ui
                        .add(ActionButton::secondary(t!("proposal.card.reject")).row())
                        .clicked()
                    {
                        action = Some(Card::Reject);
                    }
                });
            });
        match action {
            Some(Card::Show) => {
                self.proposal_open = true;
                self.show_tool(tools::Tool::Proposal);
            }
            Some(Card::Apply) => self.apply_proposal(),
            Some(Card::Again) => self.prepare_again(ctx),
            Some(Card::Reject) => {
                self.proposal = None;
                self.proposal_open = false;
            }
            None => {}
        }
    }

    fn prepare_again(&mut self, ctx: &Context) {
        let Some(request) = self.proposal.as_ref().map(|p| p.request.clone()) else {
            return;
        };
        let label = format!(
            "Przygotuj ponownie: {}",
            request.lines().next().unwrap_or_default()
        );
        if self.start_agent(
            label,
            prompt(&request),
            agent::Access::Read,
            agent::Purpose::Propose(request),
            ctx,
        ) {
            self.proposal = None;
            self.proposal_open = false;
        }
    }

    fn apply_proposal(&mut self) {
        let (Some(proposal), Some(workspace)) = (&self.proposal, &self.workspace) else {
            return;
        };
        if let Some(tab) = self
            .tabs
            .iter()
            .find(|tab| tab.dirty() && proposal.files.iter().any(|file| file.path == tab.relative))
        {
            self.status = t!(
                "proposal.status.unsaved",
                path = tab.relative.display().to_string()
            )
            .into_owned();
            return;
        }
        let root = workspace.root().to_path_buf();
        if let Err(error) = proposal.apply(&root) {
            self.status = error;
            self.proposal_checked = None;
            return;
        }
        let count = proposal.files.len();
        let paths: Vec<PathBuf> = proposal
            .files
            .iter()
            .map(|file| file.path.clone())
            .collect();
        for tab in &mut self.tabs {
            if paths.contains(&tab.relative) {
                let _ = tab.reload(&root.join(&tab.relative));
            }
        }
        self.proposal = None;
        self.proposal_open = false;
        self.git.wanted = true;
        self.make = None;
        self.http.collection = None;
        self.status = t!(
            "proposal.status.applied",
            files = crate::i18n::plural("common.files", count)
        )
        .into_owned();
    }

    pub(super) fn proposal_window(&mut self, ctx: &Context) {
        if !self.proposal_open {
            return;
        }
        let Some(proposal) = &self.proposal else {
            self.proposal_open = false;
            return;
        };
        let lines = proposal.diff();
        let mut apply = false;
        let stale = !self.proposal_stale.is_empty();
        let Some(window) = self.tool_window(tools::Tool::Proposal) else {
            return;
        };
        window.show(ctx, |ui| {
            if !proposal.summary.is_empty() {
                ui.add(egui::Label::new(&proposal.summary).wrap());
                ui.separator();
            }
            let height = ui.text_style_height(&egui::TextStyle::Monospace);
            egui::ScrollArea::both()
                .max_height(ui.available_height() - 40.0)
                .auto_shrink([false, false])
                .show_rows(ui, height, lines.len(), |ui, rows| {
                    for line in &lines[rows] {
                        let color = match line.chars().next() {
                            Some('+') => pal().green,
                            Some('-') if line.starts_with("--- ") => pal().accent,
                            Some('-') => pal().error,
                            Some('@') => pal().muted,
                            _ => pal().ink,
                        };
                        ui.add(
                            egui::Label::new(RichText::new(line).monospace().color(color)).extend(),
                        );
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                if stale {
                    ui.label(RichText::new(t!("proposal.window.stale")).color(pal().amber));
                } else {
                    ui.label(RichText::new(t!("proposal.window.note")).color(pal().muted));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    apply = ui
                        .add_enabled(
                            !stale,
                            ActionButton::primary(t!("proposal.apply")).toolbar(),
                        )
                        .clicked();
                });
            });
        });
        if apply {
            self.apply_proposal();
        }
    }
}

enum Card {
    Show,
    Apply,
    Again,
    Reject,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unified_diff_has_hunks_with_context() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n";
        let new = "a\nB\nc\nd\ne\nf\ng\nh\ni\nj\nk\n";
        assert_eq!(
            unified(old, new),
            [
                "@@ -1,5 +1,5 @@",
                " a",
                "-b",
                "+B",
                " c",
                " d",
                " e",
                "@@ -8,3 +8,4 @@",
                " h",
                " i",
                " j",
                "+k",
            ]
        );
        assert!(
            unified("same\n", "same\n").is_empty(),
            "{:?}",
            unified("same\n", "same\n")
        );
        assert_eq!(unified("", "x\n"), ["@@ -1,0 +1,1 @@", "+x"]);
    }

    #[test]
    fn proposal_applies_only_while_files_are_unchanged() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), "fn a() {}\r\n").unwrap();
        let answer = r#"Gotowe: {"summary": "Dodaje b", "files": [
            {"path": "./src/lib.rs", "content": "fn a() {}\nfn b() {}\n"},
            {"path": "src/new.rs", "content": "pub const X: u8 = 1;\n"},
            {"path": "README.md", "content": "unchanged"}]}"#;
        fs::write(root.join("README.md"), "unchanged").unwrap();
        let proposal = parse(root, "dodaj b", answer).unwrap();
        assert_eq!(proposal.summary, "Dodaje b");
        assert_eq!(proposal.files.len(), 2);
        assert_eq!(proposal.files[1].before, None);
        assert!(proposal.diff().contains(&"+fn b() {}".to_owned()));
        proposal.apply(root).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("src/lib.rs")).unwrap(),
            "fn a() {}\r\nfn b() {}\r\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("src/new.rs")).unwrap(),
            "pub const X: u8 = 1;\n"
        );
        let error = proposal.apply(root).unwrap_err();
        assert!(error.contains("src/lib.rs"), "{error}");
        assert_eq!(proposal.stale(root).len(), 2);
    }

    #[test]
    fn proposals_outside_the_project_are_refused() {
        let temp = tempfile::tempdir().unwrap();
        for path in [
            "../x.rs",
            "/etc/passwd",
            ".neruvik/config.json",
            ".git/config",
        ] {
            let answer = format!(r#"{{"files": [{{"path": "{path}", "content": "x"}}]}}"#);
            assert!(parse(temp.path(), "", &answer).is_err(), "{path}");
        }
        assert!(parse(temp.path(), "", r#"{"files": []}"#).is_err());
    }
}
