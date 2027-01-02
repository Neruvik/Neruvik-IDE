use super::*;
use std::io::BufRead as _;

/// The project, and how Xdebug writes it. A whole path has a drive on Windows.
const SHOP: &str = if cfg!(windows) { "C:/shop" } else { "/shop" };
const SHOP_URI: &str = if cfg!(windows) {
    "file:///C:/shop"
} else {
    "file:///shop"
};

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

/// The editor's end of an adapter.
struct Editor {
    sender: Sender<Event>,
    messages: Receiver<Value>,
    seq: u64,
}

impl Editor {
    fn send(&mut self, command: &str, arguments: &Value) -> u64 {
        self.seq += 1;
        let request = json!({"seq": self.seq, "command": command, "arguments": arguments});
        self.sender
            .send(Event::Request(request))
            .expect("the adapter");
        self.seq
    }

    /// The answer to a request, without the events before it.
    fn ask(&mut self, command: &str, arguments: &Value) -> Value {
        let seq = self.send(command, arguments);
        self.wait(|message| message["request_seq"] == seq)["body"].clone()
    }

    fn event(&self, name: &str) -> Value {
        self.wait(|message| message["event"] == name)["body"].clone()
    }

    fn wait(&self, wanted: impl Fn(&Value) -> bool) -> Value {
        loop {
            let message = self.messages.recv_timeout(Duration::from_secs(20));
            let message = message.expect("a message");
            if wanted(&message) {
                return message;
            }
        }
    }

    fn set_breakpoints(&mut self, lines: &[usize]) {
        let lines: Vec<Value> = lines.iter().map(|line| json!({"line": line})).collect();
        let file = json!({"path": in_shop("src/Cart.php")});
        self.send(
            "setBreakpoints",
            &json!({"source": file, "breakpoints": lines}),
        );
    }

    /// The names, values and types of what is in a scope or a variable.
    fn rows(&mut self, reference: &Value) -> Vec<Value> {
        let body = self.ask("variables", &json!({"variablesReference": reference}));
        body["variables"].as_array().cloned().unwrap_or_default()
    }
}

