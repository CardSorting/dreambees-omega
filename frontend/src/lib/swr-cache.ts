// [LAYER: UI]
import { onCacheInvalidation } from "./cache-bus.ts";

const SESSION_PREFIX = "dreambees_swr_v1:";
const DEFAULT_FRESH_TTL_MS = 90_000;
const DEFAULT_STALE_TTL_MS = 10 * 60 * 1000;

interface CacheEntry<T = unknown> {
  data: T;
  storedAt: number;
  freshUntil: number;
  staleUntil: number;
}

export interface SwrOptions {
  freshTtlMs?: number;
  staleTtlMs?: number;
  forceRefresh?: boolean;
  persistSession?: boolean;
}

const ramCache = new Map<string, CacheEntry>();
const inflight = new Map<string, Promise<unknown>>();
let cacheEpoch = 0;

function readSessionEntry<T>(key: string): CacheEntry<T> | null {
  if (typeof sessionStorage === "undefined") return null;
  try {
    const raw = sessionStorage.getItem(`${SESSION_PREFIX}${key}`);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<CacheEntry<T>>;
    if (
      typeof parsed.storedAt !== "number" ||
      typeof parsed.freshUntil !== "number" ||
      typeof parsed.staleUntil !== "number" ||
      !("data" in parsed)
    ) {
      sessionStorage.removeItem(`${SESSION_PREFIX}${key}`);
      return null;
    }
    if (Date.now() >= parsed.staleUntil) {
      sessionStorage.removeItem(`${SESSION_PREFIX}${key}`);
      return null;
    }
    return parsed as CacheEntry<T>;
  } catch {
    return null;
  }
}

function writeSessionEntry<T>(key: string, entry: CacheEntry<T>): void {
  if (typeof sessionStorage === "undefined") return;
  try {
    sessionStorage.setItem(`${SESSION_PREFIX}${key}`, JSON.stringify(entry));
  } catch {
    // ignore storage quota or private-mode restrictions
  }
}

function removeSessionPrefix(prefix: string): void {
  if (typeof sessionStorage === "undefined") return;
  try {
    const fullPrefix = `${SESSION_PREFIX}${prefix}`;
    const toRemove: string[] = [];
    for (let i = 0; i < sessionStorage.length; i++) {
      const k = sessionStorage.key(i);
      if (k && k.startsWith(fullPrefix)) {
        toRemove.push(k);
      }
    }
    for (const k of toRemove) {
      sessionStorage.removeItem(k);
    }
  } catch {
    // ignore storage errors
  }
}

export function clearSwrCache(): void {
  cacheEpoch += 1;
  ramCache.clear();
  inflight.clear();
  removeSessionPrefix("");
}

export function invalidateSwrPrefix(prefix: string): void {
  cacheEpoch += 1;
  for (const key of Array.from(ramCache.keys())) {
    if (key.startsWith(prefix)) {
      ramCache.delete(key);
    }
  }
  for (const key of Array.from(inflight.keys())) {
    if (key.startsWith(prefix)) {
      inflight.delete(key);
    }
  }
  removeSessionPrefix(prefix);
}

/**
 * Synchronous zero-latency peek into L1 RAM or L2 sessionStorage cache.
 * Returns `null` when absent or past `staleUntil`.
 */
export function peekSwr<T>(key: string, persistSession = true): T | null {
  const now = Date.now();
  const ram = ramCache.get(key) as CacheEntry<T> | undefined;
  if (ram) {
    if (now < ram.staleUntil) return ram.data;
    ramCache.delete(key);
  }
  if (persistSession) {
    const sess = readSessionEntry<T>(key);
    if (sess && now < sess.staleUntil) {
      ramCache.set(key, sess);
      return sess.data;
    }
  }
  return null;
}

/**
 * Stale-while-revalidate + single-flight deduplicated fetcher.
 * - Fresh hit (< freshTtlMs): returns immediately with 0 network roundtrips.
 * - Stale hit (< staleTtlMs): returns cached data immediately and triggers 1 background refresh.
 * - Miss or forceRefresh: executes 1 deduplicated network fetch and populates L1 + L2.
 */
export async function fetchSwr<T>(
  key: string,
  fetcher: () => Promise<T>,
  options: SwrOptions = {},
): Promise<T> {
  const freshTtlMs = options.freshTtlMs ?? DEFAULT_FRESH_TTL_MS;
  const staleTtlMs = Math.max(freshTtlMs, options.staleTtlMs ?? DEFAULT_STALE_TTL_MS);
  const persistSession = options.persistSession ?? true;
  const forceRefresh = options.forceRefresh === true;
  const now = Date.now();

  if (!forceRefresh) {
    let entry = ramCache.get(key) as CacheEntry<T> | undefined;
    if (!entry && persistSession) {
      const sess = readSessionEntry<T>(key);
      if (sess) {
        ramCache.set(key, sess);
        entry = sess;
      }
    }
    if (entry && now < entry.freshUntil) {
      return entry.data;
    }
    if (entry && now < entry.staleUntil) {
      if (!inflight.has(key)) {
        void runAndCache(key, fetcher, freshTtlMs, staleTtlMs, persistSession).catch(() => undefined);
      }
      return entry.data;
    }
  }

  return runAndCache(key, fetcher, freshTtlMs, staleTtlMs, persistSession);
}

function runAndCache<T>(
  key: string,
  fetcher: () => Promise<T>,
  freshTtlMs: number,
  staleTtlMs: number,
  persistSession: boolean,
): Promise<T> {
  const existing = inflight.get(key) as Promise<T> | undefined;
  if (existing) return existing;

  const capturedEpoch = cacheEpoch;
  const promise = fetcher()
    .then((data) => {
      if (capturedEpoch === cacheEpoch) {
        const storedAt = Date.now();
        const entry: CacheEntry<T> = {
          data,
          storedAt,
          freshUntil: storedAt + freshTtlMs,
          staleUntil: storedAt + staleTtlMs,
        };
        ramCache.set(key, entry);
        if (persistSession) {
          writeSessionEntry(key, entry);
        }
      }
      return data;
    })
    .finally(() => {
      if (inflight.get(key) === promise) {
        inflight.delete(key);
      }
    });

  inflight.set(key, promise);
  return promise;
}

onCacheInvalidation("session", () => {
  clearSwrCache();
});
