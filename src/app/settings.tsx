import { createContext, useCallback, useContext, useEffect, useLayoutEffect, useMemo, type ReactNode } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { api } from '@/services/api';
import { keys } from '@/hooks/queries';
import type { DeepPartial, Settings } from '@/types/api';
import { useToasts } from './toasts';
import { applyPalette, buildPalette } from './theme';

interface SettingsApi {
  settings: Settings;
  /** Applies a partial change at once and saves it; rolls back when the engine refuses. */
  update: (patch: DeepPartial<Settings>) => Promise<void>;
  reset: () => Promise<void>;
}

const SettingsContext = createContext<SettingsApi | null>(null);

function merge<T>(base: T, patch: DeepPartial<T>): T {
  if (patch === null || typeof patch !== 'object' || Array.isArray(patch)) return patch as T;
  const out: Record<string, unknown> = { ...(base as Record<string, unknown>) };
  for (const [k, v] of Object.entries(patch as Record<string, unknown>)) {
    const cur = out[k];
    out[k] = v && typeof v === 'object' && !Array.isArray(v) && cur && typeof cur === 'object' ? merge(cur, v as never) : v;
  }
  return out as T;
}

export function SettingsProvider({ settings, children }: { settings: Settings; children: ReactNode }) {
  const qc = useQueryClient();
  const toasts = useToasts();

  const update = useCallback(
    async (patch: DeepPartial<Settings>) => {
      const before = qc.getQueryData<Settings>(keys.settings);
      if (before) qc.setQueryData(keys.settings, merge(before, patch));
      try {
        const saved = await api.updateSettings(patch);
        qc.setQueryData(keys.settings, saved);
      } catch (e) {
        if (before) qc.setQueryData(keys.settings, before);
        toasts.push({ tone: 'error', title: 'Could not save the setting', body: e instanceof Error ? e.message : undefined, durationMs: 6000 });
        throw e;
      }
    },
    [qc, toasts],
  );

  const reset = useCallback(async () => {
    const fresh = await api.resetSettings();
    qc.setQueryData(keys.settings, fresh);
  }, [qc]);

  const value = useMemo(() => ({ settings, update, reset }), [settings, update, reset]);

  // The colours are custom properties on <html> (src/app/theme.ts). Applied before the browser paints, so a
  // change of theme never shows a frame of the old one; remembered, so the next start draws the right ones at once.
  const { theme, accent, customAccent, customBackground, animations } = settings.appearance;
  useLayoutEffect(() => {
    applyPalette(buildPalette({ theme, accent, customAccent, customBackground }), { remember: true });
  }, [theme, accent, customAccent, customBackground]);

  // motion is an attribute of <html>
  useEffect(() => {
    document.documentElement.dataset.motion = animations;
  }, [animations]);

  return <SettingsContext.Provider value={value}>{children}</SettingsContext.Provider>;
}

export function useSettings(): SettingsApi {
  const v = useContext(SettingsContext);
  if (!v) throw new Error('useSettings needs <SettingsProvider>');
  return v;
}

/**
 * Saves a change without waiting for it. A failure has already told the person (a toast) and put the
 * old value back, so there is nothing left to handle where a switch or a field calls this.
 */
export function useSaveSettings(): (patch: DeepPartial<Settings>) => void {
  const { update } = useSettings();
  return useCallback(
    (patch) => {
      update(patch).catch(() => undefined);
    },
    [update],
  );
}

/** Loads the settings before anything is drawn (so the theme never flashes). */
export function useSettingsQuery() {
  return useQuery({ queryKey: keys.settings, queryFn: api.settings, staleTime: Infinity });
}
