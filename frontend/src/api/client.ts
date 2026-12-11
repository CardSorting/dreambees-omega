// [LAYER: UI]
import { emitCacheInvalidation } from "../lib/cache-bus.ts";
import { fetchSwr, invalidateSwrPrefix, peekSwr } from "../lib/swr-cache.ts";
import type {
  BulkCreateProductsResponse,
  Cart,
  Order,
  PageSummary,
  PersistenceStats,
  Product,
  Promotion,
  PublicUser,
  ShippingAddress,
  StoreConfig,
  StorePage,
  StreamStageFrame,
} from "../types/store.ts";
import { streamSseRequest } from "./stream.ts";

const CART_TOKEN_KEY = "dreambees_cart_token";
export const AUTH_TOKEN_KEY = "dreambees_auth_token";
export const SESSION_EXPIRED_EVENT = "dreambees:session-expired";

const DEFAULT_TIMEOUT_MS = 25_000;
const STORE_FRESH_MS = 180_000;
const CATALOG_FRESH_MS = 90_000;
const ORDERS_FRESH_MS = 60_000;
const ADMIN_FRESH_MS = 60_000;
const STALE_WINDOW_MS = 10 * 60 * 1000;

export class ApiError extends Error {
  readonly status: number;
  readonly code?: string;
  readonly retryAfterSecs?: number;
  readonly lane?: string;

  constructor(
    message: string,
    status: number,
    opts?: { code?: string; retryAfterSecs?: number; lane?: string },
  ) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = opts?.code;
    this.retryAfterSecs = opts?.retryAfterSecs;
    this.lane = opts?.lane;
  }
}

export function getOrCreateCartToken(): string {
  if (typeof window === "undefined") return "ssr-guest";
  let token = window.localStorage.getItem(CART_TOKEN_KEY);
  if (!token) {
    token = crypto.randomUUID
      ? crypto.randomUUID()
      : `guest_${Date.now()}_${Math.random().toString(36).slice(2)}`;
    window.localStorage.setItem(CART_TOKEN_KEY, token);
  }
  return token;
}

export function getAuthToken(): string | null {
  if (typeof window === "undefined") return null;
  return window.localStorage.getItem(AUTH_TOKEN_KEY);
}

export function setAuthToken(token: string | null): void {
  if (typeof window === "undefined") return;
  if (token) {
    window.localStorage.setItem(AUTH_TOKEN_KEY, token);
  } else {
    window.localStorage.removeItem(AUTH_TOKEN_KEY);
  }
}

interface InflightGet {
  promise: Promise<unknown>;
  controller: AbortController;
}

let httpEpoch = 0;
const inflightGets = new Map<string, InflightGet>();

export function clearInflightGets(): void {
  httpEpoch += 1;
  for (const entry of inflightGets.values()) {
    entry.controller.abort(new DOMException("Session changed", "AbortError"));
  }
  inflightGets.clear();
}

export function shouldEmitSessionExpired(path: string, hadAuthToken: boolean): boolean {
  if (!hadAuthToken) return false;
  if (
    path.startsWith("/api/auth/login") ||
    path.startsWith("/api/auth/register") ||
    path.startsWith("/api/auth/logout") ||
    path.startsWith("/api/auth/me")
  ) {
    return false;
  }
  return true;
}

interface FetchOpts extends RequestInit {
  timeoutMs?: number;
  suppressSessionExpired?: boolean;
}

async function executeFetch<T>(
  path: string,
  init: FetchOpts,
  headers: Headers,
  signal: AbortSignal,
  hadAuthToken: boolean,
): Promise<T> {
  const res = await fetch(path, { ...init, headers, signal });
  const text = await res.text();
  let data: unknown = null;
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = { message: text };
    }
  }
  if (!res.ok) {
    if (
      res.status === 401 &&
      !init.suppressSessionExpired &&
      shouldEmitSessionExpired(path, hadAuthToken) &&
      typeof window !== "undefined"
    ) {
      window.dispatchEvent(new CustomEvent(SESSION_EXPIRED_EVENT));
    }
    const retryRaw = res.headers.get("Retry-After");
    const retryAfterSecs = retryRaw ? Number.parseInt(retryRaw, 10) : undefined;
    const lane = res.headers.get("X-Dreambees-Workload-Lane") ?? undefined;
    const parsedErr = data as { message?: string; error?: string; code?: string } | null;
    let msg = parsedErr?.message || `Request failed (${res.status})`;
    if (retryRaw && (res.status === 429 || res.status === 503)) {
      msg = `${msg} (retry after ${retryRaw}s${lane ? `, lane: ${lane}` : ""})`;
    }
    throw new ApiError(msg, res.status, {
      code: parsedErr?.code || parsedErr?.error,
      retryAfterSecs: Number.isFinite(retryAfterSecs) ? retryAfterSecs : undefined,
      lane,
    });
  }
  return data as T;
}

