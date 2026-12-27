import { describe, expect, it } from 'vitest';
import fixture from '../fixtures/shortcuts.json';
import {
  DEFAULT_SCREENSHOT_SHORTCUT,
  describeRefusal,
  describeShortcut,
  isModifierKey,
  keyName,
  matchesShortcut,
  normalizeShortcut,
  readShortcut,
  shortcutParts,
  type KeyLike,
} from '@/services/shortcuts';

const press = (code: string, mods: Partial<Pick<KeyLike, 'ctrlKey' | 'altKey' | 'shiftKey' | 'metaKey'>> = {}): KeyLike => ({
  code,
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  metaKey: false,
  ...mods,
});

describe('the shortcut grammar shared with the engine', () => {
  it('writes every accepted spelling in the shared list the same way the engine does', () => {
    expect(fixture.valid.length).toBeGreaterThan(20);
    for (const [input, want] of fixture.valid as [string, string][]) {
      expect(normalizeShortcut(input), input).toBe(want);
      // normalising is idempotent
      expect(normalizeShortcut(want), want).toBe(want);
    }
  });

  it('refuses every spelling in the shared list that the engine refuses', () => {
    expect(fixture.invalid.length).toBeGreaterThan(40);
    for (const input of fixture.invalid as string[]) expect(normalizeShortcut(input), JSON.stringify(input)).toBeNull();
  });

  it('has a default that is itself valid, in canonical form', () => {
    expect(normalizeShortcut(DEFAULT_SCREENSHOT_SHORTCUT)).toBe(DEFAULT_SCREENSHOT_SHORTCUT);
    expect(DEFAULT_SCREENSHOT_SHORTCUT).toBe('Ctrl+Shift+S');
  });

  it('never offers a key the player uses by itself', () => {
    for (const k of ['Space', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'M', 'F', 'C', 'N', 'P', '[', ']', '.', '/', '?', '0', '5', 'Shift+ArrowLeft', 'Shift+N', 'Escape']) {
      expect(normalizeShortcut(k), k).toBeNull();
    }
  });
});

describe('reading a key press as a shortcut', () => {
  it('names a key by its place on the keyboard, so it survives a change of layout', () => {
    // the same physical key whatever letter the layout prints on it (`س` on an Arabic keyboard)
    expect(keyName('KeyS')).toBe('S');
    expect(readShortcut(press('KeyS', { ctrlKey: true, shiftKey: true }))).toEqual({ shortcut: 'Ctrl+Shift+S' });
    expect(keyName('Digit7')).toBe('7');
    expect(keyName('Numpad7')).toBe('7');
    expect(keyName('F9')).toBe('F9');
    expect(keyName('F24')).toBe('F24');
    expect(keyName('F25')).toBeNull();
    expect(keyName('Period')).toBe('.');
    expect(keyName('Escape')).toBeNull();
    expect(keyName('AudioVolumeUp')).toBeNull();
  });

  it('writes the modifiers in one order whatever order they were pressed in', () => {
    expect(readShortcut(press('KeyK', { shiftKey: true, altKey: true, ctrlKey: true }))).toEqual({ shortcut: 'Ctrl+Alt+Shift+K' });
    expect(readShortcut(press('F8'))).toEqual({ shortcut: 'F8' });
    expect(readShortcut(press('F8', { shiftKey: true }))).toEqual({ shortcut: 'Shift+F8' });
  });

  it('says why a press cannot be a shortcut', () => {
    expect(readShortcut(press('ControlLeft', { ctrlKey: true }))).toEqual({ refusal: 'incomplete' });
    expect(readShortcut(press('ShiftRight', { shiftKey: true }))).toEqual({ refusal: 'incomplete' });
    expect(readShortcut(press('KeyS', { metaKey: true, ctrlKey: true }))).toEqual({ refusal: 'meta' });
    expect(readShortcut(press('KeyS'))).toEqual({ refusal: 'modifier' });
    expect(readShortcut(press('KeyS', { shiftKey: true }))).toEqual({ refusal: 'modifier' });
    expect(readShortcut(press('Escape', { ctrlKey: true }))).toEqual({ refusal: 'key' });
    expect(readShortcut(press('KeyW', { ctrlKey: true }))).toEqual({ refusal: 'reserved' });
    expect(readShortcut(press('F5'))).toEqual({ refusal: 'reserved' });
    for (const refusal of ['incomplete', 'meta', 'key', 'modifier', 'reserved'] as const) {
      expect(describeRefusal(refusal).length).toBeGreaterThan(10);
    }
  });

  it('agrees with the grammar: whatever a press reads as is accepted by the grammar, unchanged', () => {
    const codes = ['KeyA', 'KeyS', 'KeyZ', 'Digit1', 'Digit0', 'Space', 'Enter', 'Tab', 'Delete', 'ArrowLeft', 'F1', 'F8', 'F12', 'Period', 'Slash', 'Backquote', 'BracketLeft', 'PrintScreen'];
    let seen = 0;
    for (const code of codes) {
      for (const ctrlKey of [false, true]) {
        for (const altKey of [false, true]) {
          for (const shiftKey of [false, true]) {
            const reading = readShortcut(press(code, { ctrlKey, altKey, shiftKey }));
            if ('shortcut' in reading) {
              seen++;
              expect(normalizeShortcut(reading.shortcut), `${code} ${ctrlKey}${altKey}${shiftKey}`).toBe(reading.shortcut);
            }
          }
        }
      }
    }
    expect(seen).toBeGreaterThan(50);
  });
});

