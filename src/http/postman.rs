//! A Postman collection (v2.0 and v2.1) as a `.http` file: folders become separators,
//! collection variables become file variables.
//!
//! Nothing here touches the editor or the network, so the module can move into a plugin.

use super::curl::BOUNDARY;
use serde_json::Value;

/// A converted collection: the name for the file and its text.
#[derive(Debug, PartialEq, Eq)]
pub struct Converted {
    pub name: String,
    pub text: String,
    /// How many requests the collection had.
    pub requests: usize,
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn enabled(entry: &Value) -> bool {
    !entry["disabled"].as_bool().unwrap_or(false)
}

/// Postman's dynamic variables under the names a `.http` file knows.
fn variables(text: &str) -> String {
    text.replace("{{$guid}}", "{{$uuid}}")
        .replace("{{$randomUUID}}", "{{$uuid}}")
}

/// The URL of a request: a string, or an object with a `raw` text.
fn url(request: &Value) -> String {
    let url = &request["url"];
    if let Some(raw) = url.as_str() {
        return variables(raw);
    }
    if let Some(raw) = url["raw"].as_str() {
        return variables(raw);
    }
    let host = url["host"]
        .as_array()
        .map_or_default(|parts| parts.iter().map(text).collect::<Vec<_>>().join("."));
    let path = url["path"]
        .as_array()
        .map_or_default(|parts| parts.iter().map(text).collect::<Vec<_>>().join("/"));
    let protocol = url["protocol"].as_str().unwrap_or("https");
    variables(&format!("{protocol}://{host}/{path}"))
}

/// The `key`/`value` entries of an array such as `header` or `urlencoded`.
fn pairs(list: &Value) -> Vec<(String, String)> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter(|entry| enabled(entry))
        .map(|entry| {
            (
                variables(text(&entry["key"])),
                variables(text(&entry["value"])),
            )
        })
        .collect()
}

/// The value of `key` in the `auth` entries (`[{key, value}]`).
fn auth_value(auth: &Value, kind: &str, key: &str) -> String {
    auth[kind]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["key"] == key)
        .map_or_default(|entry| variables(text(&entry["value"])))
}

/// The header that an `auth` object stands for.
fn auth_header(auth: &Value) -> Option<(String, String)> {
    match auth["type"].as_str()? {
        "bearer" => Some((
            "Authorization".into(),
            format!("Bearer {}", auth_value(auth, "bearer", "token")),
        )),
        "basic" => Some((
            "Authorization".into(),
            format!(
                "Basic {} {}",
                auth_value(auth, "basic", "username"),
                auth_value(auth, "basic", "password")
            ),
        )),
        "digest" => Some((
            "Authorization".into(),
            format!(
                "Digest {} {}",
                auth_value(auth, "digest", "username"),
                auth_value(auth, "digest", "password")
            ),
        )),
        "apikey" => {
            let name = auth_value(auth, "apikey", "key");
            let value = auth_value(auth, "apikey", "value");
            (auth_value(auth, "apikey", "in") != "query" && !name.is_empty())
                .then_some((name, value))
        }
        _ => None,
    }
}

