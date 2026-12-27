//! The texts sent to the agent, and the context and earlier turns added to them.

use super::{AgentTurn, Chip, Purpose, RunConfig, RunId};

const LOG_TAIL: usize = 6000;

pub fn execute_prompt(request: &str) -> String {
    format!(
        "{request}\n\nMake the changes directly in the project files. You may run build and test commands \
(e.g. cargo build, cargo test, cargo clippy, make, npm test) to check your work; other commands are blocked. \
Do not create commits, do not push, and do not touch the .neruvik directory. At the end, write a few sentences \
in {language} about what you changed and how you checked it.",
        language = crate::i18n::answer_language()
    )
}

const HISTORY_TURNS: usize = 6;

const HISTORY_ANSWER: usize = 1500;

const OUTPUT_TAIL: usize = 4000;

/// Earlier turns of the conversation for an engine that cannot resume them itself:
/// turns already in the engine's CLI session are left out.
pub fn conversation(turns: &[AgentTurn], session: u32, engine: &str) -> String {
    let resumed = turns
        .iter()
        .any(|turn| turn.session == session && turn.engine == engine && turn.thread.is_some());
    if resumed {
        return String::new();
    }
    let past: Vec<_> = turns
        .iter()
        .filter(|turn| {
            turn.session == session
                && matches!(
                    turn.purpose,
                    Purpose::Chat | Purpose::Steps | Purpose::Propose(_)
                )
                && turn
                    .result
                    .as_ref()
                    .is_some_and(crate::workspace::JobResult::success)
        })
        .collect();
    let past = &past[past.len().saturating_sub(HISTORY_TURNS)..];
    if past.is_empty() {
        return String::new();
    }
    let mut text = String::from("Earlier conversation in this session:\n");
    for turn in past {
        text.push_str(&format!(
            "\nUser: {}\nAgent: {}\n",
            turn.prompt.trim(),
            tail(turn.answer.trim(), HISTORY_ANSWER)
        ));
    }
    text.push_str("\nNew message:\n");
    text
}

/// What the chips say to the agent. `output` finds the output of a run that still has its tab.
pub(crate) fn context<'a>(chips: &[Chip], output: impl Fn(RunId) -> Option<&'a str>) -> String {
    let mut text = String::new();
    for chip in chips {
        match chip {
            Chip::File(path) => text.push_str(&format!(
                "\n\nFile in context: {} (read it if needed).",
                path.display()
            )),
            Chip::Output { run, name, kept } => {
                let output = kept.as_deref().or_else(|| output(*run)).unwrap_or_default();
                if !output.trim().is_empty() {
                    text.push_str(&format!(
                        "\n\nOutput of the run \"{name}\":\n```\n{}\n```",
                        output_tail(output)
                    ));
                }
            }
        }
    }
    text
}

/// The part of an output that the agent gets.
pub(super) fn output_tail(output: &str) -> &str {
    tail(output, OUTPUT_TAIL)
}

fn tail(text: &str, limit: usize) -> &str {
    let mut start = text.len().saturating_sub(limit);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

pub(super) fn meaning_prompt(query: &str) -> String {
    format!(
        "Find places in this project's code related to: \"{query}\". Search by meaning, not only by words. \
Answer only with a JSON array of at most 15 elements, best matches first: \
[{{\"path\": \"relative path\", \"line\": line number from 1, \"reason\": \"a short note in {language} on why this place matches\"}}]. \
Skip the .neruvik directory (it holds editor data). If nothing matches, return [].",
        language = crate::i18n::answer_language()
    )
}

pub(super) fn fix_prompt(config: &RunConfig, output: &str, task: Option<&str>) -> String {
    let command = format!("{} {}", config.program.trim(), config.args.trim());
    let goal = task.map_or_else(String::new, |task| {
        format!("\nYou are working on the task: {task}\n")
    });
    format!(
        "The run configuration \"{}\" (`{}`) fails. Fix the project code so that it passes.{goal}\n\
Change tests or configuration only when they are clearly wrong. Do not run commands: Neruvik will run the configuration again after your changes. \
At the end, write in 1-3 sentences in {} what you fixed.\n\nEnd of the last output:\n```\n{}\n```",
        config.name,
        command.trim(),
        crate::i18n::answer_language(),
        tail(output, LOG_TAIL)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::agent::tests::turn;

    #[test]
    fn conversation_keeps_successful_turns_of_the_session() {
        let turns = [
            turn(0, "old", "a0", true),
            turn(1, "first", "a1", true),
            turn(1, "failed", "x", false),
            turn(1, "second", "a2", true),
        ];
        let text = conversation(&turns, 1, "Codex");
        assert!(text.contains("User: first\nAgent: a1"), "{text}");
        assert!(text.contains("User: second"), "{text}");
        assert!(!text.contains("old") && !text.contains("failed"), "{text}");
        assert!(text.ends_with("New message:\n"));
        assert_eq!(conversation(&turns, 2, "Codex"), "");
    }

    #[test]
    fn resumed_sessions_skip_the_pasted_history() {
        let mut first = turn(1, "first", "a1", true);
        first.thread = Some("s-1".into());
        let turns = [first];
        assert_eq!(conversation(&turns, 1, "Claude Code"), "");
        assert!(conversation(&turns, 1, "Codex").contains("first"));
    }

    #[test]
    fn context_lists_files_and_the_output_tail() {
        let (one, other) = (RunId::default(), RunId::numbered(7));
        let output = |run| Chip::Output {
            run,
            name: "Tests".into(),
            kept: None,
        };
        let log = |run| (run == one).then_some("error[E0425]");
        let mut chips = [Chip::File("src/a.rs".into()), output(one), output(other)];
        let text = context(&chips, log);
        assert!(
            text.contains("src/a.rs") && text.contains("error[E0425]"),
            "{text}"
        );
        assert_eq!(text.matches("Output of the run").count(), 1, "{text}");

        // The tab has another run now: the attached output stays.
        chips[1].keep(one, "the first output");
        chips[1].keep(one, "never");
        let text = context(&chips, log);
        assert!(text.contains("the first output"), "{text}");
        assert!(!text.contains("E0425") && !text.contains("never"), "{text}");
    }

    #[test]
    fn fix_prompt_keeps_the_end_of_long_output() {
        let config = RunConfig {
            name: "Testy".into(),
            program: "cargo".into(),
            args: "test".into(),
            ..RunConfig::default()
        };
        let output = format!("{}KONIEC błędu", "x".repeat(20_000));
        let prompt = fix_prompt(&config, &output, Some("Dodaj rabat"));
        assert!(prompt.contains("`cargo test`"));
        assert!(prompt.contains("KONIEC błędu"));
        assert!(prompt.contains("Dodaj rabat"));
        assert!(prompt.len() < 8000);
    }
}
