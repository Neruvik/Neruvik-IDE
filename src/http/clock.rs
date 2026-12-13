//! Wall-clock text and random values without a dependency.

use std::{
    collections::hash_map::RandomState,
    hash::{BuildHasher, Hasher},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn since_epoch(time: SystemTime) -> Duration {
    time.duration_since(UNIX_EPOCH).unwrap_or_default()
}

/// Whole seconds since 1970.
pub(super) fn unix_seconds(time: SystemTime) -> u64 {
    since_epoch(time).as_secs()
}

/// The date and time of a day count and the seconds into it, as `(y, m, d, h, min, s)`.
fn civil(time: SystemTime) -> (i64, u32, u32, u32, u32, u32) {
    let total = since_epoch(time).as_secs();
    let days = i64::try_from(total / 86_400).unwrap_or(0);
    let rest = u32::try_from(total % 86_400).unwrap_or(0);
    // Howard Hinnant's days-to-civil algorithm.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = u32::try_from(day_of_year - (153 * month_index + 2) / 5 + 1).unwrap_or(1);
    let month = u32::try_from(if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    })
    .unwrap_or(1);
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day, rest / 3600, rest % 3600 / 60, rest % 60)
}

/// `2026-12-12T09:30:00.123Z`, the form HAR files and `{{$isoTimestamp}}` use.
pub(super) fn iso8601(time: SystemTime) -> String {
    let (year, month, day, hour, minute, second) = civil(time);
    let millis = since_epoch(time).subsec_millis();
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// `20261212-093000`, for file names that sort by time.
pub(super) fn file_stamp(time: SystemTime) -> String {
    let (year, month, day, hour, minute, second) = civil(time);
    format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}")
}

/// Days since 1970 of a civil date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let shifted_month = (month + 9) % 12;
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The seconds since 1970 at the start of a civil date in UTC.
pub(super) fn seconds_of(year: i64, month: i64, day: i64) -> u64 {
    u64::try_from(days_from_civil(year, month, day) * 86_400).unwrap_or(0)
}

/// How many seconds the clock of the person is ahead of UTC at `time`. Only Unix asks the
/// system; elsewhere the clock is shown in UTC.
#[cfg(unix)]
fn utc_offset(time: SystemTime) -> i64 {
    let seconds = i64::try_from(since_epoch(time).as_secs()).unwrap_or(0);
    let stamp: libc::time_t = seconds;
    // SAFETY: an all-zero `tm` is a valid value, and `localtime_r` only writes through the
    // pointer to it, reading the stamp it is given by reference.
    let mut parts: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are to live locals, and `localtime_r` keeps no reference.
    let found = unsafe { libc::localtime_r(&raw const stamp, &raw mut parts) };
    if found.is_null() { 0 } else { parts.tm_gmtoff }
}

#[cfg(not(unix))]
fn utc_offset(_: SystemTime) -> i64 {
    0
}

/// The date and time at `time` on the clock of the person.
pub(super) fn local_civil(time: SystemTime) -> (i64, u32, u32, u32, u32, u32) {
    let offset = utc_offset(time);
    let shifted = if offset >= 0 {
        time + Duration::from_secs(offset.unsigned_abs())
    } else {
        time - Duration::from_secs(offset.unsigned_abs())
    };
    civil(shifted)
}

/// The seconds since 1970 of an HTTP date such as `Sat, 12 Dec 2026 10:28:42 GMT` (also the
/// `12-Dec-26` form old servers send in `Set-Cookie`).
pub(super) fn parse_http_date(text: &str) -> Option<u64> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c == ',' || c == '-')
        .filter(|word| !word.is_empty())
        .collect();
    let ([_, day, month, year, time, ..] | [day, month, year, time, ..]) = words.as_slice() else {
        return None;
    };
    let day: i64 = day.parse().ok()?;
    let month = i64::try_from(
        MONTHS
            .iter()
            .position(|name| month.to_ascii_lowercase().starts_with(name))?,
    )
    .ok()?
        + 1;
    let mut year: i64 = year.parse().ok()?;
    if year < 70 {
        year += 2000;
    } else if year < 100 {
        year += 1900;
    }
    let mut clock = time.split(':').map(|part| part.parse::<i64>().ok());
    let (hour, minute, second) = (clock.next()??, clock.next()??, clock.next().flatten()?);
    let seconds = days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second;
    u64::try_from(seconds).ok()
}

/// A random number; not for secrets.
pub(super) fn random_u64() -> u64 {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u128(since_epoch(SystemTime::now()).as_nanos());
    hasher.finish()
}

/// A random version 4 UUID.
pub(super) fn uuid() -> String {
    let mut bytes = [0_u8; 16];
    bytes[..8].copy_from_slice(&random_u64().to_le_bytes());
    bytes[8..].copy_from_slice(&random_u64().to_le_bytes());
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_formatted_in_utc() {
        let time = UNIX_EPOCH + Duration::from_millis(1_800_000_000_123);
        assert_eq!(iso8601(time), "2027-01-15T08:00:00.123Z");
        assert_eq!(file_stamp(UNIX_EPOCH), "19700101-000000");
        // A leap day.
        let leap = UNIX_EPOCH + Duration::from_hours(474_768);
        assert_eq!(iso8601(leap), "2024-02-29T00:00:00.000Z");
    }

    #[test]
    fn http_dates_are_read_in_both_forms() {
        let date = Some(1_800_000_000);
        assert_eq!(parse_http_date("Fri, 15 Jan 2027 08:00:00 GMT"), date);
        assert_eq!(parse_http_date("Friday, 15-Jan-27 08:00:00 GMT"), date);
        assert_eq!(parse_http_date("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(parse_http_date("soon"), None);
    }

    #[test]
    fn uuids_have_the_version_and_variant_bits() {
        let id = uuid();
        assert_eq!(id.len(), 36);
        assert_eq!(id.as_bytes()[14], b'4');
        assert!(
            matches!(id.as_bytes()[19], b'8' | b'9' | b'a' | b'b'),
            "{id}"
        );
        assert_ne!(id, uuid());
    }
}
