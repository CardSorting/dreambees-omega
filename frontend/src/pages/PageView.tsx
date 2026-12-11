// [LAYER: UI]
import { useCallback, useEffect, useState } from "react";
import { useParams } from "react-router-dom";
import { api, apiCache } from "../api/client";
import { ErrorState, LoadingState } from "../components/StateViews";
import type { StorePage } from "../types/store";

export function PageView() {
  const { slug } = useParams<{ slug: string }>();
  const [page, setPage] = useState<StorePage | null>(() =>
    slug ? apiCache.peekPage(slug) : null,
  );
  const [error, setError] = useState<string | null>(null);

  const loadPage = useCallback(
    async (force = false) => {
      if (!slug) return;
      const cached = force ? null : apiCache.peekPage(slug);
      if (cached) {
        setPage(cached);
      } else {
        setPage(null);
      }
      setError(null);
      try {
        const fresh = await api.getPage(slug, force);
        setPage(fresh);
      } catch (err) {
        if (!cached) {
          setError(err instanceof Error ? err.message : "Page not found");
        }
      }
    },
    [slug],
  );

  useEffect(() => {
    void loadPage();
  }, [loadPage]);

  if (error) {
    return (
      <div className="mx-auto max-w-3xl px-4 py-16">
        <ErrorState title="Page unavailable" message={error} onRetry={() => void loadPage(true)} />
      </div>
    );
  }
  if (!page) {
    return (
      <div className="mx-auto max-w-3xl px-4 py-16">
        <LoadingState label="Loading page…" onRetry={() => void loadPage(true)} />
      </div>
    );
  }

  return (
    <div className="mx-auto max-w-3xl px-4 py-12 sm:px-6">
      <article className="rounded-2xl border border-slate-200 bg-white p-8">
        <div className="prose-press" dangerouslySetInnerHTML={{ __html: page.body_html }} />
        <p className="mt-8 border-t border-slate-100 pt-4 text-xs font-mono text-slate-400">
          HEAV3NS-PRESS CAS: {page.content_hash.slice(0, 16)}...
        </p>
      </article>
    </div>
  );
}
