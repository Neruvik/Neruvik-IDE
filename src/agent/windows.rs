//! Search by meaning and explaining a selection, with the windows that show the answers.

use super::{
    Access, App, Context, Frame, Location, Purpose, Range, RichText, byte_at, language,
    meaning_prompt, name, pal, ui,
};
use serde::Deserialize;

const CODE_LIMIT: usize = 12_000;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Place {
    pub path: String,
    #[serde(default)]
    pub line: u32,
    #[serde(default)]
    pub reason: String,
}

impl App {
    pub(crate) fn explain_selection(
        &mut self,
        index: usize,
        ctx: &Context,
        once: Option<&super::QuickSettings>,
    ) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let tab = &self.tabs[index];
        let id = ui::editor::view_id(Some(workspace.root()), tab);
        let range = ui::editor::editor_selection(ctx, id, &tab.view.folds)
            .filter(|(anchor, head)| anchor != head)
            .map(|(anchor, head)| (anchor.min(head), anchor.max(head)));
        let (code, first, selected) = match range {
            Some((start, end)) => {
                let code = &tab.text[byte_at(&tab.text, start)..byte_at(&tab.text, end)];
                let first = language::position(&tab.text, start).line + 1;
                (code, first, true)
            }
            None => (tab.text.as_str(), 1, false),
        };
        let code: String = code.chars().take(CODE_LIMIT).collect();
        let last = first + code.bytes().filter(|byte| *byte == b'\n').count();
        let path = tab.relative.display().to_string();
        let request = format!(
            "Explain in {language} what this code does and how it fits into the rest of the project. Be concise: first a one-sentence summary, \
then the most important details and any pitfalls. You may look at other project files.\n\n{path} (lines {first}-{last}):\n```\n{code}\n```",
            language = crate::i18n::answer_language()
        );
        let label = if selected {
            t!(
                "agent.explain.selection",
                name = name(&tab.relative),
                first = first,
                last = last
            )
        } else {
            t!(
                "agent.explain.file",
                name = name(&tab.relative),
                first = first,
                last = last
            )
        }
        .into_owned();
        if self.start_agent_with(label, request, Access::Read, Purpose::Explain, ctx, once) {
            self.views.explain_open = true;
        }
    }

    pub(crate) fn search_meaning(&mut self, query: String, ctx: &Context) {
        self.views.meaning = Some((query.clone(), Vec::new()));
        self.views.meaning_error = None;
        self.start_agent(
            t!("agent.meaning.label", query = query).into_owned(),
            meaning_prompt(&query),
            Access::Read,
            Purpose::Meaning(query),
            ctx,
        );
    }

    fn open_place(&mut self, path: &str, line: u32) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let Ok(uri) = url::Url::from_file_path(root.join(path)) else {
            return;
        };
        let position = language::Position {
            line: line.saturating_sub(1) as usize,
            character: 0,
        };
        self.navigate(&Location {
            uri,
            range: Range {
                start: position,
                end: position,
            },
        });
    }

    pub(crate) fn agent_windows(&mut self, ctx: &Context) {
        self.map_window(ctx);
        self.meaning_window(ctx);
        self.explain_window(ctx);
    }

    fn meaning_window(&mut self, ctx: &Context) {
        let Some((query, places)) = &self.views.meaning else {
            return;
        };
        let mut open = true;
        let mut target = None;
        let busy = self.agent_running(&Purpose::Meaning(query.clone()));
        egui::Window::new(t!("agent.meaning.window", query = query))
            .id(egui::Id::unique("meaning-search"))
            .open(&mut open)
            .default_size([560.0, 420.0])
            .collapsible(false)
            .show(ctx, |ui| {
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(t!("agent.meaning.searching")).color(pal().muted));
                    });
                } else if let Some(error) = &self.views.meaning_error {
                    ui.label(RichText::new(error).color(pal().error));
                } else if places.is_empty() {
                    ui.label(RichText::new(t!("agent.meaning.none")).color(pal().muted));
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for place in places {
                        let response = Frame::new()
                            .fill(pal().card)
                            .corner_radius(8.0)
                            .inner_margin(9.0)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(format!("{}:{}", place.path, place.line))
                                        .monospace()
                                        .color(pal().accent),
                                );
                                ui.add(egui::Label::new(&place.reason).wrap());
                            })
                            .response
                            .interact(egui::Sense::click());
                        if response
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            target = Some((place.path.clone(), place.line));
                        }
                        ui.add_space(5.0);
                    }
                });
            });
        if !open {
            self.views.meaning = None;
        }
        if let Some((path, line)) = target {
            self.open_place(&path, line);
        }
    }

    fn explain_window(&mut self, ctx: &Context) {
        if !self.views.explain_open {
            return;
        }
        let Some(turn) = self
            .agent_turns
            .iter()
            .rev()
            .find(|turn| turn.purpose == Purpose::Explain)
        else {
            return;
        };
        let mut open = true;
        egui::Window::new(t!("agent.explain.window"))
            .id(egui::Id::unique("explain"))
            .open(&mut open)
            .default_size([480.0, 360.0])
            .collapsible(false)
            .show(ctx, |ui| {
                ui.label(RichText::new(&turn.prompt).color(pal().muted).size(12.0));
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if !turn.answer.trim().is_empty() {
                        ui.add(egui::Label::new(turn.answer.trim()).selectable(true).wrap());
                    }
                    match turn.result.as_ref() {
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new(turn.engine).color(pal().muted));
                            });
                        }
                        Some(status) if !status.success() => {
                            ui.label(RichText::new(status.to_string()).color(pal().amber));
                        }
                        Some(_) => {}
                    }
                });
            });
        self.views.explain_open = open;
    }
}
