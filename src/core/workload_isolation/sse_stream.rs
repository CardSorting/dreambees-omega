// [LAYER: CORE]
//! Bounded, backpressure-aware Server-Sent Events (SSE) frame emitter and zero-dependency
//! `ChannelStream` adapter over `tokio::sync::mpsc::Receiver`.

use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Instant;

use futures_core::Stream;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::domain::StreamStageFrame;

/// A single structured SSE frame produced by core workflows and rendered by `src/ui/sse.rs`.
#[derive(Debug, Clone)]
pub struct SseFrame {
    pub event: String,
    pub data: String,
    pub id: Option<String>,
}

/// Producer handle for emitting structured stage, complete, telemetry, and error SSE frames.
#[derive(Clone)]
pub struct StreamStageEmitter {
    tx: mpsc::Sender<SseFrame>,
    started_at: Instant,
}

impl StreamStageEmitter {
    pub fn channel(capacity: usize) -> (Self, mpsc::Receiver<SseFrame>) {
        let (tx, rx) = mpsc::channel(capacity.max(8));
        (
            Self {
                tx,
                started_at: Instant::now(),
            },
            rx,
        )
    }

    pub fn elapsed_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }

    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }

    pub async fn emit_stage(
        &self,
        stage: impl Into<String>,
        status: impl Into<String>,
        percent: u8,
        message: impl Into<String>,
        detail: Option<Value>,
    ) {
        let frame = StreamStageFrame {
            stage: stage.into(),
            status: status.into(),
            elapsed_ms: self.elapsed_ms(),
            percent: percent.min(100),
            message: message.into(),
            detail,
        };
        if let Ok(data) = serde_json::to_string(&frame) {
            let _ = self
                .tx
                .send(SseFrame {
                    event: "stage".to_string(),
                    data,
                    id: None,
                })
                .await;
        }
    }

    pub fn emit_stage_blocking(
        &self,
        stage: impl Into<String>,
        status: impl Into<String>,
        percent: u8,
        message: impl Into<String>,
        detail: Option<Value>,
    ) {
        let frame = StreamStageFrame {
            stage: stage.into(),
            status: status.into(),
            elapsed_ms: self.elapsed_ms(),
            percent: percent.min(100),
            message: message.into(),
            detail,
        };
        if let Ok(data) = serde_json::to_string(&frame) {
            let _ = self.tx.blocking_send(SseFrame {
                event: "stage".to_string(),
                data,
                id: None,
            });
        }
    }

    pub async fn emit_event<T: Serialize>(&self, event: impl Into<String>, payload: &T) {
        if let Ok(data) = serde_json::to_string(payload) {
            let _ = self
                .tx
                .send(SseFrame {
                    event: event.into(),
                    data,
                    id: None,
                })
                .await;
        }
    }

    pub async fn emit_complete<T: Serialize>(&self, payload: &T) {
        let envelope = json!({
            "elapsed_ms": self.elapsed_ms(),
            "result": payload,
        });
        let _ = self
            .tx
            .send(SseFrame {
                event: "complete".to_string(),
                data: envelope.to_string(),
                id: None,
            })
            .await;
    }

    pub async fn emit_error(&self, code: &str, message: &str) {
        let envelope = json!({
            "error": code,
            "message": message,
            "elapsed_ms": self.elapsed_ms(),
        });
        let _ = self
            .tx
            .send(SseFrame {
                event: "error".to_string(),
                data: envelope.to_string(),
                id: None,
            })
            .await;
    }
}

/// Zero-dependency `Stream` wrapper over `tokio::sync::mpsc::Receiver<T>`.
pub struct ChannelStream<T> {
    rx: mpsc::Receiver<T>,
}

impl<T> ChannelStream<T> {
    pub fn new(rx: mpsc::Receiver<T>) -> Self {
        Self { rx }
    }
}

impl<T> Stream for ChannelStream<T> {
    type Item = T;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}
