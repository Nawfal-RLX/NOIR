import { api } from '@/services/api';
import type { PlayerSnapshot } from '@/types/api';

/**
 * Two things the player screen must do exactly once even though React may mount it twice in a row
 * (development) or the person may leave and come straight back: start a file, and stop it.
 */

let inflight: { id: number; promise: Promise<PlayerSnapshot> } | null = null;

/** Opens an episode; a second request for the same one while the first is running shares it. */
export function openEpisode(id: number): Promise<PlayerSnapshot> {
  if (inflight && inflight.id === id) return inflight.promise;
  const promise = api.playerOpen(id).finally(() => {
    if (inflight?.promise === promise) inflight = null;
  });
  inflight = { id, promise };
  return promise;
}

let stopTimer: number | undefined;

/** Stops playback a moment after the player screen goes away; coming back in time cancels it. */
export function scheduleStop(delayMs = 400): void {
  window.clearTimeout(stopTimer);
  stopTimer = window.setTimeout(() => {
    stopTimer = undefined;
    api.playerStop().catch(() => undefined);
  }, delayMs);
}

export function cancelStop(): void {
  window.clearTimeout(stopTimer);
  stopTimer = undefined;
}
