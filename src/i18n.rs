//! Interface language: the locale choice, plural forms and the checks that keep the
//! translation files complete.
//!
//! Texts live in `locales/*.yml` (rust-i18n format version 2), one file per area, with
//! every key carrying both an `en` and a `pl` value. English is the fallback.
use serde::{Deserialize, Serialize};

/// The language the user picked in Preferences.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum Language {
    /// Follow the operating system: Polish when it is set to Polish, English otherwise.
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "pl")]
    Polish,
}

impl Language {
    pub const ALL: [Self; 3] = [Self::System, Self::English, Self::Polish];

    /// The rust-i18n locale this choice resolves to.
    pub fn locale(self) -> &'static str {
        match self {
            Self::System => system_locale(sys_locale::get_locale().as_deref()),
            Self::English => "en",
            Self::Polish => "pl",
        }
    }

    /// The name shown in the language picker. Language names stay in their own
    /// language, so they are not translated.
    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::System => t!("prefs.language.system"),
            Self::English => "English".into(),
            Self::Polish => "Polski".into(),
        }
    }
}

/// Switch the interface language. egui redraws every frame, so the next frame is in
/// the new language.
pub fn apply(language: Language) {
    rust_i18n::set_locale(language.locale());
}

/// The language name to put in a prompt so the model answers in the interface
/// language.
pub fn answer_language() -> &'static str {
    answer_language_in(&rust_i18n::locale())
}

fn answer_language_in(locale: &str) -> &'static str {
    if locale == "pl" { "Polish" } else { "English" }
}

/// Polish for a `pl` system locale such as `pl-PL` or `pl_PL.UTF-8`, English for
/// anything else or none.
fn system_locale(tag: Option<&str>) -> &'static str {
    let primary = tag
        .and_then(|tag| tag.split(['-', '_', '.']).next())
        .unwrap_or_default();
    if primary.eq_ignore_ascii_case("pl") {
        "pl"
    } else {
        "en"
    }
}

/// The plural form a count takes in a locale. Polish has three: 1 plik, 2 pliki,
/// 5 plików; English uses `one` and `many`.
fn plural_form(locale: &str, n: u64) -> &'static str {
    if n == 1 {
        return "one";
    }
    if locale == "pl" && matches!(n % 10, 2..=4) && !matches!(n % 100, 12..=14) {
        return "few";
    }
    "many"
}

/// The text for `n` things: looks up `key.one`, `key.few` or `key.many` and fills
/// `%{n}` in it.
pub fn plural(key: &str, n: impl TryInto<u64> + std::fmt::Display + Copy) -> String {
    plural_in(&rust_i18n::locale(), key, n)
}