async function apiFetch<T>(path: string, init: FetchOpts = {}): Promise<T> {
  const { timeoutMs = DEFAULT_TIMEOUT_MS, suppressSessionExpired, ...rest } = init;
  const headers = new Headers(rest.headers);
  if (!headers.has("Content-Type") && rest.body) {
    headers.set("Content-Type", "application/json");
  }
  headers.set("X-Cart-Token", getOrCreateCartToken());
  const auth = getAuthToken();
  if (auth) {
    headers.set("Authorization", `Bearer ${auth}`);
  }
  const method = (rest.method ?? "GET").toUpperCase();

  if (method === "GET" && !rest.body) {
    const dedupeKey = `${httpEpoch}::${path}::${auth ? "auth" : "anon"}`;
    const existing = inflightGets.get(dedupeKey);
    if (existing && !existing.controller.signal.aborted) {
      return existing.promise as Promise<T>;
    }
    const controller = new AbortController();
    const timer =
      timeoutMs > 0
        ? globalThis.setTimeout(
            () => controller.abort(new DOMException("Timeout", "TimeoutError")),
            timeoutMs,
          )
        : undefined;
    const entry: InflightGet = {
      controller,
      promise: Promise.resolve(),
    };
    entry.promise = executeFetch<T>(
      path,
      { ...rest, suppressSessionExpired },
      headers,
      controller.signal,
      Boolean(auth),
    ).finally(() => {
      if (timer !== undefined) globalThis.clearTimeout(timer);
      if (inflightGets.get(dedupeKey) === entry) {
        inflightGets.delete(dedupeKey);
      }
    });
    inflightGets.set(dedupeKey, entry);
    return entry.promise as Promise<T>;
  }

  const controller = new AbortController();
  const timer =
    timeoutMs > 0
      ? globalThis.setTimeout(
          () => controller.abort(new DOMException("Timeout", "TimeoutError")),
          timeoutMs,
        )
      : undefined;
  try {
    return await executeFetch<T>(
      path,
      { ...rest, suppressSessionExpired },
      headers,
      rest.signal ?? controller.signal,
      Boolean(auth),
    );
  } finally {
    if (timer !== undefined) globalThis.clearTimeout(timer);
  }
}

function catalogCacheKey(params?: { category?: string; q?: string }): string {
  const sp = new URLSearchParams();
  if (params?.category) sp.set("category", params.category);
  if (params?.q) sp.set("q", params.q);
  const qs = sp.toString();
  return `catalog:list:${qs || "all"}`;
}

function isBrowser(): boolean {
  return typeof window !== "undefined";
}

export const apiCache = {
  peekStore: () =>
    isBrowser() ? peekSwr<{ store: StoreConfig; pages: PageSummary[] }>("store:meta", true) : null,
  peekCatalog: (params?: { category?: string; q?: string }) =>
    isBrowser() ? peekSwr<{ products: Product[] }>(catalogCacheKey(params), true) : null,
  peekProduct: (id: string): Product | null => {
    if (!isBrowser() || !id) return null;
    const direct = peekSwr<Product>(`catalog:product:${id}`, true);
    if (direct) return direct;
    const catalog = peekSwr<{ products: Product[] }>(catalogCacheKey(), true);
    return catalog?.products.find((p) => p.id === id) ?? null;
  },
  peekPage: (slug: string) =>
    isBrowser() && slug ? peekSwr<StorePage>(`store:page:${slug}`, true) : null,
  peekMyOrders: () =>
    isBrowser() ? peekSwr<{ orders: Order[] }>("orders:mine", true) : null,
  peekAdminProducts: () =>
    isBrowser() ? peekSwr<{ products: Product[] }>("admin:products", true) : null,
  peekAdminOrders: () =>
    isBrowser() ? peekSwr<{ orders: Order[] }>("admin:orders", true) : null,
  peekAdminPromotions: () =>
    isBrowser() ? peekSwr<{ promotions: Promotion[] }>("admin:promotions", true) : null,
  peekAdminPages: () =>
    isBrowser() ? peekSwr<{ pages: StorePage[] }>("admin:pages", true) : null,
  peekAdminStats: () =>
    isBrowser()
      ? peekSwr<{ persistence: PersistenceStats; storage: { objects: number; bytes: number } }>(
          "admin:stats",
          true,
        )
      : null,
  invalidateCatalog: () => {
    invalidateSwrPrefix("catalog:");
    invalidateSwrPrefix("admin:products");
    invalidateSwrPrefix("admin:stats");
    emitCacheInvalidation("catalog");
  },
  invalidateOrders: () => {
    invalidateSwrPrefix("orders:");
    invalidateSwrPrefix("admin:orders");
    invalidateSwrPrefix("admin:stats");
    emitCacheInvalidation("orders");
  },
  invalidateStore: () => {
    invalidateSwrPrefix("store:");
    invalidateSwrPrefix("admin:pages");
    emitCacheInvalidation("store");
  },
  invalidateAdmin: () => {
    invalidateSwrPrefix("admin:");
    emitCacheInvalidation("admin");
  },
};

