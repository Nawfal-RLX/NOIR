import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { CircleAlert, CircleCheck, Info, TriangleAlert, X } from 'lucide-react';
import { artUrl } from '@/services/art';

export interface ToastAction {
  label: string;
  onClick: () => void | Promise<void>;
  primary?: boolean;
  /** Keep the toast open after the click (default: it closes). */
  keepOpen?: boolean;
}

export interface ToastInput {
  /** Pushing a toast with the same key replaces the earlier one. */
  key?: string;
  tone?: 'info' | 'success' | 'warning' | 'error';
  title: string;
  body?: string;
  /** Artwork cache key shown as a small poster. */
  image?: string | null;
  actions?: ToastAction[];
  /** 0 keeps it until dismissed. Default 4000. */
  durationMs?: number;
}

interface ToastItem extends ToastInput {
  id: string;
}

export interface ToastApi {
  push(toast: ToastInput): string;
  dismiss(id: string): void;
  dismissKey(key: string): void;
}

const ToastContext = createContext<ToastApi | null>(null);
const MAX_VISIBLE = 4;
let counter = 0;

export function ToastProvider({ children }: { children: ReactNode }) {
  const [items, setItems] = useState<ToastItem[]>([]);

  const dismiss = useCallback((id: string) => setItems((list) => list.filter((t) => t.id !== id)), []);
  const dismissKey = useCallback((key: string) => setItems((list) => list.filter((t) => t.key !== key)), []);
  const push = useCallback((toast: ToastInput) => {
    const id = `t${++counter}`;
    setItems((list) => {
      const rest = toast.key ? list.filter((t) => t.key !== toast.key) : list;
      return [...rest, { ...toast, id }].slice(-MAX_VISIBLE);
    });
    return id;
  }, []);

  const api = useMemo<ToastApi>(() => ({ push, dismiss, dismissKey }), [push, dismiss, dismissKey]);

  return (
    <ToastContext.Provider value={api}>
      {children}
      <section className="toasts" aria-label="Notifications">
        {items.map((t) => (
          <ToastView key={t.id} toast={t} onClose={() => dismiss(t.id)} />
        ))}
      </section>
    </ToastContext.Provider>
  );
}

export function useToasts(): ToastApi {
  const api = useContext(ToastContext);
  if (!api) throw new Error('useToasts needs <ToastProvider>');
  return api;
}

const TONE_ICON = { info: Info, success: CircleCheck, warning: TriangleAlert, error: CircleAlert } as const;

function ToastView({ toast, onClose }: { toast: ToastItem; onClose: () => void }) {
  const duration = toast.durationMs ?? 4000;
  const [paused, setPaused] = useState(false);
  const remaining = useRef(duration);
  const startedAt = useRef(0);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  useEffect(() => {
    if (duration <= 0 || paused) return;
    startedAt.current = Date.now();
    const timer = window.setTimeout(() => closeRef.current(), remaining.current);
    return () => {
      window.clearTimeout(timer);
      remaining.current = Math.max(600, remaining.current - (Date.now() - startedAt.current));
    };
  }, [paused, duration]);

  const tone = toast.tone ?? 'info';
  const Icon = TONE_ICON[tone];
  const image = artUrl(toast.image);
  const assertive = tone === 'error' || tone === 'warning';

  return (
    <div
      className={`toast toast--${tone}`}
      role={assertive ? 'alert' : 'status'}
      aria-live={assertive ? 'assertive' : 'polite'}
      onMouseEnter={() => setPaused(true)}
      onMouseLeave={() => setPaused(false)}
      onFocus={() => setPaused(true)}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setPaused(false);
      }}
      onKeyDown={(e) => {
        if (e.key === 'Escape') onClose();
      }}
    >
      {image ? <img className="toast__image" src={image} alt="" /> : <Icon className="toast__icon" size={18} aria-hidden="true" />}
      <div className="toast__text">
        <strong>{toast.title}</strong>
        {toast.body && <span className="muted">{toast.body}</span>}
        {toast.actions && toast.actions.length > 0 && (
          <div className="toast__actions">
            {toast.actions.map((a) => (
              <button
                key={a.label}
                type="button"
                className={`btn btn--small${a.primary ? ' btn--primary' : ' btn--ghost'}`}
                onClick={async () => {
                  try {
                    await a.onClick();
                  } finally {
                    if (!a.keepOpen) onClose();
                  }
                }}
              >
                {a.label}
              </button>
            ))}
          </div>
        )}
      </div>
      <button type="button" className="icon-btn toast__close" aria-label="Dismiss notification" onClick={onClose}>
        <X size={15} />
      </button>
      {duration > 0 && !paused && <span className="toast__timer" style={{ animationDuration: `${duration}ms` }} aria-hidden="true" />}
    </div>
  );
}
