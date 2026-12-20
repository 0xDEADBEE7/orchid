//! Provider connection resolution, credentials and model discovery.
use super::{read_json, Connection, Credential, ResolvedConnection, Settings};
use crate::client::http::{ca_bundle, client, CaBundle};
use crate::model::Subscription;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    path::Path,
    time::Duration,
};

fn read_connection(root: &Path, name: &str) -> io::Result<Connection> {
    read_json(&root.join("connections").join(format!("{name}.json")))
}

impl crate::Metadata {
    pub fn refresh_subscription(&mut self, root: &Path) {
        self.subscription = subscription(root, &self.agent.connection);
    }
}

fn subscription(root: &Path, name: &str) -> Option<Subscription> {
    if name.is_empty() || name == "echo" || name.contains('/') {
        return None;
    }
    let connection = read_connection(root, name).ok()?;
    let auth = connection.auth?;
    if connection.interface == "local" || auth.is_empty() || auth.contains('/') {
        return None;
    }
    if !crate::client::openai_codex::auth::token_path(root, &auth).is_file() {
        return None;
    }
    let path = root.join("usage").join(format!("{auth}.json"));
    let mut usage = read_json::<BTreeMap<String, Value>>(&path).unwrap_or_default();
    usage.retain(|key, _| matches!(key.as_str(), "provider" | "checked_at" | "windows"));
    Some(Subscription { auth, usage })
}

impl Settings {
    /// Read the named connection from the configuration root.
    pub fn connection(&self, name: &str) -> io::Result<Connection> {
        read_connection(&self.root, name)
    }

    /// Resolve credentials, TLS settings and headers for a provider.
    pub fn resolve_connection(&self, name: &str) -> io::Result<ResolvedConnection> {
        if name == "echo" {
            return Ok(ResolvedConnection {
                connection: echo_connection(),
                credential: None,
                params: HashMap::new(),
                headers: HashMap::new(),
                ca_bundle: None,
            });
        }
        let connection = self.connection(name)?;
        validate_connection(&connection)?;
        // Before the credential: a Codex token refresh uses it too.
        let ca_bundle = ca_bundle(&self.root)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let credential = self.resolve_credential(&connection, ca_bundle.as_ref())?;
        let headers = resolve_headers(&connection.headers)?;
        Ok(ResolvedConnection {
            params: connection.params.clone(),
            connection,
            credential,
            headers,
            ca_bundle,
        })
    }

    /// Select the credential type required by the connection.
    fn resolve_credential(
        &self,
        connection: &Connection,
        ca_bundle: Option<&CaBundle>,
    ) -> io::Result<Option<Credential>> {
        if connection.interface == "local" {
            return Ok(None);
        }
        if let Some(auth) = connection.auth.as_deref() {
            return self.resolve_auth(auth, ca_bundle);
        }
        connection
            .api_key
            .as_deref()
            .map(resolve_secret)
            .transpose()
            .map(|key| key.map(Credential::ApiKey))
    }

    /// Check for retired auth profiles before resolving the Codex login.
    fn resolve_auth(
        &self,
        name: &str,
        ca_bundle: Option<&CaBundle>,
    ) -> io::Result<Option<Credential>> {
        let profile = self.root.join("auth").join(format!("{name}.json"));
        if profile.exists() {
            let value: Value = read_json(&profile)?;
            // API-key profiles were replaced by `api_key` on the connection.
            if value["type"].as_str().unwrap_or("api_key") == "api_key" {
                return Err(safe_config_error(&format!(
                    "auth profile {name} holds an API key; set the connection's \"api_key\" to its env./file. reference instead"
                )));
            }
        }
        Ok(Some(self.codex_credential(name, ca_bundle)?))
    }

    /// Load or refresh Codex tokens without exposing credential errors.
    fn codex_credential(&self, name: &str, ca_bundle: Option<&CaBundle>) -> io::Result<Credential> {
        let tokens = crate::client::openai_codex::auth::access_token(&self.root, name, ca_bundle)
            .map_err(|_| safe_config_error("Codex credential unavailable"))?;
        let access_token = tokens.access_token;
        let account_id = tokens.account_id;
        Ok(Credential::Codex {
            access_token,
            account_id,
        })
    }
}

/// Build the local echo connection without network settings.
fn echo_connection() -> Connection {
    Connection {
        interface: "echo".into(),
        base_url: String::new(),
        model: String::new(),
        api_key: None,
        auth: None,
        params: HashMap::new(),
        headers: HashMap::new(),
    }
}

/// Check the required fields and supported provider interface.
pub(super) fn validate_connection(connection: &Connection) -> io::Result<()> {
    if connection.interface.is_empty()
        || connection.base_url.is_empty()
        || connection.model.is_empty()
    {
        return Err(safe_config_error(
            "connection requires interface, base_url, and model",
        ));
    }
    if matches!(
        connection.interface.as_str(),
        "local" | "openai" | "codex" | "openai-codex" | "echo"
    ) {
        Ok(())
    } else {
        Err(safe_config_error("unknown connection interface"))
    }
}

/// Expand secret references in connection headers.
fn resolve_headers(headers: &HashMap<String, String>) -> io::Result<HashMap<String, String>> {
    headers
        .iter()
        .map(|(name, value)| resolve_inline(value).map(|value| (name.clone(), value)))
        .collect()
}
/// Allow either a literal header value or a secret reference.
fn resolve_inline(reference: &str) -> io::Result<String> {
    if reference.starts_with("env.") || reference.starts_with("file.") {
        return resolve_secret(reference);
    }
    Ok(reference.to_owned())
}

/// Read a nonempty secret from an environment variable or file.
fn resolve_secret(reference: &str) -> io::Result<String> {
    let missing = || safe_config_error(&format!("credential {reference} is unset or empty"));
    let value = if let Some(name) = reference.strip_prefix("env.") {
        std::env::var(name).map_err(|_| missing())?
    } else if let Some(path) = reference.strip_prefix("file.") {
        fs::read_to_string(path).map_err(|_| missing())?
    } else {
        return Err(safe_config_error(
            "credentials must be env.NAME or file.PATH references",
        ));
    };
    let value = value.trim_end_matches('\n').to_owned();
    if value.is_empty() {
        Err(missing())
    } else {
        Ok(value)
    }
}

/// Report invalid configuration without including secret values.
fn safe_config_error(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// List models when the endpoint answers. A broken CA bundle is a configuration error.
pub(super) fn model_ids(
    root: &Path,
    url: reqwest::Url,
    azure: bool,
    key: Option<&str>,
) -> io::Result<Vec<String>> {
    let builder = reqwest::blocking::Client::builder();
    let http = match ca_bundle(root).and_then(|bundle| client(bundle.as_ref(), builder)) {
        Ok(http) => http,
        Err(error) if error.retryable() => return Ok(Vec::new()),
        Err(error) => return Err(io::Error::new(io::ErrorKind::InvalidData, error)),
    };
    let mut request = http.get(url).timeout(Duration::from_secs(10));
    if let Some(Ok(key)) = key.map(resolve_secret) {
        request = if azure {
            request.header("api-key", key)
        } else {
            request.bearer_auth(key)
        };
    }
    let body: Value = request
        .send()
        .and_then(|response| response.json())
        .unwrap_or_default();
    let ids = body["data"].as_array().into_iter().flatten();
    let mut ids: Vec<String> = ids
        .filter_map(|model| Some(model["id"].as_str()?.to_owned()))
        .collect();
    ids.sort();
    Ok(ids)
}
