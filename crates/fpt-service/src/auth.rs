//! Small role-based bearer-token authentication for service APIs.

use std::collections::HashMap;
use std::path::Path;

use axum::{
    extract::{Request, State},
    http::{Method, StatusCode},
    middleware::Next,
    response::Response,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Viewer,
    Operator,
    Admin,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Viewer => "viewer",
            Role::Operator => "operator",
            Role::Admin => "admin",
        }
    }
}

impl std::str::FromStr for Role {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "viewer" => Ok(Role::Viewer),
            "operator" => Ok(Role::Operator),
            "admin" => Ok(Role::Admin),
            other => Err(format!("invalid role: {other}")),
        }
    }
}

#[derive(Debug, Deserialize)]
struct TokenEntry {
    token: String,
    role: Role,
}

#[derive(Debug, Deserialize)]
struct TokenFile {
    tokens: Vec<TokenEntry>,
}

#[derive(Debug, Clone)]
pub struct Auth {
    tokens: HashMap<String, Role>,
}

impl Auth {
    pub fn from_sources(
        legacy_token: Option<String>,
        tokens_file: Option<&Path>,
    ) -> Result<Option<Self>, String> {
        let mut tokens = HashMap::new();
        if let Some(token) = legacy_token {
            tokens.insert(token, Role::Admin);
        }
        if let Some(path) = tokens_file {
            let content = std::fs::read_to_string(path).map_err(|err| err.to_string())?;
            let file: TokenFile = serde_json::from_str(&content)
                .map_err(|err| format!("invalid token file: {err}"))?;
            for entry in file.tokens {
                if entry.token.is_empty() {
                    return Err("token file contains an empty token".to_string());
                }
                tokens.insert(entry.token, entry.role);
            }
        }
        if tokens.is_empty() {
            Ok(None)
        } else {
            Ok(Some(Self { tokens }))
        }
    }

    pub fn role_for(&self, token: &str) -> Option<Role> {
        self.tokens.get(token).copied()
    }

    pub async fn middleware(
        State(auth): State<std::sync::Arc<Auth>>,
        request: Request,
        next: Next,
    ) -> Result<Response, StatusCode> {
        let token = request
            .headers()
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .or_else(|| {
                request
                    .headers()
                    .get("x-fpt-token")
                    .and_then(|value| value.to_str().ok())
            });
        let Some(role) = token.and_then(|token| auth.role_for(token)) else {
            return Err(StatusCode::UNAUTHORIZED);
        };
        let required = required_role(request.method());
        if role < required {
            return Err(StatusCode::FORBIDDEN);
        }
        let mut request = request;
        request.extensions_mut().insert(role);
        let mut response = next.run(request).await;
        response.extensions_mut().insert(role);
        Ok(response)
    }
}

pub fn required_role(method: &Method) -> Role {
    match *method {
        Method::GET | Method::HEAD | Method::OPTIONS => Role::Viewer,
        Method::DELETE => Role::Admin,
        _ => Role::Operator,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_token_is_admin() {
        let auth = Auth::from_sources(Some("secret".into()), None)
            .unwrap()
            .unwrap();
        assert_eq!(auth.role_for("secret"), Some(Role::Admin));
        assert_eq!(auth.role_for("wrong"), None);
    }

    #[test]
    fn method_roles_are_ordered() {
        assert!(Role::Admin >= Role::Operator);
        assert!(Role::Operator >= Role::Viewer);
        assert_eq!(required_role(&Method::GET), Role::Viewer);
        assert_eq!(required_role(&Method::POST), Role::Operator);
        assert_eq!(required_role(&Method::DELETE), Role::Admin);
    }
}
