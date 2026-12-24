//! HTTPS without anything to configure: the certificate is requested by the web player through
//! `/get-https` when somebody signs in, and is used as soon as it is on disk, without a restart.

use crate::routes::system::ServerSettings;
use axum::Router;
use axum_server::tls_rustls::RustlsConfig;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const CHECK_EVERY: Duration = Duration::from_secs(3);

/// The address other devices of the network reach this computer at. Nothing is sent: connecting
/// a UDP socket only makes the system choose the interface.
fn lan_address() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

fn is_local(address: &str) -> bool {
    if_addrs::get_if_addrs()
        .map(|all| all.iter().any(|i| i.ip().to_string() == address))
        .unwrap_or(true)
}

/// With `STREMIO_AUTO_HTTPS=1` or `--auto-https` (used by the installers), `remoteHttps` follows this computer's
/// address: it is filled in when empty and corrected when the address no longer exists here.
pub fn choose_address(settings: &mut ServerSettings) {
    if std::env::var("STREMIO_AUTO_HTTPS").as_deref() != Ok("1") && !std::env::args().any(|arg| arg == "--auto-https") {
        return;
    }
    let current = settings.remote_https.as_deref().unwrap_or("");
    if !current.is_empty() && is_local(current) {
        return;
    }
    if let Some(ip) = lan_address() {
        tracing::info!(%ip, "HTTPS address chosen for this computer");
        settings.remote_https = Some(ip.to_string());
    }
}

fn modified(cert: &Path, key: &Path) -> Option<(SystemTime, SystemTime)> {
    let time = |path: &Path| std::fs::metadata(path).and_then(|m| m.modified()).ok();
    Some((time(cert)?, time(key)?))
}

/// Waits for a certificate, serves HTTPS with it, and loads each new one that replaces it.
pub async fn serve(addr: SocketAddr, cert: PathBuf, key: PathBuf, app: Router) {
    let mut announced = false;
    let (config, mut loaded) = loop {
        if let Some(found) = modified(&cert, &key) {
            match RustlsConfig::from_pem_file(&cert, &key).await {
                Ok(config) => break (config, found),
                Err(error) => tracing::warn!(%error, "HTTPS certificate not usable yet"),
            }
        } else if !announced {
            announced = true;
            tracing::info!("No HTTPS certificate yet: it is requested when someone signs in to the web player");
        }
        tokio::time::sleep(CHECK_EVERY).await;
    };
    tracing::info!("Starting HTTPS server on {addr}");
    let reload = config.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(CHECK_EVERY).await;
            let Some(found) = modified(&cert, &key).filter(|found| *found != loaded) else { continue };
            match reload.reload_from_pem_file(&cert, &key).await {
                Ok(()) => {
                    loaded = found;
                    tracing::info!("HTTPS certificate renewed");
                }
                // The two files are written one after the other: tried again at the next check.
                Err(error) => tracing::warn!(%error, "new HTTPS certificate not usable yet"),
            }
        }
    });
    if let Err(error) = axum_server::bind_rustls(addr, config)
        .serve(app.into_make_service_with_connect_info::<SocketAddr>())
        .await
    {
        tracing::error!(%error, "HTTPS server error");
    }
}
