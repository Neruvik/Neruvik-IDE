use super::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub name: String,
    pub description: String,
    pub line: usize,
}

pub fn targets(root: &Path) -> Vec<Target> {
    fs::read_to_string(root.join("Makefile"))
        .map(|text| parse(&text))
        .unwrap_or_default()
}

pub fn parse(text: &str) -> Vec<Target> {
    let mut targets: Vec<Target> = Vec::new();
    let mut comment: Vec<&str> = Vec::new();
    for (line, content) in text.lines().enumerate() {
        if let Some(rest) = content.strip_prefix('#') {
            comment.push(rest.trim_start_matches('#').trim());
            continue;
        }
        let above = std::mem::take(&mut comment).join(" ");
        if content.starts_with(['\t', ' ', '.']) {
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
            .map(|(_, text)| text.trim())
            .unwrap_or_default();
        let description = if inline.is_empty() { &above } else { inline };
        for name in head.split_whitespace() {
            if !targets.iter().any(|target| target.name == name) {
                targets.push(Target {
                    name: name.to_owned(),
                    description: description.to_owned(),
                    line,
                });
            }
        }
    }
    targets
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
}
