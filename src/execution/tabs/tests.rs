use super::*;
use crate::execution::Execution;
use crate::workspace::Played;
use egui::Context;
use std::process::ExitStatus;

fn config(name: &str) -> RunConfig {
    RunConfig {
        name: name.into(),
        program: name.into(),
        ..RunConfig::default()
    }
}

fn found(name: &str, id: &str) -> RunConfig {
    RunConfig {
        detected: Some(id.into()),
        ..config(name)
    }
}

fn key(config: &RunConfig) -> Key {
    Key::Config(Chosen::of(config))
}

fn start(config: &RunConfig) -> Start {
    Start::new(key(config), config.clone())
}

/// Opens a tab for a run that the test plays.
fn open(runs: &mut Runs, config: &RunConfig, list: &[RunConfig]) -> (RunId, Played) {
    let (played, job) = Played::new(false);
    let mut console = Console::default();
    console.start(job, &config.name);
    let what = Started {
        key: key(config),
        config: config.clone(),
        variables: BTreeMap::new(),
        targets: Vec::new(),
    };
    let (id, _) = runs.open(what, console, (None, None), list);
    (id, played)
}

fn passed() -> JobResult {
    JobResult::Exited(ExitStatus::default())
}

fn titles(runs: &Runs) -> Vec<String> {
    runs.tabs().iter().map(Tab::title).collect()
}

#[test]
fn an_ended_run_gives_its_tab_to_the_next_one_of_the_same_configuration() {
    let (server, tests) = (config("Server"), config("Tests"));
    let list = [server.clone(), tests.clone()];
    let ctx = Context::default();
    let mut execution = Execution::default();
    let (first, server_job) = open(&mut execution.runs, &server, &list);
    let (second, tests_job) = open(&mut execution.runs, &tests, &list);
    assert_eq!(execution.runs.shown().unwrap().id, first);
    tests_job.write("one\n");
    tests_job.end(passed());
    let finished = execution.poll(&ctx);
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0].run, Some(second));
    assert!(execution.runs.is(first, State::Running));

    let (third, _tests_job) = open(&mut execution.runs, &tests, &list);
    assert_ne!(second, third);
    assert_eq!(titles(&execution.runs), ["Server", "Tests"]);
    let log = |id| execution.runs.tab(id).map(|tab| tab.console.log());
    assert_eq!(log(third), Some("› Tests\n"));
    assert!(log(second).is_none());
    assert!(!server_job.asked_to_end());
}

#[test]
fn runs_with_one_name_are_told_apart_and_only_ended_ones_close() {
    let several = RunConfig {
        allow_several: true,
        ..config("Worker")
    };
    let list = [several.clone()];
    let mut execution = Execution::default();
    let (first, one) = open(&mut execution.runs, &several, &list);
    let (second, _two) = open(&mut execution.runs, &several, &list);
    assert_eq!(titles(&execution.runs), ["Worker", "Worker (2)"]);
    assert_eq!(execution.runs.in_the_way(&start(&several), &list), []);
    let alone = config("Worker");
    let way = execution.runs.in_the_way(&start(&alone), &list);
    assert_eq!(way, [first, second]);
    // The button of a tab is about its own run.
    let mut again = start(&several);
    again.tab = Some(second);
    assert_eq!(execution.runs.in_the_way(&again, &list), [second]);

    assert!(execution.runs.close(first).is_none(), "it runs");
    one.end(passed());
    execution.poll(&Context::default());
    assert!(execution.runs.close(first).is_some());
    assert_eq!(execution.runs.shown().unwrap().id, second);
    let _ = open(&mut execution.runs, &several, &list);
    assert_eq!(titles(&execution.runs), ["Worker (2)", "Worker"]);
}

