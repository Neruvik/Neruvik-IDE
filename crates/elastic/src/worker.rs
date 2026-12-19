use crate::panel;
use neruvik_plugin_api::ui::{self, Event, Mount, Unmount};
use neruvik_plugin_api::{
    BUSY, EXECUTE, EXECUTION, Execute, Identity, MAX_IN_FLIGHT, OUTCOME_UNKNOWN,
};
use neruvik_plugin_sdk::runtime::{self, Plugin, Request, error, result};
use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex};

type Jobs = Arc<Mutex<BTreeMap<u64, bool>>>;

#[derive(Default)]
struct Worker {
    jobs: Jobs,
}

pub fn serve() -> io::Result<()> {
    runtime::serve(&Identity::elastic(), &mut Worker::default())
}

impl Plugin for Worker {
    fn initialize(&mut self, locale: &str) {
        rust_i18n::set_locale(locale);
    }

    fn request(&mut self, request: Request) -> io::Result<()> {
        match request.method.as_str() {
            EXECUTE => self.execute(&request),
            ui::MOUNT => mount(&request),
            ui::EVENT => event(&request),
            ui::UNMOUNT => unmount(&request),
            _ => error(request.id, -32601, "Method not found"),
        }
    }

    fn cancel(&mut self, id: u64) -> io::Result<()> {
        if let Some(cancelled) = self.jobs.lock().map_err(poisoned)?.get_mut(&id) {
            *cancelled = true;
        }
        Ok(())
    }

    fn shutdown(&mut self) -> io::Result<()> {
        for cancelled in self.jobs.lock().map_err(poisoned)?.values_mut() {
            *cancelled = true;
        }
        Ok(())
    }
}

impl Worker {
    fn execute(&self, call: &Request) -> io::Result<()> {
        let id = call.id;
        let Ok(request) = call.params::<Execute<'static>>() else {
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

fn mount(request: &Request) -> io::Result<()> {
    let id = request.id;
    let view = request
        .params::<Mount>()
        .ok()
        .and_then(|params| panel::mount(&params.view, &params.locale));
    match view {
        Some(view) => result(id, &view),
        None => error(id, -32602, "Unknown Elasticsearch panel"),
    }
}

fn event(request: &Request) -> io::Result<()> {
    let id = request.id;
    let Ok(event) = request.params::<Event>() else {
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

fn unmount(request: &Request) -> io::Result<()> {
    let id = request.id;
    match request.params::<Unmount>() {
        // Views are stateless in this worker, so there is nothing to retain after close.
        Ok(params) if panel::contributes(&params.view) => result(id, &()),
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

fn poisoned<T>(_: std::sync::PoisonError<T>) -> io::Error {
    io::Error::other("worker state is unavailable")
}
