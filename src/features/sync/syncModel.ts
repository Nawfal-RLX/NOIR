/**
 * The pure logic behind Settings → Updates: what Confirm will do, why it cannot run, how a run is
 * worded. Kept free of React so it can be tested on its own.
 */
import { plural } from '@/services/format';
import type { OperationKind, OperationState, OperationStatus, RefreshFields, Settings, SyncProgress, SyncRequest } from '@/types/api';

export const OPERATION_LABEL: Record<OperationKind, string> = {
  newEpisodes: 'Update New Episodes',
  newShows: 'Update New Shows & Movies',
  refreshMetadata: 'Refresh Metadata',
};

export const OPERATION_ORDER: OperationKind[] = ['newEpisodes', 'newShows', 'refreshMetadata'];

export const OPERATION_STATE_LABEL: Record<OperationState, string> = {
  pending: 'Waiting',
  running: 'Running',
  completed: 'Done',
  failed: 'Failed',
  skipped: 'Skipped',
  cancelled: 'Cancelled',
};

export type BadgeTone = 'default' | 'accent' | 'new' | 'ok' | 'warn' | 'danger';

export const operationTone = (state: OperationState): BadgeTone =>
  state === 'running' ? 'accent' : state === 'completed' ? 'ok' : state === 'failed' ? 'danger' : state === 'cancelled' ? 'warn' : 'default';

export const NO_FIELDS: RefreshFields = { details: false, artwork: false, episodes: false };
export const ALL_FIELDS: RefreshFields = { details: true, artwork: true, episodes: true };

export const anyField = (f: RefreshFields) => f.details || f.artwork || f.episodes;

/** "details and artwork", "details, artwork and episodes". */
export function describeFields(f: RefreshFields): string {
  const names = [f.details && 'details', f.artwork && 'artwork', f.episodes && 'episodes'].filter((x): x is string => Boolean(x));
  if (names.length === 0) return 'nothing';
  if (names.length === 1) return names[0]!;
  return `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`;
}

/** What the person picked in the Refresh Metadata dialog. */
export interface RefreshChoice {
  mediaIds: number[];
  fields: RefreshFields;
}

export type PlanState = 'will-run' | 'off' | 'needs-titles' | 'needs-folder';

export interface PlanLine {
  kind: OperationKind;
  state: PlanState;
  text: string;
}

export interface SyncPlan {
  lines: PlanLine[];
  /** What is sent to the engine; `null` when nothing would run. */
  request: SyncRequest | null;
  /** Why Confirm cannot be used, in words, or `null`. */
  problem: string | null;
  /** How many operations will really run. */
  runnable: number;
}

/**
 * Settings decide what runs: an operation that is switched off is never performed. Those are still
 * sent, so the run reports each of them as "Skipped" instead of leaving the person to wonder.
 */
export function planSync(sync: Settings['sync'], choice: RefreshChoice, hasLibraryFolder: boolean): SyncPlan {
  const lines: PlanLine[] = [];

  const library = (kind: 'newEpisodes' | 'newShows', enabled: boolean, willRun: string) => {
    if (!enabled) lines.push({ kind, state: 'off', text: 'Switched off, so it will be skipped.' });
    else if (!hasLibraryFolder) lines.push({ kind, state: 'needs-folder', text: 'Needs a library folder. Add one under Library.' });
    else lines.push({ kind, state: 'will-run', text: willRun });
  };
  library('newEpisodes', sync.updateNewEpisodes, 'Looks for new episode files of titles you already have.');
  library('newShows', sync.updateNewShows, 'Looks for new folders and adds them as titles.');

  const ids = [...new Set(choice.mediaIds)].sort((a, b) => a - b);
  const titles = ids.length;
  const refreshReady = sync.refreshMetadata && titles > 0 && anyField(choice.fields);
  if (!sync.refreshMetadata) {
    lines.push({
      kind: 'refreshMetadata',
      state: 'off',
      text: titles > 0 ? `Switched off, so the ${plural(titles, 'chosen title')} will be skipped.` : 'Switched off, so it will be skipped.',
    });
  } else if (titles === 0) {
    lines.push({ kind: 'refreshMetadata', state: 'needs-titles', text: 'Choose the titles to refresh first.' });
  } else if (!anyField(choice.fields)) {
    lines.push({ kind: 'refreshMetadata', state: 'needs-titles', text: 'Choose what to refresh: details, artwork or episodes.' });
  } else {
    lines.push({ kind: 'refreshMetadata', state: 'will-run', text: `Refreshes ${describeFields(choice.fields)} of ${plural(titles, 'title')}. Watch history, progress, favorites and file links stay as they are.` });
  }

  const libraryRuns = hasLibraryFolder ? (sync.updateNewEpisodes ? 1 : 0) + (sync.updateNewShows ? 1 : 0) : 0;
  const runnable = libraryRuns + (refreshReady ? 1 : 0);

  let problem: string | null = null;
  if (runnable === 0) {
    if (!sync.updateNewEpisodes && !sync.updateNewShows && !sync.refreshMetadata) {
      problem = 'Every update is switched off. Switch one on to use Confirm.';
    } else if ((sync.updateNewEpisodes || sync.updateNewShows) && !hasLibraryFolder && !refreshReady) {
      problem = 'There is no library folder to look at. Add one under Library first.';
    } else if (sync.refreshMetadata && titles === 0) {
      problem = 'Choose the titles to refresh first.';
    } else if (sync.refreshMetadata && !anyField(choice.fields)) {
      problem = 'Choose what to refresh: details, artwork or episodes.';
    } else {
      problem = 'Nothing is switched on that can run now.';
    }
  }

  const request: SyncRequest | null =
    runnable === 0
      ? null
      : {
          newEpisodes: hasLibraryFolder,
          newShows: hasLibraryFolder,
          refresh: titles > 0 && anyField(choice.fields) ? { mediaIds: ids, fields: choice.fields } : null,
        };

  return { lines, request, problem, runnable };
}

