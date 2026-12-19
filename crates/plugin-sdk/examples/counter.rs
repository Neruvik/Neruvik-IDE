//! A panel plugin whose button changes the view without rebuilding the host.
use neruvik_plugin_sdk::runtime::{self, Identity, Plugin, Request, VERSION};
use neruvik_plugin_sdk::{Control, ControlKind, Event, Mount, Panel, Patch, Unmount, View};
use std::io;

const VIEW: &str = "example.counter";
const BUTTON: &str = "increment";

#[derive(Default)]
struct Counter {
    revision: Option<u64>,
}

impl Plugin for Counter {
    fn request(&mut self, request: Request) -> io::Result<()> {
        match request.method.as_str() {
            "ui.mount" => {
                if !request
                    .params::<Mount>()
                    .is_ok_and(|mount| mount.view == VIEW)
                {
                    return runtime::error(request.id, -32602, "Unknown view");
                }
                self.revision = Some(1);
                runtime::result(request.id, &view(1))
            }
            "ui.event" => {
                let Ok(event) = request.params::<Event>() else {
                    return runtime::error(request.id, -32602, "Invalid panel event");
                };
                self.increment(request.id, event)
            }
            "ui.unmount" => {
                if !request
                    .params::<Unmount>()
                    .is_ok_and(|unmount| unmount.view == VIEW)
                {
                    return runtime::error(request.id, -32602, "Unknown view");
                }
                self.revision = None;
                runtime::result(request.id, &())
            }
            _ => runtime::error(request.id, -32601, "Method not found"),
        }
    }
}

impl Counter {
    fn increment(&mut self, id: u64, event: Event) -> io::Result<()> {
        if event.view != VIEW || self.revision != Some(event.revision) || event.action != BUTTON {
            return runtime::error(id, -32602, "Unknown or stale panel action");
        }
        let Some(revision) = event.revision.checked_add(1) else {
            return runtime::error(id, -32602, "Panel revision exhausted");
        };
        self.revision = Some(revision);
        runtime::result(
            id,
            &Patch {
                view: event.view,
                base_revision: event.revision,
                replacement: Some(view(revision)),
                action: None,
            },
        )
    }
}

fn view(revision: u64) -> View {
    Panel::new(VIEW, revision)
        .section(
            "counter",
            "Counter",
            vec![Control {
                id: BUTTON.into(),
                kind: ControlKind::Button {
                    label: format!("Count {}", revision - 1),
                },
            }],
        )
        .build()
}

fn main() -> io::Result<()> {
    runtime::serve(
        &Identity {
            id: VIEW.into(),
            protocol_version: VERSION,
            capabilities: vec!["neruvik.ui.v1".into()],
        },
        &mut Counter::default(),
    )
}
