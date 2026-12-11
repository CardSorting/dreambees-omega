// [LAYER: UI]
import { useCallback, useEffect, useState } from "react";
import { KeyRound, LogOut } from "lucide-react";
import { api, apiCache, setAuthToken } from "../api/client";
import { ErrorState, LoadingState } from "../components/StateViews";
import { useStore } from "../context/StoreContext";
import { formatMoney, type Order } from "../types/store";

export function AccountPage() {
  const { user, authChecked, sessionExpired, clearSessionExpired, login, register, logout, notify } =
    useStore();
  const [mode, setMode] = useState<"login" | "register">("login");
  const [email, setEmail] = useState("");
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  const [authSubmitting, setAuthSubmitting] = useState(false);
  const [orders, setOrders] = useState<Order[]>(() => apiCache.peekMyOrders()?.orders ?? []);
  const [ordersLoading, setOrdersLoading] = useState(() => Boolean(user) && !apiCache.peekMyOrders());
  const [ordersError, setOrdersError] = useState<string | null>(null);

  const [curPw, setCurPw] = useState("");
  const [newPw, setNewPw] = useState("");
  const [pwSaving, setPwSaving] = useState(false);

  const loadOrders = useCallback(
    async (force = false) => {
      if (!user) {
        setOrders([]);
        setOrdersLoading(false);
        setOrdersError(null);
        return;
      }
      const cached = force ? null : apiCache.peekMyOrders();
      if (cached) {
        setOrders(cached.orders);
        setOrdersLoading(false);
      } else {
        setOrdersLoading(true);
      }
      setOrdersError(null);
      try {
        const res = await api.listMyOrders(force);
        setOrders(res.orders);
      } catch (err) {
        if (!cached) {
          setOrdersError(err instanceof Error ? err.message : "Failed to load order history");
        }
      } finally {
        setOrdersLoading(false);
      }
    },
    [user],
  );

  useEffect(() => {
    void loadOrders();
  }, [loadOrders]);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (authSubmitting) return;
    setAuthSubmitting(true);
    clearSessionExpired();
    try {
      if (mode === "login") {
        await login(email, password);
      } else {
        await register(email, name, password);
      }
    } catch (err) {
      notify(err instanceof Error ? err.message : "Authentication failed", "err");
    } finally {
      setAuthSubmitting(false);
    }
  };

  const handleChangePassword = async (e: React.FormEvent) => {
    e.preventDefault();
    setPwSaving(true);
    try {
      const res = await api.changePassword(curPw, newPw);
      setAuthToken(res.token);
      setCurPw("");
      setNewPw("");
      notify("Password updated and prior sessions revoked");
    } catch (err) {
      notify(err instanceof Error ? err.message : "Failed to update password", "err");
    } finally {
      setPwSaving(false);
    }
  };

  if (!authChecked) {
    return (
      <div className="mx-auto max-w-md px-4 py-14">
        <LoadingState label="Verifying your session…" />
      </div>
    );
  }

  if (!user) {
    return (
      <div className="mx-auto max-w-md px-4 py-14">
        <div className="rounded-2xl border border-slate-200 bg-white p-8">
          {sessionExpired && (
            <div
              role="alert"
              className="mb-4 rounded-lg border border-amber-200 bg-amber-50 px-3 py-2 text-xs text-amber-900"
            >
              Your session expired. Sign in again to continue.
            </div>
          )}
          <div className="flex gap-2 mb-6 rounded-lg bg-slate-100 p-1">
            <button
              type="button"
              onClick={() => setMode("login")}
              className={`flex-1 rounded-md py-1.5 text-xs font-semibold cursor-pointer ${
                mode === "login" ? "bg-white text-slate-900 shadow-xs" : "text-slate-600"
              }`}
            >
              Sign In
            </button>
            <button
              type="button"
              onClick={() => setMode("register")}
              className={`flex-1 rounded-md py-1.5 text-xs font-semibold cursor-pointer ${
                mode === "register" ? "bg-white text-slate-900 shadow-xs" : "text-slate-600"
              }`}
            >
              Create Account
            </button>
          </div>

          <form onSubmit={handleSubmit} className="space-y-4">
            {mode === "register" && (
              <div>
                <label className="block text-xs font-medium text-slate-700 mb-1">Full Name</label>
                <input
                  required
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                  className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm"
                />
              </div>
            )}
            <div>
              <label className="block text-xs font-medium text-slate-700 mb-1">Email</label>
              <input
                required
                type="email"
                value={email}
                onChange={(e) => setEmail(e.target.value)}
                className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm"
              />
            </div>
            <div>
              <label className="block text-xs font-medium text-slate-700 mb-1">Password</label>
              <input
                required
                type="password"
                minLength={8}
                maxLength={128}
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm"
              />
            </div>
            <button
              type="submit"
              disabled={authSubmitting}
              className="w-full rounded-lg bg-slate-900 px-4 py-2.5 text-sm font-semibold text-white hover:bg-slate-800 disabled:opacity-60 cursor-pointer"
            >
              {authSubmitting
                ? mode === "login"
                  ? "Signing in…"
                  : "Creating account…"
                : mode === "login"
                  ? "Sign In"
                  : "Create Account"}
            </button>
          </form>
        </div>
      </div>
    );
  }

  return (
    <div className="mx-auto max-w-4xl px-4 py-10 sm:px-6 space-y-8">
      <div className="flex items-center justify-between rounded-xl border border-slate-200 bg-white p-6">
        <div>
          <h1 className="text-2xl font-bold text-slate-900">{user.name}</h1>
          <p className="text-sm text-slate-500">
            {user.email} · <span className="uppercase text-xs font-semibold">{user.role}</span>
          </p>
        </div>
        <button
          type="button"
          onClick={logout}
          className="inline-flex items-center gap-1.5 rounded-lg border border-slate-300 px-3.5 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
        >
          <LogOut className="h-3.5 w-3.5" />
          Sign Out
        </button>
      </div>

      <div>
        <h2 className="text-lg font-bold text-slate-900 mb-4">Order History</h2>
        {ordersError && orders.length === 0 ? (
          <ErrorState
            title="Unable to load order history"
            message={ordersError}
            onRetry={() => void loadOrders(true)}
          />
        ) : ordersLoading && orders.length === 0 ? (
          <LoadingState label="Loading order history…" onRetry={() => void loadOrders(true)} />
        ) : orders.length === 0 ? (
          <div className="rounded-xl border border-dashed border-slate-300 bg-white p-8 text-center text-sm text-slate-500">
            No orders placed yet.
          </div>
        ) : (
          <div className="space-y-4">
            {orders.map((o) => (
              <div key={o.id} className="rounded-xl border border-slate-200 bg-white p-5">
                <div className="flex items-center justify-between mb-2">
                  <span className="font-bold text-slate-900">{o.order_number}</span>
                  <span className="rounded-full bg-slate-100 px-2.5 py-0.5 text-xs font-semibold uppercase text-slate-800">
                    {o.status}
                  </span>
                </div>
                <p className="text-xs text-slate-500 mb-2">
                  {o.items.length} item(s) · Total {formatMoney(o.total_cents, o.currency)}
                  {o.tracking_number ? ` · ${o.carrier}: ${o.tracking_number}` : ""}
                </p>
                <ul className="text-xs text-slate-600 space-y-1 border-t border-slate-100 pt-2">
                  {o.items.map((it) => (
                    <li key={it.product_id} className="flex justify-between">
                      <span>{it.title} × {it.quantity}</span>
                      <span>{formatMoney(it.line_total_cents, o.currency)}</span>
                    </li>
                  ))}
                </ul>
              </div>
            ))}
          </div>
        )}
      </div>

      <form onSubmit={handleChangePassword} className="rounded-xl border border-slate-200 bg-white p-6 space-y-4">
        <h2 className="text-lg font-bold text-slate-900 flex items-center gap-2">
          <KeyRound className="h-4 w-4 text-slate-500" />
          Security & Password
        </h2>
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
          <input
            required
            type="password"
            placeholder="Current password"
            value={curPw}
            onChange={(e) => setCurPw(e.target.value)}
            className="rounded-lg border border-slate-300 px-3 py-2 text-sm"
          />
          <input
            required
            type="password"
            minLength={8}
            maxLength={128}
            placeholder="New password (8+ chars)"
            value={newPw}
            onChange={(e) => setNewPw(e.target.value)}
            className="rounded-lg border border-slate-300 px-3 py-2 text-sm"
          />
        </div>
        <button
          type="submit"
          disabled={pwSaving}
          className="rounded-lg bg-slate-900 px-4 py-2 text-sm font-semibold text-white hover:bg-slate-800 cursor-pointer"
        >
          {pwSaving ? "Updating..." : "Update Password"}
        </button>
      </form>
    </div>
  );
}
