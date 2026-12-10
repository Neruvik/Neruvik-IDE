//! The Testy tab of the dock: the project's tests, their results, and the actions.

use crate::{
    pal,
    testing::{Case, Status},
    App, Context, RichText, Ui,
};

/// What was clicked in the test list.
enum Click {
    Discover,
    RunAll,
    RunFailed,
    Stop,
    Run(String),
    Open(String),
    Fix(String),
}

impl App {
    pub(super) fn tests_view(&mut self, ui: &mut Ui, ctx: &Context) {
        if !self.tests.loaded && self.workspace.is_some() {
            self.discover_tests(ctx);
        }
        let mut click = self.tests_toolbar(ui);
        if let Some(error) = &self.tests.error {
            egui::ScrollArea::vertical()
                .id_salt("tests-error")
                .max_height(140.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(error)
                                .monospace()
                                .size(11.5)
                                .color(pal().amber),
                        )
                        .selectable(true)
                        .wrap(),
                    );
                });
        }
        egui::ScrollArea::vertical()
            .id_salt("tests-list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some(clicked) = self.test_rows(ui) {
                    click = Some(clicked);
                }
            });
        match click {
            Some(Click::Discover) => self.discover_tests(ctx),
            Some(Click::RunAll) => self.run_tests(Vec::new(), ctx),
            Some(Click::RunFailed) => {
                let failed = failed_ids(&self.tests.cases);
                self.run_tests(failed, ctx);
            }
            Some(Click::Stop) => self.stop_tests(),
            Some(Click::Run(id)) => self.run_tests(vec![id], ctx),
            Some(Click::Open(id)) => self.open_test(&id),
            Some(Click::Fix(id)) => self.fix_test(&id, ctx),
            None => {}
        }
    }

    fn tests_toolbar(&mut self, ui: &mut Ui) -> Option<Click> {
        let mut click = None;
        let busy = self.tests.busy();
        let (passed, failed, skipped) = self.tests.counts();
        ui.horizontal(|ui| {
            if let Some(runner) = self.tests.runner {
                ui.label(RichText::new(runner.name()).strong());
            }
            if ui
                .add_enabled(!busy, egui::Button::new(t!("tests_panel.run_all")))
                .clicked()
            {
                click = Some(Click::RunAll);
            }
            if ui
                .add_enabled(
                    !busy && failed > 0,
                    egui::Button::new(t!("tests_panel.run_failed", count = failed)),
                )
                .clicked()
            {
                click = Some(Click::RunFailed);
            }
            if ui
                .add_enabled(!busy, egui::Button::new(t!("tests_panel.refresh")))
                .clicked()
            {
                click = Some(Click::Discover);
            }
            if busy {
                ui.spinner();
                if ui.button(t!("common.stop")).clicked() {
                    click = Some(Click::Stop);
                }
            }
            ui.label(RichText::new(format!("✓ {passed}")).color(pal().green));
            ui.label(RichText::new(format!("✗ {failed}")).color(pal().error));
            if skipped > 0 {
                ui.label(RichText::new(format!("○ {skipped}")).color(pal().muted));
            }
            ui.add(
                crate::theme::input(&mut self.tests.filter)
                    .hint_text(t!("tests_panel.filter.hint"))
                    .desired_width(180.0),
            );
        });
        ui.add_space(4.0);
        click
    }

    fn test_rows(&self, ui: &mut Ui) -> Option<Click> {
        let mut click = None;
        let busy = self.tests.busy();
        let mut group = None;
        for case in visible(&self.tests.cases, &self.tests.filter) {
            if group != Some(case.group()) {
                group = Some(case.group());
                ui.add_space(4.0);
                ui.label(RichText::new(case.group()).size(11.0).color(pal().muted));
            }
            if let Some(clicked) = test_row(ui, case, busy) {
                click = Some(clicked);
            }
        }
        if self.tests.cases.is_empty() && !busy && self.tests.error.is_none() {
            ui.label(RichText::new(t!("tests_panel.empty")).color(pal().muted));
        }
        click
    }
}

/// The cases whose id contains the filter, ignoring case; all of them for an empty one.
fn visible<'a>(cases: &'a [Case], filter: &str) -> impl Iterator<Item = &'a Case> {
    let filter = filter.to_lowercase();
    cases
        .iter()
        .filter(move |case| filter.is_empty() || case.id.to_lowercase().contains(&filter))
}

