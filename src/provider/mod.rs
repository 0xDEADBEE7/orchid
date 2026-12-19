//! Shared conversation rendering and model requests for the turn loop.
use crate::model::{Event, EventKind, Session, Usage};
use serde_json::Value;
use std::io;

mod command;
mod compact;
mod defs;
pub mod dispatch;
mod lifecycle;
mod usage;
pub use command::run_command as command;
pub use defs::tools as tool_definitions;
pub use lifecycle::{run, run_with_progress, try_run_with_progress};

pub trait Provider {
    /// Providers that keep their own prompt expose it for token estimates.
    fn system_prompt(&self) -> Option<&str> {
        None
    }

    /// Requests the next reply for the session's transcript.
    fn stream(&self, session: &Session) -> io::Result<Vec<StreamEvent>>;

    /// One tool-free request to summarise selected history.
    fn summarize(&self, _: Vec<crate::client::Message>) -> io::Result<Vec<StreamEvent>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamEvent {
    Text(String),
    Usage(Usage),
    ToolCall { name: String, input: Value },
    Done,
}

/// A worker's model, prompt and tools, fixed for its lifetime.
pub struct ClientProvider {
    pub client: Box<dyn crate::client::Client>,
    pub model: String,
    pub system_prompt: String,
    pub tools: Vec<String>,
    pub params: serde_json::Map<String, Value>,
}
impl Provider for ClientProvider {
    fn system_prompt(&self) -> Option<&str> {
        Some(&self.system_prompt)
    }

    /// Streams events for a request.
    fn stream(&self, session: &Session) -> io::Result<Vec<StreamEvent>> {
        self.send(request(self, messages(&session.events)))
    }

    fn summarize(&self, messages: Vec<crate::client::Message>) -> io::Result<Vec<StreamEvent>> {
        // Connection params merge last on both wires. Omit them here so
        // they cannot replace the prompt, history, model or tool policy.
        self.send(crate::client::ClientRequest {
            model: self.model.clone(),
            system_prompt: compact::INSTRUCTION.into(),
            messages,
            tools: Vec::new(),
            params: Default::default(),
        })
    }
}

impl ClientProvider {
    fn send(&self, request: crate::client::ClientRequest) -> io::Result<Vec<StreamEvent>> {
        self.client
            .stream(request)
            .map_err(io::Error::other)
            .map(stream_events)
    }
}

/// Render the same transcript events for requests and input estimates.
fn messages(events: &[Event]) -> Vec<crate::client::Message> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::Compaction { summary, .. } => Some(crate::client::Message {
                role: "assistant".into(),
                content: format!("Summary of earlier work:\n{summary}"),
                tool_calls: Vec::new(),
                tool_call_id: None,
            }),
            EventKind::Message { role, content } => Some(crate::client::Message {
                role: role.clone(),
                content: content.clone(),
                tool_calls: Vec::new(),
                tool_call_id: None,
            }),
            EventKind::ToolCall { calls } => Some(crate::client::Message {
                role: "assistant".into(),
                content: String::new(),
                tool_calls: calls.clone(),
                tool_call_id: None,
            }),
            EventKind::ToolResult { call_id, content } => Some(crate::client::Message {
                role: "tool".into(),
                content: crate::tools::text(&crate::tools::clip(content.clone())),
                tool_calls: Vec::new(),
                tool_call_id: Some(call_id.clone()),
            }),
            _ => None,
        })
        .collect()
}

/// Builds and validates a request.
fn request(
    provider: &ClientProvider,
    messages: Vec<crate::client::Message>,
) -> crate::client::ClientRequest {
    let tools = defs::tools(&provider.tools)
        .into_iter()
        .filter_map(|tool| {
            Some(crate::client::ToolDefinition {
                name: tool["function"]["name"].as_str()?.into(),
                description: tool["function"]["description"].as_str()?.into(),
                parameters: tool["function"]["parameters"].clone(),
            })
        })
        .collect();
    crate::client::ClientRequest {
        model: provider.model.clone(),
        system_prompt: provider.system_prompt.clone(),
        messages,
        tools,
        params: provider.params.clone(),
    }
}

/// Performs the stream events operation.
fn stream_events(events: Vec<crate::client::ClientEvent>) -> Vec<StreamEvent> {
    events
        .into_iter()
        .filter_map(|event| match event {
            crate::client::ClientEvent::TextDelta(text) => Some(StreamEvent::Text(text)),
            crate::client::ClientEvent::ToolCall(call) => Some(StreamEvent::ToolCall {
                name: call.name,
                input: call.input,
            }),
            crate::client::ClientEvent::Usage(usage) => Some(StreamEvent::Usage(usage)),
            crate::client::ClientEvent::Done => Some(StreamEvent::Done),
            crate::client::ClientEvent::ReasoningDelta(_) => None,
        })
        .collect()
}
