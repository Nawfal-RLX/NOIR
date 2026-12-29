/**
 * Keyboard shortcuts the person can choose, always written the same way: `Ctrl+Shift+S`.
 *
 * This is the interface's half of a grammar shared with the engine (`crates/noir-core/src/config/shortcut.rs`);
 * `tests/fixtures/shortcuts.json` is run through both, so the two cannot drift apart. The engine keeps only what
 * `normalizeShortcut` accepts, whatever got it there.
 *
 *  - Modifiers are `Ctrl`, `Alt` and `Shift`, always written in that order. `Meta` (the Windows key) is refused:
 *    Windows keeps its combinations for itself and a page never hears them.
 *  - The key is named for its place on the keyboard (`KeyboardEvent.code`), not for the letter a layout prints
 *    on it: `S` is the key that makes `s` on an English keyboard and `س` on an Arabic one, so the shortcut keeps
 *    working when the layout is switched.
 *  - One of Ctrl or Alt is needed (a lone letter, or Shift and a letter, is typing and the player's own keys).
 *    Function keys stand alone.
 *  - What the window or the system already does with a combination is not offered.
 */

export const DEFAULT_SCREENSHOT_SHORTCUT = 'Ctrl+Shift+S';

/** Combinations the window, the web engine or the system use for themselves. */
const RESERVED = new Set([
  'Alt+F4',
  'Alt+Tab',
  'Alt+ArrowLeft',
  'Alt+ArrowRight',
  'Alt+Home',
  'Ctrl+W',
  'Ctrl+Q',
  'Ctrl+R',
  'Ctrl+Shift+R',
  'Ctrl+F5',
  'Ctrl+Shift+I',
  'Ctrl+Shift+J',
  'Ctrl+Shift+C',
  'Ctrl+Tab',
  'Ctrl+Shift+Tab',
  'Ctrl+=',
  'Ctrl+-',
  'Ctrl+0',
  'Ctrl+A',
  'Ctrl+C',
  'Ctrl+V',
  'Ctrl+X',
  'Ctrl+Z',
  'Ctrl+Y',
  'Ctrl+F',
  'Ctrl+P',
  'Ctrl+U',
  'Ctrl+Alt+Delete',
  'F5',
  'F7',
  'F10',
  'F11',
  'F12',
  'Shift+F10',
]);

/** The keys with a name, each with the spellings that mean it. */
const NAMED_KEYS: [string, string[]][] = [
  ['Space', ['space', 'spacebar']],
  ['Enter', ['enter', 'return']],
  ['Tab', ['tab']],
  ['Backspace', ['backspace']],
  ['Delete', ['delete', 'del']],
  ['Insert', ['insert', 'ins']],
  ['Home', ['home']],
  ['End', ['end']],
  ['PageUp', ['pageup', 'pgup']],
  ['PageDown', ['pagedown', 'pgdn']],
  ['ArrowUp', ['arrowup', 'up']],
  ['ArrowDown', ['arrowdown', 'down']],
  ['ArrowLeft', ['arrowleft', 'left']],
  ['ArrowRight', ['arrowright', 'right']],
  ['PrintScreen', ['printscreen', 'prtsc', 'prtscn']],
];

const PUNCTUATION = '`-=[]\\;\',./';

/** ASCII-only lower casing, as the engine does it. */
const lowerAscii = (s: string) => s.replace(/[A-Z]/g, (c) => c.toLowerCase());

function canonicalKey(raw: string): string | null {
  const chars = Array.from(raw);
  if (chars.length === 1) {
    const c = chars[0]!;
    if (/^[A-Za-z0-9]$/.test(c)) return c.toUpperCase();
    return PUNCTUATION.includes(c) ? c : null;
  }
  const lower = lowerAscii(raw);
  const f = /^f(\d+)$/.exec(lower);
  if (f) {
    const n = Number(f[1]);
    // "f01" is not the canonical spelling of F1
    return n >= 1 && n <= 24 && f[1] === String(n) ? `F${n}` : null;
  }
  return NAMED_KEYS.find(([, names]) => names.includes(lower))?.[0] ?? null;
}

const isFunctionKey = (key: string) => /^F\d+$/.test(key);

/** The shortcut in its one canonical spelling, or `null` when it is not one that can be used. */
export function normalizeShortcut(raw: string): string | null {
  let ctrl = false;
  let alt = false;
  let shift = false;
  let key: string | null = null;
  for (const piece of raw.split('+')) {
    const part = piece.trim();
    if (part === '') return null;
    switch (lowerAscii(part)) {
      case 'ctrl':
      case 'control':
        if (ctrl) return null;
        ctrl = true;
        break;
      case 'alt':
      case 'option':
        if (alt) return null;
        alt = true;
        break;
      case 'shift':
        if (shift) return null;
        shift = true;
        break;
      default: {
        if (key !== null) return null;
        key = canonicalKey(part);
        if (key === null) return null;
      }
    }
  }
  if (key === null) return null;
  if (!(ctrl || alt || isFunctionKey(key))) return null;
  const out = `${ctrl ? 'Ctrl+' : ''}${alt ? 'Alt+' : ''}${shift ? 'Shift+' : ''}${key}`;
  return RESERVED.has(out) ? null : out;
}

