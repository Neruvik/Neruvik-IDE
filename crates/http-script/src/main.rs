fn main() -> std::process::ExitCode {
    if neruvik_http_script::worker_main() == 0 {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
