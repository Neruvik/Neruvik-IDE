use neruvik_http::script_protocol::{Job, REPORT_MARKER, Report};
use std::io::{self, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};

const WORKER: &str = env!("CARGO_BIN_EXE_neruvik-http-script");

#[test]
fn the_standalone_worker_runs_request_scripts_and_stops_at_eof() -> io::Result<()> {
    exercise(Path::new(WORKER))
}

#[test]
#[ignore = "requires a staged or extracted distribution"]
fn packaged_script_worker() -> io::Result<()> {
    let path = std::env::var_os("NERUVIK_QA_PACKAGED_BIN_DIR").ok_or_else(|| {
        io::Error::other("set NERUVIK_QA_PACKAGED_BIN_DIR to the package's binary directory")
    })?;
    let name = format!("neruvik-http-script{}", std::env::consts::EXE_SUFFIX);
    exercise(&Path::new(&path).join(name))
}

fn exercise(worker: &Path) -> io::Result<()> {
    let mut child = Command::new(worker)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().expect("piped input");
    for value in ["one", "two"] {
        let job = Job {
            name: "request.http".into(),
            source: format!("request.variables.set('result', '{value}');"),
            ..Job::default()
        };
        serde_json::to_writer(&mut input, &job)?;
        input.write_all(b"\n")?;
    }
    drop(input);
    let output = child.wait_with_output()?;
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let values = stdout
        .lines()
        .map(|line| {
            let text = line.strip_prefix(REPORT_MARKER).expect("framed report");
            let report: Report = serde_json::from_str(text).expect("JSON report");
            assert!(report.error.is_none(), "{:?}", report.error);
            report.variables.set["result"].clone()
        })
        .collect::<Vec<_>>();
    assert_eq!(values, ["one", "two"]);
    Ok(())
}
