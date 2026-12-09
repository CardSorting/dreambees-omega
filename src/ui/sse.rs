// [LAYER: UI]
//! Anti-buffered Server-Sent Events (SSE) Axum adapter with 5-second keepalives,
//! `X-Accel-Buffering: no`, and `X-Dreambees-Workload-Lane` tagging.

use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::{
    http::{header, HeaderMap, HeaderValue},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
};
use futures_core::Stream;
use tokio::sync::mpsc;

use crate::core::workload_isolation::{ChannelStream, SseFrame};
use crate::domain::WorkloadLane;
use crate::ui::workload_guard::WORKLOAD_LANE_HEADER;

/// Returns `true` when the client requested SSE streaming via `?stream=1`/`?stream=true`
/// or `Accept: text/event-stream`.
pub fn wants_sse(headers: &HeaderMap, stream_query: Option<&str>) -> bool {
    if let Some(raw) = stream_query {
        let trimmed = raw.trim();
        if trimmed == "1" || trimmed.eq_ignore_ascii_case("true") {
            return true;
        }
    }
    headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|accept| accept.to_ascii_lowercase().contains("text/event-stream"))
}

struct SseEventStream {
    inner: ChannelStream<SseFrame>,
}

impl Stream for SseEventStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match Pin::new(&mut self.inner).poll_next(cx) {
            Poll::Ready(Some(frame)) => {
                let mut ev = Event::default().event(frame.event).data(frame.data);
                if let Some(id) = frame.id {
                    ev = ev.id(id);
                }
                Poll::Ready(Some(Ok(ev)))
            }
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

/// Converts a bounded `SseFrame` receiver into an anti-buffered Axum SSE HTTP response.
pub fn into_sse_response(rx: mpsc::Receiver<SseFrame>, lane: WorkloadLane) -> Response {
    let stream = SseEventStream {
        inner: ChannelStream::new(rx),
    };
    let sse = Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(5))
            .text("keep-alive"),
    );
    let mut resp = sse.into_response();
    let headers = resp.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-transform"),
    );
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    headers.insert(
        WORKLOAD_LANE_HEADER,
        HeaderValue::from_static(lane.as_str()),
    );
    resp
}
