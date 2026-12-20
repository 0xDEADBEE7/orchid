//! Agents: a named prompt, connection, tool allowlist, token cap, and hooks.
use crate::config::{read_json, HookMap, Settings};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::PathBuf};

/// An agent definition (`agents/<name>.json`). Sessions keep their own copy, so
/// editing an agent affects new sessions only.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    /// Prompt name, resolved as `prompts/<name>.md` or `.txt` when copied.
    pub prompt: String,
    /// Connection name (`connections/<name>.json`, or the built-in `echo`).
    #[serde(default)]
    pub connection: String,
    /// File tool roots, resolved and combined with the working directory
    /// when copied into a session. None denotes a legacy snapshot.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "workspace"
    )]
    pub workspace: Option<Vec<PathBuf>>,
    /// Tools the model is offered and allowed to run.
    #[serde(default)]
    pub tools: Vec<String>,
    /// Input-token cap checked before each request; negative or absent = none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<i64>,
    /// Try to summarise older work once when the next request exceeds the cap.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_compact: bool,
    /// Session copies include global defaults first.
    #[serde(default, skip_serializing_if = "HookMap::is_empty")]
    pub hooks: HookMap,
}

// An explicit null must not turn an invalid workspace into a legacy default.
fn workspace<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<Vec<PathBuf>>, D::Error> {
    Vec::deserialize(de).map(Some)
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentSummary {
    pub name: String,
    pub prompt: String,
    pub connection: String,
    pub valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Settings {
    /// Reads `agents/<name>.json` and checks that its prompt exists.
    pub fn agent_named(&self, name: &str) -> io::Result<Agent> {
        let mut agent: Agent = read_json(&self.root.join("agents").join(format!("{name}.json")))?;
        self.prompt_text(&agent.prompt)?;
        for (event, defaults) in &self.hooks {
            let hooks = agent.hooks.entry(event.clone()).or_default();
            hooks.splice(..0, defaults.iter().cloned());
        }
        Ok(agent)
    }

    /// Summarises every agent definition, including invalid ones.
    pub fn agent_summaries(&self) -> io::Result<Vec<AgentSummary>> {
        let mut summaries = Vec::new();
        for entry in fs::read_dir(self.root.join("agents"))? {
            let path = entry?.path();
            if path.extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            let name = path
                .file_stem()
                .and_then(|x| x.to_str())
                .ok_or_else(|| io::Error::other("invalid agent filename"))?
                .to_owned();
            let agent = self.agent_named(&name).and_then(|mut agent| {
                agent.resolve_workspace(&self.root)?;
                Ok(agent)
            });
            let shown = agent.as_ref().cloned().unwrap_or_default();
            summaries.push(AgentSummary {
                name,
                prompt: shown.prompt,
                connection: shown.connection,
                valid: agent.is_ok(),
                error: agent.err().map(|error| error.to_string()),
            });
        }
        summaries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(summaries)
    }
}
