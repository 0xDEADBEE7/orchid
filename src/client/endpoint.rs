use super::{ClientError, ClientErrorKind};

const CHAT: &str = "/chat/completions";

#[derive(Clone, Copy)]
pub(super) enum Api {
    Chat,
    Responses,
}

/// Discover models next to the resolved Chat endpoint, including when the
/// configured URL already ends in `/chat/completions` under a custom prefix.
pub(crate) fn models_endpoint(base: &str) -> Result<reqwest::Url, ClientError> {
    let mut url = parse(base)?;
    let path = url.path().trim_end_matches('/');
    let root = match path.strip_suffix(CHAT) {
        Some(root) => root.to_owned(),
        None => api_root(path, Api::Chat)?,
    };
    url.set_path(&format!("{root}/models"));
    Ok(url)
}

/// Keep complete endpoints as supplied, including trailing slashes and queries.
pub(super) fn resolve(base: &str, api: Api) -> Result<String, ClientError> {
    let mut url = parse(base)?;
    let path = url.path().trim_end_matches('/');
    let expected = match api {
        Api::Chat => CHAT,
        Api::Responses => "/responses",
    };
    if path.ends_with(expected) {
        return Ok(base.into());
    }
    let root = api_root(path, api)?;
    url.set_path(&format!("{root}{expected}"));
    Ok(url.into())
}

fn parse(base: &str) -> Result<reqwest::Url, ClientError> {
    let url = reqwest::Url::parse(base).map_err(|_| configuration_error("invalid base URL"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(configuration_error("base URL must use HTTP or HTTPS"));
    }
    Ok(url)
}

/// Validate a base path before adding the interface's default API version.
fn api_root(path: &str, api: Api) -> Result<String, ClientError> {
    if [CHAT, "/responses", "/messages"]
        .iter()
        .any(|endpoint| path.ends_with(endpoint))
    {
        return Err(configuration_error(
            "endpoint does not match the configured client interface",
        ));
    }
    Ok(match api {
        Api::Chat if !path.ends_with("/v1") => format!("{path}/v1"),
        _ => path.to_owned(),
    })
}

fn configuration_error(message: &str) -> ClientError {
    ClientError::new(ClientErrorKind::Configuration, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_follow_the_chat_prefix_and_preserve_query_parameters() {
        for (path, expected) in [
            ("", "/v1/models"),
            ("/proxy/", "/proxy/v1/models"),
            ("/v1?tenant=blue", "/v1/models?tenant=blue"),
            ("/v1/?next=/responses", "/v1/models?next=/responses"),
            ("/v1/chat/completions", "/v1/models"),
            (
                "/gateway%2Fteam/chat/completions/?x=a%2Fb&x=2",
                "/gateway%2Fteam/models?x=a%2Fb&x=2",
            ),
        ] {
            let url = models_endpoint(&format!("https://example.com{path}")).unwrap();
            assert_eq!(url.as_str(), format!("https://example.com{expected}"));
        }
    }

    #[test]
    fn preserves_complete_endpoints() {
        for (api, path) in [
            (Api::Chat, "chat/completions"),
            (Api::Responses, "responses"),
        ] {
            for suffix in ["", "/", "?api-version=2024-10-21", "/?x=a%2Fb#section"] {
                let url = format!("https://example.com/custom/v1/{path}{suffix}");
                assert_eq!(resolve(&url, api).unwrap(), url);
            }
        }
    }

    #[test]
    fn appends_only_to_the_path() {
        for (api, base, expected) in [
            (
                Api::Chat,
                "https://example.com",
                "https://example.com/v1/chat/completions",
            ),
            (
                Api::Chat,
                "https://example.com/v1/?x=1",
                "https://example.com/v1/chat/completions?x=1",
            ),
            (
                Api::Chat,
                "https://example.com/proxy",
                "https://example.com/proxy/v1/chat/completions",
            ),
            (
                Api::Responses,
                "https://example.com/v1/?x=1",
                "https://example.com/v1/responses?x=1",
            ),
            (
                Api::Responses,
                "https://example.com/backend-api/codex",
                "https://example.com/backend-api/codex/responses",
            ),
            (
                Api::Chat,
                "https://example.com?next=/chat/completions",
                "https://example.com/v1/chat/completions?next=/chat/completions",
            ),
        ] {
            assert_eq!(resolve(base, api).unwrap(), expected);
        }
    }

    #[test]
    fn rejects_incompatible_endpoints_and_invalid_urls() {
        for (api, url) in [
            (Api::Chat, "https://example.com/v1/responses/?x=1"),
            (Api::Responses, "https://example.com/v1/chat/completions"),
            (Api::Chat, "https://example.com/v1/messages"),
            (Api::Chat, "not a URL"),
            (Api::Responses, "file:///v1/responses"),
        ] {
            assert!(resolve(url, api).is_err());
            if matches!(api, Api::Chat) {
                assert!(models_endpoint(url).is_err());
            }
        }
    }
}
