// [LAYER: UI]
//! Zero-dependency Server-Sent Events (SSE) parser and streaming fetch adapter with
//! automatic JSON fallback and Retry-After awareness.

import type { StreamStageFrame } from "../types/store";

export interface SseParsedEvent {
  event: string;
  data: string;
  id?: string;
}

/**
 * Incrementally parses complete SSE frames separated by blank lines (`\n\n` or `\r\n\r\n`),
 * returning parsed events and any trailing incomplete buffer chunk.
 */
export function parseSseBuffer(buffer: string): {
  events: SseParsedEvent[];
  remainder: string;
} {
  const normalized = buffer.replace(/\r\n/g, "\n");
  const blocks = normalized.split("\n\n");
  const remainder = blocks.pop() ?? "";
  const events: SseParsedEvent[] = [];

  for (const block of blocks) {
    if (!block.trim()) continue;
    let eventName = "message";
    let id: string | undefined;
    const dataLines: string[] = [];

    for (const rawLine of block.split("\n")) {
      if (rawLine.startsWith(":")) {
        // Keep-alive comment frame
        continue;
      }
      const colonIdx = rawLine.indexOf(":");
      const field = colonIdx === -1 ? rawLine : rawLine.slice(0, colonIdx);
      let value = colonIdx === -1 ? "" : rawLine.slice(colonIdx + 1);
      if (value.startsWith(" ")) value = value.slice(1);

      if (field === "event") {
        eventName = value || "message";
      } else if (field === "data") {
        dataLines.push(value);
      } else if (field === "id") {
        id = value;
      }
    }

    if (dataLines.length > 0) {
      events.push({
        event: eventName,
        data: dataLines.join("\n"),
        ...(id !== undefined ? { id } : {}),
      });
    }
  }

  return { events, remainder };
}

export interface StreamSseOptions {
  method?: "GET" | "POST";
  headers?: HeadersInit;
  body?: BodyInit | null;
  signal?: AbortSignal;
  onStage?: (frame: StreamStageFrame) => void;
  onEvent?: (event: SseParsedEvent) => void;
}

/**
 * Executes an HTTP request requesting `text/event-stream`, emitting structured `stage` frames
 * and resolving with the final `complete` payload (or transparently falling back to JSON).
 */
export async function streamSseRequest<T>(
  path: string,
  options: StreamSseOptions = {},
): Promise<T> {
  const headers = new Headers(options.headers);
  headers.set("Accept", "text/event-stream, application/json");

  const res = await fetch(path, {
    method: options.method ?? "GET",
    headers,
    body: options.body ?? undefined,
    signal: options.signal,
  });

  if (!res.ok) {
    const retryAfter = res.headers.get("Retry-After");
    const text = await res.text();
    let msg = `Request failed (${res.status})`;
    try {
      const parsed = JSON.parse(text) as { message?: string };
      if (parsed?.message) msg = parsed.message;
    } catch {
      if (text) msg = text;
    }
    if (retryAfter && (res.status === 429 || res.status === 503)) {
      msg = `${msg} (retry after ${retryAfter}s)`;
    }
    throw new Error(msg);
  }

  const contentType = res.headers.get("Content-Type") ?? "";
  if (!contentType.includes("text/event-stream") || !res.body) {
    return (await res.json()) as T;
  }

  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";
  let completedResult: T | undefined;
  let streamError: string | null = null;

  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      const { events, remainder } = parseSseBuffer(buffer);
      buffer = remainder;

      for (const ev of events) {
        options.onEvent?.(ev);
        if (ev.event === "stage" && options.onStage) {
          try {
            options.onStage(JSON.parse(ev.data) as StreamStageFrame);
          } catch {
            // Ignore malformed progress payload
          }
        } else if (ev.event === "complete") {
          const env = JSON.parse(ev.data) as { result?: T };
          completedResult = (env.result !== undefined ? env.result : (env as unknown as T));
        } else if (ev.event === "error") {
          try {
            const errObj = JSON.parse(ev.data) as { message?: string };
            streamError = errObj.message || "Streaming operation failed";
          } catch {
            streamError = ev.data || "Streaming operation failed";
          }
        }
      }
    }
  } finally {
    reader.releaseLock();
  }

  if (streamError) {
    throw new Error(streamError);
  }
  if (completedResult === undefined) {
    throw new Error("Stream ended without a completion payload");
  }
  return completedResult;
}
