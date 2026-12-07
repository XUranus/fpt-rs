//! HTTP client for a standalone FSM service.

use reqwest::Client;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

use crate::storage::model::{FsmError, GcReport, PrepareRequest, ResourceLease, RestoreReference};

#[derive(Clone)]
pub struct FsClient {
    base_url: String,
    token: Option<String>,
    http: Client,
}

impl FsClient {
    pub fn new(base_url: impl Into<String>) -> Result<Self, FsmError> {
        Self::build(base_url, None, None, None, None)
    }

    pub fn with_token(
        base_url: impl Into<String>,
        token: impl Into<String>,
    ) -> Result<Self, FsmError> {
        Self::build(base_url, Some(token.into()), None, None, None)
    }

    pub fn with_ca(
        base_url: impl Into<String>,
        token: Option<String>,
        ca: impl AsRef<std::path::Path>,
    ) -> Result<Self, FsmError> {
        Self::build(base_url, token, Some(ca.as_ref()), None, None)
    }

    pub fn with_tls(
        base_url: impl Into<String>,
        token: Option<String>,
        ca: impl AsRef<std::path::Path>,
        cert: impl AsRef<std::path::Path>,
        key: impl AsRef<std::path::Path>,
    ) -> Result<Self, FsmError> {
        Self::build(
            base_url,
            token,
            Some(ca.as_ref()),
            Some(cert.as_ref()),
            Some(key.as_ref()),
        )
    }

    fn build(
        base_url: impl Into<String>,
        token: Option<String>,
        ca: Option<&std::path::Path>,
        cert: Option<&std::path::Path>,
        key: Option<&std::path::Path>,
    ) -> Result<Self, FsmError> {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        if base_url.is_empty() {
            return Err(FsmError::InvalidArgument("FSM URL is empty".into()));
        }
        let http = crate::tls::client_builder(ca, cert, key)
            .map_err(FsmError::Backend)?
            .build()
            .map_err(|err| FsmError::Backend(format!("build HTTP client: {err}")))?;
        Ok(Self {
            base_url,
            token,
            http,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub async fn prepare(&self, request: &PrepareRequest) -> Result<ResourceLease, FsmError> {
        self.post("/fsm/leases", request).await
    }

    pub async fn prepare_restore(
        &self,
        reference: &RestoreReference,
        request: &PrepareRequest,
    ) -> Result<ResourceLease, FsmError> {
        self.post(
            "/fsm/restore",
            &serde_json::json!({ "reference": reference, "request": request }),
        )
        .await
    }

    pub async fn list(&self) -> Result<Vec<ResourceLease>, FsmError> {
        self.request("GET", "/fsm/leases", None::<&()>).await
    }

    pub async fn destroy_copy(&self, lease_id: &str) -> Result<(), FsmError> {
        self.request::<(), Value>("DELETE", &format!("/fsm/leases/{lease_id}"), None)
            .await
            .map(|_| ())
    }

    pub async fn activate(&self, lease_id: &str) -> Result<ResourceLease, FsmError> {
        self.post_empty(&format!("/fsm/leases/{lease_id}/activate"))
            .await
    }

    pub async fn finalize(&self, lease_id: &str) -> Result<ResourceLease, FsmError> {
        self.post_empty(&format!("/fsm/leases/{lease_id}/finalize"))
            .await
    }

    pub async fn release(&self, lease_id: &str) -> Result<ResourceLease, FsmError> {
        self.post_empty(&format!("/fsm/leases/{lease_id}/release"))
            .await
    }

    pub async fn abort(
        &self,
        lease_id: &str,
        delete_copy: bool,
    ) -> Result<ResourceLease, FsmError> {
        self.post(
            &format!("/fsm/leases/{lease_id}/abort"),
            &serde_json::json!({ "delete_copy": delete_copy }),
        )
        .await
    }

    pub async fn set_retention(
        &self,
        lease_id: &str,
        retention_until_unix: Option<u64>,
    ) -> Result<ResourceLease, FsmError> {
        self.post(
            &format!("/fsm/leases/{lease_id}/retention"),
            &serde_json::json!({ "retention_until_unix": retention_until_unix }),
        )
        .await
    }

    pub async fn gc(&self, _now_unix: u64) -> Result<GcReport, FsmError> {
        self.post_empty("/fsm/gc").await
    }

    pub async fn detach_repo(&self, repo_id: &str) -> Result<(), FsmError> {
        self.post_empty::<Value>(&format!("/fsm/repos/{repo_id}/detach"))
            .await
            .map(|_| ())
    }

    pub async fn grow_repo(&self, repo_id: &str, additional_bytes: u64) -> Result<(), FsmError> {
        self.post::<_, Value>(
            &format!("/fsm/repos/{repo_id}/grow"),
            &serde_json::json!({ "additional_bytes": additional_bytes }),
        )
        .await
        .map(|_| ())
    }

    pub async fn destroy_repo(&self, repo_id: &str) -> Result<usize, FsmError> {
        let value = self
            .request::<Value, Value>("DELETE", &format!("/fsm/repos/{repo_id}"), None)
            .await?;
        Ok(value.get("leases").and_then(Value::as_u64).unwrap_or(0) as usize)
    }

    async fn post<P: Serialize, R: DeserializeOwned>(
        &self,
        path: &str,
        body: &P,
    ) -> Result<R, FsmError> {
        self.request("POST", path, Some(body)).await
    }

    async fn post_empty<R: DeserializeOwned>(&self, path: &str) -> Result<R, FsmError> {
        self.request("POST", path, Some(&serde_json::json!({})))
            .await
    }

    async fn request<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: Option<&P>,
    ) -> Result<R, FsmError> {
        let url = format!("{}{}", self.base_url, path);
        let mut request = self.http.request(
            reqwest::Method::from_bytes(method.as_bytes())
                .map_err(|err| FsmError::InvalidArgument(err.to_string()))?,
            &url,
        );
        if let Some(body) = body {
            request = request.json(body);
        }
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        let response = request
            .send()
            .await
            .map_err(|err| FsmError::Backend(format!("FSM request failed: {err}")))?;
        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            return Err(FsmError::Backend(format!(
                "FSM service returned HTTP {status}: {text}"
            )));
        }
        response
            .json()
            .await
            .map_err(|err| FsmError::Backend(format!("invalid FSM response: {err}")))
    }
}
