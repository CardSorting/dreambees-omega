// [LAYER: UI]
import React, { createContext, useCallback, useContext, useEffect, useRef, useState } from "react";
import {
  api,
  apiCache,
  ApiError,
  AUTH_TOKEN_KEY,
  clearInflightGets,
  getAuthToken,
  SESSION_EXPIRED_EVENT,
  setAuthToken,
} from "../api/client";
import { emitCacheInvalidation } from "../lib/cache-bus";
import type { Cart, PageSummary, PublicUser, StoreConfig } from "../types/store";

const USER_CACHE_KEY = "dreambees_user_cache_v1";

function loadCachedUser(): PublicUser | null {
  if (typeof sessionStorage === "undefined" || !getAuthToken()) return null;
  try {
    const raw = sessionStorage.getItem(USER_CACHE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<PublicUser>;
    return parsed?.id && parsed?.email ? (parsed as PublicUser) : null;
  } catch {
    return null;
  }
}

function saveCachedUser(user: PublicUser | null): void {
  if (typeof sessionStorage === "undefined") return;
  try {
    if (user) {
      sessionStorage.setItem(USER_CACHE_KEY, JSON.stringify(user));
    } else {
      sessionStorage.removeItem(USER_CACHE_KEY);
    }
  } catch {
    // ignore storage errors
  }
}

interface ToastMsg {
  id: number;
  text: string;
  kind: "ok" | "err";
}

interface StoreContextValue {
  store: StoreConfig | null;
  pages: PageSummary[];
  cart: Cart | null;
  user: PublicUser | null;
  loading: boolean;
  authChecked: boolean;
  storeError: string | null;
  sessionExpired: boolean;
  clearSessionExpired: () => void;
  refreshStore: (force?: boolean) => Promise<void>;
  refreshCart: () => Promise<void>;
  addToCart: (productId: string, quantity?: number) => Promise<void>;
  updateCartQty: (productId: string, quantity: number) => Promise<void>;
  removeCartItem: (productId: string) => Promise<void>;
  applyPromo: (code: string | null) => Promise<void>;
  login: (email: string, password: string) => Promise<PublicUser>;
  register: (email: string, name: string, password: string) => Promise<PublicUser>;
  logout: () => Promise<void>;
  notify: (text: string, kind?: "ok" | "err") => void;
}

const StoreContext = createContext<StoreContextValue | null>(null);

export function StoreProvider({ children }: { children: React.ReactNode }) {
  const initialMeta = apiCache.peekStore();
  const [store, setStore] = useState<StoreConfig | null>(() => initialMeta?.store ?? null);
  const [pages, setPages] = useState<PageSummary[]>(() => initialMeta?.pages ?? []);
  const [cart, setCart] = useState<Cart | null>(null);
  const [user, setUser] = useState<PublicUser | null>(() => loadCachedUser());
  const [loading, setLoading] = useState(() => !initialMeta);
  const [authChecked, setAuthChecked] = useState(() => !getAuthToken() || Boolean(loadCachedUser()));
  const [storeError, setStoreError] = useState<string | null>(null);
  const [sessionExpired, setSessionExpired] = useState(false);
  const [toasts, setToasts] = useState<ToastMsg[]>([]);

  const authEpochRef = useRef(0);
  const lastAuthenticatedAtRef = useRef(0);

  const clearSessionExpired = useCallback(() => setSessionExpired(false), []);

  const notify = useCallback((text: string, kind: "ok" | "err" = "ok") => {
    const id = Date.now() + Math.random();
    setToasts((prev) => [...prev, { id, text, kind }]);
    setTimeout(() => {
      setToasts((prev) => prev.filter((t) => t.id !== id));
    }, 3200);
  }, []);

  const refreshStore = useCallback(async (force = false) => {
    setStoreError(null);
    try {
      const res = await api.getStore(force);
      setStore(res.store);
      setPages(res.pages);
    } catch (err) {
      setStoreError(err instanceof Error ? err.message : "Failed to load store");
      throw err;
    }
  }, []);

  const refreshCart = useCallback(async () => {
    try {
      const c = await api.getCart();
      setCart(c);
    } catch {
      // non-fatal background cart hydration
    }
  }, []);

  const hydrateSession = useCallback(async (epoch: number) => {
    if (!getAuthToken()) {
      if (epoch === authEpochRef.current) {
        saveCachedUser(null);
        setUser(null);
        setAuthChecked(true);
      }
      return;
    }
    try {
      const me = await api.me();
      if (epoch !== authEpochRef.current) return;
      saveCachedUser(me.user);
      setUser(me.user);
      setSessionExpired(false);
    } catch (err) {
      if (epoch !== authEpochRef.current) return;
      // Only clear credentials on definitive 401 — never log out on transient network/timeout errors
      if (err instanceof ApiError && err.status === 401) {
        setAuthToken(null);
        saveCachedUser(null);
        clearInflightGets();
        emitCacheInvalidation("session");
        setUser(null);
        setSessionExpired(true);
      }
    } finally {
      if (epoch === authEpochRef.current) {
        setAuthChecked(true);
      }
    }
  }, []);

  useEffect(() => {
    const epoch = ++authEpochRef.current;
    void (async () => {
      try {
        await Promise.all([
          refreshStore().catch(() => undefined),
          refreshCart(),
          hydrateSession(epoch),
        ]);
      } finally {
        if (epoch === authEpochRef.current) {
          setLoading(false);
        }
      }
    })();
  }, [refreshStore, refreshCart, hydrateSession]);

  // Global 401 session expiry listener
  useEffect(() => {
    if (typeof window === "undefined") return;
    const onExpired = () => {
      if (Date.now() - lastAuthenticatedAtRef.current < 2_000) return;
      if (!getAuthToken()) return;
      authEpochRef.current += 1;
      clearInflightGets();
      emitCacheInvalidation("session");
      setAuthToken(null);
      saveCachedUser(null);
      setUser(null);
      setAuthChecked(true);
      setSessionExpired(true);
    };
    window.addEventListener(SESSION_EXPIRED_EVENT, onExpired);
    return () => window.removeEventListener(SESSION_EXPIRED_EVENT, onExpired);
  }, []);

  // Cross-tab auth synchronization
  useEffect(() => {
    if (typeof window === "undefined") return;
    const onStorage = (e: StorageEvent) => {
      if (e.key !== AUTH_TOKEN_KEY) return;
      const epoch = ++authEpochRef.current;
      clearInflightGets();
      emitCacheInvalidation("session");
      if (!e.newValue) {
        saveCachedUser(null);
        setUser(null);
        setAuthChecked(true);
        void refreshCart();
      } else {
        void hydrateSession(epoch);
        void refreshCart();
      }
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, [hydrateSession, refreshCart]);

  const addToCart = useCallback(
    async (productId: string, quantity = 1) => {
      const updated = await api.addCartItem(productId, quantity);
      setCart(updated);
      notify("Added to cart");
    },
    [notify],
  );

  const updateCartQty = useCallback(async (productId: string, quantity: number) => {
    const updated = await api.updateCartItem(productId, quantity);
    setCart(updated);
  }, []);

  const removeCartItem = useCallback(
    async (productId: string) => {
      const updated = await api.removeCartItem(productId);
      setCart(updated);
      notify("Removed from cart");
    },
    [notify],
  );

  const applyPromo = useCallback(
    async (code: string | null) => {
      const updated = await api.applyPromo(code);
      setCart(updated);
      if (code && updated.promo_code) {
        notify(`Applied ${updated.promo_code}`);
      } else if (code && !updated.promo_code) {
        notify("Promo code invalid or minimum not met", "err");
      } else {
        notify("Removed promo code");
      }
    },
    [notify],
  );

  const login = useCallback(
    async (email: string, password: string) => {
      const res = await api.login({ email, password });
      authEpochRef.current += 1;
      clearInflightGets();
      emitCacheInvalidation("session");
      setAuthToken(res.token);
      saveCachedUser(res.user);
      lastAuthenticatedAtRef.current = Date.now();
      setSessionExpired(false);
      setUser(res.user);
      setAuthChecked(true);
      setLoading(false);
      // Hydrate cart in the background without blocking login completion
      void refreshCart();
      notify(`Signed in as ${res.user.name}`);
      return res.user;
    },
    [refreshCart, notify],
  );

  const register = useCallback(
    async (email: string, name: string, password: string) => {
      const res = await api.register({ email, name, password });
      authEpochRef.current += 1;
      clearInflightGets();
      emitCacheInvalidation("session");
      setAuthToken(res.token);
      saveCachedUser(res.user);
      lastAuthenticatedAtRef.current = Date.now();
      setSessionExpired(false);
      setUser(res.user);
      setAuthChecked(true);
      setLoading(false);
      void refreshCart();
      notify(`Welcome, ${res.user.name}`);
      return res.user;
    },
    [refreshCart, notify],
  );

  const logout = useCallback(async () => {
    authEpochRef.current += 1;
    clearInflightGets();
    emitCacheInvalidation("session");
    const hadToken = Boolean(getAuthToken());
    setAuthToken(null);
    saveCachedUser(null);
    setUser(null);
    setAuthChecked(true);
    setSessionExpired(false);
    setLoading(false);
    try {
      if (hadToken) {
        await api.logout();
      }
    } catch {
      // local session already cleared even if server revoke fails
    } finally {
      void refreshCart();
      notify("Signed out");
    }
  }, [refreshCart, notify]);

  return (
    <StoreContext.Provider
      value={{
        store,
        pages,
        cart,
        user,
        loading,
        authChecked,
        storeError,
        sessionExpired,
        clearSessionExpired,
        refreshStore,
        refreshCart,
        addToCart,
        updateCartQty,
        removeCartItem,
        applyPromo,
        login,
        register,
        logout,
        notify,
      }}
    >
      {children}
      <div className="fixed bottom-4 right-4 z-50 flex flex-col gap-2">
        {toasts.map((t) => (
          <div
            key={t.id}
            className={`rounded-lg px-4 py-2.5 text-sm font-medium text-white shadow-lg ${
              t.kind === "err" ? "bg-red-600" : "bg-slate-900"
            }`}
          >
            {t.text}
          </div>
        ))}
      </div>
    </StoreContext.Provider>
  );
}

export function useStore(): StoreContextValue {
  const ctx = useContext(StoreContext);
  if (!ctx) throw new Error("useStore must be used inside StoreProvider");
  return ctx;
}
