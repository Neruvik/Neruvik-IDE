//! The JavaScript engine (QuickJS): runs one [`Job`] and returns what it did.
//!
//! The engine has no file system, no network and no clock of its own beyond what
//! the JavaScript prelude hands to the script. Everything a script may read is in the job, and
//! everything it changed comes back in the report. The time, the memory and the total delay
//! are limited. This is meant to run in the worker process, which adds its own limits on top
//! (see `worker`), but nothing here depends on that.

use base64::Engine as _;
use neruvik_http::{
    jsonpath, script_modules as modules, script_protocol,
    script_protocol::{Failure, Job, Level, Log, Report, Stop},
    variables,
};
use rquickjs::{
    Context, Ctx, Error, Exception, Function, Module, Object, Promise, Runtime, Value,
    context::EvalOptions,
    loader::{Loader, Resolver},
    module::Declared,
};
use sha2::Digest as _;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// The API of scripts, written in JavaScript on top of the native functions below.
const PRELUDE: &str = include_str!("prelude.js");

/// The name the API's own code carries in stack traces, so that positions skip it.
pub const PRELUDE_NAME: &str = "<neruvik>";

/// The heap's share that is left for the stack of a script.
const STACK_BYTES: usize = 512 * 1024;

/// What the native functions share with the interrupt handler.
struct Shared {
    started: Instant,
    timed_out: AtomicBool,
    delayed_too_long: AtomicBool,
    slept_ms: Cell<u64>,
    logs: RefCell<Vec<Log>>,
}

