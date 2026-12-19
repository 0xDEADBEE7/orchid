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
        let builder = reqwest::blocking::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(15))
            .timeout(None);
        let mut call = super::http::client(self.connection.ca_bundle.as_ref(), builder)?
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
        read_stream(std::io::BufReader::new(response))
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

impl PendingCall {
    /// Accumulate one chunk without trying to parse unfinished argument strings.
    fn push(&mut self, chunk: &Value) {
        if let Some(id) = chunk.get("id").and_then(Value::as_str) {
            self.id.push_str(id);
        }
        if let Some(name) = chunk.pointer("/function/name").and_then(Value::as_str) {
            self.name.push_str(name);
        }
        match chunk.pointer("/function/arguments") {
            Some(Value::String(args)) => self.arguments.push_str(args),
            Some(object @ Value::Object(_)) => self.object = Some(object.clone()),
            _ => {}
        }
    }

    /// Emit one complete tool call.
    fn into_event(self) -> ClientEvent {
        // Normalized once complete: fragments are not valid JSON on their own.
        // Streamed fragments win; an object (some gateways send `{}` as a
        // placeholder before streaming) counts only when none arrived.
        let arguments = match self.object {
            Some(object) if self.arguments.trim().is_empty() => object,
            _ => Value::String(self.arguments),
        };
        ClientEvent::ToolCall(ToolCall {
            call_id: self.id,
            name: self.name,
            input: super::base::tool_arguments(arguments),
        })
    }
}

/// Emit text in wire order and accumulate calls by their stream index.
fn record_delta(
    delta: &Value,
    events: &mut Vec<ClientEvent>,
    calls: &mut BTreeMap<u64, PendingCall>,
) {
    if let Some(content) = delta.get("content").and_then(Value::as_str) {
        events.push(ClientEvent::TextDelta(content.into()));
    }
    if let Some(reasoning) = delta.get("reasoning_content").and_then(Value::as_str) {
        events.push(ClientEvent::ReasoningDelta(reasoning.into()));
    }
    let Some(chunks) = delta.get("tool_calls").and_then(Value::as_array) else {
        return;
    };
    for chunk in chunks {
        let index = chunk.get("index").and_then(Value::as_u64).unwrap_or(0);
        calls.entry(index).or_default().push(chunk);
    }
}

/// Parses server-sent events into client events.
pub fn parse_sse(input: &str) -> Result<Vec<ClientEvent>, ClientError> {
    read_stream(input.as_bytes())
}

/// Chat sends usage after the final choice. Wait for the stream terminator
/// before releasing any text or assembled calls to the worker.
fn read_stream(reader: impl std::io::BufRead) -> Result<Vec<ClientEvent>, ClientError> {
    let mut events = Vec::new();
    let mut calls = BTreeMap::new();
    super::base::read_sse("OpenAI", reader, |value| {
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
        let choice = &value["choices"][0];
        if let Some(reason @ ("length" | "content_filter")) = choice["finish_reason"].as_str() {
            return Err(ClientError::new(
                ClientErrorKind::Protocol,
                format!("OpenAI response incomplete: {reason}"),
            ));
        }
        if let Some(delta) = choice.get("delta") {
            record_delta(delta, &mut events, &mut calls);
        }
        Ok(false)
    })?;
    events.extend(calls.into_values().map(PendingCall::into_event));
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
