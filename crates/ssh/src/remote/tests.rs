use super::*;

fn variables(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    let owned = |(name, value): &(&str, &str)| ((*name).to_owned(), (*value).to_owned());
    pairs.iter().map(owned).collect()
}

#[test]
fn values_are_only_in_the_input() {
    let all = variables(&[
        ("APP_ENV", "te st"),
        ("PATH", "/opt/bin"),
        ("app.name", "x"),
    ]);
    let text = input("5f0c", &all);
    assert_eq!(
        text,
        "export APP_ENV='te st'\nset -- 'PATH=/opt/bin' \"$@\"\n\
         set -- 'app.name=x' \"$@\"\nneruvik-end-5f0c\n"
    );
    assert_eq!(input("5f0c", &BTreeMap::new()), "");
    let args = ["bin/phpunit".to_owned()];
    let started = run("5f0c", "/srv/app", ("php", &args), true);
    assert!(started.starts_with("exec env 'NERUVIK_RUN_5f0c=1' sh -c '"));
    assert!(started.ends_with(" sh /srv/app neruvik-end-5f0c php bin/phpunit"));
    assert!(!started.contains(['\n', '\r']) && !started.contains("te st"));
    let started = run("5f0c", "", ("php", &args), false);
    assert!(started.ends_with(" sh '' '' php bin/phpunit"));
}

#[test]
fn what_is_shown_has_no_values() {
    let args = ["a b".to_owned()];
    let all = variables(&[("APP_ENV", "s3cret")]);
    let text = shown("/srv/my app", "php", &args, &all);
    assert_eq!(text, "cd '/srv/my app' && APP_ENV=… php 'a b'");
    assert_eq!(shown("", "docker", &args, &BTreeMap::new()), "docker 'a b'");
}

