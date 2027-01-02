//! One translation catalog for the IDE and its backends.
use rust_i18n::t;

rust_i18n::i18n!("../../locales", fallback = "en");

/// The plural form a count takes in a locale. Polish has three: 1 plik, 2 pliki,
/// 5 plików; English uses `one` and `many`.
pub fn plural_form(locale: &str, n: u64) -> &'static str {
    if n == 1 {
        return "one";
    }
    if locale == "pl" && matches!(n % 10, 2..=4) && !matches!(n % 100, 12..=14) {
        return "few";
    }
    "many"
}

/// The text for `n` things in a locale: looks up `key.one`, `key.few` or `key.many` and fills
/// `%{n}` in it.
pub fn plural_in(
    locale: &str,
    key: &str,
    n: impl TryInto<u64> + std::fmt::Display + Copy,
) -> String {
    let form = plural_form(locale, n.try_into().unwrap_or(u64::MAX));
    t!(format!("{key}.{form}"), locale = locale, n = n).into_owned()
}
