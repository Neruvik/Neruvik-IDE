//! Programs that the editor did not start connect by themselves.

use super::live::{press, session, value, wait};
use super::*;
use std::fs;
use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::process::Stdio;

const PAGE: &str = r#"<?php
require __DIR__ . '/../src/Cart.php';
$cart = new Cart([1, 2]);
if (isset($_GET['inner'])) {
    exit('inner ' . $cart->total());
}
$port = $_SERVER['SERVER_PORT'];
$inner = file_get_contents("http://127.0.0.1:$port/index.php?inner=1");
echo "outer $inner ", $cart->total();
"#;

const CART: &str = r"<?php
class Cart {
    public function __construct(private array $items) {}
    public function total(): int {
        $sum = array_sum($this->items);
        return $sum;
    }
}
";

/// The server of PHP, which is stopped with the test.
struct Server(std::process::Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port");
    listener.local_addr().expect("its address").port()
}

/// Asks for a page on another thread.
fn page(port: u16) -> Receiver<String> {
    ask(port, "/index.php")
}

fn ask(port: u16, path: &str) -> Receiver<String> {
    let request = format!("GET {path} HTTP/1.0\r\n\r\n");
    let (sender, answer) = mpsc::channel();
    std::thread::spawn(move || {
        let end = Instant::now() + std::time::Duration::from_secs(10);
        let mut socket = loop {
            match TcpStream::connect((Ipv4Addr::LOCALHOST, port)) {
                Ok(socket) => break socket,
                Err(error) => assert!(Instant::now() < end, "{error}"),
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let _ = socket.write_all(request.as_bytes());
        let mut text = String::new();
        let _ = socket.read_to_string(&mut text);
        let _ = sender.send(text);
    });
    answer
}

#[test]
#[ignore = "needs PHP with Xdebug 3, and the plugins in NERUVIK_QA_TARGETS_PLUGIN_DIR"]
fn pages_from_another_place_stop_one_after_another() {
    let temp = tempfile::tempdir().expect("a directory");
    let (root, there) = (temp.path().join("shop"), temp.path().join("container/html"));
    for place in [&root, &there] {
        for (file, text) in [("public/index.php", PAGE), ("src/Cart.php", CART)] {
            let file = place.join(file);
            fs::create_dir_all(file.parent().expect("a directory")).expect("a directory");
            fs::write(file, text).expect("a file");
        }
    }
    let ctx = Context::default();
    let mut app = App::new(&ctx, None);
    app.recent_path = None;
    app.open_project(&root, &ctx);
    let (xdebug, web) = (free_port(), free_port());
    if let Some(workspace) = &mut app.workspace {
        workspace.settings.debug_port = Some(xdebug);
    }
    app.open_tab(Path::new("public/index.php"));
    app.toggle_breakpoint(Path::new("src/Cart.php"), 5);
    app.debugger.watches = vec![
        "$sum * 2".into(),
        "['a' => [1, $sum]]".into(),
        "$nope(".into(),
    ];
    app.listen_for_programs(&ctx);
    assert!(wait(&mut app, &ctx, |app| !app.debugger.is_preparing()));
    assert!(app.debugger.error.is_none(), "{:?}", app.debugger.error);
    assert!(wait(&mut app, &ctx, |app| session(app).state == State::Running));
    let server = std::process::Command::new("php")
        .args(["-d", "xdebug.start_with_request=yes"])
        .args(["-d", &format!("xdebug.client_port={xdebug}")])
        .args(["-d", "xdebug.client_host=127.0.0.1"])
        .args(["-S", &format!("127.0.0.1:{web}"), "-t"])
        .arg(there.join("public"))
        .env("XDEBUG_MODE", "debug")
        .env("PHP_CLI_SERVER_WORKERS", "4")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let _server = Server(server.expect("PHP"));

    // The page waits for another page, which stops first.
    let answer = page(web);
    let stops = |app: &App, line: usize| {
        let session = session(app);
        let own = session.frames.last();
        value(app, "$sum * 2") == Some("6") && own.is_some_and(|frame| frame.line == line)
    };
    assert!(
        wait(&mut app, &ctx, |app| stops(app, 5)),
        "{}",
        session(&app).output
    );
    let frame = &session(&app).frames[0];
    assert_eq!(frame.path.as_deref(), Some(&*root.join("src/Cart.php")));
    assert!(wait(&mut app, &ctx, |app| {
        let failed = session(app)
            .variables
            .iter()
            .find(|row| row.name == "$nope(");
        failed.is_some_and(|row| row.failed)
    }));
    press(&mut app, "['a' => [1, $sum]]");
    assert!(wait(&mut app, &ctx, |app| value(app, "a") == Some("2 elements")));
    press(&mut app, "a");
    assert!(wait(&mut app, &ctx, |app| value(app, "1") == Some("3")));

    // An expression can change something.
    let debugger = &mut app.debugger;
    let session_now = debugger.session.as_mut().expect("a session");
    session_now.ask("$sum = 7");
    assert!(wait(&mut app, &ctx, |app| value(app, "$sum") == Some("7")));
    assert!(
        session(&app).output.ends_with("> $sum = 7\n7\n"),
        "{}",
        session(&app).output
    );
    let session_now = app.debugger.session.as_mut().expect("a session");
    session_now.select_frame(1);
    assert!(wait(&mut app, &ctx, |app| value(app, "$cart").is_some()));
    assert!(wait(&mut app, &ctx, |app| {
        value(app, "$sum * 2").is_some_and(|value| value.contains("top of the call stack"))
    }));

    app.debug_step("continue");
    assert!(
        wait(&mut app, &ctx, |app| stops(app, 9)),
        "{}",
        session(&app).output
    );
    app.debug_step("continue");
    let text = answer.recv_timeout(std::time::Duration::from_secs(10));
    assert!(text.expect("the page").ends_with("outer inner 7 3"));

    // Without the editor the pages go on.
    let answer = page(web);
    assert!(wait(&mut app, &ctx, |app| stops(app, 5)));
    app.debugger.session = None;
    let text = answer.recv_timeout(std::time::Duration::from_secs(10));
    assert!(text.expect("the page").ends_with("outer inner 3 3"));
}

/// A server of PHP with one way of Xdebug to start.
#[cfg(unix)]
fn server(directory: &Path, (xdebug, web): (u16, u16), start: &str) -> Server {
    let server = std::process::Command::new("php")
        .args(["-d", &format!("xdebug.start_with_request={start}")])
        .args(["-d", &format!("xdebug.client_port={xdebug}")])
        .args(["-d", "xdebug.client_host=127.0.0.1"])
        .args(["-S", &format!("127.0.0.1:{web}"), "-t"])
        .arg(directory)
        .env("XDEBUG_MODE", "debug")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    Server(server.expect("PHP"))
}

#[cfg(unix)]
#[test]
#[ignore = "needs PHP with Xdebug 3, and the plugins in NERUVIK_QA_TARGETS_PLUGIN_DIR"]
fn two_windows_and_a_project_that_is_not_open() {
    let temp = tempfile::tempdir().expect("a directory");
    let page_of = |project: &str| {
        let file = temp.path().join(project).join("index.php");
        fs::create_dir_all(file.parent().expect("a directory")).expect("a directory");
        fs::write(file, "<?php\n$a = 1;\necho 'done ' . $a;\n").expect("a file");
        let about = temp.path().join(project).join("composer.json");
        fs::write(about, format!("{{\"name\": \"{project}\"}}")).expect("a file");
        temp.path().join(project)
    };
    let (shop, api, blog) = (page_of("shop"), page_of("api"), page_of("blog"));
    let ctx = Context::default();
    let (xdebug, web) = (free_port(), free_port());
    let (other, mine) = (free_port(), free_port());
    let open = |root: &Path| {
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        if let Some(workspace) = &mut app.workspace {
            workspace.settings.debug_port = Some(xdebug);
        }
        app.open_tab(Path::new("index.php"));
        app.toggle_breakpoint(Path::new("index.php"), 2);
        app.listen_for_programs(&ctx);
        assert!(wait(&mut app, &ctx, |app| !app.debugger.is_preparing()));
        let waits = |app: &App| session(app).state == State::Running;
        assert!(wait(&mut app, &ctx, waits), "{:?}", app.debugger.error);
        app
    };
    let (mut first, mut second) = (open(&shop), open(&api));
    assert!(wait(&mut first, &ctx, |app| session(app).sharing
        == ["shop", "api"]));
    let _server = server(&blog, (xdebug, web), "trigger");
    let _always = server(&blog, (xdebug, other), "yes");

    // The key says that it is the second project, in some other place.
    let stopped = |app: &App| value(app, "$a") == Some("1");
    let goes_on = |app: &mut App, answer: Receiver<String>| {
        assert!(wait(app, &ctx, stopped), "{}", session(app).output);
        assert_eq!(session(app).program, "index.php");
        app.debug_step("continue");
        let text = answer.recv_timeout(std::time::Duration::from_secs(10));
        assert!(text.expect("the page").ends_with("done 1"));
    };
    let answer = ask(web, "/index.php?XDEBUG_TRIGGER=neruvik-api");
    goes_on(&mut second, answer);
    // A page that connects without a key, and is of no open project.
    let answer = ask(other, "/index.php");
    let text = answer.recv_timeout(std::time::Duration::from_secs(10));
    assert!(text.expect("the page").ends_with("done 1"));
    let index = blog.join("index.php").to_string_lossy().into_owned();
    assert!(wait(&mut first, &ctx, |app| session(app).stranger()
        == Some(&index)));
    let shown = first.debugger.session.as_mut().expect("a session");
    shown.hide_stranger();
    assert_eq!(session(&first).stranger(), None);
    assert_eq!(session(&first).state, State::Running);

    // The window that came first is closed, and the other one goes on.
    first.debugger.session = None;
    assert!(wait(&mut second, &ctx, |app| session(app).sharing == ["api"]));
    let _own = server(&api, (xdebug, mine), "yes");
    goes_on(&mut second, ask(mine, "/index.php"));

    // The process with the port is killed, and the window takes the port again.
    let killed = std::process::Command::new("pkill")
        .args(["-9", "-f", &format!("exchange {xdebug}")])
        .status();
    assert!(killed.is_ok_and(|status| status.success()));
    std::thread::sleep(std::time::Duration::from_secs(1));
    goes_on(&mut second, ask(mine, "/index.php"));
}

#[test]
fn the_arrow_keys_lead_to_what_was_asked_before() {
    let mut question = Question::default();
    for text in ["$a", "$b", "$a"] {
        question.text = text.into();
        assert_eq!(question.send().as_deref(), Some(text));
    }
    assert_eq!(question.send(), None);
    let mut walk = |older| {
        question.walk(older);
        question.text.clone()
    };
    assert_eq!([true, true, true].map(&mut walk), ["$a", "$b", "$b"]);
    assert_eq!([false, false, false].map(&mut walk), ["$a", "", ""]);
}

#[cfg(unix)]
#[test]
#[ignore = "needs PHP with Xdebug 3, and the plugins in NERUVIK_QA_TARGETS_PLUGIN_DIR"]
fn the_settings_check_a_page() {
    use super::setup::Visit;
    let temp = tempfile::tempdir().expect("a directory");
    let root = temp.path().join("shop");
    fs::create_dir_all(&root).expect("a directory");
    fs::write(root.join("index.php"), "<?php\necho 'done';\n").expect("a file");
    fs::write(root.join("composer.json"), "{}").expect("a file");
    let ctx = Context::default();
    let mut app = App::new(&ctx, None);
    app.recent_path = None;
    app.open_project(&root, &ctx);
    let (xdebug, web) = (free_port(), free_port());
    if let Some(workspace) = &mut app.workspace {
        workspace.settings.debug_port = Some(xdebug);
        workspace.settings.debug_url = Some(format!("http://127.0.0.1:{web}/index.php?a=b"));
    }
    app.ask_debug_plugins(&ctx);
    assert!(wait(&mut app, &ctx, |app| !app.debugger.known.is_asking()));
    let _server = server(&root, (xdebug, web), "trigger");
    app.visit_page(&ctx);
    let opens = |app: &App| matches!(app.debugger.pages.visit, Visit::Waiting { .. });
    assert!(
        wait(&mut app, &ctx, opens),
        "{:?}",
        app.debugger.pages.visit
    );
    let commands = ctx.output(|output| output.commands.clone());
    let address = commands.iter().find_map(|command| match command {
        egui::OutputCommand::OpenUrl(open) => Some(open.url.clone()),
        _ => None,
    });
    let address = address.expect("the page is opened");
    let path = address.strip_prefix(&format!("http://127.0.0.1:{web}"));
    assert_eq!(path, Some("/index.php?a=b&XDEBUG_TRIGGER=neruvik-shop"));

    let answer = ask(web, path.unwrap_or_default());
    let came = Visit::Connected("index.php".into());
    let connected = |app: &App| app.debugger.pages.visit == came;
    assert!(
        wait(&mut app, &ctx, connected),
        "{:?}",
        app.debugger.pages.visit
    );
    let text = answer.recv_timeout(std::time::Duration::from_secs(10));
    assert!(text.expect("the page").ends_with("done"));
}
