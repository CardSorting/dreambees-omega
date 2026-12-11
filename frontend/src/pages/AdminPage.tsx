// [LAYER: UI]
import { useCallback, useEffect, useRef, useState } from "react";
import { Database, Package, Plus, RefreshCw, ShieldAlert, Upload } from "lucide-react";
import { api, apiCache } from "../api/client";
import { ErrorState, LoadingState } from "../components/StateViews";
import { useStore } from "../context/StoreContext";
import {
  formatMoney,
  type Order,
  type PersistenceStats,
  type Product,
  type Promotion,
  type StorePage,
  type StreamStageFrame,
} from "../types/store";

export function AdminPage() {
  const { user, authChecked, store, refreshStore, notify } = useStore();
  const [tab, setTab] = useState<"products" | "orders" | "promos" | "pages" | "kernel">("products");

  const [products, setProducts] = useState<Product[]>(
    () => apiCache.peekAdminProducts()?.products ?? [],
  );
  const [orders, setOrders] = useState<Order[]>(() => apiCache.peekAdminOrders()?.orders ?? []);
  const [promos, setPromos] = useState<Promotion[]>(
    () => apiCache.peekAdminPromotions()?.promotions ?? [],
  );
  const [pages, setPages] = useState<StorePage[]>(() => apiCache.peekAdminPages()?.pages ?? []);
  const [stats, setStats] = useState<{
    persistence: PersistenceStats;
    storage: { objects: number; bytes: number };
  } | null>(() => apiCache.peekAdminStats());
  const [adminLoading, setAdminLoading] = useState(
    () => user?.role === "admin" && !apiCache.peekAdminProducts(),
  );
  const [adminError, setAdminError] = useState<string | null>(null);
  const loadSeqRef = useRef(0);
  const [compactStage, setCompactStage] = useState<StreamStageFrame | null>(null);
  const [bulkJson, setBulkJson] = useState("");
  const [bulkStage, setBulkStage] = useState<StreamStageFrame | null>(null);

  // New product form
  const [sku, setSku] = useState("");
  const [title, setTitle] = useState("");
  const [category, setCategory] = useState("General");
  const [priceDollars, setPriceDollars] = useState("25.00");
  const [stockQty, setStockQty] = useState("20");
  const [desc, setDesc] = useState("");

  // Inline fulfillment state
  const [fulfillingOrderId, setFulfillingOrderId] = useState<string | null>(null);
  const [trackingInput, setTrackingInput] = useState("");
  const [carrierInput, setCarrierInput] = useState("UPS");

  // New promo form
  const [promoCode, setPromoCode] = useState("");
  const [promoDesc, setPromoDesc] = useState("");
  const [promoType, setPromoType] = useState<"percentage" | "fixed_cents">("percentage");
  const [promoValue, setPromoValue] = useState("10");

  // CMS Page form
  const [pageSlug, setPageSlug] = useState("");
  const [pageTitle, setPageTitle] = useState("");
  const [pageMd, setPageMd] = useState("");
  const [pagePub, setPagePub] = useState(true);

  // Inline product edit state
  const [editingProductId, setEditingProductId] = useState<string | null>(null);
  const [editTitle, setEditTitle] = useState("");
  const [editPriceDollars, setEditPriceDollars] = useState("");
  const [editStatus, setEditStatus] = useState<Product["status"]>("active");

  // Store settings form
  const [storeName, setStoreName] = useState(store?.store_name ?? "");
  const [tagline, setTagline] = useState(store?.tagline ?? "");
  const [flatShippingCents, setFlatShippingCents] = useState(
    String(store?.shipping_flat_rate_cents ?? 695),
  );
  const [freeShippingCents, setFreeShippingCents] = useState(
    String(store?.free_shipping_threshold_cents ?? 7500),
  );
  const [taxRateBps, setTaxRateBps] = useState(String(store?.tax_rate_bps ?? 825));

  const loadAll = useCallback(
    async (force = false) => {
      if (user?.role !== "admin") return;
      const seq = ++loadSeqRef.current;
      const hadCache = !force && Boolean(apiCache.peekAdminProducts());
      if (!hadCache) setAdminLoading(true);
      setAdminError(null);
      try {
        const [p, o, pr, pg, st] = await Promise.all([
          api.adminListProducts(force),
          api.adminListOrders(force),
          api.adminListPromotions(force),
          api.adminListPages(force),
          api.adminStats(force),
        ]);
        if (seq !== loadSeqRef.current) return;
        setProducts(p.products);
        setOrders(o.orders);
        setPromos(pr.promotions);
        setPages(pg.pages);
        setStats(st);
      } catch (err) {
        if (seq !== loadSeqRef.current) return;
        if (!hadCache) {
          setAdminError(err instanceof Error ? err.message : "Failed to load admin workspace");
        }
      } finally {
        if (seq === loadSeqRef.current) {
          setAdminLoading(false);
        }
      }
    },
    [user],
  );

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  useEffect(() => {
    if (store) {
      setStoreName(store.store_name);
      setTagline(store.tagline);
      setFlatShippingCents(String(store.shipping_flat_rate_cents));
      setFreeShippingCents(String(store.free_shipping_threshold_cents));
      setTaxRateBps(String(store.tax_rate_bps));
    }
  }, [store]);

  if (!authChecked) {
    return (
      <div className="mx-auto max-w-xl px-4 py-16">
        <LoadingState label="Verifying admin access…" />
      </div>
    );
  }

  if (!user || user.role !== "admin") {
    return (
      <div className="mx-auto max-w-xl px-4 py-16 text-center">
        <ShieldAlert className="mx-auto h-10 w-10 text-amber-600 mb-3" />
        <h1 className="text-xl font-bold text-slate-900">Admin Access Required</h1>
        <p className="mt-2 text-sm text-slate-600">
          Sign in on the Account page with an admin account (default:{" "}
          <code>admin@dreambees.local</code> / <code>admin12345</code>).
        </p>
      </div>
    );
  }

  const handleCreateProduct = async (e: React.FormEvent) => {
    e.preventDefault();
    try {
      const price_cents = Math.round(Number(priceDollars) * 100);
      await api.adminCreateProduct({
        sku,
        title,
        description: desc || title,
        category,
        price_cents,
        stock_quantity: Number(stockQty) || 0,
        featured: false,
      });
      setSku("");
      setTitle("");
      setDesc("");
      notify("Product created");
      await loadAll();
    } catch (err) {
      notify(err instanceof Error ? err.message : "Failed to create product", "err");
    }
  };

  const handleFulfillSubmit = async (e: React.FormEvent, orderId: string) => {
    e.preventDefault();
    try {
      await api.adminFulfillOrder(orderId, trackingInput, carrierInput);
      setFulfillingOrderId(null);
      setTrackingInput("");
      notify("Order fulfilled & shipped");
      await loadAll();
    } catch (err) {
      notify(err instanceof Error ? err.message : "Fulfill failed", "err");
    }
  };

  const handleTransition = async (orderId: string, status: Order["status"]) => {
    try {
      await api.adminTransitionOrder(orderId, status);
      notify(`Order updated to ${status}`);
      await loadAll();
    } catch (err) {
      notify(err instanceof Error ? err.message : "Transition failed", "err");
    }
  };

  const handleCreatePromo = async (e: React.FormEvent) => {
    e.preventDefault();
    try {
      await api.adminCreatePromotion({
        code: promoCode,
        description: promoDesc || promoCode,
        discount_type: promoType,
        value: Number(promoValue) || 10,
      });
      setPromoCode("");
      setPromoDesc("");
      notify("Promotion saved");
      await loadAll();
    } catch (err) {
      notify(err instanceof Error ? err.message : "Failed to create promotion", "err");
    }
  };

  const handleUpsertPage = async (e: React.FormEvent) => {
    e.preventDefault();
    try {
      await api.adminUpsertPage({
        slug: pageSlug,
        title: pageTitle,
        body_markdown: pageMd,
        published: pagePub,
      });
      await refreshStore();
      await loadAll();
      notify("HEAV3NS-PRESS page published");
    } catch (err) {
      notify(err instanceof Error ? err.message : "Failed to save page", "err");
    }
  };

  const handleCompact = async () => {
    try {
      setCompactStage(null);
      await api.adminCompactStream((frame) => setCompactStage(frame));
      notify("WAL compacted to snapshot");
      await loadAll();
    } catch (err) {
      notify(err instanceof Error ? err.message : "Compaction failed", "err");
    }
  };

  const handleBulkImport = async (e: React.FormEvent) => {
    e.preventDefault();
    try {
      const parsed = JSON.parse(bulkJson);
      const items = Array.isArray(parsed) ? parsed : parsed?.products;
      if (!Array.isArray(items) || items.length === 0) {
        notify("Provide a JSON array of products to import", "err");
        return;
      }
      setBulkStage(null);
      const result = await api.adminBulkCreateProductsStream(items, (frame) => setBulkStage(frame));
      setBulkJson("");
      notify(
        `Bulk imported ${result.created.length} products (${result.failed.length} skipped) in ${result.elapsed_ms}ms`,
      );
      await loadAll();
    } catch (err) {
      notify(err instanceof Error ? err.message : "Bulk import failed", "err");
    }
  };

  const handleSaveStore = async (e: React.FormEvent) => {
    e.preventDefault();
    try {
      await api.adminUpdateStore({
        store_name: storeName,
        tagline,
        shipping_flat_rate_cents: Number(flatShippingCents) || 0,
        free_shipping_threshold_cents: Number(freeShippingCents) || 0,
        tax_rate_bps: Number(taxRateBps) || 0,
      });
      await refreshStore();
      notify("Store settings saved");
    } catch (err) {
      notify(err instanceof Error ? err.message : "Save failed", "err");
    }
  };

  const handleSaveProductEdit = async (e: React.FormEvent, productId: string) => {
    e.preventDefault();
    try {
      await api.adminUpdateProduct(productId, {
        title: editTitle,
        price_cents: Math.round(Number(editPriceDollars) * 100),
        status: editStatus,
      });
      setEditingProductId(null);
      notify("Product updated");
      await loadAll();
    } catch (err) {
      notify(err instanceof Error ? err.message : "Failed to update product", "err");
    }
  };

  return (
    <div className="mx-auto max-w-6xl px-4 py-10 sm:px-6">
      <div className="flex flex-wrap items-center justify-between gap-4 mb-6">
        <div>
          <h1 className="text-3xl font-bold text-slate-900">Store Admin</h1>
          <p className="text-sm text-slate-500">Single-tenant catalog, orders, HEAV3NS-PRESS, & WAL kernel</p>
        </div>
        <div className="flex flex-wrap gap-2">
          {(["products", "orders", "promos", "pages", "kernel"] as const).map((t) => (
            <button
              key={t}
              type="button"
              onClick={() => setTab(t)}
              className={`rounded-lg px-3.5 py-2 text-xs font-semibold uppercase tracking-wide cursor-pointer ${
                tab === t ? "bg-slate-900 text-white" : "bg-white border border-slate-200 text-slate-700"
              }`}
            >
              {t}
            </button>
          ))}
        </div>
      </div>

      {adminError && (
        <div className="mb-6">
          <ErrorState
            title="Unable to load admin workspace"
            message={adminError}
            onRetry={() => void loadAll(true)}
          />
        </div>
      )}

      {adminLoading && products.length === 0 && !adminError ? (
        <LoadingState label="Loading admin workspace…" detail={user.email} onRetry={() => void loadAll(true)} />
      ) : null}

      {tab === "products" && (
        <div className="grid grid-cols-1 gap-8 lg:grid-cols-3">
          <form onSubmit={handleCreateProduct} className="rounded-xl border border-slate-200 bg-white p-5 space-y-3 h-fit">
            <h2 className="font-bold text-slate-900 flex items-center gap-1.5">
              <Plus className="h-4 w-4" /> Add Product
            </h2>
            <input required placeholder="SKU" value={sku} onChange={(e) => setSku(e.target.value)} className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm" />
            <input required placeholder="Title" value={title} onChange={(e) => setTitle(e.target.value)} className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm" />
            <input placeholder="Category" value={category} onChange={(e) => setCategory(e.target.value)} className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm" />
            <div className="grid grid-cols-2 gap-2">
              <input required placeholder="Price ($)" value={priceDollars} onChange={(e) => setPriceDollars(e.target.value)} className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm" />
              <input required type="number" placeholder="Stock" value={stockQty} onChange={(e) => setStockQty(e.target.value)} className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm" />
            </div>
            <textarea placeholder="Description" rows={2} value={desc} onChange={(e) => setDesc(e.target.value)} className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm" />
            <button type="submit" className="w-full rounded-lg bg-slate-900 py-2 text-sm font-semibold text-white hover:bg-slate-800 cursor-pointer">
              Create Product
            </button>
          </form>

          <form onSubmit={handleBulkImport} className="rounded-xl border border-slate-200 bg-white p-5 space-y-3 h-fit lg:col-start-1">
            <h2 className="font-bold text-slate-900 flex items-center gap-1.5 text-sm">
              <Upload className="h-4 w-4 text-amber-600" /> Bulk Import (Single-Fsync SSE)
            </h2>
            <textarea
              rows={3}
              placeholder='[{"sku":"BULK-01","title":"Item","description":"Desc","category":"General","price_cents":1999,"stock_quantity":10}]'
              value={bulkJson}
              onChange={(e) => setBulkJson(e.target.value)}
              className="w-full rounded-lg border border-slate-300 px-3 py-2 text-xs font-mono"
            />
            {bulkStage && (
              <div className="rounded-lg bg-slate-50 border border-slate-200 px-3 py-2 text-[11px] font-mono text-slate-700">
                [{bulkStage.percent}%] {bulkStage.stage}: {bulkStage.message}
              </div>
            )}
            <button type="submit" className="w-full rounded-lg border border-slate-900 py-1.5 text-xs font-semibold text-slate-900 hover:bg-slate-50 cursor-pointer">
              Stream Bulk Import
            </button>
          </form>

          <div className="lg:col-span-2 space-y-3">
            {products.map((p) => (
              <div key={p.id} className="rounded-xl border border-slate-200 bg-white p-4 space-y-3">
                <div className="flex items-center justify-between gap-2">
                  <div>
                    <div className="flex items-center gap-2">
                      <Package className="h-4 w-4 text-slate-400" />
                      <span className="font-semibold text-slate-900">{p.title}</span>
                      <span className="text-xs font-mono text-slate-400">{p.sku}</span>
                      <span className="rounded bg-slate-100 px-1.5 py-0.5 text-[10px] font-semibold uppercase text-slate-600">
                        {p.status}
                      </span>
                    </div>
                    <p className="text-xs text-slate-500 mt-1">
                      {formatMoney(p.price_cents, p.currency)} · Stock: {p.stock_quantity}
                    </p>
                  </div>
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={() => {
                        setEditingProductId(p.id);
                        setEditTitle(p.title);
                        setEditPriceDollars((p.price_cents / 100).toFixed(2));
                        setEditStatus(p.status);
                      }}
                      className="rounded-md border border-slate-200 px-2.5 py-1 text-xs font-semibold hover:bg-slate-50 cursor-pointer"
                    >
                      Edit
                    </button>
                    <button
                      type="button"
                      onClick={() => api.adminAdjustInventory(p.id, 5).then(() => loadAll(true))}
                      className="rounded-md border border-slate-200 px-2.5 py-1 text-xs font-semibold hover:bg-slate-50 cursor-pointer"
                    >
                      +5 Stock
                    </button>
                    <button
                      type="button"
                      onClick={() => api.adminDeleteProduct(p.id).then(() => loadAll(true))}
                      className="rounded-md border border-red-200 px-2.5 py-1 text-xs font-semibold text-red-600 hover:bg-red-50 cursor-pointer"
                    >
                      Delete
                    </button>
                  </div>
                </div>
                {editingProductId === p.id && (
                  <form
                    onSubmit={(e) => handleSaveProductEdit(e, p.id)}
                    className="flex flex-wrap gap-2 border-t border-slate-100 pt-3"
                  >
                    <input
                      required
                      value={editTitle}
                      onChange={(e) => setEditTitle(e.target.value)}
                      className="flex-1 rounded-lg border border-slate-300 px-3 py-1.5 text-xs"
                    />
                    <input
                      required
                      value={editPriceDollars}
                      onChange={(e) => setEditPriceDollars(e.target.value)}
                      className="w-24 rounded-lg border border-slate-300 px-3 py-1.5 text-xs"
                    />
                    <select
                      value={editStatus}
                      onChange={(e) => setEditStatus(e.target.value as Product["status"])}
                      className="rounded-lg border border-slate-300 px-2 py-1.5 text-xs"
                    >
                      <option value="active">Active</option>
                      <option value="draft">Draft</option>
                      <option value="archived">Archived</option>
                    </select>
                    <button
                      type="submit"
                      className="rounded-lg bg-slate-900 px-3 py-1.5 text-xs font-semibold text-white cursor-pointer"
                    >
                      Save
                    </button>
                  </form>
                )}
              </div>
            ))}
          </div>
        </div>
      )}

      {tab === "orders" && (
        <div className="space-y-3">
          {orders.length === 0 ? (
            <div className="rounded-xl border border-dashed border-slate-300 bg-white p-8 text-center text-sm text-slate-500">
              No orders yet.
            </div>
          ) : (
            orders.map((o) => (
              <div key={o.id} className="rounded-xl border border-slate-200 bg-white p-4 space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-4">
                  <div>
                    <p className="font-bold text-slate-900">
                      {o.order_number} · {formatMoney(o.total_cents, o.currency)}
                    </p>
                    <p className="text-xs text-slate-500">
                      {o.customer_name} ({o.customer_email}) · Status:{" "}
                      <span className="uppercase font-semibold">{o.status}</span>
                      {o.tracking_number ? ` · ${o.carrier} ${o.tracking_number}` : ""}
                    </p>
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    {o.status === "paid" && (
                      <button
                        type="button"
                        onClick={() => handleTransition(o.id, "processing")}
                        className="rounded-lg border border-slate-300 px-3 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
                      >
                        Mark Processing
                      </button>
                    )}
                    {(o.status === "paid" || o.status === "processing") && (
                      <button
                        type="button"
                        onClick={() => {
                          setFulfillingOrderId(o.id);
                          setTrackingInput("");
                        }}
                        className="rounded-lg bg-slate-900 px-3 py-1.5 text-xs font-semibold text-white hover:bg-slate-800 cursor-pointer"
                      >
                        Fulfill & Ship
                      </button>
                    )}
                    {o.status === "shipped" && (
                      <button
                        type="button"
                        onClick={() => handleTransition(o.id, "delivered")}
                        className="rounded-lg bg-emerald-700 px-3 py-1.5 text-xs font-semibold text-white hover:bg-emerald-800 cursor-pointer"
                      >
                        Mark Delivered
                      </button>
                    )}
                    {(o.status === "paid" || o.status === "processing") && (
                      <button
                        type="button"
                        onClick={() => handleTransition(o.id, "cancelled")}
                        className="rounded-lg border border-red-200 px-3 py-1.5 text-xs font-semibold text-red-600 hover:bg-red-50 cursor-pointer"
                      >
                        Cancel (Restore Stock)
                      </button>
                    )}
                  </div>
                </div>

                {fulfillingOrderId === o.id && (
                  <form
                    onSubmit={(e) => handleFulfillSubmit(e, o.id)}
                    className="flex flex-wrap gap-2 border-t border-slate-100 pt-3"
                  >
                    <input
                      required
                      placeholder="Carrier (e.g. UPS)"
                      value={carrierInput}
                      onChange={(e) => setCarrierInput(e.target.value)}
                      className="rounded-lg border border-slate-300 px-3 py-1.5 text-xs"
                    />
                    <input
                      required
                      placeholder="Tracking number"
                      value={trackingInput}
                      onChange={(e) => setTrackingInput(e.target.value)}
                      className="flex-1 rounded-lg border border-slate-300 px-3 py-1.5 text-xs"
                    />
                    <button
                      type="submit"
                      className="rounded-lg bg-slate-900 px-3.5 py-1.5 text-xs font-semibold text-white cursor-pointer"
                    >
                      Save Shipment
                    </button>
                  </form>
                )}
              </div>
            ))
          )}
        </div>
      )}

      {tab === "promos" && (
        <div className="grid grid-cols-1 gap-8 lg:grid-cols-3">
          <form onSubmit={handleCreatePromo} className="rounded-xl border border-slate-200 bg-white p-5 space-y-3 h-fit">
            <h2 className="font-bold text-slate-900">Create Promotion</h2>
            <input required placeholder="CODE (e.g. SPRING20)" value={promoCode} onChange={(e) => setPromoCode(e.target.value.toUpperCase())} className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm font-mono uppercase" />
            <input placeholder="Description" value={promoDesc} onChange={(e) => setPromoDesc(e.target.value)} className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm" />
            <div className="grid grid-cols-2 gap-2">
              <select value={promoType} onChange={(e) => setPromoType(e.target.value as "percentage" | "fixed_cents")} className="rounded-lg border border-slate-300 px-2 py-2 text-sm">
                <option value="percentage">% Off</option>
                <option value="fixed_cents">Cents Off</option>
              </select>
              <input required type="number" min={1} value={promoValue} onChange={(e) => setPromoValue(e.target.value)} className="rounded-lg border border-slate-300 px-3 py-2 text-sm" />
            </div>
            <button type="submit" className="w-full rounded-lg bg-slate-900 py-2 text-sm font-semibold text-white hover:bg-slate-800 cursor-pointer">
              Save Promotion
            </button>
          </form>

          <div className="lg:col-span-2 space-y-3">
            {promos.map((pr) => (
              <div key={pr.code} className="flex items-center justify-between rounded-xl border border-slate-200 bg-white p-4">
                <div>
                  <p className="font-mono font-bold text-slate-900">{pr.code}</p>
                  <p className="text-xs text-slate-500">{pr.description} · Uses: {pr.uses_count}</p>
                </div>
                <button
                  type="button"
                  onClick={() => api.adminTogglePromotion(pr.code, !pr.active).then(() => loadAll(true))}
                  className={`rounded-full px-3 py-1 text-xs font-semibold cursor-pointer ${
                    pr.active
                      ? "bg-emerald-50 text-emerald-700 hover:bg-emerald-100"
                      : "bg-slate-100 text-slate-600 hover:bg-slate-200"
                  }`}
                >
                  {pr.active ? "Active (Click to Disable)" : "Inactive (Click to Enable)"}
                </button>
              </div>
            ))}
          </div>
        </div>
      )}

      {tab === "pages" && (
        <div className="grid grid-cols-1 gap-8 lg:grid-cols-3">
          <form onSubmit={handleUpsertPage} className="rounded-xl border border-slate-200 bg-white p-5 space-y-3 h-fit">
            <h2 className="font-bold text-slate-900">Publish HEAV3NS-PRESS Page</h2>
            <input required placeholder="Slug (e.g. faq)" value={pageSlug} onChange={(e) => setPageSlug(e.target.value)} className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm font-mono" />
            <input required placeholder="Title" value={pageTitle} onChange={(e) => setPageTitle(e.target.value)} className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm" />
            <textarea required placeholder="Markdown body..." rows={5} value={pageMd} onChange={(e) => setPageMd(e.target.value)} className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm font-mono" />
            <label className="flex items-center gap-2 text-xs text-slate-700">
              <input type="checkbox" checked={pagePub} onChange={(e) => setPagePub(e.target.checked)} />
              Published
            </label>
            <button type="submit" className="w-full rounded-lg bg-slate-900 py-2 text-sm font-semibold text-white hover:bg-slate-800 cursor-pointer">
              Save & Publish Page
            </button>
          </form>

          <div className="lg:col-span-2 space-y-3">
            {pages.map((pg) => (
              <div
                key={pg.slug}
                onClick={() => {
                  setPageSlug(pg.slug);
                  setPageTitle(pg.title);
                  setPageMd(pg.body_markdown);
                  setPagePub(pg.published);
                }}
                className="rounded-xl border border-slate-200 bg-white p-4 cursor-pointer hover:border-slate-400"
              >
                <div className="flex items-center justify-between gap-2">
                  <h3 className="font-bold text-slate-900">{pg.title} (/pages/{pg.slug})</h3>
                  <div className="flex items-center gap-3">
                    <span className="text-xs font-mono text-slate-400">CAS: {pg.content_hash.slice(0, 12)}</span>
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        api.adminDeletePage(pg.slug).then(async () => {
                          await refreshStore();
                          await loadAll();
                          notify("Page deleted");
                        });
                      }}
                      className="rounded-md border border-red-200 px-2 py-0.5 text-xs font-semibold text-red-600 hover:bg-red-50 cursor-pointer"
                    >
                      Delete
                    </button>
                  </div>
                </div>
                <p className="mt-1 text-xs text-slate-500 line-clamp-2">{pg.body_markdown}</p>
              </div>
            ))}
          </div>
        </div>
      )}

      {tab === "kernel" && (
        <div className="grid grid-cols-1 gap-6 md:grid-cols-2">
          <div className="rounded-xl border border-slate-200 bg-white p-6">
            <div className="flex items-center justify-between mb-4">
              <h2 className="font-bold text-slate-900 flex items-center gap-2">
                <Database className="h-4 w-4 text-amber-600" />
                D1Ledger WAL & R2 Kernel
              </h2>
              <button
                type="button"
                onClick={handleCompact}
                className="inline-flex items-center gap-1 rounded-lg bg-slate-900 px-3 py-1.5 text-xs font-semibold text-white hover:bg-slate-800 cursor-pointer"
              >
                <RefreshCw className="h-3.5 w-3.5" />
                Compact WAL
              </button>
            </div>
            {compactStage && (
              <div className="mb-3 rounded-lg border border-amber-200 bg-amber-50 px-3 py-2 text-xs font-mono text-amber-900">
                [{compactStage.percent}%] {compactStage.stage} — {compactStage.message}
              </div>
            )}
            {stats && (
              <dl className="grid grid-cols-2 gap-3 text-xs">
                <div className="rounded-lg bg-slate-50 p-3">
                  <dt className="text-slate-500">Durability Mode</dt>
                  <dd className="font-mono font-semibold text-slate-900 mt-0.5">{stats.persistence.durability_mode}</dd>
                </div>
                <div className="rounded-lg bg-slate-50 p-3">
                  <dt className="text-slate-500">Authoritative Seq</dt>
                  <dd className="font-mono font-semibold text-slate-900 mt-0.5">{stats.persistence.authoritative_seq}</dd>
                </div>
                <div className="rounded-lg bg-slate-50 p-3">
                  <dt className="text-slate-500">Pending WAL Records</dt>
                  <dd className="font-mono font-semibold text-slate-900 mt-0.5">{stats.persistence.wal_records}</dd>
                </div>
                <div className="rounded-lg bg-slate-50 p-3">
                  <dt className="text-slate-500">Compactions</dt>
                  <dd className="font-mono font-semibold text-slate-900 mt-0.5">{stats.persistence.compactions}</dd>
                </div>
                <div className="rounded-lg bg-slate-50 p-3">
                  <dt className="text-slate-500">R2 CAS Objects</dt>
                  <dd className="font-mono font-semibold text-slate-900 mt-0.5">{stats.storage.objects}</dd>
                </div>
                <div className="rounded-lg bg-slate-50 p-3">
                  <dt className="text-slate-500">EWMA Commit (µs)</dt>
                  <dd className="font-mono font-semibold text-slate-900 mt-0.5">{stats.persistence.ewma_commit_us}</dd>
                </div>
              </dl>
            )}
          </div>

          <form onSubmit={handleSaveStore} className="rounded-xl border border-slate-200 bg-white p-6 space-y-4">
            <h2 className="font-bold text-slate-900">Store Settings</h2>
            <div>
              <label className="block text-xs font-medium text-slate-700 mb-1">Store Name</label>
              <input value={storeName} onChange={(e) => setStoreName(e.target.value)} className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm" />
            </div>
            <div>
              <label className="block text-xs font-medium text-slate-700 mb-1">Tagline</label>
              <input value={tagline} onChange={(e) => setTagline(e.target.value)} className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm" />
            </div>
            <div className="grid grid-cols-3 gap-2">
              <div>
                <label className="block text-[11px] font-medium text-slate-700 mb-1">Flat Ship (¢)</label>
                <input type="number" min={0} value={flatShippingCents} onChange={(e) => setFlatShippingCents(e.target.value)} className="w-full rounded-lg border border-slate-300 px-2.5 py-2 text-xs" />
              </div>
              <div>
                <label className="block text-[11px] font-medium text-slate-700 mb-1">Free Ship (¢)</label>
                <input type="number" min={0} value={freeShippingCents} onChange={(e) => setFreeShippingCents(e.target.value)} className="w-full rounded-lg border border-slate-300 px-2.5 py-2 text-xs" />
              </div>
              <div>
                <label className="block text-[11px] font-medium text-slate-700 mb-1">Tax (bps)</label>
                <input type="number" min={0} max={5000} value={taxRateBps} onChange={(e) => setTaxRateBps(e.target.value)} className="w-full rounded-lg border border-slate-300 px-2.5 py-2 text-xs" />
              </div>
            </div>
            <button type="submit" className="rounded-lg bg-slate-900 px-4 py-2 text-sm font-semibold text-white hover:bg-slate-800 cursor-pointer">
              Save Settings
            </button>
          </form>
        </div>
      )}
    </div>
  );
}
