//! How an OAuth 2.0 token is got, read from the environment files.
//!
//! The entries live under `Security.Auth` in `http-client.env.json` (or its private twin):
//!
//! ```json
//! {"dev": {"Security": {"Auth": {"example-api": {
//!   "Grant Type": "Authorization Code",
//!   "Auth URL": "https://auth.example.com/authorize",
//!   "Token URL": "https://auth.example.com/oauth/token",
//!   "Client ID": "kern-ide",
//!   "Client Secret": "{{client_secret}}",
//!   "Scope": "repo read:user",
//!   "PKCE": true
//! }}}}}
//! ```
//!
//! Environment values arrive flattened (`Security.Auth.example-api.Grant Type`), which is the
//! form this module reads. A request uses an entry as `{{$auth.token("example-api")}}`.

use std::collections::BTreeMap;

/// The prefix of every setting of every entry.
const PREFIX: &str = "Security.Auth.";

/// The names of the settings, to tell an entry's name from the setting that follows it.
const FIELDS: [&str; 17] = [
    "Type",
    "Grant Type",
    "Auth URL",
    "Token URL",
    "Device Auth URL",
    "Redirect URL",
    "Client ID",
    "Client Secret",
    "Scope",
    "PKCE",
    "Code Challenge Method",
    "Client Credentials",
    "Username",
    "Password",
    "Custom Request Parameters",
    "Refresh Token URL",
    "Audience",
];

/// The five ways to get a token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grant {
    AuthorizationCode,
    ClientCredentials,
    DeviceAuthorization,
    Implicit,
    Password,
}

impl Grant {
    fn parse(text: &str) -> Option<Self> {
        let simple: String = text
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect();
        Some(match simple.as_str() {
            "authorizationcode" => Self::AuthorizationCode,
            "clientcredentials" => Self::ClientCredentials,
            "deviceauthorization" | "devicecode" => Self::DeviceAuthorization,
            "implicit" => Self::Implicit,
            "password" => Self::Password,
            _ => return None,
        })
    }

    /// What the grant is called, as in the entry.
    pub fn name(self) -> &'static str {
        match self {
            Self::AuthorizationCode => "Authorization Code",
            Self::ClientCredentials => "Client Credentials",
            Self::DeviceAuthorization => "Device Authorization",
            Self::Implicit => "Implicit",
            Self::Password => "Password",
        }
    }
}

/// How the client proves who it is to the token endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientAuth {
    /// `Authorization: Basic base64(id:secret)`.
    Basic,
    /// `client_id` and `client_secret` in the form body.
    Body,
}

/// How the code challenge of PKCE is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Challenge {
    Sha256,
    Plain,
}

/// One entry under `Security.Auth`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub name: String,
    pub grant: Grant,
    pub auth_url: String,
    pub token_url: String,
    pub device_url: String,
    pub redirect_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub scope: String,
    pub pkce: Option<Challenge>,
    pub client_auth: ClientAuth,
    pub username: String,
    pub password: String,
    /// Extra parameters for the request to the authorization endpoint.
    pub auth_params: Vec<(String, String)>,
    /// Extra parameters for the requests to the token endpoint.
    pub token_params: Vec<(String, String)>,
}

/// Where the redirect of the browser is received unless the entry says otherwise.
pub const DEFAULT_REDIRECT: &str = "http://localhost:8765/callback";

/// The names of the entries in `values`, sorted.
pub fn names(values: &BTreeMap<String, String>) -> Vec<String> {
    let mut found: Vec<String> = values
        .keys()
        .filter_map(|key| {
            let rest = key.strip_prefix(PREFIX)?;
            FIELDS
                .iter()
                .filter_map(|field| rest.find(&format!(".{field}")))
                .min()
                .map(|at| rest[..at].to_owned())
        })
        .filter(|name| !name.is_empty())
        .collect();
    found.sort();
    found.dedup();
    found
}