#[test]
fn a_run_is_known_after_the_list_changed() {
    let (build, dev) = (config("Build"), found("dev", "npm:dev"));
    let old = [build.clone(), dev.clone()];
    let mut runs = Runs::default();
    let (one, _build_job) = open(&mut runs, &build, &old);
    let (two, _dev_job) = open(&mut runs, &dev, &old);

    // Another place, and another label of the detected one.
    let list = [found("dev 2", "npm:dev"), config("Other"), build.clone()];
    assert_eq!(runs.going_of(&key(&list[0]), &list), [two]);
    assert_eq!(runs.going_of(&key(&list[2]), &list), [one]);
    assert_eq!(runs.going_of(&key(&list[1]), &list), []);
    // Neither has its script any more, and a new one has the name.
    let list = [config("dev")];
    assert_eq!(runs.going_of(&key(&config("Other")), &list), []);

    // Renamed, while one before it was deleted.
    let own = [config("Gone"), build.clone()];
    let renamed = RunConfig {
        name: "Compile".into(),
        ..build.clone()
    };
    let new = [renamed.clone()];
    runs.follow(&own, &new);
    assert_eq!(runs.going_of(&key(&renamed), &new), [one]);
    assert_eq!(titles(&runs), ["Compile", "dev"]);

    // Renamed and changed in its place.
    let changed = RunConfig {
        name: "Make".into(),
        ..config("cargo")
    };
    runs.follow(&new, std::slice::from_ref(&changed));
    assert_eq!(
        runs.going_of(&key(&changed), std::slice::from_ref(&changed)),
        [one]
    );
}

#[test]
fn a_script_and_a_make_target_are_not_configurations_with_their_name() {
    let test = config("test");
    let list = [test.clone()];
    let mut runs = Runs::default();
    let _job = open(&mut runs, &test, &list);
    assert_eq!(runs.going_of(&Key::Make("test".into()), &list), []);
    assert_eq!(runs.going_of(&Key::Script("test".into()), &list), []);
}

#[test]
fn a_restart_waits_for_the_end_and_refuses_after_a_failed_stop() {
    let server = config("Server");
    let list = [server.clone()];
    for (result, refused) in [
        (JobResult::Stopped, false),
        (passed(), false),
        (JobResult::MayRun, true),
        (JobResult::TargetFailed("lost".into()), true),
    ] {
        let mut runs = Runs::default();
        let (id, job) = open(&mut runs, &server, &list);
        let (other, _other_job) = open(&mut runs, &config("Other"), &list);
        runs.restart(start(&server), vec![id]);
        assert!(job.asked_to_end());
        assert!(runs.restarts(&key(&server), &list) && runs.waits_to_restart(id));
        assert!(runs.ended(other, &passed()).is_empty(), "not its run");
        let ready = runs.ended(id, &result);
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].refused, refused, "{result:?}");
        assert!(runs.ended(id, &result).is_empty(), "once");
    }
    let mut runs = Runs::default();
    let (id, _job) = open(&mut runs, &server, &list);
    runs.restart(start(&server), vec![id]);
    runs.stop_for_good(id);
    assert!(runs.ended(id, &JobResult::Stopped).is_empty());
}

#[test]
fn ended_tabs_are_limited_and_the_shown_one_and_that_of_the_agent_stay() {
    let mut execution = Execution::default();
    let ctx = Context::default();
    let mut ids = Vec::new();
    for index in 0..=MOST_ENDED + 5 {
        let config = config(&format!("run {index}"));
        let (played, job) = Played::new(false);
        let mut console = Console::default();
        console.start(job, "");
        let what = Started {
            key: key(&config),
            config,
            variables: BTreeMap::new(),
            targets: Vec::new(),
        };
        let held = ids.get(1).copied();
        ids.push(execution.runs.open(what, console, (None, held), &[]).0);
        played.end(passed());
        execution.poll(&ctx);
    }
    assert!(execution.runs.tabs().len() <= MOST_ENDED + 1);
    assert!(execution.runs.tab(ids[0]).is_some(), "shown");
    assert!(execution.runs.tab(ids[1]).is_some(), "held");
    assert!(execution.runs.tab(ids[2]).is_none());
}
