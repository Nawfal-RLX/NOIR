/**
 * What the pictures of the interface tell the rest of the app: when one could not be drawn the
 * engine is told (it answers why and repairs a damaged cache file), and everything that waits for
 * a picture can be told to look again.
 */
import { api } from './api';

const REPORT_AGAIN_MS = 10 * 60_000;
const reported = new Map<string, number>();

/** Tells the engine that a picture could not be shown. At most once in ten minutes per picture. */
export function reportBroken(key: string): void {
  const now = Date.now();
  const last = reported.get(key);
  if (last !== undefined && now - last < REPORT_AGAIN_MS) return;
  reported.set(key, now);
  api.reportArtwork(key).catch(() => undefined);
}

type Listener = () => void;
const listeners = new Set<Listener>();

/** Calls `listener` whenever missing pictures should be looked for again; returns the way to stop. */
export function onArtworkRetry(listener: Listener): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** Missing pictures are looked for again now (after a refresh, "try again", the network coming back ...). */
export function retryArtworkNow(): void {
  for (const l of [...listeners]) l();
}

const WINDOW_EVENTS_MIN_GAP_MS = 15_000;
let lastWindowRetry = 0;

function onWindowEvent(): void {
  const now = Date.now();
  if (now - lastWindowRetry < WINDOW_EVENTS_MIN_GAP_MS) return;
  lastWindowRetry = now;
  retryArtworkNow();
}

if (typeof window !== 'undefined' && typeof document !== 'undefined') {
  // coming back to the window, or the network coming back, is the moment a missing picture may be there
  window.addEventListener('online', onWindowEvent);
  window.addEventListener('focus', onWindowEvent);
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') onWindowEvent();
  });
}
