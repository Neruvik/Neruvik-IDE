//! Runs the worker as the IDE does and changes files behind its back.
use neruvik_plugin_host::{BundledPlugin, Client, Effect, Error, Host, RequestOptions};
use neruvik_watch::{
    Changes, Entry, Exclusions, NEXT, PLUGIN, START, Skipped, Start, Started, identity,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const PATIENCE: Duration = Duration::from_secs(20);

struct Watched {
    host: Host,
    client: Client,
    root: PathBuf,
    _project: tempfile::TempDir,
    _install: tempfile::TempDir,
}

fn options(timeout: Duration) -> RequestOptions<'static> {
    RequestOptions {
        locale: "en",
        timeout,
        effect: Effect::ReadOnly,
    }
}

impl Watched {
    /// A watched project with `src/lib.rs`, a `target` directory and an excluded one.
    fn new() -> Self {
        let install = tempfile::tempdir().expect("install");
        let executable = format!("{PLUGIN}{}", std::env::consts::EXE_SUFFIX);
        fs::copy(
            env!("CARGO_BIN_EXE_neruvik-watch"),
            install.path().join(&executable),
        )
        .expect("worker");
        let identity = identity();
        let manifest = format!(
            r#"{{"id":"{}","name":"File Watcher","version":"0.1.0","protocol_version":{},"capabilities":["{}"],"executable":"{executable}"}}"#,
            identity.id, identity.protocol_version, identity.capabilities[0]
        );
        fs::write(install.path().join(format!("{PLUGIN}.json")), manifest).expect("manifest");
        let project = tempfile::tempdir().expect("project");
        let root = dunce::canonicalize(project.path()).expect("root");
        for directory in ["src/deep", "target", ".git", "old"] {
            fs::create_dir_all(root.join(directory)).expect("directory");
        }
        fs::write(root.join("src/lib.rs"), "one").expect("file");
        let host = Host::installed_bundled_at(
            BundledPlugin::new(PLUGIN, identity),
            install.path().to_path_buf(),
        );
        let watched = Self {
            client: host.client(),
            host,
            root,
            _project: project,
            _install: install,
        };
        watched.start(1);
        watched
    }

    fn start(&self, watch: u64) {
        let start = Start {
            watch,
            root: self.root.clone(),
            skipped: Skipped {
                names: vec![".git".into(), "target".into()],
                exclusions: Exclusions {
                    paths: vec!["old".into()],
                    patterns: vec!["*.log".into(), "gen*/**".into()],
                },
            },
        };
        let started: Started = self
            .client
            .invoke(START, &start, options(PATIENCE))
            .expect("started");
        assert!(!started.limited);
    }

    fn next(&self, watch: u64) -> Result<Changes, Error> {
        self.client.invoke(NEXT, &watch, options(PATIENCE))
    }

    /// Asks until the changes hold these entries. Whatever comes is never from a skipped place.
    fn expect(&self, wanted: &[(&str, Entry)]) -> Changes {
        let deadline = Instant::now() + PATIENCE;
        let mut all = Changes::default();
        while Instant::now() < deadline {
            let changes = self.next(1).expect("changes");
            for path in changes.entries.keys() {
                assert!(
                    ![".git", "target", "old", "generated"]
                        .iter()
                        .any(|skipped| path.starts_with(skipped))
                        && path.extension().is_none_or(|extension| extension != "log"),
                    "{} is skipped",
                    path.display()
                );
            }
            all.entries.extend(changes.entries);
            all.moved.extend(changes.moved);
            if wanted
                .iter()
                .all(|(path, entry)| all.entries.get(Path::new(path)) == Some(entry))
            {
                return all;
            }
        }
        panic!("expected {wanted:?}, got {all:?}");
    }

    fn write(&self, path: &str, text: &str) {
        fs::write(self.root.join(path), text).expect("write");
    }
}

#[test]
fn writes_replacements_and_deletions_are_told() {
    let watched = Watched::new();
    watched.write("src/lib.rs", "two");
    watched.expect(&[("src/lib.rs", Entry::File)]);
    watched.write("src/new.tmp", "three");
    fs::rename(
        watched.root.join("src/new.tmp"),
        watched.root.join("src/lib.rs"),
    )
    .expect("replace");
    watched.expect(&[("src/lib.rs", Entry::File), ("src/new.tmp", Entry::Gone)]);
    fs::remove_file(watched.root.join("src/lib.rs")).expect("remove");
    watched.expect(&[("src/lib.rs", Entry::Gone)]);
}

