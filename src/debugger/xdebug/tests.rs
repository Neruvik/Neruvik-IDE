use super::*;
use crate::debugger::breakpoints::{Breakpoint, Lines};
use crate::debugger::{Pending, Session, State, handle};
use std::io::BufRead as _;

/// The project, and how Xdebug writes it. A whole path has a drive on Windows.
const SHOP: &str = if cfg!(windows) { "C:/shop" } else { "/shop" };
const SHOP_URI: &str = if cfg!(windows) {
    "file:///C:/shop"
} else {
    "file:///shop"
};

fn lines(lines: &[usize]) -> Lines {
    let plain = |line: &usize| (*line, Breakpoint::default());
    lines.iter().map(plain).collect()
}

fn in_shop(file: &str) -> PathBuf {
    Path::new(SHOP).join(file)
}

/// An answer that is the end of the connection.
const CLOSE: &str = "close";

/// An end of a connection that answers as Xdebug, and says which commands it got.
fn xdebug(answer: impl Fn(&str) -> String + Send + 'static) -> (TcpStream, Receiver<String>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port");
    let address = listener.local_addr().expect("its address");
    let editor = TcpStream::connect(address).expect("a connection");
    let (mut socket, _) = listener.accept().expect("a connection");
    let (sender, commands) = mpsc::channel();
    thread::spawn(move || {
        let packet = |text: &str| format!("{}\0{text}\0", text.len()).into_bytes();
        let _ = socket.write_all(&packet("<init/>"));
        let mut reader = BufReader::new(socket.try_clone().expect("the same connection"));
        let mut command = Vec::new();
        while reader
            .read_until(0, &mut command)
            .is_ok_and(|read| read > 0)
        {
            command.pop();
            let text = String::from_utf8_lossy(&command).into_owned();
            let mut words = text.splitn(4, ' ');
            let (name, number) = (words.next().unwrap_or_default(), words.nth(1));
            let rest = words.next().unwrap_or_default();
            let said = format!("{name} {rest}");
            let body = answer(&said);
            let number = number.unwrap_or_default();
            let text = format!("<response transaction_id=\"{number}\" {body}</response>");
            if name != "feature_set" {
                let _ = sender.send(said.trim().to_owned());
            }
            if body == CLOSE || socket.write_all(&packet(&text)).is_err() {
                return;
            }
            command.clear();
        }
    });
    (editor, commands)
}

/// Gives the session what came, until it is as wanted.
fn until(session: &mut Session, done: impl Fn(&Session) -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done(session) {
        assert!(Instant::now() < end, "{:?}", session.state);
        let message = session
            .client
            .messages
            .recv_timeout(Duration::from_secs(20));
        if handle(session, &message.expect("a message")).configure {
            session.set_breakpoints(&in_shop("src/Cart.php"), &lines(&[8, 11]));
            session.send("configurationDone", &json!({}), Pending::Other);
            session.state = State::Running;
        }
    }
}

fn start(answer: impl Fn(&str) -> String + Send + 'static) -> (Session, Receiver<String>) {
    let (socket, commands) = xdebug(answer);
    let root = Path::new(SHOP);
    let client = connect(root, &Context::default(), Some(socket), Remote::default());
    let launch = json!({"program": in_shop("index.php")});
    (Session::new(root, client, HashMap::new(), launch), commands)
}

fn cart(command: &str) -> String {
    let name = command.split(' ').next().unwrap_or_default();
    match name {
        "breakpoint_set" => format!("id=\"{}\">", command.len()),
        "run" | "step_over" => r#"status="break"><message lineno="9"/>"#.into(),
        "stack_get" => r#"><stack where="Cart-&gt;total" level="0" lineno="9" filename="SHOP/src/Cart.php"/>
            <stack where="{main}" level="1" lineno="16" filename="SHOP/my%20index.php"/>
            <stack where="eval" level="2" lineno="1" filename="dbgp://1"/>"#.replace("SHOP", SHOP_URI),
        "context_names" => r#"><context name="Locals" id="0"/><context name="Superglobals" id="1"/>"#.into(),
        "context_get" => r#"><property name="$name" fullname="$name" type="string" size="2" encoding="base64">w6k=</property>
            <property name="$on" fullname="$on" type="bool">1</property>
            <property name="$this" fullname="$this" type="object" classname="Cart" children="1" numchildren="2"/>"#.into(),
        "property_get" if command.contains("-p \"0\"") => r#"><property fullname="$this" type="object" children="1" numchildren="101">
            <property name="items" fullname="$this-&gt;items" type="array" children="0" numchildren="0"/></property>"#.into(),
        "property_get" => r#"><property children="1" numchildren="101"><property name="last" type="null"/></property>"#.into(),
        _ => "success=\"1\">".into(),
    }
}

