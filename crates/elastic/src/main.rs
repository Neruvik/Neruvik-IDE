//! One trusted local request per process. Never log the input or its credentials.
use neruvik_elastic::worker::{Reply, Request};
use std::io;
use std::process::ExitCode;

fn main() -> ExitCode {
    let Ok(Request::V1 {
        mut config,
        ca_file,
        secret,
        method,
        path,
        body,
        locale,
    }) = serde_json::from_reader(io::stdin().lock())
    else {
        return ExitCode::FAILURE;
    };
    let Ok(method) = method.parse() else {
        return ExitCode::FAILURE;
    };
    rust_i18n::set_locale(&locale);
    config.ca_file = ca_file;
    let result = neruvik_elastic::execute(&config, secret.as_deref(), method, &path, &body);
    match serde_json::to_writer(io::stdout().lock(), &Reply::V1(result)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
