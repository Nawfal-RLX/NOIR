import { useRef, useSyncExternalStore } from 'react';

/** A tiny observable value: what the engine pushes (progress, connectivity ...) lives in these. */
export interface Store<T> {
  get(): T;
  set(next: T | ((prev: T) => T)): void;
  subscribe(listener: () => void): () => void;
}

export function createStore<T>(initial: T): Store<T> {
  let state = initial;
  const listeners = new Set<() => void>();
  return {
    get: () => state,
    set(next) {
      const value = typeof next === 'function' ? (next as (prev: T) => T)(state) : next;
      if (Object.is(value, state)) return;
      state = value;
      listeners.forEach((l) => l());
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

/** Selectors must return a stable reference for an unchanged state (a field, not a fresh object). */
export function useStore<T, S = T>(store: Store<T>, select?: (state: T) => S): S {
  const pick = select ?? ((s: T) => s as unknown as S);
  return useSyncExternalStore(store.subscribe, () => pick(store.get()));
}

/** Structural equality for the plain data the engine sends: scalars, arrays and plain objects. */
export function sameValue(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  if (Array.isArray(a) && Array.isArray(b)) {
    return a.length === b.length && a.every((v, i) => sameValue(v, b[i]));
  }
  const x = a as Record<string, unknown>;
  const y = b as Record<string, unknown>;
  const keys = Object.keys(x);
  return keys.length === Object.keys(y).length && keys.every((k) => k in y && sameValue(x[k], y[k]));
}

/**
 * Like [`useStore`], for a selector that builds a new object or array every time: the component
 * gets the previous value back for as long as the new one holds the same data, so it renders when
 * what it shows changed and not each time the engine sends a snapshot.
 */
export function useStoreValue<T, S>(store: Store<T>, select: (state: T) => S): S {
  const last = useRef<{ value: S } | null>(null);
  return useSyncExternalStore(store.subscribe, () => {
    const next = select(store.get());
    if (last.current && sameValue(last.current.value, next)) return last.current.value;
    last.current = { value: next };
    return next;
  });
}
