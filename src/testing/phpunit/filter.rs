//! The regular expressions for `--filter` that choose exactly these tests.

use crate::testing::runner::Pick;

/// How long one filter may be. Windows takes about 32 KB for a whole command line and Linux 128 KB
/// for one argument, a program in a target adds to it, and PCRE compiles 64 KB at most.
const LONGEST: usize = 12_000;

/// One or more filters that together choose these tests.
///
/// A whole expression with its delimiters and anchors is used by `PHPUnit` as it is, while in a
/// bare text `#` and `@` have a meaning.
pub(super) fn filters(picks: &[Pick]) -> Vec<String> {
    let mut filters = Vec::new();
    let mut names = String::new();
    // The class whose tests are being added, in brackets after its name.
    let mut open: Option<&str> = None;
    for pick in picks {
        let (class, method) = pick.id.rsplit_once("::").unwrap_or(("", &pick.id));
        let method = name(method, pick.set.as_deref());
        if !names.is_empty() && names.len() + class.len() + method.len() > LONGEST {
            filters.push(whole(&names, open));
            names.clear();
            open = None;
        }
        if open == Some(class) {
            names.push('|');
        } else {
            if open.is_some() {
                names.push_str(")|");
            }
            names.push_str(&format!("{}::(?:", escape(class)));
            open = Some(class);
        }
        names.push_str(&method);
    }
    if !names.is_empty() {
        filters.push(whole(&names, open));
    }
    filters
}

/// `s` lets a dot be a line break and `D` keeps `$` from passing one over.
fn whole(names: &str, open: Option<&str>) -> String {
    let close = if open.is_some() { ")" } else { "" };
    format!("/^(?:{names}{close})$/sD")
}

fn name(method: &str, set: Option<&str>) -> String {
    let method = escape(method);
    match set {
        Some(set) if set.starts_with(['#', '"']) => {
            format!("{method} with data set {}", escape(set))
        }
        // A method runs with all its data sets.
        _ => format!("{method}(?: .*)?"),
    }
}

/// The text as an expression that finds only itself.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() * 2);
    for c in text.chars() {
        match c {
            // Not left to the quoting of command lines.
            '"' | '\0'..='\x1f' | '\x7f' => escaped.push_str(&format!("\\x{:02x}", c as u32)),
            c if c.is_ascii_alphanumeric() || !c.is_ascii() || matches!(c, '_' | ' ' | ':') => {
                escaped.push(c);
            }
            c => {
                escaped.push('\\');
                escaped.push(c);
            }
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(filter: &str, name: &str) -> bool {
        let inner = filter
            .strip_prefix('/')
            .and_then(|filter| filter.strip_suffix("$/sD"))
            .expect("delimiters");
        let inner = format!(r"{}\z", inner.replace("\\/", "/"));
        regex::Regex::new(&format!("(?s){inner}"))
            .expect("a regular expression")
            .is_match(name)
    }

    fn set(id: &str, set: &str) -> Pick {
        Pick {
            set: Some(set.into()),
            ..Pick::whole(id)
        }
    }

    #[test]
    fn a_method_has_its_data_sets_and_nothing_else() {
        let filters = filters(&[Pick::whole(r"App\Unit\CalcTest::testAdd")]);
        let [filter] = filters.as_slice() else {
            panic!("{filters:?}");
        };
        for name in [
            r"App\Unit\CalcTest::testAdd",
            r"App\Unit\CalcTest::testAdd with data set #0",
            "App\\Unit\\CalcTest::testAdd with data set \"new\nline\"",
        ] {
            assert!(matches(filter, name), "{name}");
        }
        for name in [
            r"App\Unit\CalcTest::testAddMore",
            r"App\Unit\CalcTest::testadd",
            r"App\Other\CalcTest::testAdd",
            r"Big\App\Unit\CalcTest::testAdd",
            "App\\Unit\\CalcTest::testAdd\n",
        ] {
            assert!(!matches(filter, name), "{name}");
        }
    }

    #[test]
    fn a_data_set_is_found_by_its_exact_name() {
        for name in [
            "#1",
            "\"named\"",
            "\"with \"quote\" and 'single'\"",
            "\"zażółć #1 @x\"",
            "\"new\nline\ttab\"",
            "\"a.*b (x) [y] | /z/ {2} $ ^ + ? % `\"",
            "\"back\\slash\"",
        ] {
            let filters = filters(&[set("T::testA", name)]);
            let filter = &filters[0];
            assert!(!filter.contains(['"', '\n', '\t']), "{filter}");
            assert!(
                matches(filter, &format!("T::testA with data set {name}")),
                "{filter}"
            );
            assert!(!matches(filter, "T::testA"), "{filter}");
            assert!(!matches(filter, &format!("T::testA with data set {name}0")));
        }
    }

    #[test]
    fn many_tests_become_several_filters() {
        let picks: Vec<_> = (0..5000)
            .map(|index| {
                let class = index / 7;
                Pick::whole(format!(
                    r"App\Tests\Some\LongName{class}Test::testThing{index}"
                ))
            })
            .collect();
        let filters = filters(&picks);
        assert!(filters.len() > 5, "{}", filters.len());
        assert!(filters.iter().all(|filter| filter.len() < LONGEST + 200));
        let expressions: Vec<_> = filters
            .iter()
            .map(|filter| {
                let inner = &filter[1..filter.len() - "/sD".len()];
                regex::Regex::new(inner).expect("a regular expression")
            })
            .collect();
        for pick in picks.iter().step_by(97) {
            let hits = expressions.iter().filter(|it| it.is_match(&pick.id));
            assert_eq!(hits.count(), 1, "{}", pick.id);
        }
        let other = r"App\Tests\Some\LongName0Test::testThing8";
        assert!(
            !expressions.iter().any(|it| it.is_match(other)),
            "of the next class"
        );
    }
}
