//! Stands in for a program the editor starts, such as a language server or Claude Code, in
//! QA scenarios. `src/qa/fakes.rs` compiles it with plain `rustc`, so it uses only the
//! standard library, and writes what it should answer into `<program>.d` beside it.
//!
//! It reads the few JSON fields it needs by searching the text: the editor writes them.
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let result = run();
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("qa fake: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> io::Result<ExitCode> {
    let executable = std::env::current_exe()?;
    if executable.file_stem().and_then(|name| name.to_str()) == Some("neruvik-sdk-plugin") {
        return native_plugin().map(|()| ExitCode::SUCCESS);
    }
    let dir = executable.with_extension("d");
    if dir.join("command").is_file() {
        return command(&dir);
    }
    if dir.join("agent").is_file() {
        agent(&dir)
    } else {
        language_server(&dir)
    }
    .map(|()| ExitCode::SUCCESS)
}

/// Answers with the first reply whose arguments are all given in their order.
fn command(dir: &Path) -> io::Result<ExitCode> {
    let given: Vec<String> = std::env::args().skip(1).collect();
    let mut read: Option<String> = None;
    for reply in 0.. {
        let part = |name: &str| dir.join(format!("{reply}.{name}"));
        let Ok(wanted) = fs::read_to_string(part("args")) else {
            break;
        };
        let mut rest = given.iter();
        let early = fs::read_to_string(part("after"))
            .is_ok_and(|mark| !dir.join(mark + ".mark").exists());
        if early || !wanted.lines().all(|word| rest.any(|arg| fits(arg, word))) {
            continue;
        }
        let set = |pair: &str| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            std::env::var(name).is_ok_and(|given| given == value)
        };
        if !fs::read_to_string(part("env"))?.lines().all(set) {
            continue;
        }
        if let Ok(text) = fs::read_to_string(part("input")) {
            let input = match read.take() {
                Some(input) => input,
                None => io::read_to_string(io::stdin().lock())?,
            };
            let fits = input.contains(&text);
            read = Some(input);
            if !fits {
                continue;
            }
        }
        let mut output = io::stdout().lock();
        output.write_all(&fs::read(part("stdout"))?)?;
        output.flush()?;
        io::stderr().write_all(&fs::read(part("stderr"))?)?;
        if let Ok(mark) = fs::read_to_string(part("marks")) {
            fs::write(dir.join(mark + ".mark"), "")?;
        }
        if let Ok(mark) = fs::read_to_string(part("waits_for")) {
            let mark = dir.join(mark + ".mark");
            // The folder goes away with the scenario, also when nothing left the mark.
            while !mark.exists() && dir.exists() {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        let code = fs::read_to_string(part("code"))?;
        return Ok(ExitCode::from(code.parse().unwrap_or(1)));
    }
    Err(io::Error::other(format!("no reply to {given:?} {read:?}")))
}

/// Whether an argument is the word, or has the texts between the `*` of the word in their order.
fn fits(arg: &str, word: &str) -> bool {
    match word.strip_prefix('*').and_then(|word| word.strip_suffix('*')) {
        Some(parts) if !parts.is_empty() => {
            let after = |rest: &'_ str, part: &str| rest.find(part).map(|at| at + part.len());
            let mut start = 0;
            parts.split('*').all(|part| {
                let end = after(&arg[start..], part);
                start += end.unwrap_or_default();
                end.is_some()
            })
        }
        _ => arg == word,
    }
}

fn native_plugin() -> io::Result<()> {
    let mut input = io::stdin().lock();
    while let Some(message) = read_message(&mut input)? {
        match field(&message, "\"method\":\"", '"') {
            Some("initialize") => send(
                r#"{"jsonrpc":"2.0","id":1,"result":{"id":"example.echo","protocol_version":1,"capabilities":["example/echo"]}}"#,
            )?,
            Some("shutdown") => send(r#"{"jsonrpc":"2.0","id":2,"result":null}"#)?,
            Some("exit") => break,
            _ => {}
        }
    }
    Ok(())
}

/// Answer each request with the file named after its method, or with `null`.
fn language_server(dir: &Path) -> io::Result<()> {
    let mut input = io::stdin().lock();
    while let Some(message) = read_message(&mut input)? {
        let method = field(&message, "\"method\":\"", '"').unwrap_or_default();
        if method == "exit" {
            break;
        }
        let script = |name: &str| fs::read_to_string(dir.join(name.replace('/', ".") + ".json"));
        // The editor numbers its requests; a message without an id wants no answer.
        let id = field(&message, "\"id\":", ',').filter(|_| !method.is_empty());
        if let Some(id) = id {
            let result = script(method).unwrap_or_else(|_| "null".into());
            send(&format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{result}}}"
            ))?;
        }
        if method == "textDocument/didOpen"
            && let Ok(params) = script("textDocument/publishDiagnostics")
        {
            send(&format!(
                "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/publishDiagnostics\",\"params\":{params}}}"
            ))?;
        }
    }
    Ok(())
}

