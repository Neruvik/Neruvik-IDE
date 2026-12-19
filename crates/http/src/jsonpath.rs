use serde_json::Value as Json;

/// One step of a `JSONPath`.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Key(String),
    Index(usize),
}

/// The steps of `$.a.b[0]['c d']`; the `$` may be left out after `body.`.
fn path_steps(path: &str) -> Result<Vec<Step>, String> {
    let unsupported = || t!("http.capture.error.path", path = path).into_owned();
    let mut rest = path.strip_prefix('$').ok_or_else(unsupported)?;
    let mut steps = Vec::new();
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('.') {
            let end = after.find(['.', '[']).unwrap_or(after.len());
            let key = &after[..end];
            if key.is_empty() || key == "*" {
                return Err(unsupported());
            }
            steps.push(Step::Key(key.to_owned()));
            rest = &after[end..];
        } else if let Some(after) = rest.strip_prefix('[') {
            let (inside, tail) = after.split_once(']').ok_or_else(unsupported)?;
            let quoted = inside
                .strip_prefix('\'')
                .and_then(|text| text.strip_suffix('\''))
                .or_else(|| {
                    inside
                        .strip_prefix('"')
                        .and_then(|text| text.strip_suffix('"'))
                });
            steps.push(match quoted {
                Some(key) => Step::Key(key.to_owned()),
                None => Step::Index(inside.trim().parse().map_err(|_| unsupported())?),
            });
            rest = tail;
        } else {
            return Err(unsupported());
        }
    }
    Ok(steps)
}

/// The value `path` points to, or `None` when the document has nothing there.
///
/// # Errors
/// Returns an error when the path is outside the supported subset of `JSONPath`.
pub fn follow<'a>(json: &'a Json, path: &str) -> Result<Option<&'a Json>, String> {
    let mut current = json;
    for step in path_steps(path)? {
        let next = match step {
            Step::Key(key) => current.get(&key),
            Step::Index(index) => current.get(index),
        };
        let Some(next) = next else {
            return Ok(None);
        };
        current = next;
    }
    Ok(Some(current))
}

/// Checks the syntax of a path without using a response body.
///
/// # Errors
/// Returns an error when the path is outside the supported subset of `JSONPath`.
pub fn validate(path: &str) -> Result<(), String> {
    path_steps(path).map(drop)
}
