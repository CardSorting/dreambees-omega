// [LAYER: UI]
import { useEffect, useState, type ReactNode } from "react";
import { AlertCircle, Loader2 } from "lucide-react";

export function LoadingState({
  label = "Loading…",
  detail,
  slowHint = "Taking longer than usual — waking up the server.",
  onRetry,
  secondaryAction,
}: {
  label?: string;
  detail?: string;
  slowHint?: string;
  onRetry?: () => void;
  secondaryAction?: ReactNode;
}) {
  const [phase, setPhase] = useState<0 | 1 | 2>(0);

  useEffect(() => {
    const t1 = globalThis.setTimeout(() => setPhase((p) => (p < 1 ? 1 : p)), 4_000);
    const t2 = globalThis.setTimeout(() => setPhase(2), 10_000);
    return () => {
      globalThis.clearTimeout(t1);
      globalThis.clearTimeout(t2);
    };
  }, []);

  return (
    <div
      role="status"
      aria-live="polite"
      className="flex flex-col items-center justify-center gap-2 py-12 text-center text-sm text-slate-600"
    >
      <Loader2 className="h-5 w-5 animate-spin text-slate-900" aria-hidden="true" />
      <span className="font-medium text-slate-900">{label}</span>
      {detail && <span className="text-xs text-slate-500">{detail}</span>}
      {phase >= 1 && slowHint && (
        <p className="mt-1 max-w-sm text-xs leading-relaxed text-slate-500">{slowHint}</p>
      )}
      {phase >= 2 && (onRetry || secondaryAction) && (
        <div className="mt-2 flex flex-wrap items-center justify-center gap-2">
          {onRetry && (
            <button
              type="button"
              onClick={onRetry}
              className="rounded-lg border border-slate-300 bg-white px-3 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              Retry
            </button>
          )}
          {secondaryAction}
        </div>
      )}
    </div>
  );
}

export function ErrorState({
  title = "Unable to load data",
  message,
  onRetry,
  secondaryAction,
}: {
  title?: string;
  message: string;
  onRetry?: () => void;
  secondaryAction?: ReactNode;
}) {
  return (
    <div
      role="alert"
      className="flex flex-col items-start gap-3 rounded-xl border border-red-200 bg-red-50/70 p-4 text-sm"
    >
      <div className="flex items-start gap-2.5">
        <AlertCircle className="mt-0.5 h-4 w-4 shrink-0 text-red-600" aria-hidden="true" />
        <div>
          <div className="font-semibold text-slate-900">{title}</div>
          <p className="mt-0.5 text-xs text-slate-600">{message}</p>
        </div>
      </div>
      {(onRetry || secondaryAction) && (
        <div className="flex flex-wrap items-center gap-2">
          {onRetry && (
            <button
              type="button"
              onClick={onRetry}
              className="rounded-lg border border-slate-300 bg-white px-3 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              Retry
            </button>
          )}
          {secondaryAction}
        </div>
      )}
    </div>
  );
}
