//! A settings form with every kind of field: options that are loading or could not be read, a
//! field that replaces others, and values that the plugin sets.

use super::{Example, THROUGH, TOKEN};
use neruvik_plugin_sdk::Panel;
use neruvik_plugin_sdk::fields::{self, Field};
use neruvik_plugin_sdk::targets::{Form, FormRequest, Kind, Probe, Summary, Target};

pub const KIND: &str = "showcase";
/// What the engine of the example lists: an ID and a name on each line.
pub const NAMES: &str = "1f0c neruvik-php-cli-1\n27ab neruvik-db-1\n";

const TEXT: &str = "text";
const LIST: &str = "list";
const MODE: &str = "mode";
const REMOVE: &str = "remove";
const FILE: &str = "file";
const FOLDER: &str = "folder";
const START: &str = "start";

/// The texts in Polish: an English one and its translation on each line.
const POLISH: &str = include_str!("pl.txt");

/// The text in the language of the person.
fn tr(locale: &str, text: &'static str) -> &'static str {
    if !locale.starts_with("pl") {
        return text;
    }
    let mut lines = POLISH.lines().filter_map(|line| line.split_once(" = "));
    let found = lines.find(|(english, _)| *english == text);
    found.map_or(text, |(_, polish)| polish)
}

pub fn kind(locale: &str) -> Kind {
    let description = tr(locale, "Every field of a settings form");
    Kind {
        id: KIND.into(),
        name: tr(locale, "Showcase").into(),
        description: description.into(),
        badge: "P".into(),
        through_field: Some(THROUGH.into()),
        ..Kind::default()
    }
}

/// The chosen way. A target that was just added has none yet.
fn mode(target: &Target) -> &str {
    match target.setting(MODE) {
        "" => "first",
        mode => mode,
    }
}

/// The list with what is known about its options. Asks for a probe while they are not.
fn list(example: &Example, target: &Target, probes: &mut Vec<Probe>) -> Field {
    let locale = &target.locale;
    let field = fields::select(LIST, tr(locale, "List"))
        .description(tr(
            locale,
            "The plugin supplies the values, such as running containers.",
        ))
        .initial("1f0c");
    let (id, argument) = if mode(target) == "first" {
        ("names", "--names")
    } else {
        ("no-names", "--no-names")
    };
    let Some(outcome) = target.result(id) else {
        probes.push(Probe::new(id, example.tool(&[argument])));
        return field.loading();
    };
    match outcome.output() {
        Some(names) => field.options(names.lines().filter_map(|line| line.split_once(' '))),
        // A name can still be typed.
        None => field
            .editable()
            .failed(tr(locale, "The engine does not answer. Type the name.")),
    }
}

fn folder(target: &Target, changed: Option<&str>) -> Field {
    let locale = &target.locale;
    let value = match changed.unwrap_or_else(|| target.setting(FOLDER)) {
        "" => "/aplikacja",
        value => value,
    };
    let field = fields::text(FOLDER, tr(locale, "Field with an error"))
        .initial("/aplikacja")
        .refresh();
    if ["/app", "/srv/app"].contains(&value) {
        return field;
    }
    field.error(tr(locale, "There is no such directory in the container."))
}

pub fn form(example: &Example, request: &FormRequest) -> Form {
    let target = &request.target;
    let locale = &target.locale;
    let mut probes = Vec::new();
    // The directory depends on the choice, and the action repairs it.
    let directory = match (request.changed.as_deref(), request.action.as_deref()) {
        (Some(MODE), _) if mode(target) == "third" => Some("/srv/app"),
        (Some(MODE), _) | (_, Some(START)) => Some("/app"),
        _ => None,
    };
    let text = fields::text(TEXT, tr(locale, "Text"))
        .description(tr(locale, "A description below the label is optional."))
        .initial(tr(locale, "value"));
    let ways = [
        ("first", tr(locale, "First")),
        ("second", tr(locale, "Second")),
        ("third", tr(locale, "Third")),
    ];
    let way = fields::choice(MODE, tr(locale, "Choice"), ways)
        .description(tr(locale, "A change can replace the other fields."))
        .refresh();
    let mut panel = Panel::new(KIND, 1).field(text);
    if mode(target) == "third" {
        let image = fields::text("image", tr(locale, "Image")).initial("php:8.4-cli");
        let user = fields::text("user", tr(locale, "User")).initial("www-data");
        let home = fields::text("home", tr(locale, "Directory")).initial("/app");
        let label = tr(locale, "User and directory");
        panel = panel.field(image).row("place", label, [user, home]);
    } else {
        panel = panel.field(list(example, target, &mut probes));
    }
    panel = panel
        .field(way)
        .field(fields::switch(REMOVE, tr(locale, "Switch"), true))
        .field(fields::file(FILE, tr(locale, "File or directory")).initial("compose.yaml"))
        .field(fields::secret(TOKEN, tr(locale, "Secret")).description(tr(
            locale,
            "Goes to the credential store of the system, never to the project.",
        )))
        .field(
            fields::target(THROUGH, tr(locale, "Another target"))
                .description(tr(locale, "A plugin can work through any other target."))
                .refresh(),
        )
        .field(folder(target, directory))
        .field(fields::button(
            START,
            tr(locale, "Action"),
            tr(locale, "Start the service"),
        ));
    if let Some(directory) = directory {
        panel = panel.set(FOLDER, directory);
    }
    Form {
        view: Some(panel.build()),
        summary: Summary {
            title: tr(locale, "Fields that a plugin can describe").into(),
            ..Summary::default()
        },
        probes,
        ..Form::default()
    }
}
