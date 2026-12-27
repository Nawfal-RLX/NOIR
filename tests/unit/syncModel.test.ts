import { describe, expect, it } from 'vitest';
import {
  ALL_FIELDS,
  NO_FIELDS,
  describeFields,
  freshestSync,
  operationCounts,
  orderedOperations,
  planSync,
  summarizeRun,
} from '@/features/sync/syncModel';
import type { OperationStatus, Settings, SyncProgress } from '@/types/api';

const sync = (patch: Partial<Settings['sync']> = {}): Settings['sync'] => ({
  updateNewEpisodes: true,
  updateNewShows: true,
  refreshMetadata: false,
  ...patch,
});

const op = (patch: Partial<OperationStatus>): OperationStatus => ({
  kind: 'newEpisodes',
  state: 'pending',
  processed: 0,
  total: 0,
  added: 0,
  updated: 0,
  failed: 0,
  queued: 0,
  message: null,
  errors: [],
  ...patch,
});

const run = (operations: OperationStatus[], state = 'completed'): SyncProgress => ({
  jobId: 1,
  state,
  operations,
  startedAt: 0,
  finishedAt: 1,
});

describe('describeFields', () => {
  it('lists what is chosen in plain words', () => {
    expect(describeFields(NO_FIELDS)).toBe('nothing');
    expect(describeFields({ details: true, artwork: false, episodes: false })).toBe('details');
    expect(describeFields({ details: true, artwork: true, episodes: false })).toBe('details and artwork');
    expect(describeFields(ALL_FIELDS)).toBe('details, artwork and episodes');
  });
});

describe('planSync', () => {
  const none = { mediaIds: [], fields: ALL_FIELDS };

  it('runs both library operations when they are on and a folder exists', () => {
    const plan = planSync(sync(), none, true);
    expect(plan.problem).toBeNull();
    expect(plan.runnable).toBe(2);
    expect(plan.request).toEqual({ newEpisodes: true, newShows: true, refresh: null });
    expect(plan.lines.map((l) => [l.kind, l.state])).toEqual([
      ['newEpisodes', 'will-run'],
      ['newShows', 'will-run'],
      ['refreshMetadata', 'off'],
    ]);
  });

  it('still asks for a switched-off operation so the run reports it as skipped', () => {
    const plan = planSync(sync({ updateNewShows: false }), none, true);
    expect(plan.runnable).toBe(1);
    expect(plan.request?.newShows).toBe(true);
    expect(plan.lines.find((l) => l.kind === 'newShows')?.state).toBe('off');
  });

  it('cannot run when every operation is off', () => {
    const plan = planSync(sync({ updateNewEpisodes: false, updateNewShows: false }), none, true);
    expect(plan.request).toBeNull();
    expect(plan.problem).toMatch(/switched off/i);
  });

  it('needs titles before Refresh Metadata can run on its own', () => {
    const plan = planSync(sync({ updateNewEpisodes: false, updateNewShows: false, refreshMetadata: true }), none, true);
    expect(plan.request).toBeNull();
    expect(plan.problem).toBe('Choose the titles to refresh first.');
    expect(plan.lines.find((l) => l.kind === 'refreshMetadata')?.state).toBe('needs-titles');
  });

  it('sends the chosen titles once, sorted, with the chosen fields', () => {
    const fields = { details: true, artwork: false, episodes: true };
    const plan = planSync(sync({ refreshMetadata: true }), { mediaIds: [9, 3, 9, 5], fields }, true);
    expect(plan.runnable).toBe(3);
    expect(plan.request?.refresh).toEqual({ mediaIds: [3, 5, 9], fields });
    expect(plan.lines.find((l) => l.kind === 'refreshMetadata')?.text).toContain('3 titles');
  });

  it('keeps chosen titles in the request while the switch is off, so the engine reports them skipped', () => {
    const plan = planSync(sync({ refreshMetadata: false }), { mediaIds: [4], fields: ALL_FIELDS }, true);
    expect(plan.request?.refresh?.mediaIds).toEqual([4]);
    expect(plan.runnable).toBe(2);
  });

  it('does not ask for library work without a library folder', () => {
    const plan = planSync(sync(), none, false);
    expect(plan.request).toBeNull();
    expect(plan.problem).toMatch(/library folder/i);
    expect(plan.lines[0]?.state).toBe('needs-folder');
  });

  it('can still refresh when there is no folder', () => {
    const plan = planSync(sync({ refreshMetadata: true }), { mediaIds: [1], fields: ALL_FIELDS }, false);
    expect(plan.runnable).toBe(1);
    expect(plan.request).toEqual({ newEpisodes: false, newShows: false, refresh: { mediaIds: [1], fields: ALL_FIELDS } });
  });

  it('refuses a refresh with no field chosen', () => {
    const plan = planSync(sync({ updateNewEpisodes: false, updateNewShows: false, refreshMetadata: true }), { mediaIds: [1], fields: NO_FIELDS }, true);
    expect(plan.request).toBeNull();
    expect(plan.problem).toMatch(/what to refresh/i);
  });
});