/// The entry `name`, with `{{variables}}` in its values filled in by `fill`.
///
/// # Errors
///
/// Fails when there is no such entry, its grant is missing or unknown, or a URL it needs is
/// missing.
pub fn read(
    name: &str,
    values: &BTreeMap<String, String>,
    fill: &dyn Fn(&str) -> Result<String, String>,
) -> Result<Config, String> {
    let prefix = format!("{PREFIX}{name}.");
    let get = |field: &str| -> Result<String, String> {
        values
            .get(&format!("{prefix}{field}"))
            .map_or_else(|| Ok(String::new()), |text| fill(text))
    };
    if !values.keys().any(|key| key.starts_with(&prefix)) {
        return Err(t!("http.auth.error.unknown", name = name).into_owned());
    }
    let grant_text = get("Grant Type")?;
    let grant = Grant::parse(&grant_text)
        .ok_or_else(|| t!("http.auth.error.grant", name = name, grant = grant_text).into_owned())?;
    let need = |field: &str, value: String| -> Result<String, String> {
        if value.is_empty() {
            Err(t!("http.auth.error.missing", name = name, field = field).into_owned())
        } else {
            Ok(value)
        }
    };
    let token_url = need("Token URL", get("Token URL")?)?;
    let auth_url = get("Auth URL")?;
    let device_url = get("Device Auth URL")?;
    match grant {
        Grant::AuthorizationCode | Grant::Implicit => {
            need("Auth URL", auth_url.clone())?;
        }
        Grant::DeviceAuthorization => {
            need("Device Auth URL", device_url.clone())?;
        }
        Grant::ClientCredentials | Grant::Password => {}
    }
    let method = get("Code Challenge Method")?.to_lowercase();
    let wants_pkce = get("PKCE")?.eq_ignore_ascii_case("true") || !method.is_empty();
    let pkce = (grant == Grant::AuthorizationCode && wants_pkce).then(|| {
        if method == "plain" {
            Challenge::Plain
        } else {
            Challenge::Sha256
        }
    });
    let client_auth = if get("Client Credentials")?.to_lowercase().contains("body") {
        ClientAuth::Body
    } else {
        ClientAuth::Basic
    };
    let redirect = get("Redirect URL")?;
    let (mut auth_params, mut token_params) = (Vec::new(), Vec::new());
    let custom = format!("{prefix}Custom Request Parameters.");
    for (key, value) in values {
        let Some(rest) = key.strip_prefix(&custom) else {
            continue;
        };
        let value = fill(value)?;
        match rest.rsplit_once('.') {
            Some((parameter, "Auth Request")) => auth_params.push((parameter.to_owned(), value)),
            Some((parameter, "Token Request")) => token_params.push((parameter.to_owned(), value)),
            _ => {
                auth_params.push((rest.to_owned(), value.clone()));
                token_params.push((rest.to_owned(), value));
            }
        }
    }
    let audience = get("Audience")?;
    if !audience.is_empty() {
        token_params.push(("audience".into(), audience));
    }
    Ok(Config {
        name: name.to_owned(),
        grant,
        auth_url,
        token_url,
        device_url,
        redirect_url: if redirect.is_empty() {
            DEFAULT_REDIRECT.to_owned()
        } else {
            redirect
        },
        client_id: get("Client ID")?,
        client_secret: get("Client Secret")?,
        scope: get("Scope")?,
        pkce,
        client_auth,
        username: get("Username")?,
        password: get("Password")?,
        auth_params,
        token_params,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (format!("{PREFIX}{k}"), (*v).to_owned()))
            .collect()
    }

    #[expect(clippy::unnecessary_wraps, reason = "the shape `read` asks for")]
    fn same(text: &str) -> Result<String, String> {
        Ok(text.to_owned())
    }

    #[test]
    fn entries_are_found_by_name_and_read_with_their_settings() {
        let all = values(&[
            ("example-api.Grant Type", "Authorization Code"),
            ("example-api.Auth URL", "https://a/authorize"),
            ("example-api.Token URL", "https://a/token"),
            ("example-api.PKCE", "true"),
            ("example-api.Scope", "repo read:user"),
            ("example-api.Custom Request Parameters.audience", "api"),
            (
                "example-api.Custom Request Parameters.prompt.Auth Request",
                "consent",
            ),
            ("machine.Grant Type", "client credentials"),
            ("machine.Token URL", "https://a/token"),
            ("machine.Client Credentials", "in body"),
        ]);
        assert_eq!(names(&all), ["example-api", "machine"]);
        let config = read("example-api", &all, &same).unwrap();
        assert_eq!(config.grant, Grant::AuthorizationCode);
        assert_eq!(config.pkce, Some(Challenge::Sha256));
        assert_eq!(config.redirect_url, DEFAULT_REDIRECT);
        assert_eq!(config.client_auth, ClientAuth::Basic);
        assert_eq!(config.scope, "repo read:user");
        assert!(
            config
                .auth_params
                .contains(&("audience".into(), "api".into()))
        );
        assert!(
            config
                .auth_params
                .contains(&("prompt".into(), "consent".into()))
        );
        assert_eq!(config.token_params, [("audience".into(), "api".into())]);
        let machine = read("machine", &all, &same).unwrap();
        assert_eq!(
            (machine.grant, machine.client_auth),
            (Grant::ClientCredentials, ClientAuth::Body)
        );
    }

    #[test]
    fn a_missing_entry_grant_or_url_is_reported_by_name() {
        let all = values(&[
            ("a.Grant Type", "Magic"),
            ("b.Grant Type", "Implicit"),
            ("b.Token URL", "t"),
        ]);
        assert!(read("nope", &all, &same).unwrap_err().contains("nope"));
        assert!(read("a", &all, &same).is_err());
        let error = read("b", &all, &same).unwrap_err();
        assert!(error.contains("Auth URL"), "{error}");
    }

    #[test]
    fn variables_in_values_are_filled_in() {
        let all = values(&[
            ("x.Grant Type", "Password"),
            ("x.Token URL", "https://a/token"),
            ("x.Client Secret", "{{s}}"),
        ]);
        let fill = |text: &str| Ok(text.replace("{{s}}", "hunter2"));
        assert_eq!(read("x", &all, &fill).unwrap().client_secret, "hunter2");
    }
}