/// The body lines of a request and the header it needs, when it has a body.
fn body(request: &Value) -> (Vec<String>, Option<(String, String)>) {
    let body = &request["body"];
    let json = |kind: &str| Some(("Content-Type".to_owned(), kind.to_owned()));
    match body["mode"].as_str() {
        Some("raw") => {
            let language = body["options"]["raw"]["language"]
                .as_str()
                .unwrap_or("text");
            let kind = match language {
                "json" => json("application/json"),
                "xml" => json("application/xml"),
                "html" => json("text/html"),
                _ => None,
            };
            let lines = variables(text(&body["raw"]))
                .lines()
                .map(str::to_owned)
                .collect();
            (lines, kind)
        }
        Some("urlencoded") => {
            let fields: Vec<String> = pairs(&body["urlencoded"])
                .into_iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect();
            (
                vec![fields.join("&")],
                json("application/x-www-form-urlencoded"),
            )
        }
        Some("formdata") => {
            let mut lines = Vec::new();
            for field in body["formdata"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|f| enabled(f))
            {
                let name = variables(text(&field["key"]));
                lines.push(format!("--{BOUNDARY}"));
                if field["type"] == "file" {
                    let source = text(&field["src"]);
                    let file = source.rsplit(['/', '\\']).next().unwrap_or(source);
                    lines.push(format!(
                        "Content-Disposition: form-data; name=\"{name}\"; filename=\"{file}\""
                    ));
                    if let Some(kind) = field["contentType"].as_str() {
                        lines.push(format!("Content-Type: {kind}"));
                    }
                    lines.push(String::new());
                    lines.push(format!("< {source}"));
                } else {
                    lines.push(format!("Content-Disposition: form-data; name=\"{name}\""));
                    if let Some(kind) = field["contentType"].as_str() {
                        lines.push(format!("Content-Type: {kind}"));
                    }
                    lines.push(String::new());
                    lines.push(variables(text(&field["value"])));
                }
            }
            lines.push(format!("--{BOUNDARY}--"));
            (
                lines,
                json(&format!("multipart/form-data; boundary={BOUNDARY}")),
            )
        }
        Some("file") => {
            let source = text(&body["file"]["src"]);
            (vec![format!("< {source}")], None)
        }
        Some("graphql") => {
            let graphql = &body["graphql"];
            let variables: Value =
                serde_json::from_str(text(&graphql["variables"])).unwrap_or(Value::Null);
            let mut payload = serde_json::json!({"query": text(&graphql["query"])});
            if !variables.is_null() {
                payload["variables"] = variables;
            }
            (
                vec![serde_json::to_string_pretty(&payload).unwrap_or_default()],
                json("application/json"),
            )
        }
        _ => (Vec::new(), None),
    }
}

struct Writer {
    out: Vec<String>,
    requests: usize,
}

impl Writer {
    /// Writes the items of a folder; `path` is the names of the folders above them and
    /// `auth` the authorization they inherit.
    fn items(&mut self, items: &Value, path: &[String], auth: Option<&Value>) {
        for item in items.as_array().into_iter().flatten() {
            let name = text(&item["name"]).to_owned();
            let mut inner = path.to_vec();
            inner.push(name);
            if item["item"].is_array() {
                self.out.push(format!("# ── {} ──", inner.join(" / ")));
                self.out.push(String::new());
                let own = item.get("auth").filter(|auth| auth.is_object());
                self.items(&item["item"], &inner, own.or(auth));
            } else if item["request"].is_object() {
                self.request(&inner.join(" / "), &item["request"], auth);
            }
        }
    }

    fn request(&mut self, name: &str, request: &Value, inherited: Option<&Value>) {
        self.requests += 1;
        let method = request["method"]
            .as_str()
            .unwrap_or("GET")
            .to_ascii_uppercase();
        let mut headers = pairs(&request["header"]);
        let auth = request
            .get("auth")
            .filter(|auth| auth.is_object())
            .or(inherited);
        if let Some(header) = auth.and_then(auth_header)
            && !headers
                .iter()
                .any(|(key, _)| key.eq_ignore_ascii_case(&header.0))
        {
            headers.push(header);
        }
        let (lines, content_type) = body(request);
        if let Some(header) = content_type
            && !headers
                .iter()
                .any(|(key, _)| key.eq_ignore_ascii_case(&header.0))
        {
            headers.push(header);
        }
        self.out.push(format!("### {name}"));
        for line in text(&request["description"]).lines().take(3) {
            self.out.push(format!("# {line}"));
        }
        self.out.push(format!("{method} {}", url(request)));
        self.out.extend(
            headers
                .into_iter()
                .map(|(key, value)| format!("{key}: {value}")),
        );
        if !lines.is_empty() {
            self.out.push(String::new());
            self.out.extend(lines);
        }
        self.out.push(String::new());
    }
}

