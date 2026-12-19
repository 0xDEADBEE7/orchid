//! Provides the tools functionality.
use crate::config::Settings;
use serde_json::Value;
use std::process::Command;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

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
    require(settings, "fs_read")?;
    if paths.is_empty() {
        return Err(invalid("fs_read requires a non-empty paths array"));
    }
    let mut result = serde_json::Map::new();
    for input in paths {
        match safe_path_at(input, base)
            .and_then(|path| fs::read_to_string(&path).map(|s| (path, s)))
        {
            Ok((path, content)) => {
                result.insert(input.clone(), Value::String(content));
                let _ = path;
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
    require(settings, "fs_edit")?;
    let path = safe_path_at(path, base)?;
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
    let mut content = match fs::read_to_string(&path) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    for (index, edit) in edits.iter().enumerate() {
        apply_edit(&mut content, edit)
            .map_err(|error| invalid(&format!("fs_edit edit[{index}] failed: {error}")))?;
    }
    fs::write(&path, content)?;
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
    require(settings, "bash")?;
    let output = Command::new("bash")
        .arg("-c")
        .arg(command)
        .current_dir(working_dir)
        .envs(settings.child_env())
        .output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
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

/// Resolves a path, which must stay inside the session's working directory.
/// Narrower rules (e.g. allowed subdirectories) belong in an on-tool-call hook.
fn safe_path_at(input: &str, base: &Path) -> io::Result<PathBuf> {
    let path = base.join(input);
    let base = base.canonicalize()?;
    let mut candidate = path
        .parent()
        .unwrap_or(&path)
        .canonicalize()?
        .join(path.file_name().ok_or_else(|| invalid("path is empty"))?);
    // A symbolic link is checked where it points, so it can't lead outside.
    if candidate
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_symlink())
    {
        candidate = candidate
            .canonicalize()
            .map_err(|_| invalid("path is a broken symbolic link"))?;
    }
    if candidate.starts_with(&base) {
        Ok(candidate)
    } else {
        Err(invalid("path is outside the working directory"))
    }
}

/// Whether `path` is a place orchid loads a CA bundle from (see
/// [`crate::client::http::ca_bundle_paths`]). The root is the default working
/// directory, and a planted bundle would let a TLS proxy read provider traffic,
/// API keys included. Names compare case-insensitively, as macOS does.
fn is_ca_bundle(settings: &Settings, path: &Path) -> bool {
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
    crate::client::http::ca_bundle_paths(&settings.root)
        .iter()
        .map(|bundle| resolve(bundle))
        .any(|bundle| {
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
