use super::Path;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Target {
    pub name: String,
    pub description: String,
    pub line: usize,
    /// What it needs first, as it is written.
    pub needs: Vec<String>,
    /// Its commands, as they are written.
    pub recipe: Vec<String>,
}

pub fn targets(root: &Path) -> Vec<Target> {
    crate::runs::detect::read(&root.join("Makefile")).map_or_default(|text| parse(&text))
}

pub fn parse(text: &str) -> Vec<Target> {
    let mut targets: Vec<Target> = Vec::new();
    let mut comment: Vec<&str> = Vec::new();
    // The targets of the rule that the lines below belong to.
    let mut rule: Vec<usize> = Vec::new();
    for (line, content) in text.lines().enumerate() {
        if let Some(command) = content.strip_prefix('\t') {
            let command = command.trim_start_matches(['@', '-', '+', ' ']).trim_end();
            for target in &rule {
                if !command.is_empty() {
                    targets[*target].recipe.push(command.to_owned());
                }
            }
            comment.clear();
            continue;
        }
        if let Some(rest) = content.strip_prefix('#') {
            comment.push(rest.trim_start_matches('#').trim());
            continue;
        }
        let above = std::mem::take(&mut comment).join(" ");
        if content.trim().is_empty() {
            continue;
        }
        rule.clear();
        if content.starts_with([' ', '.']) {
            continue;
        }
        let Some((head, rest)) = content.split_once(':') else {
            continue;
        };
        if rest.starts_with('=') || head.contains(['=', '$', '%']) {
            continue;
        }
        let inline = rest
            .split_once("##")
            .map_or_default(|(_, text)| text.trim());
        let description = if inline.is_empty() { &above } else { inline };
        let needs = rest.trim_start_matches(':');
        let needs = needs.split(['#', ';']).next().unwrap_or_default();
        // A variable of only this target.
        let needs = if needs.contains('=') { "" } else { needs };
        let needs = needs.split_whitespace().filter(|need| *need != "|");
        for name in head.split_whitespace() {
            let at = targets.iter().position(|target| target.name == name);
            let at = at.unwrap_or_else(|| {
                targets.push(Target {
                    name: name.to_owned(),
                    description: description.to_owned(),
                    line,
                    ..Target::default()
                });
                targets.len() - 1
            });
            let known = &mut targets[at].needs;
            known.extend(needs.clone().map(str::to_owned));
            rule.push(at);
        }
    }
    targets
}

/// The targets that make runs for `name`, in their order, with `name` as the last one. Only those
/// that the file names: what a variable or a pattern stands for is not known here.
pub fn order(targets: &[Target], name: &str) -> Vec<String> {
    fn visit(targets: &[Target], name: &str, seen: &mut Vec<String>, order: &mut Vec<String>) {
        let Some(target) = targets.iter().find(|target| target.name == name) else {
            return;
        };
        if seen.iter().any(|other| other == name) {
            return;
        }
        seen.push(name.to_owned());
        for need in &target.needs {
            visit(targets, need, seen, order);
        }
        order.push(name.to_owned());
    }
    let mut order = Vec::new();
    visit(targets, name, &mut Vec::new(), &mut order);
    order
}

/// The target that make stopped at, and the exit code of its command: the last line such as
/// `make: *** [Makefile:19: lint] Error 2`.
pub fn stopped_at(log: &str) -> Option<(String, Option<i32>)> {
    log.lines().rev().find_map(|line| {
        let (start, rest) = line.split_once("*** [")?;
        if !start.starts_with("make") && !start.starts_with("gmake") {
            return None;
        }
        let (place, rest) = rest.split_once(']')?;
        let target = place.rsplit(": ").next()?.trim();
        let code = rest.trim().strip_prefix("Error ");
        let code = code.and_then(|code| code.split_whitespace().next()?.parse().ok());
        Some((target.to_owned(), code))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_keep_order_line_and_description() {
        let text = "\
.PHONY: test
CC := gcc
# Builds the binary
build: deps
\tcc

test lint: ## Runs checks
%.o: %.c
# dangling note

deploy:
";
        let found = parse(text);
        let names = found.iter().map(|t| t.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names, ["build", "test", "lint", "deploy"]);
        assert_eq!(found[0].description, "Builds the binary");
        assert_eq!(found[0].line, 3);
        assert_eq!(found[1].description, "Runs checks");
        assert_eq!(found[2].line, 6);
        assert_eq!(found[3].description, "");
    }

    #[test]
    fn targets_have_their_order_and_commands() {
        let found = parse(
            "\
test: test-unit lint ## All
test-unit: fmt | dir
\t@cargo test
\t

\t-echo done
lint: fmt $(X)
\tcargo clippy
fmt: ; cargo fmt
loop: loop test
lint: V := 1
lint: extra
",
        );
        let order = |name| order(&found, name);
        assert_eq!(order("test"), ["fmt", "test-unit", "lint", "test"]);
        assert_eq!(order("loop"), ["fmt", "test-unit", "lint", "test", "loop"]);
        assert_eq!(order("gone"), [""; 0]);
        let of = |name: &str| found.iter().find(|target| target.name == name).unwrap();
        assert_eq!(of("test-unit").recipe, ["cargo test", "echo done"]);
        assert_eq!(of("lint").needs, ["fmt", "$(X)", "extra"]);
        assert_eq!(of("test").recipe, [""; 0]);
    }

    #[test]
    fn the_target_that_make_stopped_at_is_read() {
        for (log, expected) in [
            (
                "x\nmake: *** [Makefile:19: lint] Error 2\n",
                Some(("lint", Some(2))),
            ),
            ("make[1]: *** [lint] Error 127\n", Some(("lint", Some(127)))),
            ("make: *** [Makefile:3: a] Interrupt\n", Some(("a", None))),
            ("make: *** No rule to make target 'x'.  Stop.\n", None),
            ("echo *** [x] Error 2\n", None),
        ] {
            let found = stopped_at(log);
            let found = found.as_ref().map(|(name, code)| (name.as_str(), *code));
            assert_eq!(found, expected, "{log}");
        }
    }
}
