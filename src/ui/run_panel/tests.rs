use super::items::rows;
use super::*;
use crate::runs::{Chosen, start::make_config};
use crate::workspace::RunConfig;
use items::Row;

fn target(name: &str, about: &str) -> Item {
    let key = Key::Make(name.into());
    let place = Place::Makefile(0);
    Item::new(key, name.into(), about.into(), make_config(name), place)
}

fn configured(config: RunConfig) -> Item {
    let key = Key::Config(Chosen::of(&config));
    let place = Place::Configuration(0);
    Item::new(key, config.name.clone(), String::new(), config, place)
}

fn names(items: &[Item], search: &str) -> Vec<String> {
    let rows = rows(items, search).into_iter();
    let names = rows.map(|row| match row {
        Row::Caption(title, count) => format!("{title} {count}"),
        Row::Item(at) => items[at].name.clone(),
    });
    names.collect()
}

#[test]
fn pinned_ones_come_first_in_their_own_order() {
    let config = RunConfig {
        name: "Server".into(),
        program: "node".into(),
        ..RunConfig::default()
    };
    let mut items = vec![
        target("build", ""),
        target("lint", ""),
        target("test", ""),
        configured(config),
    ];
    items[2].pinned = Some(0);
    items[0].pinned = Some(1);
    assert_eq!(
        names(&items, " "),
        [
            "Pinned 2",
            "test",
            "build",
            "Makefile 1",
            "lint",
            "Configurations 1",
            "Server"
        ]
    );
}

#[test]
fn the_search_finds_names_first_and_descriptions_too() {
    let items = [
        target("deploy", "After the tests"),
        target("Test-unit", ""),
        target("fmt", ""),
    ];
    assert_eq!(
        names(&items, "test"),
        ["Matching “test” 2", "Test-unit", "deploy"]
    );
    assert_eq!(names(&items, "zzz"), ["Matching “zzz” 0"]);
}

#[test]
fn only_a_plain_command_can_run_in_the_terminal() {
    let config = |change: fn(&mut RunConfig)| {
        let mut config = make_config("build");
        change(&mut config);
        configured(config)
    };
    let plain = config(|_| {});
    assert!(plain.here());
    assert_eq!(plain.command, "make build");
    for change in [
        (|config| config.target = Some("box".into())) as fn(&mut RunConfig),
        |config| config.directory = "web".into(),
        |config| config.before = "make fmt".into(),
        |config| config.variables = "A=1".into(),
    ] {
        assert!(!config(change).here());
    }
}