#[test]
fn skipped_directories_stay_silent() {
    let watched = Watched::new();
    for path in [".git/HEAD", "target/out", "old/notes.md"] {
        watched.write(path, "x");
    }
    fs::create_dir_all(watched.root.join("src/target/debug")).expect("nested");
    fs::create_dir_all(watched.root.join("generated/api")).expect("excluded by a pattern");
    watched.write("generated/api/types.rs", "x");
    watched.write("src/today.log", "x");
    watched.write("src/lib.rs", "after");
    let changes = watched.expect(&[("src/lib.rs", Entry::File)]);
    assert!(
        !changes
            .entries
            .keys()
            .any(|path| path.starts_with("src/target"))
    );
}

#[test]
fn a_directory_made_later_is_watched_with_all_it_holds() {
    let watched = Watched::new();
    fs::create_dir_all(watched.root.join("a/b/c")).expect("directories");
    watched.write("a/b/c/first.txt", "1");
    watched.expect(&[
        ("a", Entry::Directory),
        ("a/b/c", Entry::Directory),
        ("a/b/c/first.txt", Entry::File),
    ]);
    watched.write("a/b/c/second.txt", "2");
    watched.expect(&[("a/b/c/second.txt", Entry::File)]);
}

#[test]
fn a_moved_directory_is_watched_at_its_new_path() {
    let watched = Watched::new();
    fs::rename(watched.root.join("src"), watched.root.join("lib")).expect("move");
    let changes = watched.expect(&[("src", Entry::Gone), ("lib", Entry::Directory)]);
    if cfg!(any(target_os = "linux", windows)) {
        assert!(
            changes.moved.contains(&("src".into(), "lib".into())),
            "{:?}",
            changes.moved
        );
    }
    watched.write("lib/deep/new.txt", "x");
    let changes = watched.expect(&[("lib/deep/new.txt", Entry::File)]);
    assert!(!changes.entries.contains_key(Path::new("src/deep/new.txt")));
}

#[test]
fn many_changes_come_together() {
    let watched = Watched::new();
    for index in 0..500 {
        watched.write(&format!("src/{index}.txt"), "x");
    }
    let mut told = 0;
    let mut answers = 0;
    while told < 500 {
        told += watched
            .next(1)
            .expect("changes")
            .entries
            .keys()
            .filter(|path| path.extension().is_some_and(|e| e == "txt"))
            .count();
        answers += 1;
    }
    assert!(answers <= 20, "{answers} answers");
}

#[test]
fn a_new_watch_ends_the_one_before() {
    let watched = Watched::new();
    std::thread::scope(|scope| {
        let before = scope.spawn(|| {
            loop {
                let changes = watched.next(1).expect("an answer");
                if changes.ended {
                    break;
                }
            }
        });
        std::thread::sleep(Duration::from_millis(200));
        watched.start(2);
        before.join().expect("ended");
    });
    assert!(watched.next(1).expect("an answer").ended, "a late question");
    watched.write("src/lib.rs", "two");
    assert!(!watched.next(2).expect("changes").ended);
}

#[test]
fn closing_the_project_ends_a_waiting_question() {
    let mut watched = Watched::new();
    let client = watched.client.clone();
    // Changes made while the project was set up can still come first.
    let waiting = std::thread::spawn(move || {
        loop {
            let answer: Result<Changes, Error> = client.invoke(NEXT, &1_u64, options(PATIENCE));
            if let Err(error) = answer {
                return error;
            }
        }
    });
    std::thread::sleep(Duration::from_millis(200));
    watched.host.close_project();
    assert_eq!(waiting.join().expect("an answer"), Error::Stopped);
}

#[test]
fn a_missing_root_is_an_error() {
    let watched = Watched::new();
    let start = Start {
        watch: 2,
        root: watched.root.join("missing"),
        skipped: Skipped::default(),
    };
    let started: Result<Started, Error> = watched.client.invoke(START, &start, options(PATIENCE));
    assert!(matches!(started, Err(Error::Backend(_))), "{started:?}");
}
