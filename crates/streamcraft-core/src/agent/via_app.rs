//! Local command bridge GUI ↔ CLI (`--via-app`).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

#[derive(Debug, Error)]
pub enum ViaAppError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("via-app server not reachable on {0}")]
    NotReachable(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum ViaAppRequest {
    Fetch { url: String },
    Open { url: String },
    Ping,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ViaAppResponse {
    Pong,
    Html { url: String, html: String, title: Option<String> },
    Error { message: String },
    Opened { url: String },
}

pub fn default_addr() -> String {
    std::env::var("STREAMCRAFT_VIA_APP").or_else(|_| std::env::var("OPENSTREAM_VIA_APP"))
        .unwrap_or_else(|_| "127.0.0.1:8787".into())
}

pub fn inbox_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("StreamCraft")
        .join("inbox")
}

/// CLI client: send one JSON line request, read one JSON line response.
pub async fn request(req: ViaAppRequest) -> Result<ViaAppResponse, ViaAppError> {
    let addr = default_addr();
    let stream = TcpStream::connect(&addr)
        .await
        .map_err(|_| ViaAppError::NotReachable(addr.clone()))?;
    let (reader, mut writer) = stream.into_split();
    let line = serde_json::to_string(&req)? + "\n";
    writer.write_all(line.as_bytes()).await?;
    let mut lines = BufReader::new(reader).lines();
    let Some(resp_line) = lines.next_line().await? else {
        return Ok(ViaAppResponse::Error {
            message: "empty response".into(),
        });
    };
    Ok(serde_json::from_str(&resp_line)?)
}

/// GUI host: bind `addr` and answer requests with `handler` (one JSON line in, one out).
pub async fn serve<F, Fut>(addr: &str, handler: F) -> Result<(), ViaAppError>
where
    F: Fn(ViaAppRequest) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = ViaAppResponse> + Send + 'static,
{
    let listener = TcpListener::bind(addr).await?;
    tracing::info!(%addr, "via-app listening");
    serve_listener(listener, handler).await
}

pub async fn serve_listener<F, Fut>(listener: TcpListener, handler: F) -> Result<(), ViaAppError>
where
    F: Fn(ViaAppRequest) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = ViaAppResponse> + Send + 'static,
{
    let handler = std::sync::Arc::new(handler);
    loop {
        let (socket, _) = listener.accept().await?;
        let handler = handler.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_conn(socket, handler).await {
                tracing::warn!(error = %e, "via-app connection error");
            }
        });
    }
}

async fn handle_conn<F, Fut>(stream: TcpStream, handler: std::sync::Arc<F>) -> Result<(), ViaAppError>
where
    F: Fn(ViaAppRequest) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = ViaAppResponse> + Send + 'static,
{
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    while let Some(line) = lines.next_line().await? {
        let resp = match serde_json::from_str::<ViaAppRequest>(&line) {
            Ok(req) => handler(req).await,
            Err(e) => ViaAppResponse::Error { message: format!("bad request: {e}") },
        };
        let out = serde_json::to_string(&resp)? + "\n";
        writer.write_all(out.as_bytes()).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ping_over_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(serve_listener(listener, |req| async move {
            match req {
                ViaAppRequest::Ping => ViaAppResponse::Pong,
                _ => ViaAppResponse::Error { message: "no".into() },
            }
        }));
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(b"{\"cmd\":\"ping\"}\n").await.unwrap();
        let mut lines = BufReader::new(s).lines();
        let line = lines.next_line().await.unwrap().unwrap();
        assert!(matches!(serde_json::from_str(&line).unwrap(), ViaAppResponse::Pong));
    }
}
