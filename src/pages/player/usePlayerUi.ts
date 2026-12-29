import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { transport } from '@/services/transport';

/** The idle timer is renewed at most this often while the controls are up. */
const WAKE_EVERY_MS = 100;

/**
 * The controls fade out a few seconds after the last sign of life and come back with any movement
 * or key. `hold` keeps them up (paused, a menu open, the pointer on them ...).
 */
export function useChrome(hold: boolean, idleMs = 2800) {
  const [shown, setShown] = useState(true);
  const timer = useRef<number | undefined>(undefined);
  const holding = useRef(hold);
  holding.current = hold;
  const shownRef = useRef(true);
  shownRef.current = shown;
  const wokeAt = useRef(0);

  const arm = useCallback(() => {
    window.clearTimeout(timer.current);
    if (!holding.current) timer.current = window.setTimeout(() => setShown(false), idleMs);
  }, [idleMs]);

  const wake = useCallback(() => {
    // A pointer can report a thousand times a second and each report lands here. The idle timer is
    // seconds long, so once the controls are up it is renewed a few times a second, not per report.
    const at = performance.now();
    if (shownRef.current && at - wokeAt.current < WAKE_EVERY_MS) return;
    wokeAt.current = at;
    setShown(true);
    arm();
  }, [arm]);

  useEffect(() => {
    if (hold) {
      window.clearTimeout(timer.current);
      setShown(true);
    } else {
      arm();
    }
    return () => window.clearTimeout(timer.current);
  }, [hold, arm]);

  return { shown, wake };
}

export interface OsdMessage {
  id: number;
  text: string;
  icon?: ReactNode;
}

/** A short message in the middle of the picture ("Volume 65%", "+10 s"). */
export function useOsd(durationMs = 1300) {
  const [message, setMessage] = useState<OsdMessage | null>(null);
  const timer = useRef<number | undefined>(undefined);
  const counter = useRef(0);

  const show = useCallback(
    (text: string, icon?: ReactNode) => {
      counter.current += 1;
      setMessage({ id: counter.current, text, icon });
      window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => setMessage(null), durationMs);
    },
    [durationMs],
  );

  useEffect(() => () => window.clearTimeout(timer.current), []);
  return { message, show };
}

/** Full screen of the window, kept in step with what the window manager does on its own. */
export function useFullscreen() {
  const [on, setOn] = useState(false);
  const current = useRef(false);
  current.current = on;

  useEffect(() => {
    let alive = true;
    const sync = () => {
      transport
        .isFullscreen()
        .then((v) => {
          if (alive) setOn(v);
        })
        .catch(() => undefined);
    };
    sync();
    // the window manager can make the window full screen, or end it, on its own (i3's `fullscreen toggle`); it says so
    const off = transport.onFullscreenChange((v) => {
      if (alive) setOn(v);
    });
    let pending: number | undefined;
    const onResize = () => {
      window.clearTimeout(pending);
      pending = window.setTimeout(sync, 150);
    };
    window.addEventListener('resize', onResize);
    return () => {
      alive = false;
      off();
      window.clearTimeout(pending);
      window.removeEventListener('resize', onResize);
      // leaving the player leaves full screen too
      if (current.current) void transport.setFullscreen(false).catch(() => undefined);
    };
  }, []);

  const set = useCallback(async (next: boolean) => {
    try {
      await transport.setFullscreen(next);
      setOn(next);
    } catch {
      /* the window manager refused; the button stays as it was */
    }
  }, []);

  const toggle = useCallback(() => set(!current.current), [set]);
  return { on, set, toggle };
}

/**
 * Calls `expire` once `ms` have passed since `value` arrived, and not a moment later, however often
 * the screen is drawn in between. The clock belongs to the value: drawing again (with a new
 * `expire` function every time, if the caller likes) leaves it alone, a different value starts it
 * over, and `null` means there is nothing to expire.
 */
export function useExpiry<T>(value: T | null, ms: number, expire: () => void): void {
  const latest = useRef(expire);
  latest.current = expire;
  useEffect(() => {
    if (value == null) return;
    const timer = window.setTimeout(() => latest.current(), ms);
    return () => window.clearTimeout(timer);
  }, [value, ms]);
}

/** `true` once `active` has held for `ms` (so a spinner does not flash for a quick load). */
export function useAfter(active: boolean, ms: number): boolean {
  const [late, setLate] = useState(false);
  useEffect(() => {
    if (!active) {
      setLate(false);
      return;
    }
    const t = window.setTimeout(() => setLate(true), ms);
    return () => window.clearTimeout(t);
  }, [active, ms]);
  return late;
}
