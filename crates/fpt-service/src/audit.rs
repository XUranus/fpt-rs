//! Lightweight JSON-lines audit logging for service APIs.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::{
    extract::{Request, State},
    middleware::Next,
    response::Response,
};

#[derive(Clone)]
pub struct AuditLog {
    service: &'static str,
    path: PathBuf,
    file: Arc<Mutex<std::fs::File>>,
}

impl AuditLog {
    pub fn new(service: &'static str, path: impl AsRef<Path>) -> std::io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(Self {
            service,
            path,
            file: Arc::new(Mutex::new(file)),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub async fn middleware(
        State(audit): State<AuditLog>,
        request: Request,
        next: Next,
    ) -> Response {
        let method = request.method().to_string();
        let uri = request.uri().to_string();
        let started = Instant::now();
        let response = next.run(request).await;
        let status = response.status().as_u16();
        let role = response
            .extensions()
            .get::<crate::auth::Role>()
            .map(|role| format!("{role:?}").to_lowercase())
            .unwrap_or_else(|| "anonymous".to_string());
        let elapsed_ms = started.elapsed().as_millis();
        let line = format!(
            "{{\"ts\":\"{}\",\"service\":\"{}\",\"method\":\"{}\",\"path\":\"{}\",\"status\":{},\"role\":\"{}\",\"elapsed_ms\":{}}}\n",
            chrono::Utc::now().to_rfc3339(),
            audit.service,
            json_escape(&method),
            json_escape(&uri),
            status,
            role,
            elapsed_ms
        );
        if let Ok(mut file) = audit.file.lock() {
            let _ = file.write_all(line.as_bytes());
            let _ = file.flush();
        }
        response
    }
}

fn json_escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}
