use super::*;

fn pair(project: &str, target: &str) -> PathPair {
    PathPair {
        project: project.into(),
        target: target.into(),
        ..PathPair::default()
    }
}

fn map(root: &str, pairs: &[(&str, &str)]) -> PathMap {
    let pairs: Vec<_> = pairs
        .iter()
        .map(|(project, target)| pair(project, target))
        .collect();
    PathMap::new(Path::new(root), &pairs)
}

#[test]
fn the_closest_pair_leads_both_ways() {
    let map = map(
        "/home/ada/shop",
        &[
            (".", "/app/"),
            ("web/src", "/srv"),
            ("./lib/", "/app/vendor/lib"),
        ],
    );
    for (target, project) in [
        ("/app", "."),
        ("/app/src/a.php", "src/a.php"),
        ("//app/./src//a.php", "src/a.php"),
        ("/app/web/../src/a.php", "src/a.php"),
        ("/app/../../app/a.php", "a.php"),
        ("/srv/css/a.css", "web/src/css/a.css"),
        ("/app/vendor/lib/a.php", "lib/a.php"),
        ("/app/vendor/library/a.php", "vendor/library/a.php"),
        ("/app/Übung größer/a b.php", "Übung größer/a b.php"),
    ] {
        assert_eq!(map.to_project(target).as_deref(), Some(project), "{target}");
    }
    for target in [
        "/application/a.php",
        "/app/../etc/passwd",
        "/srv/../etc/passwd",
        "/",
        "/APP/a.php",
        "app/a.php",
        "",
        r"C:\app\a.php",
        "/app/a\0.php",
    ] {
        assert_eq!(map.to_project(target), None, "{target}");
    }
    for (project, target) in [
        (".", "/app/"),
        ("src/a.php", "/app/src/a.php"),
        ("web/src/css/a.css", "/srv/css/a.css"),
        ("web/src-old/a", "/app/web/src-old/a"),
        ("lib/a.php", "/app/vendor/lib/a.php"),
        ("/home/ada/shop/src/a.php", "/app/src/a.php"),
    ] {
        let found = map.to_target(Path::new(project)).unwrap();
        assert_eq!(found.trim_end_matches('/'), target.trim_end_matches('/'));
    }
    for project in ["../a", "src/../../a", "/home/ada/shopping/a", "/etc/passwd"] {
        assert_eq!(map.to_target(Path::new(project)), None, "{project}");
    }
}

#[test]
fn a_project_in_the_root_of_a_target_and_a_part_of_one_are_covered() {
    let whole = map("/p", &[(".", "/")]);
    assert_eq!(whole.to_project("/src/a").as_deref(), Some("src/a"));
    assert_eq!(whole.to_target(Path::new("src/a")).unwrap(), "/src/a");
    let part = map("/p", &[("web", "/srv")]);
    assert_eq!(part.to_target(Path::new("src/a")), None);
}

#[test]
fn windows_paths_are_compared_as_windows_does() {
    let here = |root: &str| PathMap::here(Path::new(root));
    for (root, path) in [
        (r"C:\Work\Shop", r"c:\work\shop\Src\a.php"),
        (r"c:\work\shop", "C:/Work/Shop/Src/a.php"),
        (r"C:\Work\Shop", r"\\?\C:\Work\Shop\Src\a.php"),
        (r"\\Host\Share\shop", r"\\host\share\Shop\Src\a.php"),
        (r"\\host\share\shop", "//HOST/share/shop/Src/a.php"),
        (r"\\host\share", r"\\?\UNC\host\share\Src\..\Src\a.php"),
    ] {
        assert_eq!(
            here(root).to_project(path).as_deref(),
            Some("Src/a.php"),
            "{path}"
        );
    }
    for path in [
        r"C:\Work\Shopping\a.php",
        r"D:\Work\Shop\a.php",
        r"C:Work\Shop\a.php",
        r"C:\Work\Shop\..\a.php",
        r"\\.\C:\Work\Shop\a.php",
        "/Work/Shop/a.php",
    ] {
        assert_eq!(here(r"C:\Work\Shop").to_project(path), None, "{path}");
    }
    let there = map("/home/ada/shop", &[(".", r"C:\App"), ("web", r"\\h\s\web")]);
    assert_eq!(there.to_project("c:/app/src/a").as_deref(), Some("src/a"));
    assert_eq!(
        there.to_target(Path::new("src/a")).unwrap(),
        r"c:\App\src\a"
    );
    assert_eq!(there.to_target(Path::new("web/a")).unwrap(), r"\\h\s\web\a");
    let from = map(r"C:\Work\Shop", &[(".", "/app"), ("Web", "/srv")]);
    for file in [r"c:\work\shop\web\A.php", r"Web\A.php", "web/A.php"] {
        assert_eq!(from.there(file).as_deref(), Some("/srv/A.php"), "{file}");
    }
}

