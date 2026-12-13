use crate::{App, language};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use url::Url;

#[derive(Clone, Copy)]
pub(super) struct Diagnostic<'a> {
    pub value: &'a Value,
    producer: &'a str,
}

impl<'a> Diagnostic<'a> {
    pub fn new(value: &'a Value, producer: &'a str) -> Self {
        Self { value, producer }
    }

    pub fn range(self) -> Option<language::Range> {
        language::Range::deserialize(&self.value["range"]).ok()
    }

    pub fn label(self) -> String {
        let source = self.value["source"]
            .as_str()
            .filter(|source| !source.is_empty())
            .unwrap_or(self.producer);
        let message = self.value["message"].as_str().unwrap_or_default();
        match &self.value["code"] {
            Value::String(code) => format!("{source} ({code}) · {message}"),
            Value::Number(code) => format!("{source} ({code}) · {message}"),
            _ => format!("{source} · {message}"),
        }
    }
}

/// Each language server owns its list for a URI. The extension host owns one list
/// per document revision and collection, and the App presents both sets together.
#[derive(Default)]
pub(super) struct LanguageServers {
    lists: BTreeMap<Url, BTreeMap<String, Vec<Value>>>,
    /// What the features found wrong in the open file, which `lists` also holds.
    pub reported: crate::problems::Reported,
}

impl LanguageServers {
    pub fn replace(&mut self, uri: Url, server: &str, values: Vec<Value>) {
        if values.is_empty() {
            if let Some(producers) = self.lists.get_mut(&uri) {
                producers.remove(server);
                if producers.is_empty() {
                    self.lists.remove(&uri);
                }
            }
        } else {
            self.lists
                .entry(uri)
                .or_default()
                .insert(server.into(), values);
        }
    }

    pub fn clear(&mut self) {
        self.lists.clear();
        self.reported = crate::problems::Reported::default();
    }

    pub fn remove(&mut self, server: &str) {
        self.lists.retain(|_, producers| {
            producers.remove(server);
            !producers.is_empty()
        });
    }

    pub fn for_server(&self, uri: &Url, server: &str) -> &[Value] {
        self.lists
            .get(uri)
            .and_then(|producers| producers.get(server))
            .map_or(&[], Vec::as_slice)
    }

    pub fn for_uri(&self, uri: &Url) -> impl Iterator<Item = Diagnostic<'_>> {
        self.lists.get(uri).into_iter().flat_map(Self::entries)
    }

    fn iter(&self) -> impl Iterator<Item = (&Url, Diagnostic<'_>)> {
        self.lists
            .iter()
            .flat_map(|(uri, lists)| Self::entries(lists).map(move |diagnostic| (uri, diagnostic)))
    }

    fn entries(lists: &BTreeMap<String, Vec<Value>>) -> impl Iterator<Item = Diagnostic<'_>> {
        lists
            .iter()
            .flat_map(|(server, values)| values.iter().map(|value| Diagnostic::new(value, server)))
    }
}

impl App {
    pub(super) fn problem_counts(&self) -> (usize, usize) {
        let mut counts = (0, 0);
        for (_, diagnostic) in self.diagnostic_entries() {
            match diagnostic.value["severity"].as_u64() {
                Some(1) | None => counts.0 += 1,
                Some(2) => counts.1 += 1,
                _ => {}
            }
        }
        counts
    }

    pub(super) fn diagnostic_entries(&self) -> impl Iterator<Item = (&Url, Diagnostic<'_>)> {
        self.diagnostics
            .iter()
            .chain(self.extensions.diagnostics(&self.tabs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn language_servers_replace_and_clear_only_their_own_list() -> Result<(), url::ParseError> {
        let uri = Url::parse("file:///example.js")?;
        let mut diagnostics = LanguageServers::default();
        diagnostics.replace(uri.clone(), "server-a", vec![json!({"message":"replaced"})]);
        diagnostics.replace(uri.clone(), "server-b", vec![json!({"message":"kept"})]);
        diagnostics.replace(uri.clone(), "server-a", vec![json!({"message":"new"})]);
        assert_eq!(diagnostics.for_uri(&uri).count(), 2);
        assert_eq!(
            diagnostics.for_server(&uri, "server-a")[0]["message"],
            "new"
        );

        diagnostics.replace(uri.clone(), "server-a", Vec::new());
        assert_eq!(diagnostics.for_uri(&uri).count(), 1);
        assert_eq!(
            diagnostics.for_server(&uri, "server-b")[0]["message"],
            "kept"
        );

        diagnostics.remove("server-b");
        assert!(diagnostics.iter().next().is_none());
        Ok(())
    }
}
