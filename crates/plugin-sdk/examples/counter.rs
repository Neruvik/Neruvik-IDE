//! A panel plugin whose button changes the view without rebuilding the host.
use neruvik_plugin_sdk::runtime::{self, Identity, Plugin, Request, VERSION};
use neruvik_plugin_sdk::{Control, ControlKind, Event, Mount, Panel, Patch, Unmount, View, Views};
use std::io;

const VIEW: &str = "example.counter";
const BUTTON: &str = "increment";

#[derive(Default)]
struct Counter {
    views: Views,
    count: u64,
}

impl Plugin for Counter {
    fn request(&mut self, request: Request) -> io::Result<()> {
        match request.method.as_str() {
            "ui.mount" => {
                let Ok(mount) = request.params::<Mount>() else {
                    return runtime::error(request.id, -32602, "Invalid mount");
                };
                if mount.view != VIEW {
                    return runtime::error(request.id, -32602, "Unknown view");
                }
                let Some(snapshot) = self.views.mount(view(self.count), mount.locale) else {
                    return runtime::error(request.id, -32603, "Cannot mount view");
                };
                runtime::result(request.id, snapshot)
            }
            "ui.event" => {
                let Ok(event) = request.params::<Event>() else {
                    return runtime::error(request.id, -32602, "Invalid panel event");
                };
                self.increment(request.id, event)
            }
            "ui.unmount" => {
                let Ok(unmount) = request.params::<Unmount>() else {
                    return runtime::error(request.id, -32602, "Invalid unmount");
                };
                self.views.unmount(&unmount);
                runtime::result(request.id, &())
            }
            _ => runtime::error(request.id, -32601, "Method not found"),
        }
    }
}

impl Counter {
    fn increment(&mut self, id: u64, event: Event) -> io::Result<()> {
        match self.views.validate(&event) {
            Ok(_) => {}
            Err(neruvik_plugin_sdk::EventError::Stale) => {
                return runtime::error(id, -32006, "Mount a fresh panel snapshot");
            }
            Err(_) => return runtime::error(id, -32602, "Unknown panel action"),
        }
        let count = self.count.saturating_add(1);
        let mut patch = Patch {
            view: event.view,
            base_revision: event.revision,
            replacement: Some(view(count)),
            action: None,
        };
        if self.views.apply(&mut patch).is_err() {
            return runtime::error(id, -32603, "Cannot replace snapshot");
        }
        self.count = count;
        runtime::result(id, &patch)
    }
}

fn view(count: u64) -> View {
    Panel::new(VIEW, 1)
        .section(
            "counter",
            "Counter",
            vec![Control {
                id: BUTTON.into(),
                kind: ControlKind::Button {
                    label: format!("Count {count}"),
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