/** The counters of one operation as short phrases, in the order a person reads them. */
export function operationCounts(o: OperationStatus): string[] {
  const out: string[] = [];
  if (o.kind === 'newEpisodes' && o.added > 0) out.push(`${plural(o.added, 'episode')} added`);
  if (o.kind === 'newShows' && o.added > 0) out.push(`${plural(o.added, 'title')} added`);
  if (o.kind === 'refreshMetadata' && o.updated > 0) out.push(`${plural(o.updated, 'title')} refreshed`);
  if (o.kind !== 'refreshMetadata' && o.updated > 0) out.push(`${plural(o.updated, 'title')} updated`);
  if (o.queued > 0) out.push(`${o.queued} waiting for a connection`);
  if (o.failed > 0) out.push(`${o.failed} failed`);
  return out;
}

export const isRunning = (p: SyncProgress | null): boolean => p?.state === 'running';

/** How far along a run is, as numbers that put two pictures of it in order (the later one has the larger list). */
function progressOf(p: SyncProgress): number[] {
  const over = p.operations.filter((o) => o.state !== 'pending' && o.state !== 'running').length;
  const done = p.operations.reduce((n, o) => n + o.processed, 0);
  return [p.startedAt, p.jobId, p.finishedAt === null ? 0 : 1, over, done];
}

/**
 * Of the status the page already holds and one it has just read from the engine, the one that is further on.
 *
 * A status that is read, not pushed, is a picture of one moment. The engine's own events come on another
 * connection, so those from after that moment can arrive first, and laying the picture over them would show an
 * update that has finished as "Running" for good, since nothing more is coming. The page keeps what it holds
 * unless the picture is of a later run, or of the same run further on.
 */
export function freshestSync(held: SyncProgress | null, read: SyncProgress | null): SyncProgress | null {
  if (!read) return held;
  if (!held) return read;
  const a = progressOf(held);
  const b = progressOf(read);
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return b[i] > a[i] ? read : held;
  }
  return held;
}

/** One sentence for the end of a run, spoken by the status region. */
export function summarizeRun(p: SyncProgress): string {
  const by = (s: OperationState) => p.operations.filter((o) => o.state === s).length;
  const done = by('completed');
  const failed = by('failed');
  const skipped = by('skipped');
  const cancelled = by('cancelled');
  const parts: string[] = [];
  if (done > 0) parts.push(`${done} finished`);
  if (failed > 0) parts.push(`${failed} failed`);
  if (skipped > 0) parts.push(`${skipped} skipped`);
  if (cancelled > 0) parts.push(`${cancelled} cancelled`);
  const lead = p.state === 'cancelled' ? 'Stopped' : p.state === 'failed' ? 'Did not finish' : 'Finished';
  return `${lead}: ${parts.length > 0 ? parts.join(', ') : 'nothing ran'}.`;
}

/** Operations in a stable reading order, whatever order the engine reported them in. */
export const orderedOperations = (p: SyncProgress): OperationStatus[] =>
  [...p.operations].sort((a, b) => OPERATION_ORDER.indexOf(a.kind) - OPERATION_ORDER.indexOf(b.kind));
