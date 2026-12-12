//! Turns the request under a line of a `.http` file into something that can be sent.

use super::{
    scope::Scope,
    syntax::{Request, blocks, split},
    vars::substitute,
};
use base64::Engine as _;
use std::{fs, path::Path};

/// `Authorization: Basic user password` becomes the encoded form; one token is left alone.
fn encode_basic(name: &str, value: String) -> String {
    if !name.eq_ignore_ascii_case("authorization") {
        return value;
    }
    let mut words = value.splitn(2, char::is_whitespace);
    let (Some(scheme), Some(credentials)) = (words.next(), words.next()) else {
        return value;
    };
    let credentials = credentials.trim();
    if !scheme.eq_ignore_ascii_case("basic") || !credentials.contains(char::is_whitespace) {
        return value;
    }
    let Some((user, password)) = credentials.split_once(char::is_whitespace) else {
        return value;
    };
    let pair = format!("{}:{}", user.trim(), password.trim());
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(pair)
    )
}

/// The request at `line` (or the first one when that line is above all of them), with
/// the variables of `scope` filled in. A body read from `< path` is looked up under
/// `directory`.
///
/// # Errors
///
/// Fails when the file has no request, or a variable, a header or the body file is
/// not usable.
pub fn request_at(
    text: &str,
    line: usize,
    scope: &Scope<'_>,
    directory: &Path,
) -> Result<(String, Request), String> {
    let all = blocks(text);
    let block = all
        .iter()
        .rev()
        .find(|block| block.start <= line && split(block).is_some())
        .or_else(|| all.iter().find(|block| split(block).is_some()))
        .ok_or_else(|| t!("http.error.no_request_in_file").into_owned())?;
    let parts = split(block).ok_or_else(|| t!("http.error.no_request").into_owned())?;
    if parts.script {
        return Err(t!("http.error.scripts").into_owned());
    }
    let captures = parts.captures.into_iter().collect::<Result<Vec<_>, _>>()?;
    let mut masked = Vec::new();
    let sensitive = &mut masked;
    let url = substitute(&parts.target, scope, sensitive)?;
    let headers = parts
        .headers
        .iter()
        .map(|line| {
            let (name, value) = line
                .split_once(':')
                .ok_or_else(|| t!("http.error.header_colon", line = line).into_owned())?;
            let name = name.trim().to_owned();
            let plain = substitute(value.trim(), scope, sensitive)?;
            let value = encode_basic(&name, plain.clone());
            if value != plain
                && sensitive
                    .iter()
                    .any(|secret| plain.contains(secret.as_str()))
            {
                // The encoded credentials give the secret away just as well.
                sensitive.extend(value.strip_prefix("Basic ").map(str::to_owned));
            }
            Ok((name, value))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let body = match &parts.body_file {
        Some(path) => {
            let path = directory.join(substitute(path, scope, sensitive)?);
            fs::read_to_string(&path)
                .map_err(|e| t!("http.error.body_file", path = path.display(), error = e))?
        }
        None => parts.body.join("\n"),
    };
    let body = substitute(&body, scope, sensitive)?;
    let method = parts.method;
    let name = if block.name.is_empty() {
        format!("{method} {url}")
    } else {
        block.name.clone()
    };
    let request = Request {
        method,
        url,
        headers,
        body,
        directives: parts.directives,
        save: parts.save,
        captures,
        masked,
    };
    Ok((name, request))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{
        env::{Environment, Source, Value},
        scope::Captured,
        syntax::Save,
    };
    use std::{collections::BTreeMap, io};

    /// `request_at` where the project's environment holds `project`.
    fn request_at(
        text: &str,
        line: usize,
        project: &BTreeMap<String, String>,
        directory: &Path,
    ) -> Result<(String, Request), String> {
        let mut environment = Environment::default();
        for (name, text) in project {
            environment.project.insert(
                name.clone(),
                Value {
                    text: text.clone(),
                    source: Source::Project,
                },
            );
        }
        let captured = Captured::new();
        super::request_at(
            text,
            line,
            &Scope::new(text, &captured, &environment),
            directory,
        )
    }

    const FILE: &str = "@host = http://localhost:1
@token = abc

### Lista
GET {{host}}/items?limit=2
Accept: application/json
# komentarz
Authorization: Bearer {{token}}

### Dodaj
# @name nadpisana
POST {{host}}/items
Content-Type: application/json

{\"name\": \"{{token}}\"}


###
https://example.com/plain
";

    #[test]
    fn request_under_cursor_resolves_variables() {
        // A variable of the file wins over the project's environment.
        let mut environment = BTreeMap::new();
        environment.insert("host".to_owned(), "https://api.test".to_owned());
        environment.insert("extra".to_owned(), "1".to_owned());
        let (name, request) = request_at(FILE, 6, &environment, Path::new(".")).unwrap();
        assert_eq!(name, "Lista");
        assert_eq!(request.url, "http://localhost:1/items?limit=2");
        let (_, extra) = request_at("GET {{extra}}/x", 0, &environment, Path::new(".")).unwrap();
        assert_eq!(extra.url, "1/x");
        assert_eq!(
            request.headers,
            [
                ("Accept".to_owned(), "application/json".to_owned()),
                ("Authorization".to_owned(), "Bearer abc".to_owned())
            ]
        );
        let (_, post) = request_at(FILE, 14, &BTreeMap::new(), Path::new(".")).unwrap();
        assert_eq!(post.method, "POST");
        assert_eq!(post.url, "http://localhost:1/items");
        assert_eq!(post.body, "{\"name\": \"abc\"}");
        let (_, first) = request_at(FILE, 0, &BTreeMap::new(), Path::new(".")).unwrap();
        assert_eq!(first.method, "GET");
        let error =
            request_at("GET {{missing}}/x", 0, &BTreeMap::new(), Path::new(".")).unwrap_err();
        assert!(error.contains("missing"), "{error}");
        assert!(request_at("# nic\n", 0, &BTreeMap::new(), Path::new(".")).is_err());
    }

    #[test]
    fn basic_credentials_are_encoded_but_a_token_is_not() {
        let encode = |value: &str| encode_basic("Authorization", value.to_owned());
        assert_eq!(encode("Basic user pass"), "Basic dXNlcjpwYXNz");
        assert_eq!(encode("Basic dXNlcjpwYXNz"), "Basic dXNlcjpwYXNz");
        assert_eq!(encode("Bearer a b"), "Bearer a b");
        assert_eq!(encode_basic("X-Other", "Basic a b".to_owned()), "Basic a b");
    }

    #[test]
    fn a_body_is_read_from_a_file_next_to_the_request_file() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("input.json"), "{\"a\": 1}")?;
        let text = "POST http://a.test\n\n< ./input.json\n>> out.json\n";
        let (_, request) =
            request_at(text, 0, &BTreeMap::new(), dir.path()).map_err(io::Error::other)?;
        assert_eq!(request.body, "{\"a\": 1}");
        assert_eq!(request.save, Some(Save::Keep("out.json".into())));
        let missing = "POST http://a.test\n\n< ./nope.json\n";
        assert!(request_at(missing, 0, &BTreeMap::new(), dir.path()).is_err());
        Ok(())
    }

    #[test]
    fn a_variable_with_spaces_inside_the_url_is_resolved() {
        let text = "GET http://a.test/x?id={{$random.integer(1, 100)}}\n";
        let (_, request) = request_at(text, 0, &BTreeMap::new(), Path::new(".")).unwrap();
        let id = request
            .url
            .rsplit('=')
            .next()
            .unwrap()
            .parse::<u32>()
            .unwrap();
        assert!((1..100).contains(&id), "{}", request.url);
    }

    #[test]
    fn scripts_are_refused_instead_of_ignored() {
        let text = "GET http://a.test\n\n> {% client.log(1) %}\n";
        let error = request_at(text, 0, &BTreeMap::new(), Path::new(".")).unwrap_err();
        assert_ne!(error, "");
    }
}
