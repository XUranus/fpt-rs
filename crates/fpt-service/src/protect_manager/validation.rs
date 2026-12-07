//! Input validation for ProtectManager resources.

use std::net::IpAddr;

use crate::protect_manager::PmError;

const MAX_NAME_CHARS: usize = 64;
const MAX_PROTECTION_NAME_CHARS: usize = 128;
const MAX_RETENTION_SECS: u64 = 100 * 365 * 24 * 60 * 60;
const MAX_SLA_SECS: u64 = 10 * 365 * 24 * 60 * 60;

pub(crate) fn normalize_host(
    name: &str,
    address: &str,
    agent_url: &str,
) -> Result<(String, String, String), PmError> {
    let name = validate_display_name(name, "host name", 2, MAX_NAME_CHARS)?;
    let address = address.trim();
    if !address.is_empty() {
        validate_address(address)?;
    }
    let agent_url = normalize_agent_url(agent_url)?;
    Ok((name, address.to_string(), agent_url))
}

pub(crate) fn validate_agent_url(agent_url: &str) -> Result<String, PmError> {
    normalize_agent_url(agent_url)
}

fn normalize_agent_url(raw: &str) -> Result<String, PmError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(PmError::Invalid("agent URL is required".into()));
    }
    let mut url = reqwest::Url::parse(raw).map_err(|_| {
        PmError::Invalid("agent URL must be a valid http:// or https:// URL".into())
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(PmError::Invalid(
            "agent URL must use http:// or https://".into(),
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(PmError::Invalid(
            "agent URL must not contain credentials".into(),
        ));
    }
    if url.host_str().is_none() {
        return Err(PmError::Invalid("agent URL must include a host".into()));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(PmError::Invalid(
            "agent URL must not contain a query or fragment".into(),
        ));
    }
    if url.path() != "/" && !url.path().is_empty() {
        return Err(PmError::Invalid(
            "agent URL must point to the agent origin, without a path".into(),
        ));
    }
    url.set_path("");
    Ok(url.as_str().trim_end_matches('/').to_string())
}

fn validate_address(address: &str) -> Result<(), PmError> {
    if address.parse::<IpAddr>().is_ok() {
        return Ok(());
    }
    let parts = address.split('.').collect::<Vec<_>>();
    if parts.len() == 4
        && parts
            .iter()
            .all(|part| part.chars().all(|c| c.is_ascii_digit()))
    {
        if parts
            .iter()
            .all(|part| part.parse::<u16>().is_ok_and(|value| value <= 255))
        {
            return Ok(());
        }
        return Err(PmError::Invalid(
            "address is not a valid IP or hostname".into(),
        ));
    }
    let host = address.trim_end_matches('.');
    if host.is_empty() || host.len() > 253 {
        return Err(PmError::Invalid(
            "address is not a valid IP or hostname".into(),
        ));
    }
    for label in host.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return Err(PmError::Invalid(
                "address is not a valid IP or hostname".into(),
            ));
        }
    }
    Ok(())
}

pub fn validate_backup_paths(paths: &[String]) -> Result<Vec<String>, PmError> {
    if paths.is_empty() {
        return Err(PmError::Invalid(
            "select at least one file or directory".into(),
        ));
    }
    let mut normalized = Vec::with_capacity(paths.len());
    for path in paths {
        normalized.push(normalize_location(path, "backup path", true)?);
    }
    for (index, left) in normalized.iter().enumerate() {
        for right in normalized.iter().skip(index + 1) {
            if paths_overlap(left, right) {
                return Err(PmError::Invalid(format!(
                    "backup paths must not contain each other: {left} and {right}"
                )));
            }
        }
    }
    Ok(normalized)
}

fn paths_overlap(left: &str, right: &str) -> bool {
    let left = comparable_path(left);
    let right = comparable_path(right);
    path_contains(&left, &right) || path_contains(&right, &left)
}

fn comparable_path(path: &str) -> String {
    let mut value = path.replace('\\', "/");
    while value.len() > 1 && value.ends_with('/') {
        value.pop();
    }
    value
}

fn path_contains(parent: &str, child: &str) -> bool {
    if parent == child {
        return true;
    }
    if parent == "/" {
        return child.starts_with('/');
    }
    child
        .strip_prefix(parent)
        .is_some_and(|rest| rest.starts_with('/'))
}

pub fn validate_backup_inputs(
    source: &str,
    target: &str,
    format: &str,
    retention_secs: Option<u64>,
) -> Result<(String, String, String, String), PmError> {
    normalize_protection("Backup task", source, target, format, retention_secs)
}

pub(crate) fn normalize_protection_type(value: &str) -> Result<String, PmError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "fileset" | "file" | "file_set" => Ok("fileset".to_string()),
        "volume" | "block" => Ok("volume".to_string()),
        other => Err(PmError::Invalid(format!(
            "unsupported protection type: {other}"
        ))),
    }
}

pub(crate) fn normalize_protection(
    name: &str,
    source: &str,
    target: &str,
    format: &str,
    retention_secs: Option<u64>,
) -> Result<(String, String, String, String), PmError> {
    let name = validate_display_name(name, "protection name", 2, MAX_PROTECTION_NAME_CHARS)?;
    let source = normalize_location(source, "source", true)?;
    let target = normalize_location(target, "target", false)?;
    let format = match format.trim() {
        "" | "common" => "common".to_string(),
        "aggregated" | "aggr" => "aggregated".to_string(),
        other => {
            return Err(PmError::Invalid(format!(
                "unsupported backup format: {other}"
            )))
        }
    };
    if let Some(secs) = retention_secs {
        if secs > MAX_RETENTION_SECS {
            return Err(PmError::Invalid(
                "retention must be no more than 100 years".into(),
            ));
        }
    }
    Ok((name, source, target, format))
}

