//! A panel with a settings form. A change of one field replaces another and sets a third.
use neruvik_plugin_sdk::runtime::{self, Identity, Plugin, Request, VERSION};
use neruvik_plugin_sdk::{Event, Panel, Patch, Views, fields, ui};
use std::io;

const VIEW: &str = "example.settings";

#[derive(Default)]
struct Settings {
    views: Views,
}

impl Plugin for Settings {
    fn request(&mut self, request: Request) -> io::Result<()> {
        match request.method.as_str() {
            ui::MOUNT => self.views.mount_request(&request, |mount| {
                (mount.view == VIEW).then(|| form("file", "").build())
            }),
            ui::EVENT => self.views.event_request(&request, answer),
            ui::UNMOUNT => self.views.unmount_request(&request),
            _ => runtime::error(request.id, -32601, "Method not found"),
        }
    }
}

/// The event names the button, or the field that changed. It has the values of all fields.
fn answer(event: &Event, _locale: &str) -> Patch {
    let value = |field: &str| event.fields.get(field).map_or("", String::as_str);
    let source = value("source");
    let name = value("name");
    let error = if event.action == "check" && name.is_empty() {
        "Enter a name."
    } else {
        ""
    };
    let mut panel = form(source, error);
    if event.action == "source" {
        let name = if source == "file" { "report" } else { "live" };
        panel = panel.set("name", name);
    }
    Patch {
        view: event.view.clone(),
        base_revision: event.revision,
        replacement: Some(panel.build()),
        action: None,
    }
}

fn form(source: &str, error: &str) -> Panel {
    let sources = [("file", "File"), ("address", "Address")];
    let place = if source == "file" {
        fields::file("path", "Path").hint("In the project")
    } else {
        fields::text("address", "Address").initial("localhost:8080")
    };
    Panel::new(VIEW, 1)
        .field(fields::choice("source", "Read from", sources).refresh())
        .field(place)
        .row(
            "name.row",
            "Name and format",
            [
                fields::text("name", "Name").initial("report").error(error),
                fields::select("format", "Format")
                    .options([("json", "JSON"), ("csv", "Table")])
                    .initial("json"),
            ],
        )
        .field(fields::switch("watch", "Watch for changes", false))
        .field(fields::button("check", "Settings", "Check"))
}

fn main() -> io::Result<()> {
    runtime::serve(
        &Identity {
            id: VIEW.into(),
            protocol_version: VERSION,
            capabilities: vec![ui::CAPABILITY.into(), ui::FIELDS_CAPABILITY.into()],
        },
        &mut Settings::default(),
    )
}
