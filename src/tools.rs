//! Provides the tools functionality.
use crate::{
    config::Settings,
    workspace::{self, Workspace},
};
use serde_json::Value;
use std::{io, path::Path};

/// Largest tool output, in characters, kept in a session or sent to a model.
const MAX_OUTPUT: usize = 50_000;

/// Renders a tool result for a model: strings as-is, anything else as JSON.
pub fn text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

/// Keeps the head and tail of oversized tool output.
pub fn clip(value: Value) -> Value {
    let text = text(&value);
    let len = text.chars().count();
    if len <= MAX_OUTPUT {
        return value;
    }
    // Include the marker in the budget so replaying a stored result is a
    // no-op. Its width can grow when the omitted count gains another digit.
    let mut keep = MAX_OUTPUT;
    let marker = loop {
        let cut = len - keep;
        let marker = format!("\n[... {cut} characters truncated ...]\n");
        if keep + marker.len() == MAX_OUTPUT {
            break marker;
        }
        keep = MAX_OUTPUT - marker.len();
    };
    let mut clipped: String = text.chars().take(keep / 2).collect();
    clipped.push_str(&marker);
    clipped.extend(text.chars().skip(len - keep.div_ceil(2)));
    Value::String(clipped)
}

/// Reads files relative to a base directory.
pub fn read_from(settings: &Settings, paths: &[String], base: &Path) -> io::Result<Value> {
    read(settings, paths, &Workspace::new(&settings.agent, base))
}

pub(crate) fn read(
    settings: &Settings,
    paths: &[String],
    workspace: &Workspace<'_>,
) -> io::Result<Value> {
    require(settings, "fs_read")?;
    if paths.is_empty() {
        return Err(invalid("fs_read requires a non-empty paths array"));
    }
    let mut result = serde_json::Map::new();
    for input in paths {
        match workspace
            .file(input)
            .and_then(|path| workspace::read(&path))
        {
            Ok(content) => {
                result.insert(input.clone(), Value::String(content));
            }
            Err(error) if paths.len() > 1 => {
                result.insert(
                    input.clone(),
                    serde_json::json!({"error": error.to_string()}),
                );
            }
            Err(error) => return Err(error),
        }
    }
    Ok(Value::Object(result))
}

/// Applies edits to a file relative to a base directory.
pub fn edit_from(settings: &Settings, path: &str, edits: &Value, base: &Path) -> io::Result<Value> {
    edit(
        settings,
        path,
        edits,
        &Workspace::new(&settings.agent, base),
    )
}

pub(crate) fn edit(
    settings: &Settings,
    path: &str,
    edits: &Value,
    workspace: &Workspace<'_>,
) -> io::Result<Value> {
    require(settings, "fs_edit")?;
    let path = workspace.file(path)?;
    if is_ca_bundle(settings, &path) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "fs_edit may not write a CA bundle orchid trusts",
        ));
    }
    let edits = edits
        .as_array()
        .ok_or_else(|| invalid("fs_edit edits must be an array"))?;
    if edits.is_empty() {
        return Err(invalid("fs_edit edits must not be empty"));
    }
    let mut content = match workspace::read(&path) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    for (index, edit) in edits.iter().enumerate() {
        apply_edit(&mut content, edit)
            .map_err(|error| invalid(&format!("fs_edit edit[{index}] failed: {error}")))?;
    }
    workspace::write(&path, &content)?;
    Ok(serde_json::json!({"path": path, "edits_applied": edits.len()}))
}

/// Applies one text edit.
fn apply_edit(content: &mut String, edit: &Value) -> io::Result<()> {
    let string = |field: &str| {
        edit[field]
            .as_str()
            .ok_or_else(|| invalid(&format!("{field} must be a string")))
    };
    let old = string("old_string")?;
    let new = string("new_string")?;
    let replace_all = match edit.get("replace_all") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err(invalid("replace_all must be a boolean")),
    };
    if old.is_empty() {
        content.insert_str(0, new);
        return Ok(());
    }
    let mut matches = content.match_indices(old);
    let (start, _) = matches
        .next()
        .ok_or_else(|| invalid("edit pattern not found"))?;
    if replace_all {
        *content = content.replace(old, new);
    } else if matches.next().is_some() {
        return Err(invalid("edit matches multiple locations"));
    } else {
        content.replace_range(start..start + old.len(), new);
    }
    Ok(())
}

/// Runs a shell command in a working directory.
pub fn bash_in(settings: &Settings, command: &str, working_dir: &Path) -> io::Result<Value> {
    bash(
        settings,
        command,
        &Workspace::new(&settings.agent, working_dir),
    )
}

pub(crate) fn bash(
    settings: &Settings,
    command: &str,
    workspace: &Workspace<'_>,
) -> io::Result<Value> {
    require(settings, "bash")?;
    let output = workspace::command(settings, workspace)?
        .arg("-c")
        .arg(command)
        .output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    #[cfg(target_os = "macos")]
    if !output.status.success() && stderr.starts_with("sandbox-exec:") {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            stderr.trim().to_owned(),
        ));
    }
    Ok(Value::String(format!("{stdout}{stderr}")))
}

/// Checks whether a tool is allowed.
fn require(settings: &Settings, tool: &str) -> io::Result<()> {
    if settings.agent.tools.iter().any(|allowed| allowed == tool) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("tool not enabled for this agent: {tool}"),
        ))
    }
}

/// Whether `path` is a place orchid loads a CA bundle from (see
/// [`crate::client::http::ca_bundle_paths`]). The root is the default working
/// directory, and a planted bundle would let a TLS proxy read provider traffic,
/// API keys included. Names compare case-insensitively, as macOS does.
fn is_ca_bundle(settings: &Settings, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    // The full path if it exists (following links), else its parent's.
    let resolve = |path: &Path| {
        path.canonicalize()
            .or_else(|_| match (path.parent(), path.file_name()) {
                (Some(parent), Some(name)) => parent.canonicalize().map(|dir| dir.join(name)),
                _ => Err(invalid("path is empty")),
            })
            .unwrap_or_else(|_| path.to_owned())
    };
    let path = resolve(path);
    // A workspace may contain another name for an existing bundle.
    let linked = path.metadata().ok().filter(|meta| meta.nlink() > 1);
    crate::client::http::ca_bundle_paths(&settings.root)
        .iter()
        .map(|bundle| resolve(bundle))
        .any(|bundle| {
            if let Some(file) = &linked {
                if bundle.metadata().is_ok_and(|candidate| {
                    candidate.dev() == file.dev() && candidate.ino() == file.ino()
                }) {
                    return true;
                }
            }
            path.parent() == bundle.parent()
                && path
                    .file_name()
                    .zip(bundle.file_name())
                    .is_some_and(|(name, bundle)| name.eq_ignore_ascii_case(bundle))
        })
}

/// Creates an invalid-input error.
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
