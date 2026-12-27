import { useEffect, useRef } from 'react';
import { DEFAULT_SCREENSHOT_SHORTCUT, matchesShortcut } from '@/services/shortcuts';
import { isCapturing } from './useScreenshot';

export interface KeyActions {
  toggle(): void;
  /** Jump by this many seconds (negative = back). */
  seek(seconds: number): void;
  /** How far an arrow key jumps. */
  seekStep(longStep: boolean): number;
  seekPercent(percent: number): void;
  volume(direction: 1 | -1): void;
  mute(): void;
  fullscreen(): void;
  subtitles(): void;
  next(): void;
  previous(): void;
  speed(direction: 1 | -1): void;
  frameStep(): void;
  /** Take a picture of the film as it is now. */
  screenshot(): void;
  shortcuts(): void;
  escape(): void;
  /** Any key counts as a sign of life: the controls come back. */
  wake(): void;
}

/** True when text is being typed, or a dialog or menu has the keyboard (Escape closes it first). */
function interfaceHasTheKeyboard(e: KeyboardEvent): boolean {
  const t = e.target;
  if (t instanceof HTMLElement) {
    if (t.isContentEditable || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT') return true;
    if (t.tagName === 'INPUT' && (t as HTMLInputElement).type !== 'range') return true;
  }
  return document.querySelector('[role="dialog"], .menu') != null;
}

/** True when something other than the player should have this key press. */
function belongsElsewhere(e: KeyboardEvent): boolean {
  if (e.ctrlKey || e.metaKey || e.altKey) return true;
  return interfaceHasTheKeyboard(e);
}

/**
 * The keyboard of the player screen. Every key of the player is a bare key (or Shift with one), and every one
 * with Ctrl, Alt or the Windows key is left to the window and the system. The screenshot shortcut needs Ctrl or
 * Alt (the engine refuses one without, see `config/shortcut.rs`), so the two can never be the same key press;
 * it is looked at first, because it is the one combination of those that is the player's.
 */
export function usePlayerKeys(actions: KeyActions, enabled = true, screenshotShortcut = DEFAULT_SCREENSHOT_SHORTCUT): void {
  const latest = useRef(actions);
  latest.current = actions;
  const shortcut = useRef(screenshotShortcut);
  shortcut.current = screenshotShortcut;

  useEffect(() => {
    if (!enabled) return;
    let spaceHandled = false;

    const onDown = (e: KeyboardEvent) => {
      // while a picture is being taken the keyboard belongs to nobody
      if (isCapturing()) {
        e.preventDefault();
        return;
      }
      if (!e.defaultPrevented && !interfaceHasTheKeyboard(e) && matchesShortcut(shortcut.current, e)) {
        e.preventDefault();
        if (!e.repeat) latest.current.screenshot();
        return;
      }
      if (e.defaultPrevented || belongsElsewhere(e)) return;
      const a = latest.current;
      const onSlider = e.target instanceof HTMLInputElement && e.target.type === 'range';
      const key = e.key.length === 1 ? e.key.toLowerCase() : e.key;
      let handled = true;
      switch (key) {
        case ' ':
          if (!e.repeat) a.toggle();
          spaceHandled = true;
          break;
        case 'ArrowLeft':
          if (onSlider) return;
          a.seek(-a.seekStep(e.shiftKey));
          break;
        case 'ArrowRight':
          if (onSlider) return;
          a.seek(a.seekStep(e.shiftKey));
          break;
        case 'ArrowUp':
          if (onSlider) return;
          a.volume(1);
          break;
        case 'ArrowDown':
          if (onSlider) return;
          a.volume(-1);
          break;
        case 'm':
          if (!e.repeat) a.mute();
          break;
        case 'f':
          if (!e.repeat) a.fullscreen();
          break;
        case 'c':
          if (!e.repeat) a.subtitles();
          break;
        case 'n':
          if (!e.repeat) a.next();
          break;
        case 'p':
          if (!e.repeat) a.previous();
          break;
        case '[':
          a.speed(-1);
          break;
        case ']':
          a.speed(1);
          break;
        case '.':
          a.frameStep();
          break;
        case '?':
          if (!e.repeat) a.shortcuts();
          break;
        case 'Escape':
          if (!e.repeat) a.escape();
          break;
        default:
          if (/^[0-9]$/.test(key) && !e.shiftKey) a.seekPercent(Number(key) * 10);
          else handled = false;
      }
      if (handled) {
        e.preventDefault();
        a.wake();
      }
    };

    // a button that has focus would also "click" on the space key's release
    const onUp = (e: KeyboardEvent) => {
      if (e.key === ' ' && spaceHandled) {
        spaceHandled = false;
        e.preventDefault();
      }
    };

    window.addEventListener('keydown', onDown, true);
    window.addEventListener('keyup', onUp, true);
    return () => {
      window.removeEventListener('keydown', onDown, true);
      window.removeEventListener('keyup', onUp, true);
    };
  }, [enabled]);
}
