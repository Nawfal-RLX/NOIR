/** What the engine pushes while the interface is open. Filled by `EngineBridge`. */
import { createStore } from './store';
import type {
  Connectivity,
  DiscordStatus,
  MetadataQueueStatus,
  PlayerSnapshot,
  ScanProgress,
  SyncProgress,
} from '@/types/api';

/** Scans seen since the window opened, by job id. */
export const scans = createStore<Record<number, ScanProgress>>({});
/** The synchronisation that is running or ran last. */
export const sync = createStore<SyncProgress | null>(null);
export const metadataQueue = createStore<MetadataQueueStatus>({
  pending: 0,
  queuedRefreshes: 0,
  working: false,
});
export const connectivity = createStore<Connectivity | null>(null);
export const player = createStore<PlayerSnapshot | null>(null);
/** The Discord connection, as the engine last said (null until it has). */
export const discord = createStore<DiscordStatus | null>(null);

/** The scan that is running right now, if any. */
export function runningScan(all: Record<number, ScanProgress>): ScanProgress | null {
  let best: ScanProgress | null = null;
  for (const s of Object.values(all)) {
    if (s.state === 'running' && (!best || s.jobId > best.jobId)) best = s;
  }
  return best;
}