/// The ids of the cases that failed, in list order, for "run failed".
fn failed_ids(cases: &[Case]) -> Vec<String> {
    cases
        .iter()
        .filter(|case| case.status == Status::Failed)
        .map(|case| case.id.clone())
        .collect()
}

/// The glyph and color that mark a case's status in the list.
fn status_glyph(status: Status) -> (&'static str, egui::Color32) {
    match status {
        Status::Passed => ("✓", pal().green),
        Status::Failed => ("✗", pal().error),
        Status::Skipped => ("○", pal().muted),
        Status::Running => ("◌", pal().accent),
        Status::Unknown => ("·", pal().muted),
    }
}

fn test_row(ui: &mut Ui, case: &Case, busy: bool) -> Option<Click> {
    let mut click = None;
    ui.horizontal(|ui| {
        let (glyph, color) = status_glyph(case.status);
        if case.status == Status::Running {
            ui.spinner();
        } else {
            ui.label(RichText::new(glyph).color(color).strong());
        }
        if ui
            .link(RichText::new(case.name()).color(pal().ink))
            .on_hover_text(t!("tests_panel.open.tooltip", id = case.id))
            .clicked()
        {
            click = Some(Click::Open(case.id.clone()));
        }
        if ui
            .add_enabled(!busy, egui::Button::new("▶").small())
            .on_hover_text(t!("tests_panel.run_one.tooltip"))
            .clicked()
        {
            click = Some(Click::Run(case.id.clone()));
        }
        if case.status == Status::Failed
            && ui
                .small_button(t!("tests_panel.fix"))
                .on_hover_text(t!("tests_panel.fix.tooltip"))
                .clicked()
        {
            click = Some(Click::Fix(case.id.clone()));
        }
    });
    if case.status == Status::Failed && !case.output.is_empty() {
        egui::CollapsingHeader::new(
            RichText::new(t!("tests_panel.output"))
                .size(11.5)
                .color(pal().muted),
        )
        .id_salt(("test-output", &case.id))
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(RichText::new(&case.output).monospace().size(11.5))
                    .selectable(true)
                    .wrap(),
            );
        });
    }
    click
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(id: &str, status: Status) -> Case {
        Case {
            id: id.into(),
            status,
            output: String::new(),
        }
    }

    fn ids<'a>(cases: impl Iterator<Item = &'a Case>) -> Vec<&'a str> {
        cases.map(|case| case.id.as_str()).collect()
    }

    #[test]
    fn filter_matches_any_part_of_the_id_ignoring_case() {
        let cases = [
            case("parser::reads_numbers", Status::Passed),
            case("Parser::Reads_Strings", Status::Failed),
            case("lexer::skips_comments", Status::Unknown),
        ];
        assert_eq!(ids(visible(&cases, "")).len(), 3);
        assert_eq!(
            ids(visible(&cases, "PARSER::reads")),
            ["parser::reads_numbers", "Parser::Reads_Strings"]
        );
        assert_eq!(ids(visible(&cases, "comments")), ["lexer::skips_comments"]);
        assert_eq!(ids(visible(&cases, "missing")), Vec::<&str>::new());
    }

    #[test]
    fn failed_ids_keep_list_order_and_skip_the_rest() {
        let cases = [
            case("a::one", Status::Failed),
            case("a::two", Status::Passed),
            case("b::three", Status::Failed),
            case("b::four", Status::Running),
        ];
        assert_eq!(failed_ids(&cases), ["a::one", "b::three"]);
        assert_eq!(failed_ids(&[]), Vec::<String>::new());
    }

    #[test]
    fn every_status_has_its_own_glyph() {
        let glyphs: Vec<_> = [
            Status::Passed,
            Status::Failed,
            Status::Skipped,
            Status::Running,
            Status::Unknown,
        ]
        .into_iter()
        .map(|status| status_glyph(status).0)
        .collect();
        assert_eq!(glyphs, ["✓", "✗", "○", "◌", "·"]);
        assert_eq!(status_glyph(Status::Failed).1, pal().error);
        assert_eq!(status_glyph(Status::Passed).1, pal().green);
    }
}
