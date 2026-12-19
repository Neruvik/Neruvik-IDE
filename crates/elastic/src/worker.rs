use crate::panel;
use neruvik_plugin_api::ui::{self, Event, Mount, Unmount};
use neruvik_plugin_api::{
    BUSY, Call, Cancel, EXECUTE, EXECUTION, Execute, INCOMPATIBLE, Identity, Initialize,
    MAX_IN_FLIGHT, NOT_INITIALIZED, OUTCOME_UNKNOWN, frame, write_error, write_result,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex};

type Jobs = Arc<Mutex<BTreeMap<u64, bool>>>;

#[derive(Default, PartialEq, Eq)]
enum State {
    #[default]
    Initializing,
    Ready,
    Stopping,
}

#[derive(Default)]
struct Worker {
    state: State,
    jobs: Jobs,
}

pub fn serve() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut worker = Worker::default();
    while let Some(body) = frame::read(&mut input)? {
        let call: Call = serde_json::from_slice(&body)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid JSON-RPC call"))?;
        if call.jsonrpc != "2.0" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid JSON-RPC version",
            ));
        }
        match (call.method.as_str(), call.id) {
            ("exit", None) => break,
            ("$/cancelRequest", None) => worker.cancel(call.params)?,
            ("initialize", Some(id)) => worker.initialize(id, call.params)?,
            (_, Some(id)) if worker.state != State::Ready => {
                error(id, NOT_INITIALIZED, "Worker is not accepting requests")?;
            }
            ("shutdown", Some(id)) => worker.shutdown(id)?,
            (EXECUTE, Some(id)) => worker.execute(id, call.params)?,
            (ui::MOUNT, Some(id)) => mount(id, call.params)?,
            (ui::EVENT, Some(id)) => event(id, call.params)?,
            (ui::UNMOUNT, Some(id)) => unmount(id, call.params)?,
            (_, Some(id)) => error(id, -32601, "Method not found")?,
            (_, None) => {}
        }
    }
    Ok(())
}

impl Worker {
    fn initialize(&mut self, id: u64, params: Value) -> io::Result<()> {
        if self.state != State::Initializing {
            return error(id, -32600, "Worker was already initialized");
        }
        let Ok(params) = serde_json::from_value::<Initialize>(params) else {
            return error(id, -32602, "Invalid initialize parameters");
        };
        let identity = Identity::elastic();
        if params.identity != identity {
            return error(
                id,
                INCOMPATIBLE,
                "Incompatible Elasticsearch plugin protocol",
            );
        }
        rust_i18n::set_locale(&params.locale);
        self.state = State::Ready;
        result(id, &identity)
    }

    fn cancel(&self, params: Value) -> io::Result<()> {
        if let Ok(Cancel { id }) = serde_json::from_value(params)
            && let Some(cancelled) = self.jobs.lock().map_err(poisoned)?.get_mut(&id)
        {
            *cancelled = true;
        }
        Ok(())
    }

    fn shutdown(&mut self, id: u64) -> io::Result<()> {
        self.state = State::Stopping;
        for cancelled in self.jobs.lock().map_err(poisoned)?.values_mut() {
            *cancelled = true;
        }
        result(id, &())
    }

    fn execute(&self, id: u64, params: Value) -> io::Result<()> {
        let Ok(request) = serde_json::from_value::<Execute<'static>>(params) else {
            return error(id, -32602, "Invalid Elasticsearch request");
        };
        let Ok(method) = request.method.parse::<reqwest::Method>() else {
            return error(id, -32602, "Invalid HTTP method");
        };
        {
            let mut jobs = self.jobs.lock().map_err(poisoned)?;
            if jobs.len() >= MAX_IN_FLIGHT || jobs.contains_key(&id) {
                drop(jobs);
                return error(id, BUSY, "Elasticsearch worker is busy");
            }
            jobs.insert(id, false);
        }
        let jobs = Arc::clone(&self.jobs);
        if std::thread::Builder::new()
            .name("elastic-request".into())
            .spawn(move || {
                let mut config = request.config;
                config.ca_file = request.trusted_ca;
                let mutating = !matches!(method.as_str(), "GET" | "HEAD");
                let response = neruvik_elastic::execute(
                    &config,
                    request.secret.as_deref(),
                    method,
                    &request.path,
                    &request.body,
                );
                finish(&jobs, id, mutating, response);
            })
            .is_err()
        {
            self.jobs.lock().map_err(poisoned)?.remove(&id);
            return error(id, BUSY, "Elasticsearch could not start a request");
        }
        Ok(())
    }
}

fn mount(id: u64, params: Value) -> io::Result<()> {
    match serde_json::from_value::<Mount>(params) {
        Ok(params) if params.view == panel::REST_VIEW => result(id, &panel::rest(&params.locale)),
        _ => error(id, -32602, "Unknown Elasticsearch panel"),
    }
}

fn event(id: u64, params: Value) -> io::Result<()> {
    let Ok(event) = serde_json::from_value::<Event>(params) else {
        return error(id, -32602, "Invalid Elasticsearch panel event");
    };
    match panel::event(event) {
        Ok(patch) => match result(id, &patch) {
            Err(failure) if failure.kind() == io::ErrorKind::InvalidData => error(
                id,
                EXECUTION,
                "Elasticsearch panel reply exceeds the frame limit",
            ),
            written => written,
        },
        Err(message) => error(id, EXECUTION, &message),
    }
}

fn unmount(id: u64, params: Value) -> io::Result<()> {
    match serde_json::from_value::<Unmount>(params) {
        // Views are stateless in this worker, so there is nothing to retain after close.
        Ok(params) if params.view == panel::REST_VIEW => result(id, &()),
        _ => error(id, -32602, "Unknown Elasticsearch panel"),
    }
}

fn finish(
    jobs: &Jobs,
    id: u64,
    mutating: bool,
    response: Result<neruvik_plugin_api::elastic::HttpResponse, neruvik_elastic::ExecutionError>,
) {
    if jobs.lock().is_ok_and(|jobs| jobs.get(&id) == Some(&false)) {
        let written = match response {
            Ok(response) => result(id, &response),
            Err(failure) if mutating && failure.dispatched => error(
                id,
                OUTCOME_UNKNOWN,
                "Elasticsearch did not confirm the write outcome",
            ),
            Err(failure) => error(id, EXECUTION, &failure.message),
        };
        if let Err(failure) = written {
            if failure.kind() == io::ErrorKind::InvalidData {
                let _ = error(
                    id,
                    if mutating { OUTCOME_UNKNOWN } else { EXECUTION },
                    "Elasticsearch response exceeds the frame limit",
                );
            } else {
                // A partial frame cannot be repaired. The IDE settles pending work on EOF.
                std::process::exit(1);
            }
        }
    }
    if let Ok(mut jobs) = jobs.lock() {
        jobs.remove(&id);
    }
}

fn result(id: u64, value: &impl Serialize) -> io::Result<()> {
    write_result(&mut io::stdout().lock(), id, value)
}

fn error(id: u64, code: i32, message: &str) -> io::Result<()> {
    write_error(&mut io::stdout().lock(), id, code, message)
}

fn poisoned<T>(_: std::sync::PoisonError<T>) -> io::Error {
    io::Error::other("worker state is unavailable")
}