impl Shared {
    fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// Runs `job` and reports what it did; never panics on bad scripts.
pub fn execute(job: &Job) -> Report {
    let started = Instant::now();
    let mut report = Report::default();
    let shared = Rc::new(Shared {
        started,
        timed_out: AtomicBool::new(false),
        delayed_too_long: AtomicBool::new(false),
        slept_ms: Cell::new(0),
        logs: RefCell::new(Vec::new()),
    });
    let outcome = run(job, &shared, &mut report);
    if let Err(failure) = outcome {
        report.error = Some(failure);
    }
    report.logs = shared.logs.take();
    report.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    report
}

fn run(job: &Job, shared: &Rc<Shared>, report: &mut Report) -> Result<(), Failure> {
    let internal = |error: Error| Failure {
        kind: "InternalError".into(),
        message: error.to_string(),
        ..Failure::default()
    };
    let runtime = Runtime::new().map_err(internal)?;
    runtime.set_memory_limit(usize::try_from(job.limits.memory_mb).unwrap_or(64) * 1024 * 1024);
    runtime.set_max_stack_size(STACK_BYTES);
    let limit = Arc::new(AtomicU64::new(job.limits.time_ms));
    {
        let interrupted = Rc::clone(shared);
        let limit = Arc::clone(&limit);
        runtime.set_interrupt_handler(Some(Box::new(move || {
            let past = interrupted.elapsed_ms() > limit.load(Ordering::Relaxed);
            if past {
                interrupted.timed_out.store(true, Ordering::Relaxed);
            }
            past
        })));
    }
    let files = Arc::new(job.modules.clone());
    runtime.set_loader(
        Files {
            files: Arc::clone(&files),
        },
        Files { files },
    );
    let context = Context::full(&runtime).map_err(internal)?;
    let outcome = context.with(|ctx| execute_in(&ctx, job, shared, &limit));
    // A script that ran out of time or memory leaves the engine in a state that says so;
    // what the script threw is not what to report then.
    outcome
        .map(|output| {
            fill(report, &output);
        })
        .map_err(|failure| stopped(failure, job, shared))
}

fn stopped(failure: Failure, job: &Job, shared: &Shared) -> Failure {
    if shared.timed_out.load(Ordering::Relaxed) {
        return Failure {
            kind: "InterruptedError".into(),
            message: format!("time limit of {} ms exceeded", job.limits.time_ms),
            stop: Some(Stop::Time),
            ..failure
        };
    }
    if shared.delayed_too_long.load(Ordering::Relaxed) {
        return Failure {
            kind: "InterruptedError".into(),
            message: format!("delays added up to more than {} ms", job.limits.delay_ms),
            stop: Some(Stop::Delay),
            ..failure
        };
    }
    if failure.message.contains("out of memory") {
        return Failure {
            stop: Some(Stop::Memory),
            ..failure
        };
    }
    failure
}

/// What the script's own API collected, as JSON.
fn fill(report: &mut Report, output: &str) {
    #[derive(serde::Deserialize)]
    struct Output {
        variables: script_protocol::Changes,
        globals: script_protocol::Changes,
        tests: Vec<script_protocol::TestResult>,
    }
    if let Ok(output) = serde_json::from_str::<Output>(output) {
        report.variables = output.variables;
        report.globals = output.globals;
        report.tests = output.tests;
    }
}

fn execute_in(
    ctx: &Ctx<'_>,
    job: &Job,
    shared: &Rc<Shared>,
    limit: &Arc<AtomicU64>,
) -> Result<String, Failure> {
    let thrown = |error: Error| describe(ctx, &error);
    let host = host(ctx, shared, job, limit).map_err(thrown)?;
    let mut options = EvalOptions::default();
    options.strict = true;
    options.filename = Some(PRELUDE_NAME.to_owned());
    let install: Function<'_> = ctx.eval_with_options(PRELUDE, options).map_err(thrown)?;
    let input = ctx
        .json_parse(serde_json::to_string(job).unwrap_or_default())
        .map_err(thrown)?;
    let api: Object<'_> = install.call((host, input)).map_err(thrown)?;
    let main = start(ctx, job).map_err(thrown)?;
    let timer: Function<'_> = api.get("timer").map_err(thrown)?;
    settle(ctx, &main, &timer)?;
    let drain: Function<'_> = api.get("drain").map_err(thrown)?;
    // Async test bodies finish after the script does; their results are recorded then.
    let pending = drain.call::<_, Promise<'_>>(()).map_err(thrown)?;
    settle(ctx, &pending, &timer)?;
    let output: Function<'_> = api.get("output").map_err(thrown)?;
    output.call::<_, String>(()).map_err(thrown)
}

/// Runs jobs and timers until `promise` is settled and no timer is left.
fn settle<'js>(
    ctx: &Ctx<'js>,
    promise: &Promise<'js>,
    timer: &Function<'js>,
) -> Result<(), Failure> {
    let thrown = |error: Error| describe(ctx, &error);
    loop {
        match promise.finish::<Value<'js>>() {
            Ok(_) => {
                // The script is done; timers it left behind still count.
                if timer.call::<_, bool>(()).map_err(thrown)? {
                    continue;
                }
                return Ok(());
            }
            Err(Error::WouldBlock) => {
                if !timer.call::<_, bool>(()).map_err(thrown)? {
                    return Err(Failure {
                        kind: "Error".into(),
                        message: "the script waits for something that never happens".into(),
                        ..Failure::default()
                    });
                }
            }
            Err(error) => return Err(thrown(error)),
        }
    }
}

/// Starts the script, as a module when it imports, and as plain code otherwise. Plain code
/// may use `await` at its top level.
fn start<'js>(ctx: &Ctx<'js>, job: &Job) -> rquickjs::Result<Promise<'js>> {
    if modules::is_module(&job.source) {
        return Module::evaluate(ctx.clone(), job.name.clone(), job.source.clone());
    }
    let mut options = EvalOptions::default();
    options.strict = false;
    options.promise = true;
    options.filename = Some(job.name.clone());
    ctx.eval_with_options(job.source.clone(), options)
}

/// The failure an engine error stands for, with its position in the user's file.
fn describe(ctx: &Ctx<'_>, error: &Error) -> Failure {
    if matches!(error, Error::Exception) {
        return failure_of(&ctx.catch());
    }
    Failure {
        kind: "Error".into(),
        message: error.to_string(),
        ..Failure::default()
    }
}

