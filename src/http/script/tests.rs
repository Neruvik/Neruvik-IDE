use super::{
    protocol::{Assertion, Job, Limits, Phase, ResponseData, Stop},
    *,
};
use neruvik_http_script::{execute, locate, worker_main};
use std::{fs, io};

/// The entry point the tests use to start a worker: the test runner starts itself with this
/// test selected and the variable set, and the test becomes the worker (see `host`).
#[test]
fn worker_entry() {
    if std::env::var_os("NERUVIK_HTTP_SCRIPT_WORKER").is_some() {
        std::process::exit(worker_main());
    }
}

fn job(source: &str) -> Job {
    Job {
        name: "api.http".into(),
        source: source.into(),
        ..Job::default()
    }
}

#[expect(clippy::unnecessary_wraps, reason = "the shape of `Job::response`")]
fn json_response(body: &str) -> Option<ResponseData> {
    Some(ResponseData {
        status: 200,
        headers: vec![
            (
                "Content-Type".into(),
                "application/json; charset=utf-8".into(),
            ),
            ("Set-Cookie".into(), "a=1".into()),
            ("set-cookie".into(), "b=2".into()),
        ],
        body: body.into(),
        stream: None,
    })
}

#[test]
fn variables_globals_and_logs_come_back() {
    let mut input = job(
        "request.variables.set('ts', 42);\nclient.global.set('token', 'abc');\nclient.global.clear('old');\nclient.log('hello', {a: 1});\nconsole.warn('careful');\nrequest.variables.set('seen', request.variables.get('given'));",
    );
    input.variables.insert("given".into(), "yes".into());
    input.globals.insert("old".into(), "1".into());
    let report = execute(&input);
    assert_eq!(report.error, None);
    assert_eq!(report.variables.set["ts"], "42");
    assert_eq!(report.variables.set["seen"], "yes");
    assert_eq!(report.globals.set["token"], "abc");
    assert_eq!(report.globals.cleared, ["old"]);
    let texts: Vec<&str> = report.logs.iter().map(|log| log.text.as_str()).collect();
    assert_eq!(texts, ["hello {\"a\":1}", "careful"]);
}

#[test]
fn the_response_is_parsed_and_headers_have_all_their_values() {
    let mut input = job(
        "client.global.set('t', response.body.token);\nclient.global.set('cookies', response.headers.valuesOf('set-cookie').join('|'));\nclient.global.set('type', response.contentType.mimeType);\nclient.global.set('one', response.headers.valueOf('Content-Type'));\nclient.global.set('none', String(response.headers.valueOf('X-Nope')));\nclient.global.set('status', response.status);",
    );
    input.phase = Phase::Post;
    input.response = json_response("{\"token\": \"xyz\"}");
    let report = execute(&input);
    assert_eq!(report.error, None);
    let set = &report.globals.set;
    assert_eq!(set["t"], "xyz");
    assert_eq!(set["cookies"], "a=1|b=2");
    assert_eq!(set["type"], "application/json");
    assert_eq!(set["one"], "application/json; charset=utf-8");
    assert_eq!(set["none"], "null");
    assert_eq!(set["status"], "200");
}

#[expect(clippy::unnecessary_wraps, reason = "the shape of `Job::response`")]
fn stream_response() -> Option<ResponseData> {
    use super::protocol::{StreamData, StreamEvent};
    let event = |name: &str, data: &str, id: Option<&str>| StreamEvent {
        event: name.into(),
        data: data.into(),
        id: id.map(Into::into),
    };
    Some(ResponseData {
        status: 200,
        headers: vec![("Content-Type".into(), "text/event-stream".into())],
        body: "data: 1\n\nevent: end\ndata: {\"done\": true}\n\n".into(),
        stream: Some(StreamData {
            lines: vec![
                "data: 1".into(),
                String::new(),
                "event: end".into(),
                "data: {\"done\": true}".into(),
                String::new(),
            ],
            events: vec![
                event("message", "1", None),
                event("end", "{\"done\": true}", Some("2")),
            ],
        }),
    })
}

