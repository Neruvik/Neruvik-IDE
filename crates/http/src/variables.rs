use crate::clock;
use std::time::SystemTime;

/// The value of a dynamic variable such as `$uuid` or `$random.integer(1, 9)`.
///
/// # Errors
/// Returns an error for an unknown variable, missing environment entry, or invalid range.
pub fn dynamic(name: &str) -> Result<String, String> {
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
