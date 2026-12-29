/**
 * Turns a burst of requests into one run.
 *
 * The engine reports what it is doing as it goes, and a busy moment (a scan, a metadata run, a folder that
 * changes a hundred files) is a hundred reports in a second. Re-reading the library for each one made the
 * screen redraw as often as the engine could talk; this runs the re-read once the reports have paused for
 * `quietMs`, and at the latest `maxWaitMs` after the first of them, so that a report that never stops cannot
 * hold the screen back for ever. Nothing is lost: a request always leads to one run after it.
 *
 * The clock is a parameter so that the rules can be tested without waiting.
 */
export interface Timers {
  setTimeout(run: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
  now(): number;
}

const realTimers: Timers = {
  setTimeout: (run, ms) => globalThis.setTimeout(run, ms),
  clearTimeout: (handle) => globalThis.clearTimeout(handle as ReturnType<typeof setTimeout>),
  now: () => Date.now(),
};

export interface Coalescer {
  /** Asks for a run. */
  request(): void;
  /** Runs now, if a run is waiting. */
  flush(): void;
  /** Drops the waiting run (the owner is going away). */
  cancel(): void;
  readonly pending: boolean;
}

export function createCoalescer(run: () => void, options: { quietMs: number; maxWaitMs: number }, timers: Timers = realTimers): Coalescer {
  let handle: unknown;
  let waiting = false;
  let firstAt = 0;

  const fire = () => {
    waiting = false;
    handle = undefined;
    run();
  };

  return {
    request() {
      const now = timers.now();
      if (waiting) timers.clearTimeout(handle);
      else {
        waiting = true;
        firstAt = now;
      }
      // quiet for `quietMs`, but never later than `maxWaitMs` after the first request of the burst
      const wait = Math.max(0, Math.min(options.quietMs, firstAt + options.maxWaitMs - now));
      handle = timers.setTimeout(fire, wait);
    },
    flush() {
      if (!waiting) return;
      timers.clearTimeout(handle);
      fire();
    },
    cancel() {
      if (!waiting) return;
      timers.clearTimeout(handle);
      waiting = false;
      handle = undefined;
    },
    get pending() {
      return waiting;
    },
  };
}
