//! Provides the mod functionality.
pub mod auth;
pub mod compatibility;

use super::{base::token_count, Client, ClientError, ClientErrorKind, ClientEvent, ClientRequest};
use crate::config::ResolvedConnection;
use crate::model::{ToolCall, Usage};
use serde_json::json;
use std::io::{BufRead, BufReader};
use uuid::Uuid;

/// Performs the CodexClient operation.
pub struct CodexClient {
    connection: ResolvedConnection,
}

/// A finished text part or function call can still belong to a failed response.
fn read_stream(reader: impl BufRead) -> Result<Vec<ClientEvent>, ClientError> {
    let mut events = Vec::new();
    super::base::read_sse("Codex", reader, |value| record_event(value, &mut events))?;
    events.push(ClientEvent::Done);
    Ok(events)
}

/// Keep retryable server failures distinct from incomplete model output.
fn stream_failure(value: &serde_json::Value) -> Option<ClientError> {
    let status = value["response"]["status"].as_str();
    let error = match (value["type"].as_str(), status) {
        (Some("error"), _) => value
            .get("error")
            .filter(|e| e.is_object())
            .unwrap_or(value),
        (Some("response.failed"), _) | (_, Some("failed")) => &value["response"]["error"],
        (Some("response.incomplete" | "response.cancelled"), _)
        | (_, Some("incomplete" | "cancelled")) => {
            let reason = value["response"]["incomplete_details"]["reason"]
                .as_str()
                .unwrap_or("unknown reason");
            return Some(ClientError::new(
                ClientErrorKind::Protocol,
                format!("Codex response incomplete: {reason}"),
            ));
        }
        // Some compatible gateways send the error envelope without a type.
        _ => value.get("error").filter(|error| error.is_object())?,
    };
    let code = error["code"].as_str().unwrap_or("unknown");
    let message = error["message"].as_str().unwrap_or("no message");
    Some(ClientError::new(
        super::base::error_kind(error),
        format!("Codex response failed: {message} (code: {code})"),
    ))
}

impl CodexClient {
    /// Creates a new value.
    pub fn new(connection: ResolvedConnection) -> Self {
        Self { connection }
    }
}
impl Client for CodexClient {
    /// Streams events for a request.
    fn stream(&self, request: ClientRequest) -> Result<Vec<ClientEvent>, ClientError> {
        self.stream_for_session(&Uuid::new_v4().to_string(), request)
    }

    fn stream_for_session(
        &self,
        session_id: &str,
        request: ClientRequest,
    ) -> Result<Vec<ClientEvent>, ClientError> {
        let credential = self.connection.credential.as_ref().ok_or_else(|| {
            ClientError::new(
                ClientErrorKind::Authentication,
                "Codex credential unavailable",
            )
        })?;
        let (token, account) = auth::CodexAuth::present(credential)?;
        let mut body = request_body(&request);
        merge_params(&mut body, request.params);
        let response = send_request(&self.connection, token, account, session_id, &body)?;
        if !response.status().is_success() {
            return Err(super::base::http_error("Codex", response));
        }
        read_stream(BufReader::new(response))
    }
}

/// Performs the request body operation.
fn request_body(request: &ClientRequest) -> serde_json::Value {
    json!({
        "model": request.model,
        "instructions": request.system_prompt,
        "input": request.messages.iter().flat_map(|m| {
            if !m.tool_calls.is_empty() {
                return m.tool_calls.iter().map(|call| json!({"type":"function_call","call_id":call.call_id,"name":call.name,"arguments":call.input.to_string()})).collect::<Vec<_>>();
            }
            if let Some(call_id) = &m.tool_call_id {
                return vec![json!({"type":"function_call_output","call_id":call_id,"output":m.content})];
            }
            vec![json!({"role":m.role,"content":[{"type":if m.role == "assistant" {"output_text"} else {"input_text"},"text":m.content}]})]
        }).collect::<Vec<_>>(),
        "tools": request.tools.iter().map(|tool| json!({"type":"function","name":tool.name,"description":tool.description,"parameters":tool.parameters})).collect::<Vec<_>>(),
        "store": false,
        "stream": true
    })
}

