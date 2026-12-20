//! Configuration files and session-specific settings.
use crate::{agent::Agent, client::http::CaBundle, model::Session};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};

mod auth_command;
mod connection;
mod prompt;
mod setup;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Credential {
    ApiKey(String),
    Codex {
        access_token: String,
        account_id: String,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub log_level: Option<String>,
    /// Optional startup file for every agent's Bash tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bash_setup: Option<BashSetup>,
    /// Hooks that run for every agent.
    #[serde(default)]
    pub hooks: HookMap,
}

/// A trusted startup file for the global Bash tool environment.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BashSetup {
    /// Absolute, relative to the configuration root, or under ~/.
    pub file: PathBuf,
    /// Interpreter for the file. Tool commands still use /bin/bash.
    #[serde(default)]
    pub shell: SetupShell,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SetupShell {
    #[default]
    Bash,
    Zsh,
}

/// BASH_ENV for Bash hooks and commands without an explicit bash_setup.
pub const ENV_FILE: &str = "env.bash";

/// Hook scripts by event name, run in order.
pub type HookMap = HashMap<String, Vec<HookDefinition>>;

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Comparison {
    Eq,
    Neq,
    Gt,
    Gte,
    Lt,
    Lte,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct HookDefinition {
    #[serde(flatten)]
    pub conditions: HashMap<Comparison, HashMap<String, Value>>,
    pub script: String,
    /// Seconds before the hook is killed (default 30).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Connection {
    pub interface: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub auth: Option<String>,
    #[serde(default)]
    pub params: HashMap<String, Value>,
    #[serde(default)]
    pub headers: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub root: PathBuf,
    pub log_level: String,
    /// Global setup from config.json, never copied into a session's agent.
    pub bash_setup: Option<BashSetup>,
    /// Global hooks from config.json.
    pub hooks: HookMap,
    /// The agent in effect: the default agent, or a session's own copy.
    pub agent: Agent,
    /// Set when acting on a session, whose prompt.md is the system prompt.
    pub session: Option<String>,
    pub(crate) temp_root: Option<PathBuf>,
    pub(crate) bash_context: Vec<(&'static str, std::ffi::OsString)>,
}

impl Settings {
    /// Returns the system prompt in effect.
    pub fn prompt(&self) -> io::Result<String> {
        match &self.session {
            Some(id) => fs::read_to_string(self.root.join("sessions").join(id).join("prompt.md")),
            None => self.prompt_text(&self.agent.prompt),
        }
    }

    /// Reads `prompts/<name>.md`, or `prompts/<name>.txt`.
    pub fn prompt_text(&self, name: &str) -> io::Result<String> {
        let prompts = self.root.join("prompts");
        fs::read_to_string(prompts.join(format!("{name}.md")))
            .or_else(|_| fs::read_to_string(prompts.join(format!("{name}.txt"))))
            .map_err(|_| {
                io::Error::new(io::ErrorKind::NotFound, format!("prompt not found: {name}"))
            })
    }

    /// Hooks for an event: global hooks first, then the agent's own.
    pub fn hooks(&self, event: &str) -> impl Iterator<Item = &HookDefinition> {
        let global = self.hooks.get(event).into_iter().flatten();
        global.chain(self.agent.hooks.get(event).into_iter().flatten())
    }

    /// Hooks and Bash commands without explicit setup use the current env.bash.
    pub fn child_env(&self) -> Vec<(&'static str, std::ffi::OsString)> {
        let mut env = self.orchid_env();
        let setup = self.root.join(ENV_FILE);
        if setup.is_file() {
            env.push(("BASH_ENV", setup.into_os_string()));
        }
        env
    }

    /// Point child commands back at this Orchid configuration and session.
    pub(crate) fn orchid_env(&self) -> Vec<(&'static str, std::ffi::OsString)> {
        let mut env = vec![("ORCHID_CONFIG", self.root.clone().into_os_string())];
        if let Ok(bin) = std::env::current_exe() {
            env.push(("ORCHID_BIN", bin.into_os_string()));
        }
        if let Some(id) = &self.session {
            env.push(("ORCHID_SESSION_ID", id.into()));
        }
        env
    }

    /// Appends a record to the session's and the global log (best effort).
    pub fn log(&self, id: &str, level: &str, message: &str, fields: Value) {
        let record = crate::model::LogRecord::new(level, message, fields);
        let _ = crate::store::Store::new(&self.root)
            .and_then(|store| store.log_both(id, &record, &self.log_level));
    }

    /// Settings for acting on a session: its own agent copy and prompt. Every
    /// path that touches a session uses this, so all of them see the same hooks.
    pub fn for_session(&self, session: &Session) -> Settings {
        Settings {
            agent: session.metadata.agent.clone(),
            session: Some(session.metadata.id.clone()),
            temp_root: None,
            bash_context: Vec::new(),
            ..self.clone()
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedConnection {
    pub connection: Connection,
    pub credential: Option<Credential>,
    pub params: HashMap<String, Value>,
    pub headers: HashMap<String, String>,
    /// Certificates trusted in addition to the built-in roots.
    pub ca_bundle: Option<CaBundle>,
}

impl Settings {
    /// Loads data from persistent storage.
    pub fn load(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        let config: Config = read_json(&root.join("config.json"))?;
        Ok(Self {
            // Sessions use their own agent copy, so a broken default agent only
            // affects `create` (and is reported by `orchid agent`).
            agent: read_json(&root.join("agents/default.json")).unwrap_or_default(),
            root,
            log_level: config.log_level.unwrap_or_else(|| "info".into()),
            bash_setup: config.bash_setup,
            hooks: config.hooks,
            session: None,
            temp_root: None,
            bash_context: Vec::new(),
        })
    }
}

/// Reads a JSON file; errors name the file.
pub fn read_json<T: for<'a> Deserialize<'a>>(path: &Path) -> io::Result<T> {
    let context = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    let bytes = fs::read(path).map_err(|error| io::Error::new(error.kind(), context(&error)))?;
    serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, context(&error)))
}

pub fn init(root: &Path) -> io::Result<()> {
    for name in ["agents", "connections", "auth", "prompts"] {
        fs::create_dir_all(root.join(name))?;
    }
    write_default(
        &root.join("config.json"),
        br#"{"log_level":"debug"}
"#,
    )?;
    if !root.join("prompts/default.txt").exists() {
        write_default(
            &root.join("prompts/default.md"),
            b"You are a helpful assistant.",
        )?;
    }
    write_default(
        &root.join("agents/default.json"),
        br#"{"prompt":"default","max_tokens":120000}
"#,
    )
}

/// Performs the write default operation.
fn write_default(path: &Path, content: &[u8]) -> io::Result<()> {
    if !path.exists() {
        fs::write(path, content)?;
    }
    Ok(())
}

pub fn auth(settings: &Settings, args: &[String]) -> io::Result<String> {
    auth_command::run(settings, args)
}
