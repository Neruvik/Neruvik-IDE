//! `{{name}}` references: file variables, the project's environment and dynamic values.

use super::clock;
use std::{collections::BTreeMap, time::SystemTime};

/// The value of a dynamic variable such as `$uuid` or `$random.integer(1, 9)`.
fn dynamic(name: &str) -> Result<String, String> {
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

/// Replaces every `{{name}}` in `text`.
pub(super) fn substitute(
    text: &str,
    variables: &BTreeMap<String, String>,
) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find("}}") else {
            return Err(t!("http.error.unclosed").into_owned());
        };
        let name = rest[start + 2..start + end].trim();
        if name.starts_with('$') {
            out.push_str(&dynamic(name)?);
        } else {
            let value = variables
                .get(name)
                .ok_or_else(|| t!("http.error.variable", name = name).into_owned())?;
            out.push_str(value);
        }
        rest = &rest[start + end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_variables_are_filled_in() -> Result<(), String> {
        let none = BTreeMap::new();
        assert_eq!(substitute("{{$uuid}}", &none)?.len(), 36);
        assert!(substitute("{{$timestamp}}", &none)?.parse::<u64>().is_ok());
        assert!(substitute("{{$isoTimestamp}}", &none)?.ends_with('Z'));
        assert!(
            substitute("{{$randomInt}}", &none)?
                .parse::<u32>()
                .is_ok_and(|n| n < 1000)
        );
        for _ in 0..20 {
            let number: i64 = substitute("{{$random.integer(10, 13)}}", &none)?
                .parse()
                .map_err(|_| "number".to_owned())?;
            assert!((10..13).contains(&number), "{number}");
        }
        assert!(substitute("{{$random.integer(5, 5)}}", &none).is_err());
        assert!(substitute("{{$nothing}}", &none).is_err());
        Ok(())
    }

    #[test]
    fn named_and_environment_variables_are_filled_in() -> Result<(), String> {
        let mut scope = BTreeMap::new();
        scope.insert("host".to_owned(), "a.test".to_owned());
        assert_eq!(
            substitute("https://{{ host }}/x", &scope)?,
            "https://a.test/x"
        );
        assert!(substitute("{{missing}}", &scope).is_err());
        assert!(substitute("{{open", &scope).is_err());
        assert!(substitute("{{$env.NERUVIK_SURELY_UNSET_VARIABLE}}", &scope).is_err());
        Ok(())
    }
}