#[test]
fn a_stream_body_calls_back_for_each_event_and_line_until_unsubscribed() {
    let report = execute(&Job {
        response: stream_response(),
        ..job(
            "response.body.onEachEvent((e) => client.log(e.event + '/' + e.data + '/' + e.id))\n\
             response.body.onEachLine((line, unsubscribe) => { client.log('line ' + line); if (line === '') unsubscribe() })\n\
             client.log(response.body.events[1].json().done + ' ' + response.body.lines.length + ' ' + response.status)",
        )
    });
    assert!(report.error.is_none(), "{:?}", report.error);
    let logs: Vec<&str> = report.logs.iter().map(|log| log.text.as_str()).collect();
    assert_eq!(
        logs,
        [
            "message/1/null",
            "end/{\"done\": true}/2",
            "line data: 1",
            "line ",
            "true 5 200"
        ]
    );
}

#[test]
fn tests_pass_and_fail_with_their_position() {
    let mut input = job(
        "\n\nclient.test('Status 200', () => client.assert(response.status === 200));\nclient.test('Has token', () => client.assert(response.body.token));\nclient.test('Custom', () => client.assert(false, 'nope'));\nclient.test('Throws', () => { null.x; });\nclient.test('Empty', () => client.assert(''));",
    );
    input.phase = Phase::Post;
    input.response = json_response("{}");
    let report = execute(&input);
    assert_eq!(report.error, None);
    let tests = &report.tests;
    assert_eq!(tests.len(), 5);
    assert!(tests[0].passed && tests[0].line.is_none());
    assert!(!tests[1].passed);
    assert_eq!(
        tests[1].assertion,
        Some(Assertion::Missing("undefined".into()))
    );
    assert_eq!(
        (tests[1].file.as_deref(), tests[1].line),
        (Some("api.http"), Some(4))
    );
    assert_eq!(tests[2].message.as_deref(), Some("nope"));
    assert!(
        tests[3]
            .message
            .as_deref()
            .is_some_and(|m| m.starts_with("TypeError"))
    );
    assert_eq!(tests[4].assertion, Some(Assertion::Missing("\"\"".into())));
    assert_eq!(
        execute(&job("client.test('b', () => client.assert(1 === 2));")).tests[0].assertion,
        Some(Assertion::False)
    );
}

#[test]
fn an_error_points_at_the_line_and_column_of_the_file() {
    let source = format!(
        "{}{}client.global.set('a', respons.body)",
        "\n".repeat(8),
        " ".repeat(0)
    );
    let report = execute(&job(&source));
    let error = report.error.expect("a failure");
    assert_eq!(error.kind, "ReferenceError");
    assert!(error.message.contains("respons"), "{error:?}");
    assert_eq!(error.file.as_deref(), Some("api.http"));
    assert_eq!(error.line, Some(9));
    assert!(error.column.is_some(), "{error:?}");
    let syntax = execute(&job("let = = 1")).error.expect("a failure");
    assert_eq!(syntax.kind, "SyntaxError");
    assert_eq!(syntax.line, Some(1));
}

#[test]
fn positions_are_read_from_stack_traces() {
    assert_eq!(
        locate("    at <anonymous> (<neruvik>:4:9)\n    at <eval> (api.http:11:30)\n"),
        Some(("api.http".into(), 11, Some(30)))
    );
    assert_eq!(
        locate("    at <eval> (lib/x.js:3)\n"),
        Some(("lib/x.js".into(), 3, None))
    );
    assert_eq!(locate("    at f (<neruvik>:1:1)\n"), None);
}

#[test]
fn an_endless_loop_is_stopped_by_the_time_limit() {
    let mut input = job("while (true) {}");
    input.limits = Limits {
        time_ms: 200,
        ..Limits::default()
    };
    let started = std::time::Instant::now();
    let report = execute(&input);
    assert!(started.elapsed().as_millis() < 3000);
    let error = report.error.expect("a failure");
    assert_eq!(error.stop, Some(Stop::Time), "{error:?}");
}

