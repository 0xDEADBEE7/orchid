//! Command-line argument helpers shared by the CLI commands.
use std::io;

/// Only the arguments before the first separator can contain options.
pub fn options(args: &[String]) -> &[String] {
    let end = args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len());
    &args[..end]
}

/// Skip the command's value-taking option and switches. All arguments
/// following the separator are literal, even if they look like flags.
pub fn positional<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
    let mut result = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            result.extend(iter.map(String::as_str));
            break;
        }
        if arg == flag {
            iter.next();
        } else if !arg.starts_with('-') {
            result.push(arg.as_str());
        }
    }
    result
}

/// Read one option in either `--name VALUE` or `--name=VALUE` form.
pub fn checked_value(args: &[String], name: &str) -> io::Result<Option<String>> {
    let args = options(args);
    let mut found = None;
    let prefix = format!("{name}=");
    for (index, arg) in args.iter().enumerate() {
        let value = if arg == name {
            args.get(index + 1)
                .filter(|v| !v.starts_with("--"))
                .ok_or_else(|| invalid(&format!("{name} requires a value")))?
                .as_str()
        } else if let Some(value) = arg.strip_prefix(&prefix) {
            value
        } else {
            continue;
        };
        if value.is_empty() && name != "--label" {
            return Err(invalid(&format!("{name} requires a value")));
        }
        if found.replace(value.to_owned()).is_some() {
            return Err(invalid(&format!("duplicate option {name}")));
        }
    }
    Ok(found)
}

/// Creates an invalid-input error.
pub fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