/// An adapter with a program that has two breakpoints and runs.
fn start(answer: impl Fn(&str) -> String + Send + 'static) -> (Editor, Receiver<String>) {
    let (socket, commands) = xdebug(answer);
    let (sender, events) = mpsc::channel();
    let (messages, answers) = mpsc::channel();
    let mut bridge = Bridge::new(events, sender.clone(), messages);
    bridge.root = SHOP.into();
    bridge.connected(socket);
    thread::spawn(move || {
        bridge.work();
        bridge.close();
    });
    let mut editor = Editor {
        sender,
        messages: answers,
        seq: 0,
    };
    editor.event("initialized");
    editor.set_breakpoints(&[9, 12]);
    editor.send("configurationDone", &json!({}));
    (editor, commands)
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

fn texts(rows: &[Value]) -> Vec<[&str; 4]> {
    rows.iter()
        .map(|row| ["name", "value", "type", "code"].map(|part| row[part].as_str().unwrap_or("")))
        .collect()
}

#[test]
fn a_stop_shows_the_frames_and_the_variables() {
    let (mut editor, commands) = start(cart);
    assert_eq!(editor.event("stopped")["reason"], "step");
    let sent: Vec<String> = commands.try_iter().collect();
    let set =
        |line| format!(r#"breakpoint_set -t "line" -f "{SHOP_URI}/src/Cart.php" -n "{line}""#);
    assert_eq!(sent[..3], [set(9), set(12), "run".into()]);
    let frames = editor.ask("stackTrace", &json!({}));
    let frame = |index: usize| {
        let frame = &frames["stackFrames"][index];
        let path = frame["source"]["path"].as_str().map(PathBuf::from);
        (
            frame["name"].as_str().unwrap_or_default().to_owned(),
            path,
            frame["line"].clone(),
        )
    };
    let (class, index) = (in_shop("src/Cart.php"), in_shop("my index.php"));
    assert_eq!(frame(0), ("Cart->total".into(), Some(class), json!(9)));
    assert_eq!(frame(1), ("{main}".into(), Some(index), json!(16)));
    assert_eq!(frame(2), ("eval".into(), None, json!(1)));

    let scopes = editor.ask("scopes", &json!({"frameId": 1}));
    let names = ["Locals", "Globals", "Superglobals"];
    for (index, name) in names.into_iter().enumerate() {
        assert_eq!(scopes["scopes"][index]["name"], name);
    }
    let rows = editor.rows(&scopes["scopes"][0]["variablesReference"]);
    let expected = [
        ["$name", "\"é\"", "string", "'é'"],
        ["$on", "true", "bool", "true"],
        ["$this", "2 properties", "Cart", ""],
    ];
    assert_eq!(texts(&rows), expected);

    // The children come in pages.
    let rows = editor.rows(&rows[2]["variablesReference"]);
    let expected = [
        ["items", "0 elements", "array", ""],
        ["\u{2026}", "1 more", "", ""],
    ];
    assert_eq!(texts(&rows), expected);
    let rows = editor.rows(&rows[1]["variablesReference"]);
    assert_eq!(texts(&rows), [["last", "null", "null", "null"]]);
}

#[test]
fn a_breakpoint_waits_until_xdebug_listens() {
    // The program goes on and does not stop by itself.
    let (release, wait) = mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    let (mut editor, commands) = start(move |command| {
        if command.starts_with("step_over") {
            let _ = wait.lock().map(|wait| wait.recv());
        }
        cart(command)
    });
    editor.event("stopped");
    commands.try_iter().for_each(drop);
    editor.send("next", &json!({}));
    let sent = commands.recv_timeout(Duration::from_millis(300));
    assert!(sent.is_err(), "the answer is still awaited: {sent:?}");
    editor.set_breakpoints(&[3]);
    thread::sleep(Duration::from_millis(100));
    release.send(()).expect("Xdebug waits");
    editor.event("stopped");
    let sent: Vec<String> = commands.try_iter().collect();
    assert_eq!(sent[0], "step_over");
    assert!(sent[1].starts_with("breakpoint_remove") && sent[2].starts_with("breakpoint_remove"));
    assert!(sent[3].ends_with("-n \"3\""), "{sent:?}");
}

#[test]
fn the_end_of_the_script_ends_the_session() {
    let runs = std::sync::atomic::AtomicUsize::new(0);
    let (editor, _commands) = start(move |command| {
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
    editor.event("terminated");
}

#[test]
fn only_simple_values_are_written_as_code() {
    let property = |kind: &str, size: usize, text: &str| {
        let text = format!("<property type=\"{kind}\" size=\"{size}\">{text}</property>");
        code(&Element::parse(&text).expect("a property"))
    };
    assert_eq!(property("string", 4, r"it's\"), r"'it\'s\\'");
    assert_eq!(property("string", TEXT + 1, "a"), "");
    assert_eq!(property("float", 0, "1.5"), "1.5");
    assert_eq!(property("object", 0, ""), "");
}

/// An adapter that has not started anything.
fn idle() -> Editor {
    let (sender, events) = mpsc::channel();
    let (messages, answers) = mpsc::channel();
    let mut bridge = Bridge::new(events, sender.clone(), messages);
    thread::spawn(move || {
        bridge.work();
        bridge.close();
    });
    Editor {
        sender,
        messages: answers,
        seq: 0,
    }
}

#[test]
fn a_port_that_is_taken_is_named() {
    let taken = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).expect("a port");
    let port = taken.local_addr().expect("its address").port();
    let mut editor = idle();
    let seq = editor.send("attach", &json!({"port": port, "cwd": SHOP}));
    let answer = editor.wait(|message| message["request_seq"] == seq);
    assert_eq!(answer["success"], false);
    let message = answer["message"].as_str().unwrap_or_default();
    assert!(message.contains(&port.to_string()), "{message}");
}

#[test]
fn a_program_from_a_run_target_waits_for_its_paths() {
    let temp = tempfile::tempdir().expect("a directory");
    std::fs::create_dir(temp.path().join("web")).expect("a directory");
    std::fs::write(temp.path().join("web/index.php"), "").expect("a file");
    let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port");
    let port = free.local_addr().expect("its address").port();
    drop(free);
    let mut editor = idle();
    editor.ask("attach", &json!({"port": port, "cwd": temp.path()}));
    editor.event("initialized");
    let file = json!({"path": temp.path().join("web/index.php")});
    let lines = json!({"source": file, "breakpoints": [{"line": 3}]});
    editor.send("setBreakpoints", &lines);
    editor.send("configurationDone", &json!({}));

    // The name of the directory there says nothing about the one here.
    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("it waits");
    let init = r#"<init fileuri="file:///srv/public/index.php"/>"#;
    let packet = |text: &str| format!("{}\0{text}\0", text.len()).into_bytes();
    socket.write_all(&packet(init)).expect("a connection");
    let mut reader = BufReader::new(socket.try_clone().expect("the same connection"));
    let pairs = json!([[{"project": "web", "target": "/srv/public"}]]);
    editor.send("paths", &json!({"targets": pairs}));
    let mut command = Vec::new();
    loop {
        command.clear();
        reader.read_until(0, &mut command).expect("a command");
        let text = String::from_utf8_lossy(&command).into_owned();
        if text.starts_with("breakpoint_set -i") && text.contains("line") {
            assert!(text.contains("file:///srv/public/index.php"), "{text}");
            return;
        }
        let number = text
            .split(' ')
            .nth(2)
            .unwrap_or_default()
            .trim_end_matches('\0');
        let answer = format!(r#"<response transaction_id="{number}" id="1"/>"#);
        socket.write_all(&packet(&answer)).expect("a connection");
    }
}

/// A project whose session waits at the port.
fn window(port: u16, key: &str) -> (tempfile::TempDir, Editor) {
    let temp = tempfile::tempdir().expect("a directory");
    std::fs::create_dir(temp.path().join("public")).expect("a directory");
    std::fs::write(temp.path().join("public/index.php"), "<?php").expect("a file");
    std::fs::write(temp.path().join("composer.json"), key).expect("a file");
    let mut editor = idle();
    let attach = json!({"port": port, "cwd": temp.path(), "key": key});
    editor.ask("attach", &attach);
    editor.event("initialized");
    editor.send("paths", &json!({"targets": []}));
    (temp, editor)
}

/// A program that connects, and answers what the exchange asks. The commands that it got.
fn program(port: u16, file: &str, key: &str, is_same: bool) -> Receiver<String> {
    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("it waits");
    let (sender, commands) = mpsc::channel();
    let init = format!(r#"<init fileuri="file://{file}" idekey="{key}"/>"#);
    thread::spawn(move || {
        let packet = |text: &str| format!("{}\0{text}\0", text.len()).into_bytes();
        socket.write_all(&packet(&init)).expect("a connection");
        let mut reader = BufReader::new(socket.try_clone().expect("the same connection"));
        let mut command = Vec::new();
        while reader
            .read_until(0, &mut command)
            .is_ok_and(|read| read > 0)
        {
            let text = String::from_utf8_lossy(&command).into_owned();
            let text = text.trim_end_matches('\0');
            let number = text.split(' ').nth(2).unwrap_or_default();
            let same = u8::from(is_same);
            let answer = format!(
                r#"<response transaction_id="{number}"><property type="bool">{same}</property></response>"#
            );
            let _ = socket.write_all(&packet(&answer));
            let _ = sender.send(text.to_owned());
            command.clear();
        }
    });
    commands
}

fn free_port() -> u16 {
    let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port");
    free.local_addr().expect("its address").port()
}

#[test]
fn windows_share_a_port_and_get_their_own_programs() {
    let port = free_port();
    let (shop, mut first) = window(port, "neruvik-shop");
    let (_api, mut second) = window(port, "neruvik-api");
    let both = first.wait(|it| it["event"] == "sharing" && it["body"]["windows"][1].is_string());
    let name = shop.path().file_name().and_then(|name| name.to_str());
    assert_eq!(both["body"]["windows"][0].as_str(), name);

    // The key decides, whatever the path is.
    let _commands = program(port, "/srv/other.php", "neruvik-api", false);
    assert_eq!(second.event("process")["name"], "other.php");
    // Then the directory of the project.
    let own = shop.path().join("public/index.php");
    let own = remote_uri(own.to_str().expect("a path")).expect("a URI");
    let _commands = program(port, own.path(), "", false);
    assert_eq!(first.event("process")["name"], "index.php");

    // The rest stays when the first one leaves, and the port is free after the last one.
    first.send("disconnect", &json!({}));
    let left = second.event("sharing");
    assert_eq!(left["windows"].as_array().map(Vec::len), Some(1));
    let _commands = program(port, "/srv/other.php", "neruvik-api", false);
    assert_eq!(second.event("process")["name"], "other.php");
    second.send("disconnect", &json!({}));
    let end = Instant::now() + Duration::from_secs(10);
    while TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).is_err() {
        assert!(Instant::now() < end, "the port is still taken");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_program_of_a_project_that_is_not_open_goes_on() {
    let port = free_port();
    let (_shop, editor) = window(port, "neruvik-shop");
    // The path ends like one of ours, but composer.json is another one.
    let file = "/var/www/blog/public/index.php";
    let commands = program(port, file, "", false);
    assert_eq!(editor.event("stranger")["path"], file);
    let sent: Vec<String> = commands.iter().collect();
    assert_eq!(sent.len(), 1, "only the question: {sent:?}");
    assert!(sent[0].starts_with("eval"));
    // The same project in a container.
    let commands = program(port, file, "", true);
    assert_eq!(editor.event("process")["name"], "index.php");
    assert!(commands.iter().any(|it| it.starts_with("run")));
}

#[test]
fn letters_are_not_cut() {
    assert_eq!(whole_letters("aé".as_bytes()), 3);
    assert_eq!(whole_letters(&"aé".as_bytes()[..2]), 1);
    assert_eq!(whole_letters(b"a\xffb"), 3);
}
