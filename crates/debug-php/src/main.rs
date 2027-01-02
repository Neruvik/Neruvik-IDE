//! The plugin that debugs PHP under Xdebug. Neruvik starts it a second time as the adapter,
//! and the first adapter that waits for programs a third time for the port.
use neruvik_debug_php::{ADAPTER, EXCHANGE, ID, Php, adapter, exchange};
use neruvik_plugin_sdk::debuggers;
use std::io;

fn main() -> io::Result<()> {
    if std::env::args().nth(1).as_deref() == Some(ADAPTER) {
        return adapter::run(io::stdin(), io::stdout());
    }
    if std::env::args().nth(1).as_deref() == Some(EXCHANGE) {
        let port = std::env::args().nth(2).and_then(|port| port.parse().ok());
        return exchange::run(port.unwrap_or(adapter::PORT), io::stdout());
    }
    debuggers::serve(ID, Php)
}