describe('matching a key press with the chosen shortcut', () => {
  const chosen = 'Ctrl+Shift+S';

  it('matches only that combination', () => {
    expect(matchesShortcut(chosen, press('KeyS', { ctrlKey: true, shiftKey: true }))).toBe(true);
    expect(matchesShortcut(chosen, press('KeyS', { ctrlKey: true }))).toBe(false);
    expect(matchesShortcut(chosen, press('KeyS', { ctrlKey: true, shiftKey: true, altKey: true }))).toBe(false);
    expect(matchesShortcut(chosen, press('KeyS', { shiftKey: true }))).toBe(false);
    expect(matchesShortcut(chosen, press('KeyD', { ctrlKey: true, shiftKey: true }))).toBe(false);
    expect(matchesShortcut(chosen, press('KeyS', { ctrlKey: true, shiftKey: true, metaKey: true }))).toBe(false);
    expect(matchesShortcut(chosen, press('ShiftLeft', { ctrlKey: true, shiftKey: true }))).toBe(false);
  });

  it('works on another layout: the key is the place, not the letter', () => {
    // Arabic layout: `key` would be 'س', `code` is still KeyS
    expect(matchesShortcut(chosen, { code: 'KeyS', ctrlKey: true, shiftKey: true, altKey: false, metaKey: false })).toBe(true);
  });

  it('does not trip over a player key: none of them is Ctrl- or Alt-modified, which the shortcut needs', () => {
    for (const code of ['Space', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'KeyM', 'KeyF', 'KeyC', 'KeyN', 'KeyP', 'BracketLeft', 'BracketRight', 'Period', 'Digit5', 'Slash']) {
      expect(matchesShortcut(chosen, press(code)), code).toBe(false);
      expect(matchesShortcut(chosen, press(code, { shiftKey: true })), code).toBe(false);
    }
  });

  it('can be a function key on its own', () => {
    expect(matchesShortcut('F9', press('F9'))).toBe(true);
    expect(matchesShortcut('F9', press('F9', { shiftKey: true }))).toBe(false);
  });
});

describe('showing a shortcut', () => {
  it('splits and spells it for labels', () => {
    expect(shortcutParts('Ctrl+Shift+S')).toEqual(['Ctrl', 'Shift', 'S']);
    expect(describeShortcut('Ctrl+Alt+K')).toBe('Ctrl + Alt + K');
    expect(describeShortcut('F9')).toBe('F9');
    expect(isModifierKey('ControlLeft')).toBe(true);
    expect(isModifierKey('KeyS')).toBe(false);
  });
});
