// [LAYER: UI]
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { shouldEmitSessionExpired } from "../src/api/client.ts";
import { parseSseBuffer } from "../src/api/stream.ts";
import { emitCacheInvalidation } from "../src/lib/cache-bus.ts";
import {
  clearSwrCache,
  fetchSwr,
  invalidateSwrPrefix,
  peekSwr,
} from "../src/lib/swr-cache.ts";
import { formatMoney } from "../src/types/store.ts";

test("formatMoney formats USD and non-USD currencies", () => {
  assert.equal(formatMoney(3200, "USD"), "$32.00");
  assert.equal(formatMoney(0, "USD"), "$0.00");
  assert.equal(formatMoney(1999, "EUR"), "EUR 19.99");
});

test("parseSseBuffer handles split chunks, keep-alive comments, and structured frames", () => {
  const chunk1 = ": keep-alive\n\nevent: stage\ndata: {\"stage\":\"validating\",\"percent\":25}\n\nevent: comp";
  const pass1 = parseSseBuffer(chunk1);
  assert.equal(pass1.events.length, 1);
  assert.equal(pass1.events[0].event, "stage");
  assert.equal(JSON.parse(pass1.events[0].data).percent, 25);
  assert.equal(pass1.remainder, "event: comp");

  const chunk2 = `${pass1.remainder}lete\nid: 42\ndata: {"result":{"ok":true}}\n\n`;
  const pass2 = parseSseBuffer(chunk2);
  assert.equal(pass2.events.length, 1);
  assert.equal(pass2.events[0].event, "complete");
  assert.equal(pass2.events[0].id, "42");
  assert.deepEqual(JSON.parse(pass2.events[0].data), { result: { ok: true } });
  assert.equal(pass2.remainder, "");
});

test("swr-cache deduplicates concurrent fetches, serves fresh hits with 0 roundtrips, and wipes on session invalidation", async () => {
  const bag = new Map<string, string>();
  const mockStorage = {
    get length() {
      return bag.size;
    },
    key(index: number) {
      return Array.from(bag.keys())[index] ?? null;
    },
    getItem(k: string) {
      return bag.get(k) ?? null;
    },
    setItem(k: string, v: string) {
      bag.set(k, v);
    },
    removeItem(k: string) {
      bag.delete(k);
    },
    clear() {
      bag.clear();
    },
  };
  const prev = (globalThis as { sessionStorage?: Storage }).sessionStorage;
  (globalThis as { sessionStorage?: Storage }).sessionStorage = mockStorage as Storage;

  try {
    clearSwrCache();
    let calls = 0;
    const fetcher = async () => {
      calls += 1;
      await new Promise((r) => setTimeout(r, 10));
      return { rev: calls };
    };

    const [a, b, c] = await Promise.all([
      fetchSwr("catalog:list:all", fetcher, { freshTtlMs: 60_000, persistSession: true }),
      fetchSwr("catalog:list:all", fetcher, { freshTtlMs: 60_000, persistSession: true }),
      fetchSwr("catalog:list:all", fetcher, { freshTtlMs: 60_000, persistSession: true }),
    ]);
    assert.equal(calls, 1);
    assert.deepEqual(a, { rev: 1 });
    assert.deepEqual(b, { rev: 1 });
    assert.deepEqual(c, { rev: 1 });

    // Sync peek returns cached snapshot immediately (0ms)
    assert.deepEqual(peekSwr("catalog:list:all", true), { rev: 1 });

    // Subsequent fresh hit triggers 0 network roundtrips
    const d = await fetchSwr("catalog:list:all", fetcher, {
      freshTtlMs: 60_000,
      persistSession: true,
    });
    assert.equal(calls, 1);
    assert.deepEqual(d, { rev: 1 });

    // Prefix invalidation clears L1 + L2 and forces fresh read
    invalidateSwrPrefix("catalog:");
    assert.equal(peekSwr("catalog:list:all", true), null);
    const e = await fetchSwr("catalog:list:all", fetcher, {
      freshTtlMs: 60_000,
      persistSession: true,
    });
    assert.equal(calls, 2);
    assert.deepEqual(e, { rev: 2 });

    // Session invalidation bus wipes all cached state
    emitCacheInvalidation("session");
    assert.equal(peekSwr("catalog:list:all", true), null);
    assert.equal(bag.size, 0);
  } finally {
    clearSwrCache();
    if (prev === undefined) {
      delete (globalThis as { sessionStorage?: Storage }).sessionStorage;
    } else {
      (globalThis as { sessionStorage?: Storage }).sessionStorage = prev;
    }
  }
});

test("auth expiry guard suppresses logout on auth entry endpoints and preserves session on transient errors", () => {
  assert.equal(shouldEmitSessionExpired("/api/auth/login", true), false);
  assert.equal(shouldEmitSessionExpired("/api/auth/register", true), false);
  assert.equal(shouldEmitSessionExpired("/api/auth/logout", true), false);
  assert.equal(shouldEmitSessionExpired("/api/auth/me", true), false);
  assert.equal(shouldEmitSessionExpired("/api/orders", false), false);
  assert.equal(shouldEmitSessionExpired("/api/orders", true), true);

  const root = path.resolve(import.meta.dirname, "..");
  const storeCtx = fs.readFileSync(path.join(root, "src/context/StoreContext.tsx"), "utf8");
  assert.match(storeCtx, /authEpochRef/);
  assert.match(storeCtx, /err instanceof ApiError && err\.status === 401/);
});
