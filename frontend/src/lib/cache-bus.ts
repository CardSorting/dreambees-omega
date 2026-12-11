// [LAYER: UI]
export type CacheDomain = "session" | "store" | "catalog" | "orders" | "admin";

type Listener = (key?: string) => void;
const listeners = new Map<CacheDomain, Set<Listener>>();

export function onCacheInvalidation(domain: CacheDomain, listener: Listener): () => void {
  let set = listeners.get(domain);
  if (!set) {
    set = new Set();
    listeners.set(domain, set);
  }
  set.add(listener);
  return () => {
    set?.delete(listener);
  };
}

export function emitCacheInvalidation(domain: CacheDomain, key?: string): void {
  const set = listeners.get(domain);
  if (!set) return;
  for (const fn of Array.from(set)) {
    try {
      fn(key);
    } catch {
      // isolate subscriber failures
    }
  }
}