/// Performs the send request operation.
fn send_request(
    connection: &ResolvedConnection,
    token: &str,
    account: &str,
    session_id: &str,
    body: &serde_json::Value,
) -> Result<reqwest::blocking::Response, ClientError> {
    let url = super::endpoint::resolve(
        &connection.connection.base_url,
        super::endpoint::Api::Responses,
    )?;
    let builder = reqwest::blocking::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(None);
    let http = super::http::client(connection.ca_bundle.as_ref(), builder)?;
    let mut call = http
        .post(url)
        .bearer_auth(token)
        .header("ChatGPT-Account-ID", account)
        .header("originator", "codex_cli_rs")
        .header("openai-beta", "responses=experimental")
        .header("Version", compatibility::VERSION)
        .header("User-Agent", compatibility::USER_AGENT)
        .header("Accept", "text/event-stream")
        .header("Content-Type", "application/json")
        .json(body);
    // ChatGPT uses this header for cache affinity. Respect a configured override.
    if !connection
        .headers
        .keys()
        .any(|name| name.eq_ignore_ascii_case("session-id"))
    {
        call = call.header("session-id", session_id);
    }
    for (name, value) in &connection.headers {
        call = call.header(name, value);
    }
    call.send().map_err(|e| {
        ClientError::new(
            ClientErrorKind::Transport,
            format!("Codex request dispatch failed: {e}"),
        )
    })
}

/// Performs the merge params operation.
fn merge_params(body: &mut serde_json::Value, params: serde_json::Map<String, serde_json::Value>) {
    if let Some(object) = body.as_object_mut() {
        object.extend(params);
    }
}

/// Decode an extracted JSON payload or a complete SSE stream. The live client
/// uses `read_stream` directly to retain errors and retry information.
pub fn parse_sse(input: &str) -> Vec<ClientEvent> {
    if !input.trim_start().starts_with('{') {
        return read_stream(input.as_bytes()).unwrap_or_default();
    }
    let Ok(value) = serde_json::from_str(input) else {
        return Vec::new();
    };
    let mut events = Vec::new();
    if let Ok(true) = record_event(&value, &mut events) {
        events.push(ClientEvent::Done);
    }
    events
}

/// Decode one event and report whether it completes the whole response.
fn record_event(
    value: &serde_json::Value,
    events: &mut Vec<ClientEvent>,
) -> Result<bool, ClientError> {
    if let Some(error) = stream_failure(value) {
        return Err(error);
    }
    events.extend(text_events(value));
    if let Some(usage) = completed_usage(value) {
        events.push(ClientEvent::Usage(usage));
    }
    if let Some(call) = tool_call(value) {
        events.push(ClientEvent::ToolCall(call));
    }
    Ok(value["type"] == "response.completed")
}

/// The Responses stream reports final authoritative usage on `response.completed`
/// under `response.usage`. The fallback `/usage` also supports compatible
/// gateways which flatten the completed response.
fn completed_usage(value: &serde_json::Value) -> Option<Usage> {
    let usage = value
        .pointer("/response/usage")
        .or_else(|| value.get("usage"))?;
    Some(Usage {
        input: token_count(&usage["input_tokens"])?,
        output: token_count(&usage["output_tokens"])?,
        cached_input: token_count(&usage["input_tokens_details"]["cached_tokens"]).unwrap_or(0),
    })
}

/// Performs the text events operation.
fn text_events(value: &serde_json::Value) -> Vec<ClientEvent> {
    let mut events = Vec::new();
    if let Some(text) = value["delta"].as_str().filter(|_| {
        value["type"]
            .as_str()
            .is_some_and(|kind| kind.ends_with("output_text.delta"))
    }) {
        events.push(ClientEvent::TextDelta(text.into()));
    }
    if value["type"] == "response.output_text.done" {
        if let Some(text) = value["output_text"].as_str() {
            events.push(ClientEvent::TextDelta(text.into()));
        }
    }
    events
}

/// Performs the tool call operation.
fn tool_call(value: &serde_json::Value) -> Option<ToolCall> {
    if value["type"] != "response.output_item.done"
        || value.pointer("/item/type").and_then(|v| v.as_str()) != Some("function_call")
    {
        return None;
    }
    let (name, arguments, call_id) = (
        value["item"]["name"].as_str()?,
        // Normally a JSON string; some gateways send the object itself.
        Some(&value["item"]["arguments"]).filter(|args| args.is_string() || args.is_object())?,
        value["item"]["call_id"].as_str()?,
    );
    Some(ToolCall {
        call_id: call_id.into(),
        name: name.into(),
        input: super::base::tool_arguments(arguments.clone()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_keepalives_and_waits_for_completion() {
        let input = ": ping\n\ndata: {\"type\":\"response.created\"}\n\ndata: {\"type\":\"response.completed\"}\n";
        assert_eq!(
            read_stream(input.as_bytes()).unwrap(),
            vec![ClientEvent::Done]
        );
    }

    #[test]
    fn classifies_in_stream_failures_by_code() {
        let failed = |code: &str| {
            let event =
                json!({"type":"response.failed","response":{"error":{"code":code,"message":"m"}}});
            read_stream(format!("data: {event}\n").as_bytes()).unwrap_err()
        };
        assert!(failed("server_is_overloaded").retryable());
        assert!(!failed("context_length_exceeded").retryable());
        let cut_short = read_stream("data: {\"type\":\"response.created\"}\n".as_bytes());
        assert!(cut_short.unwrap_err().retryable());
    }
}