fn failure_of(value: &Value<'_>) -> Failure {
    let Some(object) = value.as_object() else {
        return Failure {
            kind: "Error".into(),
            message: value
                .as_string()
                .and_then(|text| text.to_string().ok())
                .unwrap_or_else(|| "the script threw a value".into()),
            ..Failure::default()
        };
    };
    let text = |key: &str| object.get::<_, Option<String>>(key).ok().flatten();
    let stack = text("stack").unwrap_or_default();
    let place = locate(&stack);
    Failure {
        kind: text("name").unwrap_or_else(|| "Error".into()),
        message: text("message").unwrap_or_default(),
        file: place.as_ref().map(|place| place.0.clone()),
        line: place.as_ref().map(|place| place.1),
        column: place.and_then(|place| place.2),
        stop: None,
    }
}

/// The first position in `stack` that is not in the API's own code, as the file, the line
/// and the column.
pub fn locate(stack: &str) -> Option<(String, usize, Option<usize>)> {
    stack.lines().find_map(|line| {
        let line = line.trim().strip_prefix("at ").unwrap_or(line.trim());
        if line.contains(PRELUDE_NAME) {
            return None;
        }
        let spot = match (line.rfind('('), line.rfind(')')) {
            (Some(open), Some(close)) if open < close => &line[open + 1..close],
            _ => line.rsplit_once(' ').map_or(line, |(_, spot)| spot),
        };
        let (rest, last) = spot.rsplit_once(':')?;
        let last: usize = last.parse().ok()?;
        match rest.rsplit_once(':') {
            Some((file, line)) if line.parse::<usize>().is_ok() => {
                Some((file.to_owned(), line.parse().ok()?, Some(last)))
            }
            _ => Some((rest.to_owned(), last, None)),
        }
    })
}

/// Throws `message` into the script. The natives take the context as an argument rather
/// than keeping one: a function that holds its own context is never freed.
fn throw(ctx: &Ctx<'_>, message: &str) -> Error {
    Exception::throw_message(ctx, message)
}

/// The native functions of the script's API.
fn host<'js>(
    ctx: &Ctx<'js>,
    shared: &Rc<Shared>,
    job: &Job,
    limit: &Arc<AtomicU64>,
) -> rquickjs::Result<Object<'js>> {
    let host = Object::new(ctx.clone())?;
    let logs = Rc::clone(shared);
    host.set(
        "log",
        Function::new(ctx.clone(), move |level: String, text: String| {
            let level = match level.as_str() {
                "warn" => Level::Warn,
                "error" => Level::Error,
                _ => Level::Log,
            };
            logs.logs.borrow_mut().push(Log { level, text });
        })?,
    )?;
    let clock = Rc::clone(shared);
    host.set(
        "now",
        Function::new(ctx.clone(), move || {
            clock.started.elapsed().as_secs_f64() * 1000.0
        })?,
    )?;
    let sleeper = Rc::clone(shared);
    let allowed = job.limits.delay_ms;
    let sleep_limit = Arc::clone(limit);
    host.set(
        "sleep",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, ms: f64| -> rquickjs::Result<()> {
                let seconds = if ms.is_finite() {
                    ms.max(0.0) / 1000.0
                } else {
                    0.0
                };
                let wait =
                    u64::try_from(Duration::from_secs_f64(seconds).as_millis()).unwrap_or(u64::MAX);
                let total = sleeper.slept_ms.get().saturating_add(wait);
                if total > allowed {
                    sleeper.delayed_too_long.store(true, Ordering::Relaxed);
                    return Err(throw(
                        &ctx,
                        &format!("delays added up to more than {allowed} ms"),
                    ));
                }
                sleeper.slept_ms.set(total);
                std::thread::sleep(Duration::from_millis(wait));
                // Time spent waiting is not time spent computing.
                sleep_limit.fetch_add(wait, Ordering::Relaxed);
                Ok(())
            },
        )?,
    )?;
    natives(ctx, &host)?;
    Ok(host)
}

