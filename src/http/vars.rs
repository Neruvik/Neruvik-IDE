//! `{{name}}` references: file variables, the project's environment and dynamic values.

use super::{clock, scope::Scope};
use std::time::SystemTime;

/// `example-api` for `$auth.token("example-api")`.
pub(super) fn auth_name(expression: &str) -> Option<String> {
    let inside = expression
        .trim()
        .strip_prefix("$auth.token(")?
        .strip_suffix(')')?
        .trim();
    let quote = inside.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let name = inside.strip_prefix(quote)?.strip_suffix(quote)?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// The names of the tokens a text asks for with `{{$auth.token("name")}}`, in order.
pub(super) fn auth_names(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(end) = rest[start..].find("}}") else {
            break;
        };
        if let Some(name) = auth_name(&rest[start + 2..start + end])
            && !names.contains(&name)
        {
            names.push(name);
        }
        rest = &rest[start + end + 2..];
    }
    names
}

/// The value of a dynamic variable such as `$uuid` or `$random.integer(1, 9)`.
pub(super) fn dynamic(name: &str) -> Result<String, String> {
    let now = SystemTime::now();
    let text = match name {
        "$uuid" | "$random.uuid" => clock::uuid(),
        "$timestamp" => clock::unix_seconds(now).to_string(),
        "$isoTimestamp" => clock::iso8601(now),
        "$randomInt" => (clock::random_u64() % 1000).to_string(),
        _ => {
            if let Some(key) = name.strip_prefix("$env.") {
                return std::env::var(key)
                    .map_err(|_| t!("http.error.env", name = key).into_owned());
            }
            if let Some(arguments) = name
                .strip_prefix("$random.integer(")
                .and_then(|rest| rest.strip_suffix(')'))
            {
                return random_integer(arguments);
            }
            return Err(t!("http.error.variable", name = name).into_owned());
        }
    };
    Ok(text)
}

/// `from, to`: a number from `from` up to, but not including, `to`.
fn random_integer(arguments: &str) -> Result<String, String> {
    let invalid = || t!("http.error.random_range", range = arguments).into_owned();
    let (from, to) = arguments.split_once(',').ok_or_else(invalid)?;
    let from: i64 = from.trim().parse().map_err(|_| invalid())?;
    let to: i64 = to.trim().parse().map_err(|_| invalid())?;
    let width = u64::try_from(to.checked_sub(from).ok_or_else(invalid)?).map_err(|_| invalid())?;
    if width == 0 {
        return Err(invalid());
    }
    let offset = i64::try_from(clock::random_u64() % width).map_err(|_| invalid())?;
    Ok((from + offset).to_string())
}

/// Replaces every `{{name}}` in `text`. The values that came from a private source or from a
/// response are added to `sensitive`, so that what is saved can leave them out.
pub(super) fn substitute(
    text: &str,
    scope: &Scope<'_>,
    sensitive: &mut Vec<String>,
) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find("}}") else {
            return Err(t!("http.error.unclosed").into_owned());
        };
        let name = rest[start + 2..start + end].trim();
        if let Some(entry) = auth_name(name) {
            // The token was got before the request was built; a token is a secret.
            let token = scope
                .token(&entry)
                .ok_or_else(|| t!("http.auth.error.not_acquired", name = entry).into_owned())?;
            if !sensitive.contains(&token) {
                sensitive.push(token.clone());
            }
            out.push_str(&token);
        } else if name.starts_with('$') {
            // `$index` and the like are set by `# @foreach`; the rest are dynamic.
            match scope.get(name) {
                Some(value) => out.push_str(&value.text),
                None => out.push_str(&dynamic(name)?),
            }
        } else {
            let value = scope
                .get(name)
                .ok_or_else(|| t!("http.error.variable", name = name).into_owned())?;
            if value.source.is_private() && !sensitive.contains(&value.text) {
                sensitive.push(value.text.clone());
            }
            out.push_str(&value.text);
        }
        rest = &rest[start + end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::{
        env::{Environment, Source, Value},
        scope::Captured,
    };

    fn fill(text: &str, file: &str) -> Result<String, String> {
        let (captured, environment) = (Captured::new(), Environment::default());
        substitute(
            text,
            &Scope::new(file, &captured, &environment),
            &mut Vec::new(),
        )
    }

    #[test]
    fn dynamic_variables_are_filled_in() -> Result<(), String> {
        assert_eq!(fill("{{$uuid}}", "")?.len(), 36);
        assert!(fill("{{$timestamp}}", "")?.parse::<u64>().is_ok());
        assert!(fill("{{$isoTimestamp}}", "")?.ends_with('Z'));
        assert!(
            fill("{{$randomInt}}", "")?
                .parse::<u32>()
                .is_ok_and(|n| n < 1000)
        );
        for _ in 0..20 {
            let number: i64 = fill("{{$random.integer(10, 13)}}", "")?
                .parse()
                .map_err(|_| "number".to_owned())?;
            assert!((10..13).contains(&number), "{number}");
        }
        assert!(fill("{{$random.integer(5, 5)}}", "").is_err());
        assert!(fill("{{$nothing}}", "").is_err());
        Ok(())
    }

    #[test]
    fn named_variables_are_filled_in() -> Result<(), String> {
        let file = "@host = a.test\n";
        assert_eq!(fill("https://{{ host }}/x", file)?, "https://a.test/x");
        assert!(fill("{{missing}}", file).is_err());
        assert!(fill("{{open", file).is_err());
        assert!(fill("{{$env.NERUVIK_SURELY_UNSET_VARIABLE}}", file).is_err());
        Ok(())
    }

    #[test]
    fn values_from_private_sources_are_noted_as_sensitive() -> Result<(), String> {
        let mut environment = Environment::default();
        environment.private.insert(
            "password".into(),
            Value {
                text: "s3cret".into(),
                source: Source::Private("p.json".into()),
            },
        );
        let captured = Captured::new();
        let scope = Scope::new("@user = me\n", &captured, &environment);
        let mut sensitive = Vec::new();
        let text = substitute("{{user}}:{{password}}:{{password}}", &scope, &mut sensitive)?;
        assert_eq!(text, "me:s3cret:s3cret");
        assert_eq!(sensitive, ["s3cret"]);
        Ok(())
    }
}
