//! A panel plugin whose button changes the view without rebuilding the host.
use neruvik_plugin_sdk::runtime::{self, Identity, Plugin, Request, VERSION};
use neruvik_plugin_sdk::{Control, ControlKind, Panel, Patch, View, Views, ui};
use std::io;

const VIEW: &str = "example.counter";
const BUTTON: &str = "increment";
const DRAFT: &str = "draft";

#[derive(Default)]
struct Counter {
    views: Views,
    count: u64,
}

impl Plugin for Counter {
    fn request(&mut self, request: Request) -> io::Result<()> {
        match request.method.as_str() {
            ui::MOUNT => self.views.mount_request(&request, |mount| {
                (mount.view == VIEW).then(|| view(self.count, "Counter", ""))
            }),
            ui::EVENT => self.views.event_request(&request, |event, _| {
                self.count = self.count.saturating_add(1);
                let draft: String = event
                    .fields
                    .get(DRAFT)
                    .into_iter()
                    .flat_map(|text| text.chars().take(80))
                    .collect();
                Patch {
                    view: event.view.clone(),
                    base_revision: event.revision,
                    replacement: Some(view(
                        self.count,
                        &format!("Submitted: {draft}"),
                        "Worker default",
                    )),
                    action: None,
                }
            }),
            ui::UNMOUNT => self.views.unmount_request(&request),
            _ => runtime::error(request.id, -32601, "Method not found"),
        }
    }
}

fn view(count: u64, title: &str, initial: &str) -> View {
    Panel::new(VIEW, 1)
        .section(
            "counter",
            title,
            vec![
                Control {
                    id: DRAFT.into(),
                    kind: ControlKind::Text {
                        hint: "Counter draft".into(),
                        rows: 2,
                        initial: initial.into(),
                    },
                },
                Control {
                    id: BUTTON.into(),
                    kind: ControlKind::Button {
                        label: format!("Count {count}"),
                    },
                },
            ],
        )
        .build()
}

fn main() -> io::Result<()> {
    runtime::serve(
        &Identity {
            id: VIEW.into(),
            protocol_version: VERSION,
            capabilities: vec![ui::CAPABILITY.into()],
        },
        &mut Counter::default(),
    )
}