fn natives<'js>(ctx: &Ctx<'js>, host: &Object<'js>) -> rquickjs::Result<()> {
    host.set(
        "sha",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, algorithm: String, data: String, encoding: String| {
                let bytes = digest(&algorithm, data.as_bytes()).ok_or_else(|| {
                    throw(&ctx, &format!("unsupported hash algorithm {algorithm}"))
                })?;
                Ok::<_, Error>(encode(&bytes, &encoding))
            },
        )?,
    )?;
    host.set(
        "hmac",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, algorithm: String, key: String, data: String, encoding: String| {
                let bytes = hmac(&algorithm, key.as_bytes(), data.as_bytes()).ok_or_else(|| {
                    throw(&ctx, &format!("unsupported hash algorithm {algorithm}"))
                })?;
                Ok::<_, Error>(encode(&bytes, &encoding))
            },
        )?,
    )?;
    host.set(
        "base64",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, direction: String, data: String| {
                let engine = base64::engine::general_purpose::STANDARD;
                if direction == "encode" {
                    return Ok(engine.encode(data.as_bytes()));
                }
                engine
                    .decode(data.trim())
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                    .map_err(|error| throw(&ctx, &format!("not base64: {error}")))
            },
        )?,
    )?;
    host.set(
        "dynamic",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, name: String| {
            variables::dynamic(&name).map_err(|error| throw(&ctx, &error))
        })?,
    )?;
    host.set(
        "jsonpath",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, json: String, path: String| {
            let value: serde_json::Value = serde_json::from_str(&json)
                .map_err(|error| throw(&ctx, &format!("not JSON: {error}")))?;
            let found = jsonpath::follow(&value, &path).map_err(|error| throw(&ctx, &error))?;
            Ok::<_, Error>(found.map(ToString::to_string))
        })?,
    )?;
    host.set(
        "xpath",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, xml: String, expression: String| {
                super::xpath::evaluate(&xml, &expression).map_err(|error| throw(&ctx, &error))
            },
        )?,
    )?;
    Ok(())
}

fn digest(algorithm: &str, data: &[u8]) -> Option<Vec<u8>> {
    Some(match algorithm {
        "md5" => md5::Md5::digest(data).to_vec(),
        "sha1" => sha1::Sha1::digest(data).to_vec(),
        "sha256" => sha2::Sha256::digest(data).to_vec(),
        "sha384" => sha2::Sha384::digest(data).to_vec(),
        "sha512" => sha2::Sha512::digest(data).to_vec(),
        _ => return None,
    })
}

fn hmac(algorithm: &str, key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    use hmac::{Hmac, Mac as _};
    macro_rules! mac {
        ($hash:ty) => {{
            let mut mac = <Hmac<$hash> as hmac::KeyInit>::new_from_slice(key).ok()?;
            mac.update(data);
            mac.finalize().into_bytes().to_vec()
        }};
    }
    Some(match algorithm {
        "md5" => mac!(md5::Md5),
        "sha1" => mac!(sha1::Sha1),
        "sha256" => mac!(sha2::Sha256),
        "sha384" => mac!(sha2::Sha384),
        "sha512" => mac!(sha2::Sha512),
        _ => return None,
    })
}

fn encode(bytes: &[u8], encoding: &str) -> String {
    if encoding == "base64" {
        return base64::engine::general_purpose::STANDARD.encode(bytes);
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The importable files, looked up by name; nothing is read from disk.
struct Files {
    files: Arc<BTreeMap<String, String>>,
}

impl Resolver for Files {
    fn resolve<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<rquickjs::loader::ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        modules::resolve(base, name)
            .filter(|resolved| self.files.contains_key(resolved))
            .ok_or_else(|| {
                Exception::throw_message(ctx, &format!("cannot find the module '{name}'"))
            })
    }
}

impl Loader for Files {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<rquickjs::loader::ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js, Declared>> {
        let source = self.files.get(name).cloned().ok_or_else(|| {
            Exception::throw_message(ctx, &format!("cannot find the module '{name}'"))
        })?;
        Module::declare(ctx.clone(), name, source)
    }
}