fn read_message(input: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut length = 0;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length: ") {
            length = value.parse().map_err(io::Error::other)?;
        }
    }
    let mut body = vec![0; length];
    input.read_exact(&mut body)?;
    String::from_utf8(body).map(Some).map_err(io::Error::other)
}

fn send(body: &str) -> io::Result<()> {
    let mut output = io::stdout().lock();
    write!(output, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    output.flush()
}

fn field<'t>(text: &'t str, start: &str, end: char) -> Option<&'t str> {
    let rest = &text[text.find(start)? + start.len()..];
    Some(&rest[..rest.find([end, '}'])?])
}

/// Play the script's turns the way `claude -p` does with stream-json: read a prompt, ask
/// for permission if the script says so, change files, answer, and go on with the next
/// prompt until the editor closes the input. Interrupts are ignored, as by a turn that
/// already ended, and the warm-up turn of a suggestion session is answered with nothing.
fn agent(dir: &Path) -> io::Result<()> {
    let mut input = io::stdin().lock();
    loop {
        let mut prompt = String::new();
        if input.read_line(&mut prompt)? == 0 {
            return Ok(());
        }
        if prompt.contains("\"control_request\"") {
            continue;
        }
        if prompt.contains("warm-up.rs") {
            say(r#"{"type":"result","subtype":"success","is_error":false,"result":"<none>"}"#)?;
            continue;
        }
        turn(dir, &mut input, &prompt)?;
    }
}

fn turn(dir: &Path, input: &mut impl BufRead, prompt: &str) -> io::Result<()> {
    let turn = (0..)
        .find(|turn| !dir.join(format!("{turn}.done")).exists())
        .unwrap_or_default();
    fs::write(dir.join(format!("{turn}.done")), prompt)?;
    let part = |name: &str| dir.join(format!("{turn}.{name}"));
    let answer = fs::read_to_string(part("answer"))
        .map_err(|_| io::Error::other(format!("the scenario has no answer number {}", turn + 1)))?;
    if let Ok(expected) = fs::read_to_string(part("prompt"))
        && !prompt.contains(&expected)
    {
        return Err(io::Error::other(format!("the prompt lacks {expected:?}")));
    }

    if let Ok(expected) = fs::read_to_string(part("args")) {
        for arg in expected.lines() {
            if !std::env::args_os().skip(1).any(|actual| actual == arg) {
                return Err(io::Error::other(format!("the CLI lacks {arg:?}")));
            }
        }
    }

    if let Ok(uses) = fs::read_to_string(part("uses")) {
        say(uses.trim_end())?;
    }
    let mut allowed = true;
    if let Ok(question) = fs::read_to_string(part("ask")) {
        say(&question)?;
        let mut reply = String::new();
        input.read_line(&mut reply)?;
        allowed = reply.contains("\"behavior\":\"allow\"");
    }
    if allowed {
        copy(&part("files"), Path::new("."))?;
    }
    say(&answer)
}

fn say(line: &str) -> io::Result<()> {
    let mut output = io::stdout().lock();
    writeln!(output, "{line}")?;
    output.flush()
}

fn copy(from: &Path, to: &Path) -> io::Result<()> {
    if !from.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let path = entry?.path();
        let target = to.join(path.file_name().unwrap_or_default());
        if path.is_dir() {
            copy(&path, &target)?;
        } else {
            fs::copy(&path, target)?;
        }
    }
    Ok(())
}
