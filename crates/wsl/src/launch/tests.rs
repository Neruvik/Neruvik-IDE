use super::*;
use neruvik_plugin_sdk::targets::Value;

fn session(login: bool) -> Session {
    Session {
        distribution: "Ubuntu".into(),
        user: String::new(),
        login,
    }
}

#[test]
fn nothing_of_the_person_or_the_project_is_an_argument() {
    let variables = [("APP_ENV".to_owned(), "s3cret".to_owned())].into();
    let args = ["--filter=Secret".to_owned()];
    for login in [false, true] {
        let session = Session {
            user: "ala".into(),
            ..session(login)
        };
        let directory = There::Windows(r"C:\a b".into());
        let command = session.program("5f0c", Some(&directory), ("php", &args), &variables, "no");
        assert_eq!(command.program, "wsl.exe");
        assert_eq!(
            command.args[..7],
            [
                "--distribution",
                "Ubuntu",
                "--user",
                "ala",
                "--exec",
                "env",
                "NERUVIK_RUN_5f0c=1"
            ]
        );
        let all = command.args.join(" ");
        for kept in ["s3cret", "APP_ENV", "Secret", "php", "a b"] {
            assert!(!all.contains(kept), "{kept}: {all}");
            assert!(command.input.contains(kept), "{kept}: {}", command.input);
        }
        assert!(command.input.ends_with("\nneruvik-end-5f0c\n"));
        // Windows does not keep line ends in every command line.
        assert!(!all.contains(['\n', '\r']));
        assert_eq!(command.variables["WSL_UTF8"], Value::Text("1".into()));
        assert!(command.utf16);
    }
    let shown = session(false).shown(Some("/mnt/c/a b"), ("php", &args), &variables);
    assert_eq!(
        shown,
        [
            "wsl.exe",
            "--distribution",
            "Ubuntu",
            "--exec",
            "sh",
            "-c",
            "cd '/mnt/c/a b' && APP_ENV=… php '--filter=Secret'"
        ]
    );
}

/// Runs the commands with a stand-in for `wsl.exe` that takes its options and then really runs the
/// rest on this computer, in an environment of its own.
#[cfg(target_os = "linux")]
mod here {
    use super::*;
    use std::fs;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command as Local, Output, Stdio};
    use std::time::{Duration, Instant};

    const WSL: &str = r#"#!/bin/sh
