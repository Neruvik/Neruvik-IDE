use super::*;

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