#[test]
fn a_pair_that_a_person_wrote_wins_over_a_found_one() {
    let found = |project: &str, target: &str| PathPair {
        origin: "found".into(),
        ..pair(project, target)
    };
    let own = [pair("./", "/srv"), found("old", "/old")];
    let all = [
        found(".", "/app"),
        found("web", "/srv/"),
        found("lib", "/lib"),
    ];
    assert_eq!(
        settled(&own, &all),
        [pair("./", "/srv"), found("lib", "/lib")]
    );
    // Two mounts of one directory are both right.
    let twice = [found(".", "/app"), found(".", "/srv")];
    let map = PathMap::new(Path::new("/p"), &settled(&[], &twice));
    assert_eq!(map.to_project("/srv/a").as_deref(), Some("a"));
    assert_eq!(map.to_target(Path::new("a")).unwrap(), "/app/a");
}

#[test]
fn wrong_pairs_lead_nowhere() {
    let map = map(
        "/p",
        &[
            ("../other", "/a"),
            ("/etc", "/b"),
            (".", "relative"),
            (".", ""),
        ],
    );
    assert_eq!(map.pairs, []);
}

#[test]
fn relative_paths_stay_in_the_project() {
    assert_eq!(
        relative("web", "../src/a.php").as_deref(),
        Some("src/a.php")
    );
    assert_eq!(relative(".", "./a.php").as_deref(), Some("a.php"));
    assert_eq!(relative("web", "../../a.php"), None);
    assert_eq!(relative(".", "/etc/passwd"), None);
    assert_eq!(join("/app/web", "../a").as_deref(), Some("/app/a"));
    assert_eq!(join("/app", "/a"), None);
    assert_eq!(join("app", "a"), None);
}

#[cfg(unix)]
#[test]
fn only_files_reached_inside_the_project_exist() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let base = dunce::canonicalize(temp.path()).unwrap();
    let root = base.join("project");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir(base.join("outside")).unwrap();
    std::fs::write(root.join("src/a.php"), "").unwrap();
    std::fs::write(base.join("outside/a.php"), "").unwrap();
    symlink("../src/a.php", root.join("src/near.php")).unwrap();
    symlink(root.join("src"), root.join("whole")).unwrap();
    symlink("../outside", root.join("out")).unwrap();
    symlink(base.join("outside/a.php"), root.join("far.php")).unwrap();
    // Out and back in: what is outside would have to be looked at.
    symlink("../project/src/a.php", root.join("around.php")).unwrap();
    symlink("loop", root.join("loop")).unwrap();
    let real = Some(root.join("src/a.php"));
    for file in ["src/a.php", "src/near.php", "whole/a.php", "whole/near.php"] {
        assert_eq!(existing(&root, file), real, "{file}");
    }
    for file in [
        "src",
        ".",
        "",
        "src/b.php",
        "src/a.php/b",
        "out/a.php",
        "far.php",
        "around.php",
        "loop",
        "../outside/a.php",
        "/etc/passwd",
    ] {
        assert_eq!(existing(&root, file), None, "{file}");
    }
}