here=$(dirname "$0")
[ "$1" = --distribution ] && [ "$2" = Ubuntu ] || exit 90
shift 2
[ "$1" = --exec ] || exit 91
shift
exec setsid -w env -i HOME="$here/home" PATH="$here/bin:/usr/bin:/bin" "$@"
"#;

    struct Linux {
        root: tempfile::TempDir,
    }

    impl Linux {
        /// A distribution whose user has this login shell.
        fn new(shell: &str) -> Self {
            let linux = Self {
                root: tempfile::tempdir().expect("a directory"),
            };
            let bin = linux.path("bin");
            linux.script("wsl.exe", WSL);
            let shell = found(shell).expect("the shell");
            linux.script(
                "bin/getent",
                &format!("#!/bin/sh\necho 'me:x:1:1::/home/me:{}'\n", shell.display()),
            );
            // The drive C is a directory here.
            linux.script(
                "bin/wslpath",
                "#!/bin/sh\ncase $2 in 'C:\\'*) ;; *) echo 'wslpath: no drive' >&2; exit 1;; esac\n\
                 printf '%s' \"$(dirname \"$0\")/../c/${2#???}\" | tr '\\\\' /\n",
            );
            linux.script("tools/from-profile", "#!/bin/sh\necho found\n");
            let tools = linux.path("tools");
            // Profile files that talk and read, as some do.
            let path = format!(
                "PATH=\"{}:{}:$PATH\"; export PATH",
                tools.display(),
                bin.display()
            );
            linux.write(
                "home/.profile",
                &format!("echo noise; echo more >&2; read -r x\n{path}\n"),
            );
            linux.write("home/.zprofile", &format!("echo noise\n{path}\n"));
            linux.write(
                "home/.config/fish/config.fish",
                &format!(
                    "echo noise\nset -x PATH {} {} $PATH\n",
                    tools.display(),
                    bin.display()
                ),
            );
            linux
        }

        fn path(&self, relative: &str) -> PathBuf {
            self.root.path().join(relative)
        }

        fn write(&self, relative: &str, text: &str) {
            let path = self.path(relative);
            fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
            fs::write(path, text).expect("a file");
        }

        fn script(&self, relative: &str, text: &str) {
            self.write(relative, text);
            let mode = fs::Permissions::from_mode(0o755);
            fs::set_permissions(self.path(relative), mode).expect("executable");
        }

        fn start(&self, command: &Command) -> Child {
            assert_eq!(command.program, "wsl.exe");
            // Through `sh`, so that no test waits for the file of another to be closed.
            let mut local = Local::new("sh");
            local.arg(self.path("wsl.exe")).args(&command.args);
            local.stdin(Stdio::piped()).stdout(Stdio::piped());
            let mut child = local.stderr(Stdio::piped()).spawn().expect("sh");
            let mut pipe = child.stdin.take().expect("its input");
            // One that ends early does not read it.
            let _ = pipe.write_all(command.input.as_bytes());
            child
        }

        fn run(&self, command: &Command) -> Output {
            self.start(command).wait_with_output().expect("its output")
        }
    }

    fn found(program: &str) -> Option<PathBuf> {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .map(|directory| directory.join(program))
            .find(|path| path.is_file())
    }

    /// The login shells that are installed here.
    fn installed() -> Vec<&'static str> {
        let shells = ["sh", "bash", "dash", "zsh", "fish"];
        shells
            .into_iter()
            .filter(|shell| found(shell).is_some())
            .collect()
    }

    fn printed(output: &Output) -> String {
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn said(output: &Output) -> String {
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    fn program(linux: &Linux, login: bool, program: &str, args: &[&str]) -> Output {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        let none = BTreeMap::new();
        let session = session(login);
        linux.run(&session.program("a1", None, (program, &args), &none, "no shell"))
    }

    /// Texts that shells change when they are not quoted well.
    const AWKWARD: &[&str] = &[
        "",
        " ",
        "a b",
        "it's",
        "\"quoted\"",
        "$HOME $(id) `id`",
        r"App\Tests\Unit",
        r"\\",
        r"\'",
        r"end\",
        "two\nlines\n",
        "-n",
        "--",
        "*",
        "~",
        "\u{17c} 😀",
    ];

    #[test]
    fn arguments_and_variables_reach_the_program_as_they_are() {
        for shell in installed() {
            let linux = Linux::new(shell);
            for login in [false, true] {
                let script = r#"printf '<%s>' "$@"; printf '{%s}' "$APP" "$PATH" "$app.name"; echo err >&2; exit 3"#;
                let mut args = vec!["-c".to_owned(), script.to_owned(), "x".to_owned()];
                args.extend(AWKWARD.iter().map(|text| (*text).to_owned()));
                let variables = BTreeMap::from([
                    ("APP".to_owned(), "it's\na \"$value\" \\".to_owned()),
                    ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
                ]);
                let command = session(login).program("a1", None, ("sh", &args), &variables, "no");
                let output = linux.run(&command);
                let mut expected: String = AWKWARD.iter().map(|text| format!("<{text}>")).collect();
                expected.push_str("{it's\na \"$value\" \\}{/usr/bin:/bin}{.name}");
                assert_eq!(
                    printed(&output),
                    expected,
                    "{shell} {login}: {}",
                    said(&output)
                );
                assert_eq!(said(&output), "err\n", "{shell} {login}");
                assert_eq!(output.status.code(), Some(3), "{shell} {login}");
            }
        }
    }

    #[test]
    fn only_a_login_shell_has_what_the_profile_files_add() {
        for shell in installed() {
            let linux = Linux::new(shell);
            let with = program(&linux, true, "from-profile", &[]);
            assert_eq!(printed(&with), "found\n", "{shell}: {}", said(&with));
            let without = program(&linux, false, "from-profile", &[]);
            assert_eq!(without.status.code(), Some(127), "{shell}");
        }
    }

    #[test]
    fn what_a_shell_adds_only_when_it_is_interactive_counts_too() {
        if found("bash").is_none() {
            return;
        }
        let linux = Linux::new("bash");
        let tools = linux.path("tools");
        // As the files of Ubuntu do, with what nvm adds at the end.
        linux.write("home/.profile", ". \"$HOME/.bashrc\"\n");
        let add = format!("PATH=\"{}:$PATH\"\n", tools.display());
        let bashrc = format!("case $- in *i*) ;; *) return;; esac\necho noise\n{add}");
        linux.write("home/.bashrc", &bashrc);
        assert_eq!(
            printed(&program(&linux, true, "from-profile", &[])),
            "found\n"
        );

        // A profile that starts another shell when it is interactive is read without that.
        let bashrc = "case $- in *i*) exec true;; esac\n";
        linux.write("home/.bashrc", bashrc);
        linux.write("home/.profile", &format!(". \"$HOME/.bashrc\"\n{add}"));
        assert_eq!(
            printed(&program(&linux, true, "from-profile", &[])),
            "found\n"
        );

        // One that always does cannot be used, and that is said.
        linux.write("home/.profile", "exec true\n");
        let lost = program(&linux, true, "from-profile", &[]);
        assert_eq!(lost.status.code(), Some(1));
        assert!(said(&lost).starts_with("no shell /"), "{}", said(&lost));
    }

    #[test]
    fn a_drive_is_translated_where_the_program_runs() {
        for login in [false, true] {
            let linux = Linux::new("sh");
            linux.write("c/a b/\u{17c} $x/file", "");
            let directory = There::Windows(r"C:\a b\ż $x".into());
            let none = BTreeMap::new();
            let command = session(login).program("a1", Some(&directory), ("ls", &[]), &none, "no");
            let output = linux.run(&command);
            assert_eq!(printed(&output), "file\n", "{}", said(&output));
            let ready = linux.run(&session(login).ready(Some(&directory), "no"));
            assert_eq!(ready.status.code(), Some(0), "{}", said(&ready));
            assert!(
                ready_user(&printed(&ready)).is_some(),
                "{}",
                printed(&ready)
            );
            for missing in [
                There::Windows(r"C:\none".into()),
                There::Windows(r"Z:\".into()),
                There::Linux("/no/such/directory".into()),
            ] {
                let ready = linux.run(&session(login).ready(Some(&missing), "no"));
                assert_eq!(ready.status.code(), Some(NO_DIRECTORY), "{missing:?}");
                assert_eq!(ready_user(&printed(&ready)), None);
                let started =
                    session(login).program("a1", Some(&missing), ("ls", &[]), &none, "no");
                let output = linux.run(&started);
                assert_eq!(
                    (output.status.code(), printed(&output)),
                    (Some(1), String::new())
                );
            }
        }
    }

    /// The processes that run `sleep` for this many seconds.
    fn sleeping(seconds: &str) -> usize {
        let wanted = format!("sleep\0{seconds}\0");
        let entries = fs::read_dir("/proc").expect("/proc").flatten();
        entries
            .filter(|entry| {
                fs::read(Path::new(&entry.path()).join("cmdline"))
                    .is_ok_and(|line| line == wanted.as_bytes())
            })
            .count()
    }

    fn until(what: &str, mut reached: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(8);
        while !reached() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_stop_ends_the_program_with_its_children() {
        for (number, shell) in installed().into_iter().enumerate() {
            let linux = Linux::new(shell);
            for login in [false, true] {
                let run = format!("5{number}{}", u8::from(login));
                let time = format!("87{}.{run}", std::process::id());
                let script = format!("setsid sh -c 'sleep {time} & wait' & exec sleep {time}");
                let args = ["-c".to_owned(), script];
                let none = BTreeMap::new();
                let session = session(login);
                let command = session.program(&run, None, ("sh", &args), &none, "no");
                let mut child = linux.start(&command);
                until("both start", || sleeping(&time) == 2);
                let stopped = linux.run(&session.end(process::stop(&run)));
                assert_eq!(
                    stopped.status.code(),
                    Some(0),
                    "{shell}: {}",
                    said(&stopped)
                );
                assert_eq!(sleeping(&time), 0, "{shell} {login}");
                child.wait().expect("it ended");
            }
        }
    }

    #[test]
    fn a_stop_while_the_profile_files_are_read_leaves_nothing() {
        let linux = Linux::new("sh");
        let time = format!("88{}.1", std::process::id());
        linux.write("home/.profile", &format!("sleep {time}\n"));
        let none = BTreeMap::new();
        let session = session(true);
        let command = session.program("5a5a", None, ("true", &[]), &none, "no");
        let mut child = linux.start(&command);
        until("the profile runs", || sleeping(&time) == 1);
        let stopped = linux.run(&session.end(process::stop("5a5a")));
        assert_eq!(stopped.status.code(), Some(0), "{}", said(&stopped));
        assert_eq!(sleeping(&time), 0);
        child.wait().expect("it ended");
        let none_left = linux.run(&session.end(process::cleanup("5a5a")));
        assert_eq!(none_left.status.code(), Some(0));
    }
}