#[test]
fn memory_and_delays_are_limited() {
    let mut input = job("const a = []; while (true) { a.push('x'.repeat(100000)); }");
    input.limits = Limits {
        memory_mb: 16,
        time_ms: 5000,
        ..Limits::default()
    };
    let error = execute(&input).error.expect("a failure");
    assert_eq!(error.stop, Some(Stop::Memory), "{error:?}");
    let mut sleeper = job("client.sleep(500);");
    sleeper.limits = Limits {
        delay_ms: 100,
        ..Limits::default()
    };
    let error = execute(&sleeper).error.expect("a failure");
    assert_eq!(error.stop, Some(Stop::Delay), "{error:?}");
}

#[test]
fn delays_do_not_use_up_the_time_limit_and_timers_run_in_order() {
    let mut input = job(
        "setTimeout(() => client.log('b'), 60);\nsetTimeout(() => client.log('a'), 10);\nclient.sleep(50);\nclient.log('main');\nawait new Promise((done) => setTimeout(done, 20));\nclient.log('awaited');",
    );
    input.limits = Limits {
        time_ms: 100,
        ..Limits::default()
    };
    let report = execute(&input);
    assert_eq!(report.error, None);
    let texts: Vec<&str> = report.logs.iter().map(|log| log.text.as_str()).collect();
    assert_eq!(texts, ["main", "a", "awaited", "b"]);
}

fn trusted() -> Input {
    Input {
        trusted: true,
        ..Input::default()
    }
}

#[test]
fn an_untrusted_project_runs_no_script() {
    let dir = tempfile::tempdir().expect("dir");
    let inline = Script {
        phase: Phase::Pre,
        source: Source::Inline {
            code: "client.global.set('a', '1');".into(),
            line: 0,
            column: 0,
        },
        line: 0,
    };
    let ran = run(&inline, dir.path(), Path::new("api.http"), Input::default());
    assert_eq!(
        ran.report.error.map(|error| error.kind),
        Some("Untrusted".into())
    );
    assert!(ran.report.globals.set.is_empty());
}

#[test]
fn async_test_bodies_report_rejections() {
    let report = execute(&job(
        "client.test('late', async () => { await client.sleep(1); client.assert(false, 'nope'); });\nclient.test('fine', async () => { await Promise.resolve(); });",
    ));
    assert_eq!(report.error, None);
    let passed: Vec<(&str, bool)> = report
        .tests
        .iter()
        .map(|test| (test.name.as_str(), test.passed))
        .collect();
    assert_eq!(passed, [("late", false), ("fine", true)]);
}

#[test]
fn helpers_hash_sign_query_and_generate() {
    let mut input = job(
        "const out = (k, v) => client.global.set(k, v);\nout('sha', crypto.sha256('abc'));\nout('md5', crypto.md5('abc'));\nout('hmac', crypto.hmac.sha256('key', 'The quick brown fox jumps over the lazy dog'));\nout('b64', crypto.sha256('abc', 'base64'));\nout('enc', crypto.base64.encode('hi'));\nout('dec', crypto.base64.decode('aGk='));\nout('path', jsonPath({a: {b: [1, {c: 'x'}]}}, '$.a.b[1].c'));\nout('gone', String(jsonPath({a: 1}, '$.b')));\nout('xml', xpath('<r><i>1</i><i>2</i></r>', '//i').join(','));\nout('uuid', $uuid);\nout('rnd', $random.integer(5, 6));\nout('env', $env.base_url);\nout('osenv', String($env.NERUVIK_SURELY_UNSET_VARIABLE));\nout('ts', typeof $timestamp);",
    );
    input
        .environment
        .insert("base_url".into(), "http://x".into());
    let report = execute(&input);
    assert_eq!(report.error, None);
    let set = &report.globals.set;
    assert_eq!(
        set["sha"],
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(set["md5"], "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(
        set["hmac"],
        "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
    );
    assert_eq!(set["b64"], "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=");
    assert_eq!((set["enc"].as_str(), set["dec"].as_str()), ("aGk=", "hi"));
    assert_eq!(
        (set["path"].as_str(), set["gone"].as_str()),
        ("x", "undefined")
    );
    assert_eq!(set["xml"], "1,2");
    assert_eq!(set["uuid"].len(), 36);
    assert_eq!(
        (set["rnd"].as_str(), set["env"].as_str()),
        ("5", "http://x")
    );
    assert_eq!(set["osenv"], "undefined");
    assert_eq!(set["ts"], "string");
}

#[test]
fn the_script_has_no_way_to_the_system() {
    let report = execute(&job(
        "const names = ['require', 'process', 'fetch', 'XMLHttpRequest', 'std', 'os', 'Deno', 'Buffer', 'WebSocket'];\nclient.global.set('seen', names.filter((n) => typeof globalThis[n] !== 'undefined').join(','));\ntry { eval('import(\"/etc/passwd\")'); client.global.set('dynamic', 'ran'); } catch (e) { client.global.set('dynamic', 'refused'); }",
    ));
    assert_eq!(report.error, None, "{:?}", report.error);
    assert_eq!(report.globals.set["seen"], "");
}

fn project_with_modules() -> io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    fs::create_dir_all(dir.path().join("scripts"))?;
    fs::write(
        dir.path().join("scripts/lib.js"),
        "import { base } from './base.js';\nexport const sign = (x) => base + ':' + x;\n",
    )?;
    fs::write(
        dir.path().join("scripts/base.js"),
        "export const base = 'k';",
    )?;
    fs::write(
        dir.path().join("scripts/prepare.js"),
        "import { sign } from './lib.js';\nrequest.variables.set('sig', sign('a'));\n",
    )?;
    Ok(dir)
}

