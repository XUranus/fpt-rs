//! HTTP JSON-RPC client for a long-lived ProtectAgent daemon.

use std::path::Path;

use reqwest::{Certificate, Client, Identity};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

use crate::agent::spec::{TaskEnvelope, TaskStatusSnapshot};

#[derive(Clone)]
pub struct AgentClient {
    base_url: String,
    http: Client,
}

#[derive(Debug, serde::Deserialize)]
struct RpcResponse {
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error: Option<RpcError>,
}

#[derive(Debug, serde::Deserialize)]
struct RpcError {
    code: i64,
    message: String,
}

impl AgentClient {
    pub fn new(base_url: impl Into<String>) -> Result<Self, String> {
        Self::build(base_url, None)
    }

    /// Build a client that trusts a custom CA (server-authenticated TLS).
    pub fn with_ca(base_url: impl Into<String>, ca_file: impl AsRef<Path>) -> Result<Self, String> {
        let ca = std::fs::read(ca_file.as_ref()).map_err(|e| e.to_string())?;
        Self::build(base_url, Some((ca, None)))
    }

    /// Build a client with a custom CA and client certificate/key (mTLS).
    pub fn with_tls(
        base_url: impl Into<String>,
        ca_file: impl AsRef<Path>,
        cert_file: impl AsRef<Path>,
        key_file: impl AsRef<Path>,
    ) -> Result<Self, String> {
        let ca = std::fs::read(ca_file.as_ref()).map_err(|e| e.to_string())?;
        let mut pem = std::fs::read(cert_file.as_ref()).map_err(|e| e.to_string())?;
        pem.push(b'\n');
        pem.extend(std::fs::read(key_file.as_ref()).map_err(|e| e.to_string())?);
        Self::build(base_url, Some((ca, Some(pem))))
    }

    fn build(
        base_url: impl Into<String>,
        tls: Option<(Vec<u8>, Option<Vec<u8>>)>,
    ) -> Result<Self, String> {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        if base_url.is_empty() {
            return Err("agent URL is empty".to_string());
        }
        let mut builder = Client::builder().timeout(std::time::Duration::from_secs(30));
        if let Some((ca, identity_pem)) = tls {
            builder = builder
                .add_root_certificate(Certificate::from_pem(&ca).map_err(|e| e.to_string())?);
            if let Some(identity_pem) = identity_pem {
                builder =
                    builder.identity(Identity::from_pem(&identity_pem).map_err(|e| e.to_string())?);
            }
        }
        let http = builder.build().map_err(|e| e.to_string())?;
        Ok(Self { base_url, http })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub async fn submit(&self, envelope: &TaskEnvelope) -> Result<TaskStatusSnapshot, String> {
        self.call("task.submit", envelope).await
    }

    pub async fn get(&self, uuid: &str) -> Result<TaskStatusSnapshot, String> {
        self.call("task.get", &serde_json::json!({ "uuid": uuid }))
            .await
    }

    pub async fn list(&self) -> Result<Vec<TaskStatusSnapshot>, String> {
        self.call("task.list", &serde_json::json!({})).await
    }

    pub async fn logs(&self, uuid: &str) -> Result<String, String> {
        self.call("task.logs", &serde_json::json!({ "uuid": uuid }))
            .await
    }

    pub async fn cancel(&self, uuid: &str) -> Result<TaskStatusSnapshot, String> {
        self.call("task.cancel", &serde_json::json!({ "uuid": uuid }))
            .await
    }

    pub async fn index_list(&self, params: &Value) -> Result<Value, String> {
        self.call("copy.index_list", params).await
    }

    pub async fn index_status(&self, params: &Value) -> Result<Value, String> {
        self.call("copy.index_status", params).await
    }

    async fn call<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: &P,
    ) -> Result<R, String> {
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        });
        let response = self
            .http
            .post(format!("{}/rpc", self.base_url))
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("agent request failed: {e}"))?;
        if !response.status().is_success() {
            return Err(format!(
                "agent returned HTTP {}: {}",
                response.status(),
                response.text().await.unwrap_or_default()
            ));
        }
        let envelope: RpcResponse = response
            .json()
            .await
            .map_err(|e| format!("invalid agent response: {e}"))?;
        if let Some(error) = envelope.error {
            return Err(format!("agent error {}: {}", error.code, error.message));
        }
        let value = envelope
            .result
            .ok_or_else(|| "agent response has no result".to_string())?;
        serde_json::from_value(value).map_err(|e| format!("invalid agent result: {e}"))
    }
}
