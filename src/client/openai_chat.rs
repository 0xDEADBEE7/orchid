//! Provides the openai chat functionality.
use super::{Client, ClientError, ClientErrorKind, ClientEvent, ClientRequest};
use crate::{
    config::{Credential, ResolvedConnection},
    model::{ToolCall, Usage},
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub struct OpenAiChatClient {
    connection: ResolvedConnection,
}

impl OpenAiChatClient {
    /// Creates a new value.
    pub fn new(connection: ResolvedConnection) -> Self {
        Self { connection }
    }
}

impl Client for OpenAiChatClient {
    /// Streams events for a request.
    fn stream(&self, request: ClientRequest) -> Result<Vec<ClientEvent>, ClientError> {
        let mut call = reqwest::blocking::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(15))
            .timeout(None)
            .build()
            .map_err(|error| ClientError::new(ClientErrorKind::Transport, error.to_string()))?
            .post(endpoint(&self.connection.connection.base_url)?)
            .header("Accept", "text/event-stream")
            .json(&request_body(request));
        if let Some(Credential::ApiKey(key)) = &self.connection.credential {
            call = call.bearer_auth(key);
        }
        for (name, value) in &self.connection.headers {
            call = call.header(name, value);
        }
        let response = call.send().map_err(|error| {
            ClientError::new(
                ClientErrorKind::Transport,
                format!("OpenAI request failed: {error}"),
            )
        })?;
        if !response.status().is_success() {
            return Err(super::base::http_error("OpenAI", response));
        }
        let text = response
            .text()
            .map_err(|error| ClientError::new(ClientErrorKind::Transport, error.to_string()))?;
        parse_sse(&text)
    }
}

/// Resolves a Chat Completions base URL or full endpoint.
pub fn endpoint(base_url: &str) -> Result<String, ClientError> {
    super::endpoint::resolve(base_url, super::endpoint::Api::Chat)
}

/// Performs the request body operation.
fn request_body(request: ClientRequest) -> Value {
    let mut messages = Vec::new();
    if !request.system_prompt.is_empty() {
        messages.push(json!({"role":"system", "content":request.system_prompt}));
    }
    for message in request.messages {
        if let Some(call_id) = message.tool_call_id {
            messages
                .push(json!({"role":"tool", "tool_call_id":call_id, "content":message.content}));
        } else if !message.tool_calls.is_empty() {
            let calls = message
                .tool_calls
                .into_iter()
                .map(|call| {
                    json!({
                        "id":call.call_id, "type":"function",
                        "function":{"name":call.name, "arguments":call.input.to_string()}
                    })
                })
                .collect::<Vec<_>>();
            messages
                .push(json!({"role":message.role, "content":message.content, "tool_calls":calls}));
        } else {
            messages.push(json!({"role":message.role, "content":message.content}));
        }
    }
    // Ask for a final usage chunk so token limits use reported, not estimated, counts.
    let mut body = json!({"model":request.model, "messages":messages, "stream":true,
        "stream_options":{"include_usage":true}});
    if !request.tools.is_empty() {
        body["tools"] = Value::Array(request.tools.into_iter().map(|tool| json!({
            "type":"function",
            "function":{"name":tool.name,"description":tool.description,"parameters":tool.parameters}
        })).collect());
    }
    if let Some(object) = body.as_object_mut() {
        object.extend(request.params);
    }
    body
}

#[derive(Default)]
struct PendingCall {
    id: String,
    name: String,
    /// Streamed argument fragments.
    arguments: String,
    /// Arguments sent whole as an object, as some non-streaming providers do.
    object: Option<Value>,
}

/// Parses server-sent events into client events.
pub fn parse_sse(input: &str) -> Result<Vec<ClientEvent>, ClientError> {
    let mut events = Vec::new();
    let mut calls: BTreeMap<u64, PendingCall> = BTreeMap::new();
    for line in input.lines() {
        let Some(data) = line.strip_prefix("data:").map(str::trim) else {
            continue;
        };
        if data == "[DONE]" {
            continue;
        }
        let value: Value = serde_json::from_str(data).map_err(|error| {
            ClientError::new(
                ClientErrorKind::Protocol,
                format!("invalid OpenAI stream event: {error}"),
            )
        })?;
        // Some gateways report failures inside a 200 stream.
        if let Some(error) = value.get("error").filter(|error| error.is_object()) {
            let message = error["message"].as_str().unwrap_or("no message");
            let kind = super::base::error_kind(error);
            return Err(ClientError::new(
                kind,
                format!("OpenAI stream error: {message}"),
            ));
        }
        if let Some(usage) = value.get("usage").filter(|usage| !usage.is_null()) {
            events.push(ClientEvent::Usage(Usage {
                input: u32_value(usage.get("prompt_tokens")),
                output: u32_value(usage.get("completion_tokens")),
                cached_input: u32_value(usage.pointer("/prompt_tokens_details/cached_tokens")),
            }));
        }
        let Some(delta) = value.pointer("/choices/0/delta") else {
            continue;
        };
        if let Some(content) = delta.get("content").and_then(Value::as_str) {
            events.push(ClientEvent::TextDelta(content.into()));
        }
        if let Some(reasoning) = delta.get("reasoning_content").and_then(Value::as_str) {
            events.push(ClientEvent::ReasoningDelta(reasoning.into()));
        }
        if let Some(tool_calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for chunk in tool_calls {
                let index = chunk.get("index").and_then(Value::as_u64).unwrap_or(0);
                let call = calls.entry(index).or_default();
                if let Some(id) = chunk.get("id").and_then(Value::as_str) {
                    call.id.push_str(id);
                }
                if let Some(name) = chunk.pointer("/function/name").and_then(Value::as_str) {
                    call.name.push_str(name);
                }
                match chunk.pointer("/function/arguments") {
                    Some(Value::String(args)) => call.arguments.push_str(args),
                    Some(object @ Value::Object(_)) => call.object = Some(object.clone()),
                    _ => {}
                }
            }
        }
    }
    for (_, call) in calls {
        // Normalized once complete: fragments are not valid JSON on their own.
        // Streamed fragments win; an object (some gateways send `{}` as a
        // placeholder before streaming) counts only when none arrived.
        let arguments = match call.object {
            Some(object) if call.arguments.trim().is_empty() => object,
            _ => Value::String(call.arguments),
        };
        events.push(ClientEvent::ToolCall(ToolCall {
            call_id: call.id,
            name: call.name,
            input: super::base::tool_arguments(arguments),
        }));
    }
    events.push(ClientEvent::Done);
    Ok(events)
}

/// Performs the u32 value operation.
fn u32_value(value: Option<&Value>) -> u32 {
    value
        .and_then(Value::as_u64)
        .and_then(|number| number.try_into().ok())
        .unwrap_or(0)
}
