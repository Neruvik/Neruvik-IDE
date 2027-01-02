//! The plugin that debugs PHP under Xdebug. Neruvik starts it a second time as the adapter.
use neruvik_debug_php::{ADAPTER, ID, Php, adapter};
use neruvik_plugin_sdk::debuggers;
use std::io;

fn main() -> io::Result<()> {
    if std::env::args().nth(1).as_deref() == Some(ADAPTER) {
        return adapter::run(io::stdin(), io::stdout());
    }
    debuggers::serve(ID, Php)
}