/// Converts the text of a Postman collection.
///
/// # Errors
///
/// Fails when the text is not JSON or is not a collection.
pub fn convert(json: &str) -> Result<Converted, String> {
    let collection: Value =
        serde_json::from_str(json).map_err(|e| t!("http.postman.json", error = e).into_owned())?;
    if !collection["item"].is_array() {
        return Err(t!("http.postman.not_collection").into_owned());
    }
    let name = collection["info"]["name"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("collection")
        .to_owned();
    let mut writer = Writer {
        out: vec![format!("# {name}"), String::new()],
        requests: 0,
    };
    let defined: Vec<(String, String)> = collection["variable"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| enabled(entry))
        .map(|entry| {
            (
                text(&entry["key"]).to_owned(),
                variables(text(&entry["value"])),
            )
        })
        .filter(|(key, _)| !key.is_empty())
        .collect();
    for (key, value) in &defined {
        writer.out.push(format!("@{key} = {value}"));
    }
    if !defined.is_empty() {
        writer.out.push(String::new());
    }
    let auth = collection.get("auth").filter(|auth| auth.is_object());
    writer.items(&collection["item"], &[], auth);
    while writer.out.last().is_some_and(String::is_empty) {
        writer.out.pop();
    }
    writer.out.push(String::new());
    Ok(Converted {
        name,
        text: writer.out.join("\n"),
        requests: writer.requests,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLLECTION: &str = r#"{
      "info": {"name": "Kern API", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
      "variable": [{"key": "base_url", "value": "http://localhost:8080"}, {"key": "off", "value": "x", "disabled": true}],
      "auth": {"type": "bearer", "bearer": [{"key": "token", "value": "{{token}}"}]},
      "item": [
        {"name": "Projects", "item": [
          {"name": "List", "request": {"method": "GET", "header": [{"key": "Accept", "value": "application/json"}, {"key": "X-Off", "value": "1", "disabled": true}], "url": {"raw": "{{base_url}}/api/projects?limit=2"}}},
          {"name": "Create", "request": {"method": "POST", "url": "{{base_url}}/api/projects",
            "body": {"mode": "raw", "raw": "{\n  \"id\": \"{{$guid}}\"\n}", "options": {"raw": {"language": "json"}}}}}
        ]},
        {"name": "Login", "request": {"method": "POST", "auth": {"type": "basic", "basic": [{"key": "username", "value": "ada"}, {"key": "password", "value": "pw"}]},
          "url": {"raw": "{{base_url}}/login"},
          "body": {"mode": "urlencoded", "urlencoded": [{"key": "grant", "value": "password"}, {"key": "skip", "value": "1", "disabled": true}, {"key": "scope", "value": "all"}]}}},
        {"name": "Upload", "request": {"method": "POST", "url": {"raw": "{{base_url}}/up"},
          "body": {"mode": "formdata", "formdata": [{"key": "title", "value": "Hello", "type": "text"}, {"key": "file", "type": "file", "src": "./data/report.pdf"}]}}}
      ]}"#;

    #[test]
    fn folders_become_separators_and_variables_become_file_variables() {
        let converted = convert(COLLECTION).unwrap();
        assert_eq!(converted.name, "Kern API");
        assert_eq!(converted.requests, 4);
        let text = converted.text;
        assert!(text.starts_with("# Kern API\n\n@base_url = http://localhost:8080\n\n# ── Projects ──\n\n### Projects / List\nGET {{base_url}}/api/projects?limit=2\nAccept: application/json\nAuthorization: Bearer {{token}}\n"), "{text}");
        assert!(!text.contains("@off") && !text.contains("X-Off"), "{text}");
        assert!(text.contains("### Projects / Create\nPOST {{base_url}}/api/projects\nAuthorization: Bearer {{token}}\nContent-Type: application/json\n\n{\n  \"id\": \"{{$uuid}}\"\n}\n"), "{text}");
    }

    #[test]
    fn request_auth_and_body_modes_are_converted() {
        let text = convert(COLLECTION).unwrap().text;
        assert!(text.contains("### Login\nPOST {{base_url}}/login\nAuthorization: Basic ada pw\nContent-Type: application/x-www-form-urlencoded\n\ngrant=password&scope=all\n"), "{text}");
        assert!(text.contains("Content-Type: multipart/form-data; boundary=NeruvikFormBoundary\n\n--NeruvikFormBoundary\nContent-Disposition: form-data; name=\"title\"\n\nHello\n--NeruvikFormBoundary\nContent-Disposition: form-data; name=\"file\"; filename=\"report.pdf\"\n\n< ./data/report.pdf\n--NeruvikFormBoundary--\n"), "{text}");
    }

    #[test]
    fn the_converted_file_is_a_file_the_client_can_read() {
        let text = convert(COLLECTION).unwrap().text;
        let names: Vec<String> = super::super::summaries(&text)
            .into_iter()
            .map(|summary| summary.name)
            .collect();
        assert_eq!(
            names,
            ["Projects / List", "Projects / Create", "Login", "Upload"]
        );
    }

    #[test]
    fn anything_that_is_not_a_collection_is_refused() {
        assert!(convert("{").is_err());
        assert!(convert("{\"hello\": 1}").is_err());
    }
}