fn rows(session: &Session) -> Vec<(&str, &str, &str)> {
    let rows = session.variables.iter();
    rows.map(|row| (&*row.name, &*row.value, &*row.kind))
        .collect()
}

#[test]
fn a_stop_shows_the_frames_and_the_variables() {
    let (mut session, commands) = start(cart);
    until(&mut session, |session| session.variables.len() > 4);
    let sent: Vec<String> = commands.try_iter().collect();
    let set =
        |line| format!(r#"breakpoint_set -t "line" -f "{SHOP_URI}/src/Cart.php" -n "{line}""#);
    assert_eq!(sent[..3], [set(9), set(12), "run".into()]);
    let frames: Vec<_> = session
        .frames
        .iter()
        .map(|frame| (&*frame.name, frame.path.as_deref(), frame.line))
        .collect();
    let (class, index) = (in_shop("src/Cart.php"), in_shop("my index.php"));
    let expected = [
        ("Cart->total", Some(&*class), 9),
        ("{main}", Some(&*index), 16),
        ("eval", None, 1),
    ];
    assert_eq!(frames, expected);
    let expected = [
        ("Watched", "", "scope"),
        ("Locals", "", "scope"),
        ("$name", "\"é\"", "string"),
        ("$on", "true", "bool"),
        ("$this", "2 properties", "Cart"),
        ("Globals", "", "scope"),
        ("Superglobals", "", "scope"),
    ];
    assert_eq!(rows(&session), expected);

    // The children come in pages.
    session.press(4);
    until(&mut session, |session| session.variables.len() > 7);
    assert_eq!(rows(&session)[5], ("items", "0 elements", "array"));
    assert_eq!(rows(&session)[6], ("\u{2026}", "1 more", ""));
    session.press(6);
    until(&mut session, |session| session.variables.len() > 9);
    assert_eq!(rows(&session)[7], ("last", "null", "null"));
}

#[test]
fn a_breakpoint_waits_until_xdebug_listens() {
    // The program goes on and does not stop by itself.
    let (release, wait) = mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    let (mut session, commands) = start(move |command| {
        if command.starts_with("step_over") {
            let _ = wait.lock().map(|wait| wait.recv());
        }
        cart(command)
    });
    until(&mut session, |session| session.variables.len() > 4);
    commands.try_iter().for_each(drop);
    session.command("next");
    let sent = commands.recv_timeout(Duration::from_millis(300));
    assert!(sent.is_err(), "the answer is still awaited: {sent:?}");
    session.set_breakpoints(&in_shop("src/Cart.php"), &lines(&[2]));
    thread::sleep(Duration::from_millis(100));
    release.send(()).expect("Xdebug waits");
    until(&mut session, |session| session.variables.len() > 4);
    let sent: Vec<String> = commands.try_iter().collect();
    assert_eq!(sent[0], "step_over");
    assert!(sent[1].starts_with("breakpoint_remove") && sent[2].starts_with("breakpoint_remove"));
    assert!(sent[3].ends_with("-n \"3\""), "{sent:?}");
}

#[test]
fn the_end_of_the_script_ends_the_session() {
    let runs = std::sync::atomic::AtomicUsize::new(0);
    let (mut session, _commands) = start(move |command| {
        if command.starts_with("run") {
            let first = runs.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0;
            return if first {
                r#"status="stopping">"#
            } else {
                CLOSE
            }
            .into();
        }
        cart(command)
    });
    until(&mut session, |session| {
        matches!(session.state, State::Ended(_))
    });
}

#[test]
fn letters_are_not_cut() {
    assert_eq!(whole_letters("aé".as_bytes()), 3);
    assert_eq!(whole_letters(&"aé".as_bytes()[..2]), 1);
    assert_eq!(whole_letters(b"a\xffb"), 3);
}
