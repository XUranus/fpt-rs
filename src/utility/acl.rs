//! Platform ACL formatting helpers.

use std::path::Path;

/// Return a textual ACL representation for `path`, when the platform supports it.
#[cfg(target_os = "linux")]
pub fn acl_text(path: &Path) -> Option<String> {
    use exacl::getfacl;

    match getfacl(path, None) {
        Ok(entries) => {
            let text = entries
                .iter()
                .map(|entry| entry.to_string())
                .collect::<Vec<_>>()
                .join("\n");
            (!text.is_empty()).then_some(text)
        }
        Err(_) => None,
    }
}

/// ACL extraction is a no-op on platforms without ACL support.
#[cfg(not(target_os = "linux"))]
pub fn acl_text(_path: &Path) -> Option<String> {
    None
}
