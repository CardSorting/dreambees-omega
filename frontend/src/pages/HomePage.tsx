// [LAYER: UI]
import { useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { ArrowRight, ShieldCheck, Truck, Zap } from "lucide-react";
import { api, apiCache } from "../api/client";
import { useStore } from "../context/StoreContext";
import { formatMoney, type Product } from "../types/store";
import { ProductCard } from "../components/ProductCard";

export function HomePage() {
  const { store } = useStore();
  const [products, setProducts] = useState<Product[]>(
    () => apiCache.peekCatalog()?.products ?? [],
  );

  useEffect(() => {
    api.listCatalog().then((res) => setProducts(res.products)).catch(() => {});
  }, []);

  const featured = products.filter((p) => p.featured).slice(0, 3);
  const displayProducts = featured.length > 0 ? featured : products.slice(0, 6);

  return (
    <div>
      <section className="border-b border-slate-200 bg-white">
        <div className="mx-auto max-w-6xl px-4 py-16 sm:px-6 sm:py-24">
          <div className="max-w-2xl">
            <span className="inline-flex items-center rounded-full bg-amber-100 px-3 py-1 text-xs font-semibold text-amber-900">
              {store?.tagline ?? "Curated goods, direct to you."}
            </span>
            <h1 className="mt-4 text-4xl font-extrabold tracking-tight text-slate-900 sm:text-5xl">
              {store?.hero_title ?? "Thoughtful essentials for everyday craft"}
            </h1>
            <p className="mt-4 text-lg text-slate-600">
              {store?.hero_subtitle ?? "Fast local checkout, deterministic inventory, and durable order tracking."}
            </p>
            <div className="mt-8 flex flex-wrap gap-3">
              <Link
                to="/catalog"
                className="inline-flex items-center gap-2 rounded-lg bg-slate-900 px-5 py-3 text-sm font-semibold text-white hover:bg-slate-800"
              >
                Shop Catalog
                <ArrowRight className="h-4 w-4" />
              </Link>
              <Link
                to="/track-order"
                className="inline-flex items-center gap-2 rounded-lg border border-slate-300 bg-white px-5 py-3 text-sm font-semibold text-slate-700 hover:bg-slate-50"
              >
                Track an Order
              </Link>
            </div>
          </div>

          <div className="mt-14 grid grid-cols-1 gap-6 sm:grid-cols-3 border-t border-slate-100 pt-8">
            <div className="flex items-start gap-3">
              <Truck className="h-5 w-5 text-amber-600 mt-0.5 shrink-0" />
              <div>
                <h3 className="text-sm font-semibold text-slate-900">Free Shipping</h3>
                <p className="text-xs text-slate-500 mt-0.5">
                  On orders over {formatMoney(store?.free_shipping_threshold_cents ?? 7500, store?.currency)}
                </p>
              </div>
            </div>
            <div className="flex items-start gap-3">
              <Zap className="h-5 w-5 text-amber-600 mt-0.5 shrink-0" />
              <div>
                <h3 className="text-sm font-semibold text-slate-900">Promo Codes</h3>
                <p className="text-xs text-slate-500 mt-0.5">Try WELCOME10 at checkout for 10% off</p>
              </div>
            </div>
            <div className="flex items-start gap-3">
              <ShieldCheck className="h-5 w-5 text-amber-600 mt-0.5 shrink-0" />
              <div>
                <h3 className="text-sm font-semibold text-slate-900">Durable WAL Kernel</h3>
                <p className="text-xs text-slate-500 mt-0.5">Idempotent checkout & atomic inventory</p>
              </div>
            </div>
          </div>
        </div>
      </section>

      <section className="mx-auto max-w-6xl px-4 py-12 sm:px-6">
        <div className="flex items-center justify-between mb-6">
          <h2 className="text-2xl font-bold text-slate-900">Featured Goods</h2>
          <Link to="/catalog" className="text-sm font-semibold text-amber-700 hover:text-amber-800 inline-flex items-center gap-1">
            View all <ArrowRight className="h-4 w-4" />
          </Link>
        </div>
        <div className="grid grid-cols-1 gap-6 sm:grid-cols-2 lg:grid-cols-3">
          {displayProducts.map((p) => (
            <ProductCard key={p.id} product={p} />
          ))}
        </div>
      </section>
    </div>
  );
}
