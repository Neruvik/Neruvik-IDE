//! A headless plugin with one request method.
use neruvik_plugin_sdk::runtime::{self, Identity, Plugin, Request, VERSION};
use std::io;

const ECHO: &str = "example/echo";

struct Echo;

impl Plugin for Echo {
    fn request(&mut self, request: Request) -> io::Result<()> {
        if request.method != ECHO {
            return runtime::error(request.id, -32601, "Method not found");
        }
        let Ok(message) = request.params::<String>() else {
            return runtime::error(request.id, -32602, "Expected a string");
        };
        runtime::result(request.id, &message)
    }
}

fn main() -> io::Result<()> {
    runtime::serve(
        &Identity {
            id: "example.echo".into(),
            protocol_version: VERSION,
            capabilities: vec![ECHO.into()],
        },
        &mut Echo,
    )
}