export const api = {
  getStore: (forceRefresh = false) => {
    const run = () => apiFetch<{ store: StoreConfig; pages: PageSummary[] }>("/api/store");
    if (!isBrowser()) return run();
    return fetchSwr("store:meta", run, {
      freshTtlMs: STORE_FRESH_MS,
      staleTtlMs: STALE_WINDOW_MS,
      forceRefresh,
      persistSession: true,
    });
  },
  getPage: (slug: string, forceRefresh = false) => {
    const run = () => apiFetch<StorePage>(`/api/pages/${encodeURIComponent(slug)}`);
    if (!isBrowser()) return run();
    return fetchSwr(`store:page:${slug}`, run, {
      freshTtlMs: STORE_FRESH_MS,
      staleTtlMs: STALE_WINDOW_MS,
      forceRefresh,
      persistSession: true,
    });
  },
  listCatalog: (params?: { category?: string; q?: string }, forceRefresh = false) => {
    const sp = new URLSearchParams();
    if (params?.category) sp.set("category", params.category);
    if (params?.q) sp.set("q", params.q);
    const qs = sp.toString();
    const run = () => apiFetch<{ products: Product[] }>(`/api/catalog${qs ? `?${qs}` : ""}`);
    if (!isBrowser()) return run();
    return fetchSwr(catalogCacheKey(params), run, {
      freshTtlMs: CATALOG_FRESH_MS,
      staleTtlMs: STALE_WINDOW_MS,
      forceRefresh,
      persistSession: true,
    });
  },
  getProduct: (id: string, forceRefresh = false) => {
    const run = () => apiFetch<Product>(`/api/products/${encodeURIComponent(id)}`);
    if (!isBrowser()) return run();
    return fetchSwr(`catalog:product:${id}`, run, {
      freshTtlMs: CATALOG_FRESH_MS,
      staleTtlMs: STALE_WINDOW_MS,
      forceRefresh,
      persistSession: true,
    });
  },

  getCart: () => apiFetch<Cart>("/api/cart"),
  addCartItem: (product_id: string, quantity: number) =>
    apiFetch<Cart>("/api/cart/items", {
      method: "POST",
      body: JSON.stringify({ product_id, quantity }),
    }),
  updateCartItem: (product_id: string, quantity: number) =>
    apiFetch<Cart>(`/api/cart/items/${encodeURIComponent(product_id)}`, {
      method: "PUT",
      body: JSON.stringify({ quantity }),
    }),
  removeCartItem: (product_id: string) =>
    apiFetch<Cart>(`/api/cart/items/${encodeURIComponent(product_id)}`, {
      method: "DELETE",
    }),
  applyPromo: (code: string | null) =>
    apiFetch<Cart>("/api/cart/promo", {
      method: "POST",
      body: JSON.stringify({ code }),
    }),
  checkout: async (payload: {
    customer_email: string;
    customer_name: string;
    shipping_address: ShippingAddress;
    promo_code?: string;
    notes?: string;
    idempotency_key?: string;
  }) => {
    const order = await apiFetch<Order>("/api/cart/checkout", {
      method: "POST",
      timeoutMs: 30_000,
      body: JSON.stringify(payload),
    });
    apiCache.invalidateOrders();
    apiCache.invalidateCatalog();
    return order;
  },

  trackOrder: (order_number: string, email: string) =>
    apiFetch<Order>(
      `/api/orders/track?order_number=${encodeURIComponent(order_number)}&email=${encodeURIComponent(email)}`,
    ),
  listMyOrders: (forceRefresh = false) => {
    const run = () => apiFetch<{ orders: Order[] }>("/api/orders");
    if (!isBrowser()) return run();
    return fetchSwr("orders:mine", run, {
      freshTtlMs: ORDERS_FRESH_MS,
      staleTtlMs: STALE_WINDOW_MS,
      forceRefresh,
      persistSession: true,
    });
  },

  register: (payload: { email: string; name: string; password: string }) =>
    apiFetch<{ token: string; user: PublicUser }>("/api/auth/register", {
      method: "POST",
      body: JSON.stringify(payload),
    }),
  login: (payload: { email: string; password: string }) =>
    apiFetch<{ token: string; user: PublicUser }>("/api/auth/login", {
      method: "POST",
      body: JSON.stringify(payload),
    }),
  logout: () => apiFetch<{ ok: boolean }>("/api/auth/logout", { method: "POST" }),
  changePassword: (current_password: string, new_password: string) =>
    apiFetch<{ token: string; user: PublicUser }>("/api/auth/password", {
      method: "POST",
      body: JSON.stringify({ current_password, new_password }),
    }),
  me: async () => {
    try {
      return await apiFetch<{ user: PublicUser }>("/api/auth/me", {
        timeoutMs: 12_000,
        suppressSessionExpired: true,
      });
    } catch (err) {
      const isTransientAbort =
        err instanceof DOMException &&
        (err.name === "TimeoutError" || err.name === "AbortError");
      if (!isTransientAbort) throw err;
      return apiFetch<{ user: PublicUser }>("/api/auth/me", {
        timeoutMs: 20_000,
        suppressSessionExpired: true,
      });
    }
  },

  // Admin
  adminUpdateStore: async (payload: Partial<StoreConfig>) => {
    const cfg = await apiFetch<StoreConfig>("/api/admin/store", {
      method: "PUT",
      body: JSON.stringify(payload),
    });
    apiCache.invalidateStore();
    return cfg;
  },
  adminListProducts: (forceRefresh = false) => {
    const run = () => apiFetch<{ products: Product[] }>("/api/admin/products");
    if (!isBrowser()) return run();
    return fetchSwr("admin:products", run, {
      freshTtlMs: ADMIN_FRESH_MS,
      staleTtlMs: STALE_WINDOW_MS,
      forceRefresh,
      persistSession: true,
    });
  },
  adminCreateProduct: async (payload: {
    sku: string;
    title: string;
    description: string;
    category: string;
    price_cents: number;
    stock_quantity: number;
    featured?: boolean;
  }) => {
    const created = await apiFetch<Product>("/api/admin/products", {
      method: "POST",
      body: JSON.stringify(payload),
    });
    apiCache.invalidateCatalog();
    return created;
  },
  adminUpdateProduct: async (
    id: string,
    payload: {
      title?: string;
      description?: string;
      category?: string;
      price_cents?: number;
      stock_quantity?: number;
      status?: Product["status"];
      featured?: boolean;
    },
  ) => {
    const updated = await apiFetch<Product>(`/api/admin/products/${encodeURIComponent(id)}`, {
      method: "PUT",
      body: JSON.stringify(payload),
    });
    apiCache.invalidateCatalog();
    return updated;
  },
  adminAdjustInventory: async (product_id: string, delta: number) => {
    const updated = await apiFetch<Product>("/api/admin/inventory/adjust", {
      method: "POST",
      body: JSON.stringify({ product_id, delta }),
    });
    apiCache.invalidateCatalog();
    return updated;
  },
  adminDeleteProduct: async (id: string) => {
    const deleted = await apiFetch<{ deleted: boolean }>(
      `/api/admin/products/${encodeURIComponent(id)}`,
      { method: "DELETE" },
    );
    apiCache.invalidateCatalog();
    return deleted;
  },
  adminListOrders: (forceRefresh = false) => {
    const run = () => apiFetch<{ orders: Order[] }>("/api/admin/orders");
    if (!isBrowser()) return run();
    return fetchSwr("admin:orders", run, {
      freshTtlMs: ADMIN_FRESH_MS,
      staleTtlMs: STALE_WINDOW_MS,
      forceRefresh,
      persistSession: true,
    });
  },
  adminFulfillOrder: async (id: string, tracking_number: string, carrier: string) => {
    const order = await apiFetch<Order>(`/api/admin/orders/${encodeURIComponent(id)}/fulfill`, {
      method: "POST",
      body: JSON.stringify({ tracking_number, carrier }),
    });
    apiCache.invalidateOrders();
    return order;
  },
  adminTransitionOrder: async (id: string, status: Order["status"]) => {
    const order = await apiFetch<Order>(`/api/admin/orders/${encodeURIComponent(id)}/status`, {
      method: "POST",
      body: JSON.stringify({ status }),
    });
    apiCache.invalidateOrders();
    return order;
  },
  adminListPromotions: (forceRefresh = false) => {
    const run = () => apiFetch<{ promotions: Promotion[] }>("/api/admin/promotions");
    if (!isBrowser()) return run();
    return fetchSwr("admin:promotions", run, {
      freshTtlMs: ADMIN_FRESH_MS,
      staleTtlMs: STALE_WINDOW_MS,
      forceRefresh,
      persistSession: true,
    });
  },
  adminCreatePromotion: async (payload: {
    code: string;
    description: string;
    discount_type: "percentage" | "fixed_cents";
    value: number;
    min_subtotal_cents?: number;
  }) => {
    const promo = await apiFetch<Promotion>("/api/admin/promotions", {
      method: "POST",
      body: JSON.stringify(payload),
    });
    invalidateSwrPrefix("admin:promotions");
    return promo;
  },
  adminTogglePromotion: async (code: string, active: boolean) => {
    const promo = await apiFetch<Promotion>(
      `/api/admin/promotions/${encodeURIComponent(code)}/toggle`,
      {
        method: "POST",
        body: JSON.stringify({ active }),
      },
    );
    invalidateSwrPrefix("admin:promotions");
    return promo;
  },
  adminListPages: (forceRefresh = false) => {
    const run = () => apiFetch<{ pages: StorePage[] }>("/api/admin/pages");
    if (!isBrowser()) return run();
    return fetchSwr("admin:pages", run, {
      freshTtlMs: ADMIN_FRESH_MS,
      staleTtlMs: STALE_WINDOW_MS,
      forceRefresh,
      persistSession: true,
    });
  },
  adminUpsertPage: async (payload: {
    slug: string;
    title: string;
    body_markdown: string;
    published: boolean;
  }) => {
    const page = await apiFetch<StorePage>("/api/admin/pages", {
      method: "POST",
      body: JSON.stringify(payload),
    });
    apiCache.invalidateStore();
    return page;
  },
  adminDeletePage: async (slug: string) => {
    const res = await apiFetch<{ deleted: boolean }>(
      `/api/admin/pages/${encodeURIComponent(slug)}`,
      { method: "DELETE" },
    );
    apiCache.invalidateStore();
    return res;
  },
  adminStats: (forceRefresh = false) => {
    const run = () =>
      apiFetch<{
        persistence: PersistenceStats;
        storage: { objects: number; bytes: number };
      }>("/api/admin/stats");
    if (!isBrowser()) return run();
    return fetchSwr("admin:stats", run, {
      freshTtlMs: 30_000,
      staleTtlMs: STALE_WINDOW_MS,
      forceRefresh,
      persistSession: true,
    });
  },
  adminCompact: async () => {
    const res = await apiFetch<{ compacted: boolean }>("/api/admin/compact", { method: "POST" });
    invalidateSwrPrefix("admin:stats");
    return res;
  },
  adminCompactStream: async (onStage?: (frame: StreamStageFrame) => void) => {
    const headers = new Headers();
    const auth = getAuthToken();
    if (auth) headers.set("Authorization", `Bearer ${auth}`);
    const res = await streamSseRequest<{ compacted: boolean; persistence: PersistenceStats }>(
      "/api/admin/compact?stream=1",
      {
        method: "POST",
        headers,
        onStage,
      },
    );
    invalidateSwrPrefix("admin:stats");
    return res;
  },
  adminBulkCreateProductsStream: async (
    products: Array<{
      sku: string;
      title: string;
      description: string;
      category: string;
      price_cents: number;
      stock_quantity: number;
      featured?: boolean;
    }>,
    onStage?: (frame: StreamStageFrame) => void,
  ) => {
    const headers = new Headers({ "Content-Type": "application/json" });
    const auth = getAuthToken();
    if (auth) headers.set("Authorization", `Bearer ${auth}`);
    const res = await streamSseRequest<BulkCreateProductsResponse>(
      "/api/admin/products/bulk?stream=1",
      {
        method: "POST",
        headers,
        body: JSON.stringify({ products }),
        onStage,
      },
    );
    apiCache.invalidateCatalog();
    return res;
  },
};
