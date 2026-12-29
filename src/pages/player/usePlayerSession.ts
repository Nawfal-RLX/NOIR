import { useCallback, useEffect, useState } from 'react';
import { api } from '@/services/api';
import { player } from '@/services/live';
import type { PlayerCommand } from '@/types/api';
import { classifyFailure, isLive, type FailureKind } from './playerModel';
import { cancelStop, openEpisode, scheduleStop } from './session';

export interface Failure {
  kind: FailureKind;
  message: string;
}

/**
 * Opens `episodeId` in libmpv while the player screen is up and stops it when the screen goes away.
 * What the engine reports afterwards arrives through the `player` store.
 */
export function usePlayerSession(episodeId: number | null) {
  const [failure, setFailure] = useState<Failure | null>(null);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    cancelStop();
    return () => scheduleStop();
  }, []);

  useEffect(() => {
    if (episodeId == null || !Number.isInteger(episodeId) || episodeId <= 0) {
      setFailure({ kind: 'missing', message: 'This is not an episode of the library.' });
      return;
    }
    setFailure(null);
    const current = player.get();
    // the engine is already showing it (the person came back, or went to the next episode with the keys)
    if (current?.episodeId === episodeId && isLive(current.state)) return;
    let wanted = true;
    openEpisode(episodeId)
      .then((snap) => {
        // events that arrived while the call ran are newer than its answer
        const now = player.get();
        if (!now || now.episodeId !== snap.episodeId) player.set(snap);
      })
      .catch((e: unknown) => {
        if (wanted) setFailure(classifyFailure(e));
      });
    return () => {
      wanted = false;
    };
  }, [episodeId, attempt]);

  const retry = useCallback(() => setAttempt((n) => n + 1), []);
  return { failure, retry };
}

/** Sends a command to the player. A refusal is returned as a message instead of thrown. */
export async function sendCommand(command: PlayerCommand): Promise<string | null> {
  try {
    const snap = await api.playerCommand(command);
    const now = player.get();
    if (!now || now.episodeId !== snap.episodeId) player.set(snap);
    return null;
  } catch (e) {
    return e instanceof Error ? e.message : 'The player did not accept that.';
  }
}
