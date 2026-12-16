use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use futures_util::Stream;
use http::header::{CACHE_CONTROL, CONTENT_TYPE};
use http::{HeaderName, HeaderValue, Response, StatusCode};
use http_body::Frame;
use http_body_util::{BodyExt, Full, StreamBody};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::gateway::BoxBody;

/// Channel capacity for buffered SSE frames (provides backpressure without unbounded memory growth).
const SSE_CHANNEL_CAPACITY: usize = 64;

/// Heartbeat interval used to keep long-running SSE responses alive across gateways/proxies.
pub const SSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);

/// Raw SSE keepalive comment frame.
const SSE_KEEPALIVE_FRAME: &[u8] = b": keepalive\n\n";

static X_ACCEL_BUFFERING_HEADER: HeaderName = HeaderName::from_static("x-accel-buffering");

/// Sender handle passed to SSE producers built on [`spawn_sse_stream`].
#[derive(Clone, Debug)]
pub struct SseFrameSender {
    tx: mpsc::Sender<Result<Frame<Bytes>, Infallible>>,
}

impl SseFrameSender {
    /// Sends a JSON-serialized SSE `event: ...\ndata: ...\n\n` frame.
    ///
    /// Returns `false` once the client has disconnected and the channel is closed.
    pub async fn send_event(&self, event: &str, data: &Value) -> bool {
        let serialized = serde_json::to_string(data).unwrap_or_else(|_| "{}".to_string());
        let wire = format!("event: {event}\ndata: {serialized}\n\n");
        self.tx
            .send(Ok(Frame::data(Bytes::from(wire))))
            .await
            .is_ok()
    }

    /// Sends an SSE comment heartbeat frame (`: keepalive\n\n`).
    ///
    /// Returns `false` once the client has disconnected and the channel is closed.
    pub async fn send_keepalive(&self) -> bool {
        self.tx
            .send(Ok(Frame::data(Bytes::from_static(SSE_KEEPALIVE_FRAME))))
            .await
            .is_ok()
    }
}

struct ReceiverStream<T> {
    rx: mpsc::Receiver<T>,
}

impl<T> Stream for ReceiverStream<T> {
    type Item = T;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

/// Creates a streaming `text/event-stream` response whose body is produced incrementally by
/// `producer`, with a 15s `: keepalive` heartbeat that stops when the producer finishes or the
/// client disconnects.
pub fn spawn_sse_stream<F, Fut, T>(producer: F) -> Response<BoxBody>
where
    F: FnOnce(SseFrameSender) -> Fut + Send + 'static,
    Fut: Future<Output = T> + Send + 'static,
{
    let (tx, rx) = mpsc::channel::<Result<Frame<Bytes>, Infallible>>(SSE_CHANNEL_CAPACITY);
    let sender = SseFrameSender { tx: tx.clone() };
    let heartbeat_tx = tx.clone();
    let closed_tx = tx;
    let (done_tx, mut done_rx) = tokio::sync::oneshot::channel::<()>();

    tokio::spawn(async move {
        let mut interval = tokio::time::interval(SSE_KEEPALIVE_INTERVAL);
        // Consume the immediate first tick so the first heartbeat only fires after 15s.
        interval.tick().await;
        loop {
            tokio::select! {
                biased;
                _ = &mut done_rx => break,
                _ = closed_tx.closed() => break,
                _ = interval.tick() => {
                    if heartbeat_tx
                        .send(Ok(Frame::data(Bytes::from_static(SSE_KEEPALIVE_FRAME))))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
    });

    tokio::spawn(async move {
        producer(sender).await;
        let _ = done_tx.send(());
    });

    let stream = ReceiverStream { rx };
    let body = BodyExt::boxed(StreamBody::new(stream));
    let mut resp = Response::new(body);
    *resp.status_mut() = StatusCode::OK;
    let headers = resp.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert(X_ACCEL_BUFFERING_HEADER.clone(), HeaderValue::from_static("no"));
    resp
}

/// Collects a [`BoxBody`] response into a buffered [`Full<Bytes>`] response for Tower-based
/// in-process compatibility paths (`SimMockHttpService`), preserving status and headers.
pub async fn collect_box_body_to_full(resp: Response<BoxBody>) -> Response<Full<Bytes>> {
    let (parts, body) = resp.into_parts();
    let bytes = match body.collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(_) => Bytes::new(),
    };
    Response::from_parts(parts, Full::new(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn spawn_sse_stream_emits_events_and_preserves_headers() {
        let resp = spawn_sse_stream(|tx| async move {
            assert!(tx.send_event("open", &json!({ "ok": true })).await);
            assert!(tx.send_event("delta", &json!({ "delta": "hi" })).await);
            assert!(tx.send_keepalive().await);
        });
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(CONTENT_TYPE).unwrap().to_str().unwrap(),
            "text/event-stream; charset=utf-8"
        );
        assert_eq!(
            resp.headers().get(CACHE_CONTROL).unwrap().to_str().unwrap(),
            "no-cache"
        );
        assert_eq!(
            resp.headers()
                .get("x-accel-buffering")
                .unwrap()
                .to_str()
                .unwrap(),
            "no"
        );
        let full = collect_box_body_to_full(resp).await;
        let bytes = full.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(text.contains("event: open"));
        assert!(text.contains("event: delta"));
        assert!(text.contains(": keepalive"));
    }
}