/// Runs what a host would get with shells of this computer.
#[cfg(target_os = "linux")]
mod shells {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Output, Stdio};

    /// The login shells that are installed here.
    fn installed() -> Vec<&'static str> {
        let shells = ["sh", "bash", "dash", "zsh", "fish"];
        let there = |shell: &&str| {
            let mut command = Command::new(shell);
            let quiet = command.args(["-c", "exit 0"]).stderr(Stdio::null());
            quiet.status().is_ok_and(|status| status.success())
        };
        shells.into_iter().filter(there).collect()
    }

    fn login(shell: &str, text: &str, input: &str) -> Output {
        let mut command = Command::new(shell);
        command.args(["-c", text]).stdin(Stdio::piped());
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().expect("a shell");
        let mut pipe = child.stdin.take().expect("its input");
        // One that ends early does not read it.
        let _ = pipe.write_all(input.as_bytes());
        drop(pipe);
        child.wait_with_output().expect("its output")
    }

    fn printed(output: &Output) -> String {
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// Texts that shells change when they are not quoted well.
    const AWKWARD: &[&str] = &[
        "",
        " ",
        "a b",
        "it's",
        "''",
        "\"quoted\"",
        "$HOME ${HOME} $(id) `id`",
        r"App\Tests\Unit",
        r"\\",
        r"\'",
        r"'\",
        r"end\",
        "two\nlines\n",
        "-n",
        "--",
        "=ls",
        "~",
        "*",
        "{a,b}",
        "!!",
        "#x",
        "%self",
        "a;b&c|d>e<f",
        "grüße 🦀",
        "\t",
        "[a-z]?",
        "^a^b",
    ];

    #[test]
    fn arguments_and_variables_arrive_as_they_are() {
        let args: Vec<String> = ["%s\\0"]
            .iter()
            .chain(AWKWARD)
            .map(|&text| text.into())
            .collect();
        let mut all = BTreeMap::new();
        for (index, value) in AWKWARD.iter().enumerate() {
            all.insert(format!("NERUVIK_V{index}"), (*value).to_owned());
        }
        for (name, value) in [("UID", "7"), ("IFS", "x"), ("app.name", "it's\n1")] {
            all.insert(name.into(), value.into());
        }
        for shell in installed() {
            let started = run("a1", "/", ("printf", &args), false);
            let output = login(shell, &started, "");
            assert_eq!(
                printed(&output),
                format!("{}\0", AWKWARD.join("\0")),
                "{shell}"
            );
            let started = run("a1", "/", ("env", &["-0".into()]), true);
            let output = printed(&login(shell, &started, &input("a1", &all)));
            for (name, value) in &all {
                let line = format!("{name}={value}");
                assert!(output.split('\0').any(|own| own == line), "{shell}: {line}");
            }
            assert!(output.split('\0').any(|own| own == "NERUVIK_RUN_a1=1"));
            assert!(!output.contains("neruvik_"), "{shell}: {output}");
        }
    }

    #[test]
    fn the_program_reads_nothing_of_the_variables() {
        let all = variables(&[("A", "1\n2")]);
        let args = ["-c".into(), "cat; echo \"end $A\"".into()];
        for shell in installed() {
            let started = run("a2", "", ("sh", &args), true);
            let output = login(shell, &started, &input("a2", &all));
            assert_eq!(printed(&output), "end 1\n2\n", "{shell}");
        }
        // Without the end of the variables nothing is started.
        let started = run("a2", "", ("echo", &["started".into()]), true);
        let output = login("sh", &started, "export A=1\n");
        assert_eq!(
            (printed(&output).as_str(), output.status.code()),
            ("", Some(1))
        );
    }

    #[test]
    fn exit_codes_pass_and_a_signal_has_one() {
        let directory = tempfile::tempdir().expect("a directory");
        let odd = directory.path().join("a=b");
        std::fs::copy("/bin/sh", &odd).expect("a program");
        let odd = odd.to_string_lossy().into_owned();
        let sh = |program: &str, script: &str| {
            let args = ["-c".to_owned(), script.to_owned()];
            let started = run("a3", "", (program, &args), false);
            login("sh", &started, "").status.code()
        };
        assert_eq!(sh("sh", "exit 255"), Some(255));
        assert_eq!(sh("sh", "kill -9 $$"), Some(137));
        assert_eq!(sh(&odd, "exit 7"), Some(7));
        assert_eq!(sh("neruvik-no-such-program", ""), Some(127));
        // Not the command of the shell with this name.
        assert_eq!(sh("exit", ""), Some(127));
        let missing = run("a3", "/neruvik/none", ("true", &[]), false);
        assert_eq!(login("sh", &missing, "").status.code(), Some(1));
    }

    #[test]
    fn a_host_is_asked_for_what_a_run_needs() {
        for shell in installed() {
            let output = login(shell, &ready("/"), "");
            assert!(output.status.success() && is_here(&printed(&output)));
            let output = login(shell, &ready("/neruvik/it's none"), "");
            assert_eq!(output.status.code(), Some(process::NO_DIRECTORY));
            assert!(is_here(&printed(&output)));
        }
        assert!(!is_here("This service allows sftp connections only.\n"));
    }

    #[test]
    fn a_run_ends_with_its_parent_and_what_ignores_a_hangup() {
        let time = format!("86{}.7", std::process::id());
        let script = format!("trap '' HUP; sleep {time} & env -i sleep {time} & wait");
        let args = ["-c".to_owned(), script];
        for shell in installed() {
            // In a session of its own, as sshd starts it.
            let mut command = Command::new("setsid");
            let text = run("a7", "", ("sh", &args), false);
            command.args([shell, "-c", &text]).stdin(Stdio::null());
            let mut child = command.spawn().expect("setsid");
            let status = login(shell, &own(&process::stop("a7")), "").status;
            assert!(status.success(), "{shell}");
            assert!(!child.wait().expect("it ended").success());
            let mut left = Command::new("pgrep");
            left.args(["-f", &format!("^sleep {time}$")]);
            left.stdout(Stdio::null());
            assert!(!left.status().expect("pgrep").success(), "{shell}");
        }
    }
}
