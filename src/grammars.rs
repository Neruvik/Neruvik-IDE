//! Syntax grammars that are loaded on first use, so the bundled ones stay untouched.
//!
//! A feature that owns a file type ships its grammar and lists it in [`GRAMMARS`]; the
//! editor picks the set by the file's extension.

use std::{path::Path, sync::OnceLock};
use syntect::parsing::{SyntaxDefinition, SyntaxReference, SyntaxSet, SyntaxSetBuilder};

/// A `.sublime-syntax` grammar for some file extensions.
pub(crate) struct Grammar {
    extensions: &'static [&'static str],
    source: &'static str,
    /// Whether the grammar embeds others, so that the bundled ones are in its set too.
    embeds: bool,
    set: OnceLock<SyntaxSet>,
}

impl Grammar {
    pub(crate) const fn new(extensions: &'static [&'static str], source: &'static str) -> Self {
        Self {
            extensions,
            source,
            embeds: false,
            set: OnceLock::new(),
        }
    }

    /// A grammar that embeds the bundled ones, such as JavaScript inside `{% … %}`.
    pub(crate) const fn embedding(
        extensions: &'static [&'static str],
        source: &'static str,
    ) -> Self {
        Self {
            extensions,
            source,
            embeds: true,
            set: OnceLock::new(),
        }
    }

    /// The grammar alone, with plain text; built the first time it is asked for.
    pub(crate) fn set(&self) -> &SyntaxSet {
        self.set.get_or_init(|| {
            let mut builder = if self.embeds {
                SyntaxSet::load_defaults_newlines().into_builder()
            } else {
                let mut builder = SyntaxSetBuilder::new();
                builder.add_plain_text_syntax();
                builder
            };
            match SyntaxDefinition::load_from_str(self.source, true, None) {
                Ok(grammar) => builder.add(grammar),
                Err(error) => debug_assert!(false, "an embedded grammar is invalid: {error}"),
            }
            builder.build()
        })
    }

    fn matches(&self, path: &Path) -> bool {
        path.extension().is_some_and(|extension| {
            self.extensions
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
    }
}

static TOML: Grammar = Grammar::new(&["toml"], include_str!("../assets/TOML.sublime-syntax"));

/// Every grammar loaded on demand.
fn all() -> [&'static Grammar; 2] {
    [&TOML, &crate::http::GRAMMAR]
}

/// The syntax set for a file: its own grammar, or the bundled `defaults`.
pub(crate) fn set_for<'a>(defaults: &'a SyntaxSet, path: &Path) -> &'a SyntaxSet {
    all()
        .into_iter()
        .find(|grammar| grammar.matches(path))
        .map_or(defaults, Grammar::set)
}

/// The grammar named by the first word after a fence, as in `rust,ignore`.
pub(crate) fn grammar<'a>(
    defaults: &'a SyntaxSet,
    fence: &str,
) -> Option<(&'a SyntaxReference, &'a SyntaxSet)> {
    let word = fence
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '{' | ':'))
        .find(|word| !word.is_empty())?;
    let extension = match word.to_ascii_lowercase().as_str() {
        "typescript" => "ts".to_owned(),
        "csharp" => "cs".to_owned(),
        "shell" | "console" => "sh".to_owned(),
        other => other.to_owned(),
    };
    let file = format!("code.{extension}");
    let file = Path::new(&file);
    let set = set_for(defaults, file);
    let plain = set.find_syntax_plain_text();
    let syntax = Some(crate::ui::editor::syntax_for(set, file))
        .filter(|syntax| syntax.name != plain.name)
        .or_else(|| set.find_syntax_by_token(&extension))
        .filter(|syntax| syntax.name != plain.name)?;
    Some((syntax, set))
}