// ---------------------------------------------------------------------------
// From the keyboard
// ---------------------------------------------------------------------------

/** The part of a key event the shortcuts care about. */
export interface KeyLike {
  code: string;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey: boolean;
}

const CODE_PUNCTUATION: Record<string, string> = {
  Backquote: '`',
  Minus: '-',
  Equal: '=',
  BracketLeft: '[',
  BracketRight: ']',
  Backslash: '\\',
  Semicolon: ';',
  Quote: "'",
  Comma: ',',
  Period: '.',
  Slash: '/',
};

const CODE_NAMED: Record<string, string> = {
  Space: 'Space',
  Enter: 'Enter',
  NumpadEnter: 'Enter',
  Tab: 'Tab',
  Backspace: 'Backspace',
  Delete: 'Delete',
  Insert: 'Insert',
  Home: 'Home',
  End: 'End',
  PageUp: 'PageUp',
  PageDown: 'PageDown',
  ArrowUp: 'ArrowUp',
  ArrowDown: 'ArrowDown',
  ArrowLeft: 'ArrowLeft',
  ArrowRight: 'ArrowRight',
  PrintScreen: 'PrintScreen',
};

/** What the key is called in a shortcut, by its place on the keyboard; `null` for a key that cannot be part of one. */
export function keyName(code: string): string | null {
  let m = /^Key([A-Z])$/.exec(code);
  if (m) return m[1]!;
  m = /^(?:Digit|Numpad)([0-9])$/.exec(code);
  if (m) return m[1]!;
  m = /^F([0-9]{1,2})$/.exec(code);
  if (m) {
    const n = Number(m[1]);
    return n >= 1 && n <= 24 ? `F${n}` : null;
  }
  return CODE_PUNCTUATION[code] ?? CODE_NAMED[code] ?? null;
}

const MODIFIER_CODES = new Set(['ControlLeft', 'ControlRight', 'AltLeft', 'AltRight', 'ShiftLeft', 'ShiftRight', 'MetaLeft', 'MetaRight', 'OS', 'AltGraph']);

/** A pressed key that is only a modifier (the person is still building the combination). */
export const isModifierKey = (code: string) => MODIFIER_CODES.has(code);

export type Refusal =
  /** A modifier on its own: the combination is not finished. */
  | 'incomplete'
  /** The Windows key. */
  | 'meta'
  /** A key a shortcut cannot use (or no name for it). */
  | 'key'
  /** Needs Ctrl or Alt: a bare key is typing and the player's own keys. */
  | 'modifier'
  /** The window or the system already do something with it. */
  | 'reserved';

export type Reading = { shortcut: string } | { refusal: Refusal };

/** What a key press is as a shortcut: the canonical spelling, or why it cannot be one. */
export function readShortcut(e: KeyLike): Reading {
  if (isModifierKey(e.code)) return { refusal: 'incomplete' };
  if (e.metaKey) return { refusal: 'meta' };
  const key = keyName(e.code);
  if (key === null) return { refusal: 'key' };
  const hasPrimary = e.ctrlKey || e.altKey;
  if (!(hasPrimary || isFunctionKey(key))) return { refusal: 'modifier' };
  const text = `${e.ctrlKey ? 'Ctrl+' : ''}${e.altKey ? 'Alt+' : ''}${e.shiftKey ? 'Shift+' : ''}${key}`;
  const normal = normalizeShortcut(text);
  return normal === null ? { refusal: 'reserved' } : { shortcut: normal };
}

/** Whether this key press is that shortcut. */
export function matchesShortcut(shortcut: string, e: KeyLike): boolean {
  if (isModifierKey(e.code) || e.metaKey) return false;
  const reading = readShortcut(e);
  return 'shortcut' in reading && reading.shortcut === shortcut;
}

/** What to tell the person who pressed something that cannot be a shortcut. */
export function describeRefusal(refusal: Refusal): string {
  switch (refusal) {
    case 'incomplete':
      return 'Now press the key to go with it.';
    case 'meta':
      return 'The Windows key cannot be used: Windows keeps its combinations for itself.';
    case 'key':
      return 'That key cannot be used. Try a letter, a digit or a function key.';
    case 'modifier':
      return 'Hold Ctrl or Alt as well: a key on its own is for typing and for the player’s own keys.';
    case 'reserved':
      return 'The window or the system already uses that combination. Choose another.';
  }
}

/** The parts of a shortcut for display: `['Ctrl', 'Shift', 'S']`. */
export const shortcutParts = (shortcut: string): string[] => shortcut.split('+').map((p) => (p === '' ? '+' : p));

/** A shortcut for a sentence or a label: `Ctrl + Shift + S`. */
export const describeShortcut = (shortcut: string): string => shortcutParts(shortcut).join(' + ');
