// [LAYER: UI]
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
} from "../types/store";
import { streamSseRequest } from "./stream";

const CART_TOKEN_KEY = "dreambees_cart_token";
const AUTH_TOKEN_KEY = "dreambees_auth_token";

export function getOrCreateCartToken(): string {
  if (typeof window === "undefined") return "ssr-guest";
  let token = window.localStorage.getItem(CART_TOKEN_KEY);
  if (!token) {
    token = crypto.randomUUID ? crypto.randomUUID() : `guest_${Date.now()}_${Math.random().toString(36).slice(2)}`;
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

async function apiFetch<T>(path: string, init: RequestInit = {}): Promise<T> {
  const headers = new Headers(init.headers);
  if (!headers.has("Content-Type") && init.body) {
    headers.set("Content-Type", "application/json");
  }
  headers.set("X-Cart-Token", getOrCreateCartToken());
  const auth = getAuthToken();
  if (auth) {
    headers.set("Authorization", `Bearer ${auth}`);
  }

  const res = await fetch(path, { ...init, headers });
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
    const retryAfter = res.headers.get("Retry-After");
    const lane = res.headers.get("X-Dreambees-Workload-Lane");
    let msg =
      (data as { message?: string; error?: string } | null)?.message ||
      `Request failed (${res.status})`;
    if (retryAfter && (res.status === 429 || res.status === 503)) {
      msg = `${msg} (retry after ${retryAfter}s${lane ? `, lane: ${lane}` : ""})`;
    }
    throw new Error(msg);
  }
  return data as T;
}

export const api = {
  getStore: () => apiFetch<{ store: StoreConfig; pages: PageSummary[] }>("/api/store"),
  getPage: (slug: string) => apiFetch<StorePage>(`/api/pages/${encodeURIComponent(slug)}`),
  listCatalog: (params?: { category?: string; q?: string }) => {
    const sp = new URLSearchParams();
    if (params?.category) sp.set("category", params.category);
    if (params?.q) sp.set("q", params.q);
    const qs = sp.toString();
    return apiFetch<{ products: Product[] }>(`/api/catalog${qs ? `?${qs}` : ""}`);
  },
  getProduct: (id: string) => apiFetch<Product>(`/api/products/${encodeURIComponent(id)}`),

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
  checkout: (payload: {
    customer_email: string;
    customer_name: string;
    shipping_address: ShippingAddress;
    promo_code?: string;
    notes?: string;
    idempotency_key?: string;
  }) =>
    apiFetch<Order>("/api/cart/checkout", {
      method: "POST",
      body: JSON.stringify(payload),
    }),

  trackOrder: (order_number: string, email: string) =>
    apiFetch<Order>(
      `/api/orders/track?order_number=${encodeURIComponent(order_number)}&email=${encodeURIComponent(email)}`,
    ),
  listMyOrders: () => apiFetch<{ orders: Order[] }>("/api/orders"),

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
  me: () => apiFetch<{ user: PublicUser }>("/api/auth/me"),

  // Admin
  adminUpdateStore: (payload: Partial<StoreConfig>) =>
    apiFetch<StoreConfig>("/api/admin/store", {
      method: "PUT",
      body: JSON.stringify(payload),
    }),
  adminListProducts: () => apiFetch<{ products: Product[] }>("/api/admin/products"),
  adminCreateProduct: (payload: {
    sku: string;
    title: string;
    description: string;
    category: string;
    price_cents: number;
    stock_quantity: number;
    featured?: boolean;
  }) =>
    apiFetch<Product>("/api/admin/products", {
      method: "POST",
      body: JSON.stringify(payload),
    }),
  adminUpdateProduct: (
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
  ) =>
    apiFetch<Product>(`/api/admin/products/${encodeURIComponent(id)}`, {
      method: "PUT",
      body: JSON.stringify(payload),
    }),
  adminAdjustInventory: (product_id: string, delta: number) =>
    apiFetch<Product>("/api/admin/inventory/adjust", {
      method: "POST",
      body: JSON.stringify({ product_id, delta }),
    }),
  adminDeleteProduct: (id: string) =>
    apiFetch<{ deleted: boolean }>(`/api/admin/products/${encodeURIComponent(id)}`, {
      method: "DELETE",
    }),
  adminListOrders: () => apiFetch<{ orders: Order[] }>("/api/admin/orders"),
  adminFulfillOrder: (id: string, tracking_number: string, carrier: string) =>
    apiFetch<Order>(`/api/admin/orders/${encodeURIComponent(id)}/fulfill`, {
      method: "POST",
      body: JSON.stringify({ tracking_number, carrier }),
    }),
  adminTransitionOrder: (id: string, status: Order["status"]) =>
    apiFetch<Order>(`/api/admin/orders/${encodeURIComponent(id)}/status`, {
      method: "POST",
      body: JSON.stringify({ status }),
    }),
  adminListPromotions: () => apiFetch<{ promotions: Promotion[] }>("/api/admin/promotions"),
  adminCreatePromotion: (payload: {
    code: string;
    description: string;
    discount_type: "percentage" | "fixed_cents";
    value: number;
    min_subtotal_cents?: number;
  }) =>
    apiFetch<Promotion>("/api/admin/promotions", {
      method: "POST",
      body: JSON.stringify(payload),
    }),
  adminTogglePromotion: (code: string, active: boolean) =>
    apiFetch<Promotion>(`/api/admin/promotions/${encodeURIComponent(code)}/toggle`, {
      method: "POST",
      body: JSON.stringify({ active }),
    }),
  adminListPages: () => apiFetch<{ pages: StorePage[] }>("/api/admin/pages"),
  adminUpsertPage: (payload: {
    slug: string;
    title: string;
    body_markdown: string;
    published: boolean;
  }) =>
    apiFetch<StorePage>("/api/admin/pages", {
      method: "POST",
      body: JSON.stringify(payload),
    }),
  adminDeletePage: (slug: string) =>
    apiFetch<{ deleted: boolean }>(`/api/admin/pages/${encodeURIComponent(slug)}`, {
      method: "DELETE",
    }),
  adminStats: () =>
    apiFetch<{
      persistence: PersistenceStats;
      storage: { objects: number; bytes: number };
    }>("/api/admin/stats"),
  adminCompact: () =>
    apiFetch<{ compacted: boolean }>("/api/admin/compact", { method: "POST" }),
  adminCompactStream: (onStage?: (frame: StreamStageFrame) => void) => {
    const headers = new Headers();
    const auth = getAuthToken();
    if (auth) headers.set("Authorization", `Bearer ${auth}`);
    return streamSseRequest<{ compacted: boolean; persistence: PersistenceStats }>(
      "/api/admin/compact?stream=1",
      {
        method: "POST",
        headers,
        onStage,
      },
    );
  },
  adminBulkCreateProductsStream: (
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
    return streamSseRequest<BulkCreateProductsResponse>(
      "/api/admin/products/bulk?stream=1",
      {
        method: "POST",
        headers,
        body: JSON.stringify({ products }),
        onStage,
      },
    );
  },
};