describe('run wording', () => {
  it('counts each operation in its own words', () => {
    expect(operationCounts(op({ kind: 'newEpisodes', added: 2 }))).toEqual(['2 episodes added']);
    expect(operationCounts(op({ kind: 'newShows', added: 1 }))).toEqual(['1 title added']);
    expect(operationCounts(op({ kind: 'refreshMetadata', updated: 3, queued: 1, failed: 2 }))).toEqual(['3 titles refreshed', '1 waiting for a connection', '2 failed']);
    expect(operationCounts(op({ kind: 'newEpisodes' }))).toEqual([]);
  });

  it('summarises a finished run', () => {
    const p = run([op({ state: 'completed' }), op({ kind: 'newShows', state: 'skipped' }), op({ kind: 'refreshMetadata', state: 'failed' })]);
    expect(summarizeRun(p)).toBe('Finished: 1 finished, 1 failed, 1 skipped.');
    expect(summarizeRun(run([op({ state: 'cancelled' })], 'cancelled'))).toBe('Stopped: 1 cancelled.');
    expect(summarizeRun(run([]))).toBe('Finished: nothing ran.');
  });

  it('orders operations the way the switches are listed', () => {
    const p = run([op({ kind: 'refreshMetadata' }), op({ kind: 'newShows' }), op({ kind: 'newEpisodes' })]);
    expect(orderedOperations(p).map((o) => o.kind)).toEqual(['newEpisodes', 'newShows', 'refreshMetadata']);
  });
});

describe('freshestSync (a status that was read, against events that came first)', () => {
  const at = (jobId: number, startedAt: number, state: string, finishedAt: number | null, operations: OperationStatus[]): SyncProgress => ({
    jobId,
    state,
    startedAt,
    finishedAt,
    operations,
  });
  const halfWay = at(1, 100, 'running', null, [op({ kind: 'newEpisodes', state: 'skipped' }), op({ kind: 'refreshMetadata', state: 'running', processed: 1, total: 2 })]);
  const over = at(1, 100, 'completed', 100, [op({ kind: 'newEpisodes', state: 'skipped' }), op({ kind: 'refreshMetadata', state: 'completed', processed: 2, total: 2 })]);

  it('takes what it is given when it holds nothing, and keeps what it holds when it is given nothing', () => {
    expect(freshestSync(null, halfWay)).toBe(halfWay);
    expect(freshestSync(over, null)).toBe(over);
    expect(freshestSync(null, null)).toBeNull();
  });

  it('keeps a run that has finished when an older picture of it comes in afterwards (the order that left "Running" on screen for good)', () => {
    // the events said "finished"; the status call, answered a moment before, says "half way" and arrives last
    expect(freshestSync(over, halfWay)).toBe(over);
  });

  it('moves a run on when the picture it is given is further along', () => {
    expect(freshestSync(halfWay, over)).toBe(over);
    const started = at(1, 100, 'running', null, [op({ state: 'running', processed: 0 })]);
    const later = at(1, 100, 'running', null, [op({ state: 'running', processed: 3 })]);
    expect(freshestSync(started, later)).toBe(later);
    expect(freshestSync(later, started)).toBe(later);
    // an operation that has ended counts as progress even when the counters are the same
    const next = at(1, 100, 'running', null, [op({ state: 'completed', processed: 3 }), op({ kind: 'newShows', state: 'running' })]);
    expect(freshestSync(later, next)).toBe(next);
  });

  it('prefers the later run, whichever it was told of first, and across an engine restart that numbers its runs again', () => {
    const second = at(2, 160, 'running', null, [op({ state: 'running' })]);
    expect(freshestSync(over, second)).toBe(second);
    expect(freshestSync(second, over)).toBe(second);
    const restarted = at(1, 9000, 'running', null, [op({ state: 'running' })]);
    expect(freshestSync(second, restarted)).toBe(restarted);
  });

  it('keeps the very object it holds when the picture is the same, so nothing is drawn again', () => {
    expect(freshestSync(over, { ...over })).toBe(over);
  });
});
