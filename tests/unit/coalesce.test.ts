import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createCoalescer } from '@/services/coalesce';

describe('createCoalescer', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it('runs once, after the requests have paused', () => {
    const run = vi.fn();
    const c = createCoalescer(run, { quietMs: 100, maxWaitMs: 500 });
    c.request();
    c.request();
    c.request();
    expect(run).not.toHaveBeenCalled();
    expect(c.pending).toBe(true);
    vi.advanceTimersByTime(99);
    expect(run).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(run).toHaveBeenCalledTimes(1);
    expect(c.pending).toBe(false);
  });

  it('keeps waiting while requests keep coming, up to the longest wait', () => {
    const run = vi.fn();
    const c = createCoalescer(run, { quietMs: 100, maxWaitMs: 450 });
    // a request every 50 ms for two seconds: never quiet for 100 ms
    for (let t = 0; t < 2000; t += 50) {
      c.request();
      vi.advanceTimersByTime(50);
    }
    // so it ran on the way, about every 450 ms, not once per request (40) and not once at the very end
    expect(run.mock.calls.length).toBeGreaterThanOrEqual(3);
    expect(run.mock.calls.length).toBeLessThanOrEqual(5);
  });

  it('never runs later than the longest wait after the first request of a burst', () => {
    const run = vi.fn();
    const c = createCoalescer(run, { quietMs: 300, maxWaitMs: 500 });
    c.request(); // t = 0
    vi.advanceTimersByTime(250);
    c.request(); // t = 250: would wait until 550
    vi.advanceTimersByTime(249);
    expect(run).not.toHaveBeenCalled(); // t = 499
    vi.advanceTimersByTime(1); // t = 500
    expect(run).toHaveBeenCalledTimes(1);
  });

  it('starts a new burst after a run', () => {
    const run = vi.fn();
    const c = createCoalescer(run, { quietMs: 100, maxWaitMs: 500 });
    c.request();
    vi.advanceTimersByTime(100);
    expect(run).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(10_000);
    c.request();
    expect(run).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(100);
    expect(run).toHaveBeenCalledTimes(2);
  });

  it('runs nothing when nothing was asked for', () => {
    const run = vi.fn();
    const c = createCoalescer(run, { quietMs: 100, maxWaitMs: 500 });
    vi.advanceTimersByTime(5000);
    c.flush();
    expect(run).not.toHaveBeenCalled();
    expect(c.pending).toBe(false);
  });

  it('flush runs a waiting run at once, once', () => {
    const run = vi.fn();
    const c = createCoalescer(run, { quietMs: 100, maxWaitMs: 500 });
    c.request();
    c.flush();
    expect(run).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(1000);
    expect(run).toHaveBeenCalledTimes(1);
  });

  it('cancel drops a waiting run', () => {
    const run = vi.fn();
    const c = createCoalescer(run, { quietMs: 100, maxWaitMs: 500 });
    c.request();
    c.cancel();
    expect(c.pending).toBe(false);
    vi.advanceTimersByTime(1000);
    expect(run).not.toHaveBeenCalled();
    // and it can be used again
    c.request();
    vi.advanceTimersByTime(100);
    expect(run).toHaveBeenCalledTimes(1);
  });
});
