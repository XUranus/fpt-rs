//! Local/remote FSM handle used by ProtectServer.

use crate::storage::client::FsClient;
use crate::storage::http::FsHttpState;
use crate::storage::model::{FsmError, GcReport, PrepareRequest, ResourceLease, RestoreReference};
use crate::storage::{FsManager, ManagedBackend};

#[derive(Clone)]
pub enum FsHandle {
    Local(FsManager<ManagedBackend>),
    Remote(FsClient),
}

impl FsHandle {
    pub fn remote(url: impl Into<String>) -> Result<Self, FsmError> {
        Ok(Self::Remote(FsClient::new(url)?))
    }

    pub fn remote_with_token(
        url: impl Into<String>,
        token: Option<String>,
    ) -> Result<Self, FsmError> {
        let client = match token {
            Some(token) => FsClient::with_token(url, token)?,
            None => FsClient::new(url)?,
        };
        Ok(Self::Remote(client))
    }

    pub fn remote_with_ca(
        url: impl Into<String>,
        token: Option<String>,
        ca: impl AsRef<std::path::Path>,
    ) -> Result<Self, FsmError> {
        Ok(Self::Remote(FsClient::with_ca(url, token, ca)?))
    }

    pub fn remote_with_tls(
        url: impl Into<String>,
        token: Option<String>,
        ca: impl AsRef<std::path::Path>,
        cert: impl AsRef<std::path::Path>,
        key: impl AsRef<std::path::Path>,
    ) -> Result<Self, FsmError> {
        Ok(Self::Remote(FsClient::with_tls(url, token, ca, cert, key)?))
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Self::Local(_))
    }

    pub fn local_router(&self) -> Option<axum::Router> {
        match self {
            Self::Local(fsm) => Some(crate::storage::http::router(fsm.clone())),
            Self::Remote(_) => None,
        }
    }

    pub fn http_state(&self) -> Option<FsHttpState> {
        match self {
            Self::Local(fsm) => Some(FsHttpState { fsm: fsm.clone() }),
            Self::Remote(_) => None,
        }
    }

    pub async fn prepare(&self, request: PrepareRequest) -> Result<ResourceLease, FsmError> {
        match self {
            Self::Local(fsm) => fsm.prepare(request),
            Self::Remote(client) => client.prepare(&request).await,
        }
    }

    pub async fn prepare_restore(
        &self,
        reference: RestoreReference,
        request: PrepareRequest,
    ) -> Result<ResourceLease, FsmError> {
        match self {
            Self::Local(fsm) => fsm.prepare_restore(reference, request),
            Self::Remote(client) => client.prepare_restore(&reference, &request).await,
        }
    }

    pub async fn list(&self) -> Result<Vec<ResourceLease>, FsmError> {
        match self {
            Self::Local(fsm) => Ok(fsm.list()),
            Self::Remote(client) => client.list().await,
        }
    }

    pub async fn destroy_copy(&self, lease_id: &str) -> Result<(), FsmError> {
        match self {
            Self::Local(fsm) => fsm.destroy_copy(lease_id),
            Self::Remote(client) => client.destroy_copy(lease_id).await,
        }
    }

    pub async fn activate(&self, lease_id: &str) -> Result<ResourceLease, FsmError> {
        match self {
            Self::Local(fsm) => fsm.activate(lease_id),
            Self::Remote(client) => client.activate(lease_id).await,
        }
    }

    pub async fn finalize(&self, lease_id: &str) -> Result<ResourceLease, FsmError> {
        match self {
            Self::Local(fsm) => fsm.finalize(lease_id),
            Self::Remote(client) => client.finalize(lease_id).await,
        }
    }

    pub async fn release(&self, lease_id: &str) -> Result<ResourceLease, FsmError> {
        match self {
            Self::Local(fsm) => fsm.release(lease_id),
            Self::Remote(client) => client.release(lease_id).await,
        }
    }

    pub async fn abort(
        &self,
        lease_id: &str,
        delete_copy: bool,
    ) -> Result<ResourceLease, FsmError> {
        match self {
            Self::Local(fsm) => fsm.abort(lease_id, delete_copy),
            Self::Remote(client) => client.abort(lease_id, delete_copy).await,
        }
    }

    pub async fn gc(&self, now_unix: u64) -> Result<GcReport, FsmError> {
        match self {
            Self::Local(fsm) => fsm.gc(now_unix),
            Self::Remote(client) => client.gc(now_unix).await,
        }
    }

    pub async fn shutdown(&self) -> Result<(), FsmError> {
        match self {
            Self::Local(fsm) => fsm.shutdown(),
            Self::Remote(_) => Ok(()),
        }
    }
}