fn normalize_location(raw: &str, field: &str, required: bool) -> Result<String, PmError> {
    let value = raw.trim();
    if value.is_empty() {
        if required {
            return Err(PmError::Invalid(format!("{field} is required")));
        }
        return Ok(String::new());
    }
    if value.chars().any(|c| c.is_control()) {
        return Err(PmError::Invalid(format!(
            "{field} must not contain control characters"
        )));
    }
    if value.starts_with("nfs://") || value.starts_with("smb://") || value.starts_with("cifs://") {
        let url = reqwest::Url::parse(value)
            .map_err(|_| PmError::Invalid(format!("{field} is not a valid URL")))?;
        if url.host_str().is_none() {
            return Err(PmError::Invalid(format!("{field} URL must include a host")));
        }
        if url.path().is_empty() || url.path() == "/" {
            return Err(PmError::Invalid(format!(
                "{field} URL must include a share or export path"
            )));
        }
        return Ok(value.to_string());
    }
    if value.contains("://") {
        return Err(PmError::Invalid(format!(
            "{field} must be an absolute path or an nfs:// / smb:// URL"
        )));
    }
    let windows_drive = value.len() >= 3
        && value.as_bytes()[0].is_ascii_alphabetic()
        && value.as_bytes()[1] == b':'
        && matches!(value.as_bytes()[2], b'\\' | b'/');
    if !value.starts_with('/') && !windows_drive {
        return Err(PmError::Invalid(format!(
            "{field} must be an absolute path"
        )));
    }
    Ok(value.to_string())
}

pub(crate) fn validate_display_name(
    raw: &str,
    field: &str,
    min_chars: usize,
    max_chars: usize,
) -> Result<String, PmError> {
    let name = raw.trim();
    let count = name.chars().count();
    if count < min_chars {
        return Err(PmError::Invalid(format!(
            "{field} must be at least {min_chars} characters"
        )));
    }
    if count > max_chars {
        return Err(PmError::Invalid(format!(
            "{field} must be at most {max_chars} characters"
        )));
    }
    if name.chars().any(|c| c.is_control()) {
        return Err(PmError::Invalid(format!(
            "{field} must not contain control characters"
        )));
    }
    let valid = name
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-' | '(' | ')' | '@'));
    if !valid {
        return Err(PmError::Invalid(format!(
            "{field} contains unsupported characters"
        )));
    }
    Ok(name.to_string())
}

pub(crate) fn validate_sla_interval(interval_secs: u64) -> Result<(), PmError> {
    if interval_secs < 60 {
        return Err(PmError::Invalid(
            "schedule interval must be at least 60 seconds".into(),
        ));
    }
    if interval_secs > MAX_SLA_SECS {
        return Err(PmError::Invalid(
            "schedule interval must be no more than 10 years".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_inputs_are_normalized_and_validated() {
        let (name, address, url) =
            normalize_host(" Office PC ", "192.168.1.10", " https://agent.local:3900/ ").unwrap();
        assert_eq!(name, "Office PC");
        assert_eq!(address, "192.168.1.10");
        assert_eq!(url, "https://agent.local:3900");
        assert!(normalize_host("x", "", "http://127.0.0.1:3900").is_err());
        assert!(normalize_host("host", "999.1.1.1", "http://127.0.0.1:3900").is_err());
        assert!(normalize_host("host", "", "ftp://127.0.0.1").is_err());
        assert!(normalize_host("host", "", "http://127.0.0.1:3900/api").is_err());
        assert!(normalize_host("host", "", "http://user:pass@127.0.0.1:3900").is_err());
    }

    #[test]
    fn protection_inputs_are_validated() {
        let (name, source, target, format) =
            normalize_protection("Documents", "/home/me/Documents", "", "aggr", Some(86_400))
                .unwrap();
        assert_eq!(name, "Documents");
        assert_eq!(source, "/home/me/Documents");
        assert_eq!(target, "");
        assert_eq!(format, "aggregated");
        assert!(normalize_protection("Prot", "relative/path", "", "common", None).is_err());
        assert!(normalize_protection("Prot", "/data", "", "zip", None).is_err());
        assert!(normalize_protection("Prot", "nfs://host", "", "common", None).is_err());
        assert!(normalize_protection("Prot", "/data", "/target", "common", None).is_ok());
        assert!(normalize_protection("Prot", "/data", "", "common", Some(u64::MAX)).is_err());
    }

    #[test]
    fn backup_paths_reject_containment_and_duplicates() {
        let paths = validate_backup_paths(&[
            "/home/me/docs".into(),
            "/home/me/photos".into(),
            "/etc/hosts".into(),
        ])
        .unwrap();
        assert_eq!(paths.len(), 3);
        assert!(validate_backup_paths(&["/home/me".into(), "/home/me/docs".into(),]).is_err());
        assert!(validate_backup_paths(&["/home/me".into(), "/home/me".into(),]).is_err());
        assert!(validate_backup_paths(&["/".into(), "/etc".into()]).is_err());
        assert!(validate_backup_paths(&["relative".into()]).is_err());
    }

    #[test]
    fn schedules_have_sane_bounds() {
        assert!(validate_sla_interval(59).is_err());
        assert!(validate_sla_interval(60).is_ok());
        assert!(validate_sla_interval(MAX_SLA_SECS).is_ok());
        assert!(validate_sla_interval(MAX_SLA_SECS + 1).is_err());
    }
}