#[test]
fn modules_are_imported_from_the_project_and_a_script_can_come_from_a_file() -> io::Result<()> {
    let dir = project_with_modules()?;
    let from_file = Script {
        phase: Phase::Pre,
        source: Source::File("scripts/prepare.js".into()),
        line: 0,
    };
    let ran = run(&from_file, dir.path(), Path::new("api.http"), trusted());
    assert_eq!(ran.report.error, None, "{:?}", ran.report.error);
    assert_eq!(ran.report.variables.set["sig"], "k:a");
    assert_eq!(ran.name, "scripts/prepare.js");
    let inline = Script {
        phase: Phase::Pre,
        source: Source::Inline {
            code: " import { sign } from './scripts/lib.js'; request.variables.set('s', sign(1)); "
                .into(),
            line: 3,
            column: 4,
        },
        line: 3,
    };
    let ran = run(&inline, dir.path(), Path::new("api.http"), trusted());
    assert_eq!(
        ran.report.variables.set["s"], "k:1",
        "{:?}",
        ran.report.error
    );
    let missing = Script {
        phase: Phase::Pre,
        source: Source::File("scripts/none.js".into()),
        line: 0,
    };
    let ran = run(&missing, dir.path(), Path::new("api.http"), trusted());
    assert!(
        ran.report
            .error
            .is_some_and(|e| e.message.contains("none.js"))
    );
    Ok(())
}

#[test]
fn scripts_run_in_a_separate_process_that_is_replaced_after_it_is_stopped() {
    let script = |code: &str| Script {
        phase: Phase::Post,
        source: Source::Inline {
            code: code.into(),
            line: 0,
            column: 0,
        },
        line: 0,
    };
    let dir = tempfile::tempdir().expect("a folder");
    let go = |code: &str| run(&script(code), dir.path(), Path::new("a.http"), trusted());
    let first = go("client.global.set('pid', 'x');");
    assert_eq!(first.report.error, None, "{:?}", first.report.error);
    let before = host::pid().expect("the first script starts the worker");
    assert_eq!(go("client.global.set('a', 1)").report.globals.set["a"], "1");
    assert_eq!(host::pid(), Some(before), "the worker is reused");
    host::stop();
    assert_eq!(go("client.global.set('b', 2)").report.globals.set["b"], "2");
    let after = host::pid().expect("a stopped worker is replaced on demand");
    assert_ne!(before, after, "the replacement is another process");
    assert_ne!(
        after,
        std::process::id(),
        "scripts never run in the editor's own process"
    );
}
