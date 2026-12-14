//! The variables a request can refer to, and the order in which they are looked up.
//!
//! The first match wins: values captured from responses, `@name = value` lines of the file,
//! private JSON values, public JSON values, `.env` files, the project's own environment,
//! and last the dynamic variables such as `{{$uuid}}`.

use super::{
    capture::Capture,
    env::{Environment, Source, Value},
    syntax::{directive, variables},
};
use std::{collections::BTreeMap, ops::Range};

/// Values captured from responses, by variable name.
pub type Captured = BTreeMap<String, Value>;

/// Everything `{{name}}` can mean for one file.
pub struct Scope<'a> {
    /// Variables of a `run` line or of one pass of `# @foreach`; they win over everything.
    overrides: BTreeMap<String, String>,
    captured: &'a Captured,
    file: BTreeMap<String, String>,
    environment: &'a Environment,
    /// The tokens of `{{$auth.token("name")}}`, by name, got before the request is built.
    tokens: BTreeMap<String, String>,
}

impl<'a> Scope<'a> {
    /// The scope of the `.http` file `text`.
    pub fn new(text: &str, captured: &'a Captured, environment: &'a Environment) -> Self {
        Self {
            overrides: BTreeMap::new(),
            captured,
            file: variables(text),
            environment,
            tokens: BTreeMap::new(),
        }
    }

    /// The same scope that also knows the tokens of `{{$auth.token("name")}}`.
    #[must_use]
    pub fn with_tokens(mut self, tokens: BTreeMap<String, String>) -> Self {
        self.tokens = tokens;
        self
    }

    /// The access token got for the entry `name`.
    pub fn token(&self, name: &str) -> Option<String> {
        self.tokens.get(name).cloned()
    }

    /// The same scope with `overrides` in front of every other layer.
    #[must_use]
    pub fn with_overrides(mut self, overrides: BTreeMap<String, String>) -> Self {
        self.overrides = overrides;
        self
    }

    /// The value of `name`, from the first layer that has it.
    pub fn get(&self, name: &str) -> Option<Value> {
        self.overrides
            .get(name)
            .map(|text| Value {
                text: text.clone(),
                source: Source::File,
            })
            .or_else(|| self.captured.get(name).cloned())
            .or_else(|| {
                self.file.get(name).map(|text| Value {
                    text: text.clone(),
                    source: Source::File,
                })
            })
            .or_else(|| self.environment.secret.get(name).cloned())
            .or_else(|| self.environment.private.get(name).cloned())
            .or_else(|| self.environment.public.get(name).cloned())
            .or_else(|| self.environment.dotenv.get(name).cloned())
            .or_else(|| self.environment.project.get(name).cloned())
    }

