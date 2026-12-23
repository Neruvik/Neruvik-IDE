//! What the application puts in the editor's gutter, such as the play button of a test or
//! of an HTTP request.
//!
//! The gutter itself is [`neruvik_editor::gutter`]: it draws marks and reports clicks
//! without knowing what they are for. A feature adds its own by writing a [`Provider`] that
//! lists the marks of a document and adding it to [`PROVIDERS`], and by adding what a click
//! on them does to [`ACTIONS`].

use neruvik_editor::gutter::{ActionId, Colors, Mark, Style};

use crate::{App, Context, Document, FontId, pal};

/// What a click on a mark does, given the (real) line it sits on.
type Action = fn(&mut App, usize, &Context);

/// Lists the marks of one document, on lines of its real text.
type Provider = fn(&App, &Document) -> Vec<Mark>;

/// Runs the test at a line.
pub(crate) const RUN_TEST: ActionId = ActionId("testing.run");
/// Sends the HTTP request at a line.
pub(crate) const SEND_REQUEST: ActionId = ActionId("http.send");

/// Everything that puts marks in the gutter.
const PROVIDERS: &[Provider] = &[crate::testing::gutter_marks, crate::http::gutter_marks];

/// What a click on a mark does, by the mark's action.
const ACTIONS: &[(ActionId, Action)] = &[
    (RUN_TEST, App::run_test_at),
    (SEND_REQUEST, App::execute_http_at),
];

/// The marks of a document from every provider.
pub(crate) fn marks(app: &App, tab: &Document) -> Vec<Mark> {
    PROVIDERS
        .iter()
        .flat_map(|provider| provider(app, tab))
        .collect()
}

fn handler(id: ActionId) -> Option<Action> {
    ACTIONS
        .iter()
        .find(|(known, _)| *known == id)
        .map(|(_, action)| *action)
}

/// Does what a click on a mark with this action asks for.
pub(crate) fn run(app: &mut App, id: ActionId, line: usize, ctx: &Context) {
    if let Some(action) = handler(id) {
        action(app, line, ctx);
    }
}

/// The gutter in the colors of the theme, beside code in `font`.
pub(crate) fn style(font: FontId, row_height: f32) -> Style {
    let palette = pal();
    Style {
        colors: Colors {
            ink: palette.ink,
            muted: palette.muted,
            accent: palette.accent,
            success: palette.green,
            warning: palette.amber,
            error: palette.error,
            on_mark: palette.on_accent,
            button: palette.card,
            button_border: palette.line,
            separator: palette.soft_line,
            current_line: palette.current_line,
        },
        font,
        row_height,
        tint: 0.18,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_of_a_mark_has_one_handler() {
        for id in [RUN_TEST, SEND_REQUEST] {
            assert!(handler(id).is_some(), "{id:?} does nothing");
            let known = ACTIONS.iter().filter(|(known, _)| *known == id).count();
            assert_eq!(known, 1, "{id:?}");
        }
        assert!(handler(ActionId("unknown")).is_none());
    }
}
