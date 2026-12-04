//! JSON configuration-file expansion into clap arguments.
//!
//! Usage:
//! `service --config service.json`
//!
//! The JSON object maps long CLI flags to values. Keys use either dashes or
//! underscores. Boolean `true` emits a flag, `false`/`null` skips it, arrays
//! emit repeated flags, and numbers/strings become `--flag value`.
//!
//! CLI flags after `--config` are appended last, so explicit CLI arguments
//! override configuration-file values.

use std::ffi::OsString;
use std::path::PathBuf;

use serde_json::Value;

pub fn args_with_config(has_subcommand: bool) -> Result<Vec<OsString>, String> {
    let args: Vec<OsString> = std::env::args_os().collect();
    let mut config_path: Option<PathBuf> = None;
    let mut remaining: Vec<OsString> = Vec::new();
    let mut index = 1;
    while index < args.len() {
        let arg = args[index].to_string_lossy();
        if arg == "--config" {
            let Some(path) = args.get(index + 1) else {
                return Err("--config requires a path".to_string());
            };
            config_path = Some(PathBuf::from(path));
            index += 2;
            continue;
        }
        if let Some(path) = arg.strip_prefix("--config=") {
            config_path = Some(PathBuf::from(path));
            index += 1;
            continue;
        }
        remaining.push(args[index].clone());
        index += 1;
    }

    let Some(path) = config_path else {
        return Ok(args);
    };
    let content = std::fs::read_to_string(&path)
        .map_err(|err| format!("read config {}: {err}", path.display()))?;
    let value: Value = serde_json::from_str(&content)
        .map_err(|err| format!("parse config {}: {err}", path.display()))?;
    let object = value
        .as_object()
        .ok_or_else(|| "config root must be a JSON object".to_string())?;

    let mut output = vec![args[0].clone()];
    let mut subcommand: Option<OsString> = None;
    if has_subcommand {
        if let Some(position) = remaining
            .iter()
            .position(|arg| matches!(arg.to_string_lossy().as_ref(), "serve" | "worker"))
        {
            subcommand = Some(remaining.remove(position));
        }
    }
    if let Some(subcommand) = subcommand {
        output.push(subcommand);
    }

    for (key, value) in object {
        if key == "config" {
            continue;
        }
        let flag = if key.starts_with("--") {
            key.clone()
        } else {
            format!("--{}", key.replace('_', "-"))
        };
        match value {
            Value::Null => {}
            Value::Bool(true) => output.push(OsString::from(flag)),
            Value::Bool(false) => {}
            Value::String(value) => {
                output.push(OsString::from(flag));
                output.push(OsString::from(value));
            }
            Value::Number(value) => {
                output.push(OsString::from(flag));
                output.push(OsString::from(value.to_string()));
            }
            Value::Array(values) => {
                for value in values {
                    match value {
                        Value::String(value) => {
                            output.push(OsString::from(&flag));
                            output.push(OsString::from(value));
                        }
                        Value::Number(value) => {
                            output.push(OsString::from(&flag));
                            output.push(OsString::from(value.to_string()));
                        }
                        _ => return Err(format!("unsupported array value for {flag}")),
                    }
                }
            }
            Value::Object(_) => {
                return Err(format!(
                    "nested config objects are not supported (key {key}); use flat CLI flags"
                ))
            }
        }
    }
    output.extend(remaining);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_flat_values() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.json");
        std::fs::write(
            &path,
            r#"{
                "host": "0.0.0.0",
                "port": 3000,
                "audit_log": "/tmp/audit.log",
                "tls_client_ca": null,
                "verbose": false,
                "skip": ["a", "b"]
            }"#,
        )
        .unwrap();
        let args = expand_for_test(&path).unwrap();
        assert!(args.contains(&"--host".into()));
        assert!(args.contains(&"0.0.0.0".into()));
        assert!(args.contains(&"--audit-log".into()));
        assert!(args.contains(&"--skip".into()));
        assert!(!args.contains(&"--verbose".into()));
        assert!(!args.contains(&"--tls-client-ca".into()));
    }

    fn expand_for_test(path: &std::path::Path) -> Result<Vec<OsString>, String> {
        let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let value: Value = serde_json::from_str(&content).map_err(|e| e.to_string())?;
        let object = value.as_object().unwrap();
        let mut output = Vec::new();
        for (key, value) in object {
            let flag = format!("--{}", key.replace('_', "-"));
            match value {
                Value::String(value) => {
                    output.push(flag.into());
                    output.push(value.into());
                }
                Value::Number(value) => {
                    output.push(flag.into());
                    output.push(value.to_string().into());
                }
                Value::Bool(true) => output.push(flag.into()),
                Value::Array(values) => {
                    for value in values {
                        output.push(flag.clone().into());
                        output.push(value.as_str().unwrap().into());
                    }
                }
                _ => {}
            }
        }
        Ok(output)
    }
}
