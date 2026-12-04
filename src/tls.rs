//! Shared TLS helpers for service-to-service mTLS.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::Arc;

use rustls::server::WebPkiClientVerifier;
use rustls::RootCertStore;

pub fn install_crypto_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

pub fn server_config(
    cert: impl AsRef<Path>,
    key: impl AsRef<Path>,
    client_ca: Option<&Path>,
) -> Result<Arc<rustls::ServerConfig>, Box<dyn std::error::Error>> {
    install_crypto_provider();
    let certs = rustls_pemfile::certs(&mut BufReader::new(File::open(cert)?))
        .collect::<Result<Vec<_>, _>>()?;
    let key = rustls_pemfile::private_key(&mut BufReader::new(File::open(key)?))?
        .ok_or("no private key found")?;
    let config = match client_ca {
        Some(ca_path) => {
            let mut roots = RootCertStore::empty();
            for cert in rustls_pemfile::certs(&mut BufReader::new(File::open(ca_path)?)) {
                roots.add(cert?)?;
            }
            let verifier = WebPkiClientVerifier::builder(Arc::new(roots)).build()?;
            rustls::ServerConfig::builder()
                .with_client_cert_verifier(verifier)
                .with_single_cert(certs, key)?
        }
        None => rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(certs, key)?,
    };
    Ok(Arc::new(config))
}

/// Reload server certificate/key (and client CA) on SIGHUP.
pub fn spawn_reload_handler(
    tls: axum_server::tls_rustls::RustlsConfig,
    cert: std::path::PathBuf,
    key: std::path::PathBuf,
    client_ca: Option<std::path::PathBuf>,
) {
    #[cfg(unix)]
    {
        tokio::spawn(async move {
            let mut signal =
                match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()) {
                    Ok(signal) => signal,
                    Err(err) => {
                        log::warn!("failed to install SIGHUP TLS reload handler: {err}");
                        return;
                    }
                };
            loop {
                signal.recv().await;
                match server_config(&cert, &key, client_ca.as_deref()) {
                    Ok(config) => {
                        tls.reload_from_config(config);
                        log::info!("reloaded TLS certificate/key after SIGHUP");
                    }
                    Err(err) => log::warn!("failed to reload TLS config: {err}"),
                }
            }
        });
    }
    #[cfg(not(unix))]
    {
        let _ = (tls, cert, key, client_ca);
    }
}

pub fn client_builder(
    ca: Option<&Path>,
    cert: Option<&Path>,
    key: Option<&Path>,
) -> Result<reqwest::ClientBuilder, String> {
    install_crypto_provider();
    let mut builder = reqwest::Client::builder().timeout(std::time::Duration::from_secs(60));
    if let Some(ca) = ca {
        let pem = std::fs::read(ca).map_err(|e| e.to_string())?;
        builder = builder.add_root_certificate(
            reqwest::Certificate::from_pem(&pem).map_err(|e| e.to_string())?,
        );
    }
    match (cert, key) {
        (Some(cert), Some(key)) => {
            let mut pem = std::fs::read(cert).map_err(|e| e.to_string())?;
            pem.push(b'\n');
            pem.extend(std::fs::read(key).map_err(|e| e.to_string())?);
            builder = builder.identity(
                reqwest::Identity::from_pem(&pem).map_err(|e| e.to_string())?,
            );
        }
        (None, None) => {}
        _ => return Err("client certificate and key must be provided together".into()),
    }
    Ok(builder)
}
