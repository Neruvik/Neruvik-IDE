use super::*;
use crate::workspace::Played;
use std::process::ExitStatus;

fn playing(elsewhere: bool) -> (Played, Console) {
    let (played, job) = Played::new(elsewhere);
    let mut console = Console::default();
    console.start(job, "Server");
    (played, console)
}

#[test]
fn a_program_that_is_stopped_is_active_until_it_ended() {
    let (played, mut console) = playing(true);
    played.write("up\n");
    console.poll(8);
    assert_eq!(console.state(), State::Running);
    console.stop();
    console.stop();
    assert!(played.asked_to_end() && !played.asked_to_end(), "once");
    played.write("bye\n");
    console.poll(8);
    assert!(console.is_active() && console.state() == State::Stopping);
    played.end(JobResult::Stopped);
    let end = console.poll(8).end;
    assert_eq!(end, Some((JobResult::Stopped, true)));
    assert_eq!(console.state(), State::Stopped);
    assert!(!console.blames_project());
    let stopping = t!("targets.stop.stopping");
    let stopped = t!("job.stopped_sentence");
    let log = format!("› Server\nup\n\n› {stopping}\nbye\n\n{stopped}\n");
    assert_eq!(console.log(), log);
}

#[test]
fn what_ended_before_the_stop_reached_it_counts_as_stopped() {
    let (played, mut console) = playing(false);
    played.end(JobResult::Exited(ExitStatus::default()));
    console.stop();
    console.poll(8);
    assert_eq!(console.state(), State::Stopped);
}

#[test]
fn only_a_failure_of_the_program_is_for_the_agent() {
    for (result, blames) in [
        (JobResult::Exited(ExitStatus::default()), false),
        (JobResult::Failed("no such program".into()), true),
        (JobResult::NotStarted("no container".into()), false),
        (JobResult::TargetFailed("connection lost".into()), false),
        (JobResult::MayRun, false),
    ] {
        let (played, mut console) = playing(false);
        played.end(result.clone());
        console.poll(8);
        assert_eq!(console.blames_project(), blames, "{result:?}");
    }
}