    /// Every variable that has a value, each from the layer that wins.
    pub fn all(&self) -> BTreeMap<String, Value> {
        let environment = self.environment;
        let layers = [
            &environment.project,
            &environment.dotenv,
            &environment.public,
            &environment.private,
            &environment.secret,
        ];
        let mut all = BTreeMap::new();
        for layer in layers {
            all.extend(layer.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        all.extend(self.file.iter().map(|(name, text)| {
            (
                name.clone(),
                Value {
                    text: text.clone(),
                    source: Source::File,
                },
            )
        }));
        all.extend(self.captured.iter().map(|(k, v)| (k.clone(), v.clone())));
        all.extend(self.overrides.iter().map(|(name, text)| {
            (
                name.clone(),
                Value {
                    text: text.clone(),
                    source: Source::File,
                },
            )
        }));
        all
    }
}

/// The names that `# @capture` directives of `text` will set once their requests have run,
/// and the variables `# @foreach` gives to each pass of its request.
fn declared(text: &str) -> Vec<String> {
    let captured = text
        .lines()
        .filter_map(|line| directive(line, "capture"))
        .filter_map(|rest| Capture::parse(rest).ok())
        .map(|capture| capture.name);
    let each = text
        .lines()
        .filter_map(|line| directive(line, "foreach"))
        .filter_map(|rest| rest.split_once(" in "))
        .map(|(name, _)| name.trim().to_owned());
    captured.chain(each).collect()
}

impl Scope<'_> {
    /// The references in `text` that have no value, with the characters they cover. A name
    /// that a request of the file captures is not one of them: it is set by running that
    /// request.
    pub fn unresolved(&self, text: &str) -> Vec<(String, Range<usize>)> {
        let declared = declared(text);
        reference_spans(text)
            .into_iter()
            .filter(|(name, _)| self.get(name).is_none() && !declared.contains(name))
            .collect()
    }
}

/// The `{{name}}` references in `text`, each with the range of characters it covers,
/// without the dynamic `$…` ones.
pub fn reference_spans(text: &str) -> Vec<(String, Range<usize>)> {
    let mut spans = Vec::new();
    let mut offset = 0;
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(end) = rest[start..].find("}}") else {
            break;
        };
        let name = rest[start + 2..start + end].trim();
        let from = offset + rest[..start].chars().count();
        let length = rest[start..start + end + 2].chars().count();
        if !name.is_empty() && !name.starts_with('$') {
            spans.push((name.to_owned(), from..from + length));
        }
        offset = from + length;
        rest = &rest[start + end + 2..];
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn value(text: &str, source: Source) -> Value {
        Value {
            text: text.into(),
            source,
        }
    }

    /// One name in every layer, so each lookup shows which layer is next in line.
    fn layered() -> (Captured, Environment) {
        let mut environment = Environment::default();
        let at = |layer: &str| PathBuf::from(layer);
        environment
            .project
            .insert("x".into(), value("project", Source::Project));
        environment
            .dotenv
            .insert("x".into(), value("dotenv", Source::DotEnv(at(".env"))));
        environment
            .public
            .insert("x".into(), value("public", Source::Public(at("p.json"))));
        environment
            .private
            .insert("x".into(), value("private", Source::Private(at("q.json"))));
        let mut captured = Captured::new();
        captured.insert(
            "x".into(),
            value("captured", Source::Captured("Login".into())),
        );
        (captured, environment)
    }

    type Remove = fn(&mut Captured, &mut Environment, &mut &str);

    #[test]
    fn the_first_layer_with_the_name_wins() {
        let (mut captured, mut environment) = layered();
        let mut text = "@x = file\n";
        let steps: [(&str, Remove); 6] = [
            ("captured", |c, _, _| c.clear()),
            ("file", |_, _, t| *t = ""),
            ("private", |_, e, _| e.private.clear()),
            ("public", |_, e, _| e.public.clear()),
            ("dotenv", |_, e, _| e.dotenv.clear()),
            ("project", |_, e, _| e.project.clear()),
        ];
        for (expected, remove) in steps {
            let scope = Scope::new(text, &captured, &environment);
            assert_eq!(scope.get("x").map(|v| v.text), Some(expected.to_owned()));
            assert_eq!(scope.all()["x"].text, expected);
            remove(&mut captured, &mut environment, &mut text);
        }
        let scope = Scope::new(text, &captured, &environment);
        assert_eq!(scope.get("x"), None);
    }

    #[test]
    fn unresolved_references_exclude_what_a_request_captures() {
        let text = "@a = 1\n# @capture token = status\nGET {{a}}/{{b}}/{{token}}\n";
        let (captured, environment) = (Captured::new(), Environment::default());
        let scope = Scope::new(text, &captured, &environment);
        let unresolved = scope.unresolved(text);
        let names: Vec<&str> = unresolved.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["b"]);
    }

    #[test]
    fn the_variable_of_a_foreach_directive_is_not_unresolved() {
        let text = "# @foreach id in 1,2\nGET http://a.test/{{id}}/{{$index}}/{{other}}\n";
        let (captured, environment) = (Captured::new(), Environment::default());
        let scope = Scope::new(text, &captured, &environment);
        let unresolved = scope.unresolved(text);
        let names: Vec<&str> = unresolved.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["other"]);
    }
}
