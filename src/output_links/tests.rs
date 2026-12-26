use super::*;
use crate::run_targets::{Saved, Target};
use std::time::{Duration, Instant};

fn project() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let base = dunce::canonicalize(temp.path()).unwrap();
    let root = base.join("project");
    for file in ["src/a.php", "web/src/b.js", "web/c.js", "Übung/a b.php"] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }
    std::fs::write(base.join("secret.php"), "").unwrap();
    (temp, root)
}

fn pair(project: &str, target: &str) -> PathPair {
    PathPair {
        project: project.into(),
        target: target.into(),
        ..PathPair::default()
    }
}

#[test]
fn a_run_on_this_computer_leads_to_files_from_its_directory_and_the_project() {
    let (_temp, root) = project();
    let finder = Finder::here(&root, "./web");
    for (path, file) in [
        ("src/b.js", Some("web/src/b.js")),
        ("../src/a.php", Some("src/a.php")),
        ("src/a.php", Some("src/a.php")),
        ("Übung/a b.php", Some("Übung/a b.php")),
        ("../../secret.php", None),
        ("src/none.php", None),
        ("src", None),
        ("/etc/passwd", None),
    ] {
        assert_eq!(finder.resolve(path).as_deref(), file, "{path}");
    }
    let absolute = root.join("src/a.php");
    let absolute = absolute.to_str().unwrap();
    assert_eq!(finder.resolve(absolute).as_deref(), Some("src/a.php"));
    let secret = root.join("../secret.php");
    assert_eq!(finder.resolve(secret.to_str().unwrap()), None);
}

#[test]
fn relative_paths_of_a_target_count_from_where_the_program_started() {
    let (_temp, root) = project();
    let pairs = [pair(".", "/app"), pair("web/src", "/srv")];
    let there = |directory: Directory, start: Option<&str>| {
        Finder::there(&root, &directory, &pairs, start.map(str::to_owned))
    };
    let whole = || Directory::Project(".".into());
    let web = Directory::Project("web".into());
    for (finder, path, file) in [
        (there(whole(), Some("/app")), "src/a.php", Some("src/a.php")),
        (there(whole(), None), "src/a.php", Some("src/a.php")),
        (there(web, Some("/app")), "c.js", Some("web/c.js")),
        (
            there(Directory::Absolute("/srv".into()), None),
            "b.js",
            Some("web/src/b.js"),
        ),
        (
            there(whole(), Some("/app")),
            "../srv/b.js",
            Some("web/src/b.js"),
        ),
        (
            there(whole(), Some("/app")),
            "/srv/b.js",
            Some("web/src/b.js"),
        ),
        (there(whole(), Some("/app")), "../secret.php", None),
        (there(whole(), Some("/app")), "/app/../secret.php", None),
        // The same names in another place are other files.
        (there(whole(), Some("/other")), "src/a.php", None),
        (there(Directory::Any, None), "src/a.php", None),
    ] {
        assert_eq!(finder.resolve(path).as_deref(), file, "{path}");
    }
    let unmapped = Finder::there(&root, &whole(), &[], None);
    assert_eq!(unmapped.resolve("src/a.php"), None);
}

/// The links of a row once they are `right`.
fn until(links: &mut Links, row: &str, right: impl Fn(&[Link]) -> bool) -> Vec<Link> {
    let limit = Instant::now() + Duration::from_secs(10);
    loop {
        links.poll();
        if let Some(found) = links.of(row).filter(|found| right(found)) {
            return found.to_vec();
        }
        assert!(Instant::now() < limit);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The first answer about a row.
fn first(links: &mut Links, row: &str) -> Vec<Link> {
    until(links, row, |_| true)
}

#[test]
fn rows_are_asked_about_once_and_again_after_the_run() {
    let (_temp, root) = project();
    let mut links = Links::here(&root, ".", &Context::default());
    let row = "in src/new.php:3";
    assert_eq!(first(&mut links, row), []);
    std::fs::write(root.join("src/new.php"), "").unwrap();
    assert_eq!(first(&mut links, row), []);
    links.ended();
    // What was known stays until the answer comes.
    assert!(links.of(row).is_some());
    let link = until(&mut links, row, |found| !found.is_empty())[0].clone();
    assert!(links.leads(&link));
    std::fs::remove_file(root.join("src/new.php")).unwrap();
    assert!(!links.leads(&link));
    assert!(links.of("no number").is_none());
}

#[test]
fn rows_drawn_now_do_not_wait_for_those_that_passed() {
    let (_temp, root) = project();
    let mut links = Links::here(&root, ".", &Context::default());
    for row in 0..5000 {
        links.of(&format!("passed {row}"));
    }
    assert_eq!(links.waiting, MOST_WAITING);
    let row = "src/a.php:3";
    let found = until(&mut links, row, |found| !found.is_empty());
    assert_eq!(found[0].file, "src/a.php");
    until(&mut links, "passed 4999", |_| true);
    links.poll();
    assert_eq!(links.waiting, 0);
}

#[test]
fn rows_that_are_gone_are_forgotten() {
    let (_temp, root) = project();
    let mut links = Links::here(&root, ".", &Context::default());
    for frame in 0..300 {
        for row in 0..50 {
            links.of(&format!("row {frame} {row}"));
        }
        links.poll();
    }
    assert!(links.rows.len() <= MOST_ROWS + 50, "{}", links.rows.len());
}

#[test]
fn a_target_that_nobody_can_ask_still_has_the_pairs_that_were_saved() {
    let (_temp, root) = project();
    let mut launcher = Launcher::local(&root);
    let mut found = pair("web/src", "/srv");
    found.origin = "from a mount".into();
    launcher.targets.push(Target {
        saved: Saved {
            id: "t".into(),
            plugin: "gone".into(),
            paths: vec![found, pair(".", "/app")],
            ..Saved::default()
        },
        ..Target::default()
    });
    let directory = Directory::Project(".".into());
    let mut links = Links::there(&launcher, "t", directory, &Context::default());
    // The run keeps the target as it was.
    launcher.targets.clear();
    let found = first(&mut links, "/app/src/a.php:3");
    assert_eq!(found[0].file, "src/a.php");
    assert_eq!(first(&mut links, "/srv/b.js:3"), []);
    links.started();
    let found = until(&mut links, "/srv/b.js:3", |found| !found.is_empty());
    assert_eq!(found[0].file, "web/src/b.js");
}
