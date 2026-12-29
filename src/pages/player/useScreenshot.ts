import { useCallback, useEffect, useRef, useState } from 'react';
import { useToasts, type ToastInput } from '@/app/toasts';
import { api } from '@/services/api';
import { transport } from '@/services/transport';

/**
 * Set on `<html>` for as long as a picture is being taken. The player's stylesheet hides everything but the
 * film while it is there (controls, shading, notes, the pointer), and the keyboard goes quiet.
 */
export const CAPTURING_CLASS = 'is-capturing';

/** True from the key press until the film and the controls are back. */
export const isCapturing = () => document.documentElement.classList.contains(CAPTURING_CLASS);

const messageOf = (e: unknown) => (e instanceof Error ? e.message : typeof e === 'string' ? e : 'Something went wrong.');

/**
 * Taking a picture of the film, the way a person expects it to go:
 *
 *  1. The controls and every other overlay go away at once, before the engine is even asked (the class on
 *     `<html>` is set in the same breath as the key press).
 *  2. The engine pauses on the frame that is showing and has libmpv write that frame, as the film has it
 *     (no controls, no subtitles), to a private temporary file.
 *  3. The operating system's Save dialog opens on a name made from the title, the episode and the time.
 *  4. Whatever the person does there, the engine is told the outcome: the picture is saved where they chose
 *     or thrown away, and the film goes on from where it had stopped if it was playing.
 *  5. The controls come back, and a note says where the picture went (or what went wrong).
 *
 * Whatever fails on the way, the film is let go again: a screenshot never leaves it paused.
 */
export function useScreenshot(canTake: () => boolean): { take: () => void; active: boolean } {
  const toasts = useToasts();
  const toastsRef = useRef(toasts);
  toastsRef.current = toasts;
  const can = useRef(canTake);
  can.current = canTake;
  const running = useRef(false);
  const [active, setActive] = useState(false);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      // leaving the screen puts the interface back, whatever was going on
      document.documentElement.classList.remove(CAPTURING_CLASS);
    };
  }, []);

  const take = useCallback(() => {
    if (running.current || !can.current()) return;
    running.current = true;
    const root = document.documentElement;
    // before anything else: nothing of the interface may be in the way
    root.classList.add(CAPTURING_CLASS);
    setActive(true);
    void (async (): Promise<ToastInput | null> => {
      let frame: Awaited<ReturnType<typeof api.playerCaptureFrame>>;
      try {
        frame = await api.playerCaptureFrame();
      } catch (e) {
        return { tone: 'error', title: 'Could not take the screenshot', body: messageOf(e), durationMs: 6000 };
      }
      let destination: string | null;
      try {
        destination = await transport.chooseSavePath({
          title: 'Save Screenshot',
          fileName: frame.suggestedName,
          directory: frame.directory,
          format: frame.format,
        });
      } catch (e) {
        await api.playerCaptureFinish(frame.token, null).catch(() => undefined);
        return { tone: 'error', title: 'The Save dialog could not open', body: messageOf(e), durationMs: 6000 };
      }
      try {
        const outcome = await api.playerCaptureFinish(frame.token, destination);
        // cancelled: nothing to report, the film just goes on
        return outcome.saved ? { tone: 'success', title: 'Screenshot saved', body: outcome.path || outcome.fileName, durationMs: 5000 } : null;
      } catch (e) {
        return { tone: 'error', title: 'The screenshot could not be saved', body: messageOf(e), durationMs: 7000 };
      }
    })()
      .then((note) => {
        root.classList.remove(CAPTURING_CLASS);
        running.current = false;
        if (mounted.current) setActive(false);
        if (note) toastsRef.current.push({ key: 'screenshot', ...note });
      })
      .catch(() => {
        root.classList.remove(CAPTURING_CLASS);
        running.current = false;
        if (mounted.current) setActive(false);
      });
  }, []);

  return { take, active };
}
