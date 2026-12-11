// [LAYER: UI]
import { useCallback, useEffect, useMemo, useState } from "react";
import { Search } from "lucide-react";
import { api, apiCache } from "../api/client";
import type { Product } from "../types/store";
import { ProductCard } from "../components/ProductCard";
import { ErrorState, LoadingState } from "../components/StateViews";

export function CatalogPage() {
  const [products, setProducts] = useState<Product[]>(
    () => apiCache.peekCatalog()?.products ?? [],
  );
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState("All");
  const [sortBy, setSortBy] = useState<"featured" | "price_asc" | "price_desc" | "newest">("featured");
  const [loading, setLoading] = useState(() => !apiCache.peekCatalog());
  const [error, setError] = useState<string | null>(null);

  const loadCatalog = useCallback(async (force = false) => {
    const cached = force ? null : apiCache.peekCatalog();
    if (cached) {
      setProducts(cached.products);
      setLoading(false);
    } else {
      setLoading(true);
    }
    setError(null);
    try {
      const res = await api.listCatalog(undefined, force);
      setProducts(res.products);
    } catch (err) {
      if (!cached) {
        setError(err instanceof Error ? err.message : "Failed to load catalog");
      }
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadCatalog();
  }, [loadCatalog]);

  const categories = useMemo(() => {
    const set = new Set<string>(["All"]);
    for (const p of products) set.add(p.category);
    return Array.from(set);
  }, [products]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list = products.filter((p) => {
      if (category !== "All" && p.category !== category) return false;
      if (!q) return true;
      return (
        p.title.toLowerCase().includes(q) ||
        p.description.toLowerCase().includes(q) ||
        p.sku.toLowerCase().includes(q)
      );
    });
    return [...list].sort((a, b) => {
      if (sortBy === "price_asc") return a.price_cents - b.price_cents;
      if (sortBy === "price_desc") return b.price_cents - a.price_cents;
      if (sortBy === "newest") return b.created_at.localeCompare(a.created_at);
      return Number(b.featured) - Number(a.featured);
    });
  }, [products, category, query, sortBy]);

  return (
    <div className="mx-auto max-w-6xl px-4 py-10 sm:px-6">
      <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-4 mb-8">
        <div>
          <h1 className="text-3xl font-bold text-slate-900">Catalog</h1>
          <p className="text-sm text-slate-500 mt-1">{filtered.length} products available</p>
        </div>

        <div className="flex flex-wrap items-center gap-3 w-full sm:w-auto">
          <div className="relative flex-1 sm:w-64">
            <Search className="absolute left-3 top-2.5 h-4 w-4 text-slate-400" />
            <input
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Search products or SKU..."
              className="w-full rounded-lg border border-slate-300 bg-white pl-9 pr-3 py-2 text-sm focus:border-slate-900 focus:outline-none"
            />
          </div>
          <select
            aria-label="Sort products"
            value={sortBy}
            onChange={(e) => setSortBy(e.target.value as typeof sortBy)}
            className="rounded-lg border border-slate-300 bg-white px-3 py-2 text-sm text-slate-700"
          >
            <option value="featured">Featured</option>
            <option value="price_asc">Price: Low to High</option>
            <option value="price_desc">Price: High to Low</option>
            <option value="newest">Newest</option>
          </select>
        </div>
      </div>

      <div className="flex flex-wrap gap-2 mb-8">
        {categories.map((cat) => (
          <button
            key={cat}
            type="button"
            onClick={() => setCategory(cat)}
            className={`rounded-full px-3.5 py-1.5 text-xs font-semibold transition cursor-pointer ${
              category === cat
                ? "bg-slate-900 text-white"
                : "bg-white border border-slate-200 text-slate-700 hover:bg-slate-100"
            }`}
          >
            {cat}
          </button>
        ))}
      </div>

      {error && products.length === 0 ? (
        <ErrorState
          title="Unable to load catalog"
          message={error}
          onRetry={() => void loadCatalog(true)}
        />
      ) : loading ? (
        <LoadingState label="Loading catalog…" onRetry={() => void loadCatalog(true)} />
      ) : filtered.length === 0 ? (
        <div className="rounded-xl border border-dashed border-slate-300 bg-white py-16 text-center text-sm text-slate-500">
          No products match your filter.
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-6 sm:grid-cols-2 lg:grid-cols-3">
          {filtered.map((p) => (
            <ProductCard key={p.id} product={p} />
          ))}
        </div>
      )}
    </div>
  );
}
