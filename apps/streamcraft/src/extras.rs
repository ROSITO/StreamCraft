//! GUI extras: desktop notifications, update check, via-app bridge glue.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use streamcraft_core::agent::via_app::{self, ViaAppRequest, ViaAppResponse};
use tokio::sync::oneshot;

/// Request forwarded from the via-app TCP task to the egui thread.
pub type ViaCall = (ViaAppRequest, oneshot::Sender<ViaAppResponse>);

/// Fetch timeout (page load + HTML capture).
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(20);

pub fn notify(title: &str, body: &str) {
    let (title, body) = (title.to_string(), body.to_string());
    // Some backends block on the OS call: keep it off the UI thread.
    std::thread::spawn(move || {
        if let Err(e) = notify_rust::Notification::new()
            .appname("StreamCraft")
            .summary(&title)
            .body(&body)
            .show()
        {
            tracing::warn!(error = %e, "desktop notification failed");
        }
    });
}

/// Listen on the via-app address; forward requests to the GUI. Busy port: log and stop.
pub async fn run_via_app_server(tx: std::sync::mpsc::Sender<ViaCall>, ctx: egui::Context) {
    let tx = Arc::new(Mutex::new(tx));
    let addr = via_app::default_addr();
    // Loopback only: refuse a configured non-loopback address.
    if !addr.starts_with("127.0.0.1:") && !addr.starts_with("localhost:") && !addr.starts_with("[::1]:") {
        tracing::warn!(%addr, "via-app: non-loopback address refused");
        return;
    }
    let res = via_app::serve(&addr, move |req| {
        let tx = tx.clone();
        let ctx = ctx.clone();
        async move {
            match &req {
                ViaAppRequest::Ping => return ViaAppResponse::Pong,
                ViaAppRequest::Open { url } | ViaAppRequest::Fetch { url } => {
                    if !(url.starts_with("http://") || url.starts_with("https://")) {
                        return ViaAppResponse::Error { message: "only http/https urls".into() };
                    }
                }
            }
            let (rtx, rrx) = oneshot::channel();
            let sent = tx.lock().map(|t| t.send((req, rtx)).is_ok()).unwrap_or(false);
            if !sent {
                return ViaAppResponse::Error { message: "GUI unavailable".into() };
            }
            ctx.request_repaint();
            match tokio::time::timeout(FETCH_TIMEOUT, rrx).await {
                Ok(Ok(r)) => r,
                _ => ViaAppResponse::Error { message: "timeout waiting for page".into() },
            }
        }
    })
    .await;
    if let Err(e) = res {
        tracing::warn!(error = %e, %addr, "via-app server not started");
    }
}

/// Numeric `X.Y.Z` comparison (leading `v` and pre-release suffix ignored).
pub fn is_newer(latest: &str, current: &str) -> bool {
    fn parse(v: &str) -> Vec<u64> {
        v.trim()
            .trim_start_matches('v')
            .split(['-', '+'])
            .next()
            .unwrap_or("")
            .split('.')
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    }
    let (mut a, mut b) = (parse(latest), parse(current));
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a > b
}

/// Latest release as (version, html_url) when newer than this build.
pub async fn check_update() -> Option<(String, String)> {
    let client = reqwest::Client::builder()
        .user_agent(format!("StreamCraft/{}", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(10))
        .build()
        .ok()?;
    let log = |e: reqwest::Error| tracing::debug!(error = %e, "update check failed");
    let v: serde_json::Value = client
        .get("https://api.github.com/repos/ROSITO/StreamCraft/releases/latest")
        .send()
        .await
        .map_err(log)
        .ok()?
        .error_for_status()
        .map_err(log)
        .ok()?
        .json()
        .await
        .ok()?;
    let tag = v.get("tag_name")?.as_str()?.trim_start_matches('v').to_string();
    let url = v.get("html_url")?.as_str()?.to_string();
    is_newer(&tag, env!("CARGO_PKG_VERSION")).then_some((tag, url))
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn semver_compare() {
        assert!(is_newer("v0.4.7", "0.4.6"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.4.6", "0.4.6"));
        assert!(!is_newer("0.4.5", "0.4.6"));
        assert!(!is_newer("0.4.6-rc1", "0.4.6"));
    }
}
