//! Language server requests and text edits for document formatting.

use crate::{App, Document, editing, language::Range, name};
use serde_json::{Value, json};

/// The parameters of a formatting request, with the editor's indentation.
pub(super) fn format_params(uri: &url::Url, indent: usize, tab: &Document) -> Value {
    let tabs = tab.text.contains("\n\t") || tab.relative.ends_with("Makefile");
    json!({
        "textDocument": {"uri": uri},
        "options": {"tabSize": indent, "insertSpaces": !tabs, "trimTrailingWhitespace": true,
                    "insertFinalNewline": true, "trimFinalNewlines": true},
    })
}

/// A formatting reply as edits Neruvik can apply.
fn text_edits(result: &Value) -> Result<Vec<(Range, String)>, String> {
    if result.is_null() {
        return Ok(Vec::new());
    }
    result
        .as_array()
        .ok_or_else(|| t!("code_actions.error.invalid_result").into_owned())?
        .iter()
        .map(|edit| {
            let range = serde_json::from_value(edit["range"].clone()).map_err(|error| {
                t!("code_actions.error.invalid_range", error = error).into_owned()
            })?;
            let text = edit["newText"]
                .as_str()
                .ok_or_else(|| t!("code_actions.error.missing_text").into_owned())?;
            Ok((range, text.to_owned()))
        })
        .collect()
}

/// A formatter that runs inside Neruvik, for files that have no language server.
pub(crate) type LocalFormatter = fn(&str) -> String;

/// The built-in formatter for a file, if a feature ships one; add new ones here.
pub(crate) fn local_formatter(path: &std::path::Path) -> Option<LocalFormatter> {
    crate::http::is_http_file(path).then_some(crate::http::format_document as LocalFormatter)
}

impl App {
    /// Formats the tab with its built-in formatter. False when the file has none, so the
    /// language server should be asked instead.
    pub(super) fn format_locally(&mut self, index: usize) -> bool {
        let Some(format) = local_formatter(&self.tabs[index].relative) else {
            return false;
        };
        let text = format(&self.tabs[index].text);
        if text != self.tabs[index].text {
            self.apply_formatted_text(index, text);
        }
        self.status = t!(
            "code_actions.status.formatted",
            name = name(&self.tabs[index].relative)
        )
        .into_owned();
        true
    }

    /// Send formatting to the tab's running server and return the sender key and request ID.
    pub(super) fn request_save_formatting(
        &mut self,
        index: usize,
    ) -> std::io::Result<Option<(String, u64)>> {
        let Some((lang, key)) = self.ready_server(index) else {
            return Ok(None);
        };
        let Some(workspace) = &self.workspace else {
            return Ok(None);
        };
        let tab = &self.tabs[index];
        let Some(client) = self.clients.get_mut(&key) else {
            return Ok(None);
        };
        let provider = &client.capabilities["documentFormattingProvider"];
        if !provider.as_bool().unwrap_or(provider.is_object()) {
            return Ok(None);
        }
        let uri = client.sync(&workspace.root().join(&tab.relative), lang, &tab.text)?;
        let params = format_params(&uri, self.preferences.indent, tab);
        let id = self.next_id;
        self.next_id += 1;
        client.send(json!({"id": id, "method": "textDocument/formatting", "params": params}))?;
        Ok(Some((key, id)))
    }

    pub(super) fn formatted(&mut self, result: &Value) {
        if let Some(index) = self.active {
            match self.formatting_text(index, result) {
                Ok(text) => {
                    if let Some(text) = text {
                        self.apply_formatted_text(index, text);
                    }
                    self.status = t!(
                        "code_actions.status.formatted",
                        name = name(&self.tabs[index].relative)
                    )
                    .into_owned();
                }
                Err(error) => {
                    self.status =
                        t!("code_actions.status.format_failed", error = error).into_owned();
                }
            }
        }
    }

    /// Compute the formatted text without editing the buffer or saving to disk.
    pub(super) fn formatting_text(
        &self,
        index: usize,
        result: &Value,
    ) -> Result<Option<String>, String> {
        let edits = text_edits(result)?;
        if edits.is_empty() {
            return Ok(None);
        }
        let current = &self.tabs[index].text;
        let text = editing::apply_edits(current, &edits)?;
        Ok((text != *current).then_some(text))
    }

    pub(super) fn apply_formatted_text(&mut self, index: usize, text: String) {
        let tab = &mut self.tabs[index];
        tab.text = text;
        tab.changes += 1;
        tab.view.highlight = None;
        tab.view.cursor = tab.view.cursor.min(tab.text.chars().count());
        if self.active == Some(index) {
            tab.formatted_cursor = Some(tab.view.cursor);
            self.reset_suggestions();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::text_edits;
    use crate::editing;
    use serde_json::json;

    #[test]
    fn formatting_edits_apply_to_the_text() -> Result<(), String> {
        let result = json!([
            {"range":{"start":{"line":0,"character":6},"end":{"line":0,"character":6}},"newText":" "},
            {"range":{"start":{"line":0,"character":7},"end":{"line":0,"character":9}},"newText":" "}
        ]);
        let text = editing::apply_edits("fn a(){  }", &text_edits(&result)?)?;
        assert_eq!(text, "fn a() { }");
        Ok(())
    }
}