pub(crate) fn plural_in(
    locale: &str,
    key: &str,
    n: impl TryInto<u64> + std::fmt::Display + Copy,
) -> String {
    let form = plural_form(locale, n.try_into().unwrap_or(u64::MAX));
    t!(format!("{key}.{form}"), locale = locale, n = n).into_owned()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_answer_language_follows_the_locale() {
        assert_eq!(answer_language_in("en"), "English");
        assert_eq!(answer_language_in("pl"), "Polish");
        assert_eq!(answer_language_in("de"), "English");
    }

    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs;
    use std::path::Path;

    /// Every key of every locale file with its `en` and `pl` values.
    fn entries() -> BTreeMap<String, BTreeMap<String, String>> {
        let mut entries = BTreeMap::new();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("locales");
        for file in fs::read_dir(dir).expect("locales directory") {
            let path = file.expect("locale file").path();
            let text = fs::read_to_string(&path).expect("readable locale file");
            let mut key: Option<String> = None;
            for (number, line) in text.lines().enumerate() {
                let place = format!("{}:{}", path.display(), number + 1);
                if line.trim().is_empty() || line.starts_with('#') || line == "_version: 2" {
                    continue;
                }
                if let Some(value) = line.strip_prefix("  ") {
                    let (locale, value) = value.split_once(": ").expect(&place);
                    let key = key.clone().expect(&place);
                    assert!(
                        value.len() >= 2 && value.starts_with('"') && value.ends_with('"'),
                        "{place}: quote every value"
                    );
                    let value = value[1..value.len() - 1].to_owned();
                    let values: &mut BTreeMap<String, String> =
                        entries.entry(key.clone()).or_default();
                    assert!(
                        values.insert(locale.to_owned(), value).is_none(),
                        "{place}: {key} has two {locale} values"
                    );
                } else {
                    let name = line.strip_suffix(':').expect(&place).to_owned();
                    assert!(
                        !entries.contains_key(&name),
                        "{place}: {name} is defined twice"
                    );
                    key = Some(name);
                }
            }
        }
        entries
    }

    fn placeholders(text: &str) -> BTreeSet<&str> {
        text.split("%{")
            .skip(1)
            .filter_map(|rest| rest.split_once('}').map(|(name, _)| name))
            .collect()
    }

    #[test]
    fn every_key_has_english_and_polish_with_the_same_placeholders() {
        for (key, values) in entries() {
            let locales: Vec<_> = values.keys().map(String::as_str).collect();
            assert_eq!(locales, ["en", "pl"], "{key}");
            assert_eq!(
                placeholders(&values["en"]),
                placeholders(&values["pl"]),
                "{key}: placeholders differ"
            );
        }
    }

    #[test]
    fn plural_keys_have_all_three_forms() {
        let keys: BTreeSet<String> = entries().into_keys().collect();
        for key in &keys {
            for form in ["one", "few", "many"] {
                if let Some(base) = key.strip_suffix(&format!(".{form}")) {
                    for other in ["one", "few", "many"] {
                        assert!(keys.contains(&format!("{base}.{other}")), "{base}.{other}");
                    }
                }
            }
        }
    }

    /// Labels have a capital letter at the start and in names, such as "Open file".
    #[test]
    fn english_labels_are_in_sentence_case() {
        const NAMES: [&str; 39] = [
            "Agent",
            "Cargo",
            "Claude",
            "Client",
            "Code",
            "Codex",
            "Compose",
            "Container",
            "Default",
            "Digest",
            "Docker",
            "Elasticsearch",
            "Enter",
            "Explorer",
            "Git",
            "GitHub",
            "GitLab",
            "Go",
            "Graphite",
            "Linux",
            "Make",
            "Makefile",
            "Markdown",
            "Neruvik",
            "Node",
            "Postman",
            "Python",
            "Query",
            "Request",
            "Response",
            "Run",
            "Rust",
            "Settings",
            "Studio",
            "Symfony",
            "Target",
            "Usages",
            "Windows",
            "Xdebug",
        ];
        // The keys of a keyboard, and names that programs give.
        let other =
            |key: &str| key.starts_with("prefs.shortcut_keys.") || key.starts_with("workspace.");
        let mut found = Vec::new();
        for (key, texts) in entries() {
            let text = &texts["en"];
            let words: Vec<&str> = text.split(' ').collect();
            if other(&key) || text.ends_with('.') || words.len() > 7 {
                continue;
            }
            for pair in words.windows(2) {
                let word = pair[1].trim_end_matches(|c: char| !c.is_alphanumeric());
                let mut letters = word.chars();
                let capital = letters.next().is_some_and(char::is_uppercase)
                    && word.len() > 1
                    && letters.all(char::is_lowercase);
                // A new part starts after a sign, as in "Trace · Calls".
                let starts = pair[0].ends_with(|c: char| !c.is_alphanumeric() && c != ')');
                if capital && !starts && !NAMES.contains(&word) {
                    found.push(format!("{key}: {text}"));
                }
            }
        }
        assert!(found.is_empty(), "{found:#?}");
    }

    /// Every literal key passed to `t!` or `plural` in the source exists.
    #[test]
    fn keys_used_in_the_source_exist() {
        let keys: BTreeSet<String> = entries().into_keys().collect();
        let call = regex::Regex::new(r#"\b(t!|plural)\(\s*"([^"]+)""#).expect("regex");
        let mut missing = Vec::new();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut stack = vec![root.join("src"), root.join("crates")];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(dir).expect("source directory") {
                let path = entry.expect("source entry").path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let text = fs::read_to_string(&path).expect("source file");
                for found in call.captures_iter(&text) {
                    let key = &found[2];
                    let exists = if &found[1] == "plural" {
                        keys.contains(&format!("{key}.one"))
                    } else {
                        keys.contains(key)
                    };
                    if !exists {
                        missing.push(format!("{}: {key}", path.display()));
                    }
                }
            }
        }
        assert!(missing.is_empty(), "missing keys:\n{}", missing.join("\n"));
    }

    /// User-visible text belongs in `locales/`: a string literal with Polish letters
    /// outside tests and comments is almost always an untranslated text.
    #[test]
    fn no_polish_text_in_source_literals() {
        let literal = regex::Regex::new(r#""(?:[^"\\]|\\.)*[ąćęłńóśźżĄĆĘŁŃÓŚŹŻ](?:[^"\\]|\\.)*""#)
            .expect("regex");
        let mut found = Vec::new();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut stack = vec![root.join("src"), root.join("crates")];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(dir).expect("source directory") {
                let path = entry.expect("source entry").path();
                if path.is_dir() {
                    if !path.ends_with("upstream") {
                        stack.push(path);
                    }
                    continue;
                }
                let text = fs::read_to_string(&path).expect("source file");
                let code = text.split("#[cfg(test)]").next().unwrap_or_default();
                for (number, line) in code.lines().enumerate() {
                    if !line.trim_start().starts_with("//") && literal.is_match(line) {
                        found.push(format!(
                            "{}:{}: {}",
                            path.display(),
                            number + 1,
                            line.trim()
                        ));
                    }
                }
            }
        }
        assert!(
            found.is_empty(),
            "move these texts to locales/*.yml and use t!:\n{}",
            found.join("\n")
        );
    }

    #[test]
    fn polish_plurals_follow_the_last_digits() {
        let forms: Vec<_> = [1, 2, 4, 5, 11, 12, 14, 21, 22, 25, 102, 112]
            .map(|n| plural_form("pl", n))
            .into();
        assert_eq!(
            forms,
            [
                "one", "few", "few", "many", "many", "many", "many", "many", "few", "many", "few",
                "many"
            ]
        );
        assert_eq!(plural_form("en", 1), "one");
        assert_eq!(plural_form("en", 3), "many");
        assert_eq!(plural_form("en", 0), "many");
    }

    #[test]
    fn plural_fills_the_count() {
        assert_eq!(plural_in("pl", "common.files", 3), "3 pliki");
        assert_eq!(plural_in("pl", "common.files", 5), "5 plików");
        assert_eq!(plural_in("pl", "common.files", 12), "12 plików");
        assert_eq!(plural_in("pl", "common.files", 22), "22 pliki");
        assert_eq!(plural_in("en", "common.files", 1), "1 file");
        assert_eq!(plural_in("en", "common.files", 2), "2 files");
    }

    #[test]
    fn system_locale_is_polish_only_for_polish() {
        assert_eq!(system_locale(Some("pl-PL")), "pl");
        assert_eq!(system_locale(Some("pl_PL.UTF-8")), "pl");
        assert_eq!(system_locale(Some("PL")), "pl");
        assert_eq!(system_locale(Some("en-US")), "en");
        assert_eq!(system_locale(Some("plx")), "en");
        assert_eq!(system_locale(None), "en");
    }

    #[test]
    fn missing_language_in_saved_preferences_means_system() {
        let language: Language = serde_json::from_str("\"pl\"").expect("pl");
        assert_eq!(language, Language::Polish);
        assert_eq!(Language::default(), Language::System);
    }
}
