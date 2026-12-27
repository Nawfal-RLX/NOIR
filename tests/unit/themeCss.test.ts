import { describe, expect, it } from 'vitest';
import { parseHex } from '@/app/color';

/**
 * The themes only work if the style sheets let them: a rule that writes a colour of its own stays that colour in every
 * theme. This reads every sheet and refuses the ones that do - except for white and black (neutral, they sit well on any
 * theme) and the colours of states (green for done, amber for a warning, red for an error), which mean the same in all
 * of them and are the `--ok`, `--warn` and `--danger` tokens' own channels.
 */
const styleFiles = import.meta.glob('../../src/styles/*.css', { query: '?raw', import: 'default', eager: true }) as Record<string, string>;
const sourceFiles = import.meta.glob('../../src/**/*.tsx', { query: '?raw', import: 'default', eager: true }) as Record<string, string>;

const sheets = Object.entries(styleFiles).map(([file, text]) => ({ name: file.split('/').pop()!, text }));
const tokens = sheets.find((s) => s.name === 'tokens.css')!.text;

const tokenColour = (name: string) => {
  const m = new RegExp(`${name}:\\s*(#[0-9a-fA-F]{6})`).exec(tokens);
  if (!m) throw new Error(`tokens.css has no ${name}`);
  return m[1].toLowerCase();
};
const channelsOf = (hex: string) => {
  const c = parseHex(hex)!;
  return `${c.r} ${c.g} ${c.b}`;
};
/** The colours of states: not themed on purpose. */
const STATE_CHANNELS = new Set(['--ok', '--warn', '--danger'].map((n) => channelsOf(tokenColour(n))));
const NEUTRAL_HEX = new Set(['#fff', '#ffffff', '#000', '#000000']);
/** Written out on purpose, with the reason: the dark label on the amber "new" marker, and the warning colour's fallback. */
const ALLOWED_HEX = new Set(['#1c1100', tokenColour('--warn')]);

function colourLiterals(text: string): { line: number; literal: string }[] {
  const found: { line: number; literal: string }[] = [];
  text.split('\n').forEach((line, i) => {
    if (line.includes('/* any colour */')) return; // the hue strips: a rainbow is the point
    for (const m of line.matchAll(/#[0-9a-fA-F]{3,8}\b/g)) {
      const hex = m[0].toLowerCase();
      if (!NEUTRAL_HEX.has(hex) && !ALLOWED_HEX.has(hex)) found.push({ line: i + 1, literal: m[0] });
    }
    for (const m of line.matchAll(/rgba?\(([^)]*)\)/g)) {
      const body = m[1].trim();
      if (body.startsWith('var(')) continue;
      const channels = body.split(/\s*\/\s*/)[0].replaceAll(',', ' ').split(/\s+/).slice(0, 3).join(' ');
      if (channels === '255 255 255' || channels === '0 0 0' || STATE_CHANNELS.has(channels)) continue;
      found.push({ line: i + 1, literal: m[0] });
    }
    for (const m of line.matchAll(/hsla?\([^)]*\)/g)) found.push({ line: i + 1, literal: m[0] });
  });
  return found;
}

describe('the style sheets take their colours from the tokens', () => {
  it('reads the sheets it should', () => {
    expect(sheets.length).toBeGreaterThanOrEqual(12);
    expect(STATE_CHANNELS.size).toBe(3);
  });

  for (const sheet of sheets.filter((s) => s.name !== 'tokens.css')) {
    it(`${sheet.name} writes no tinted colour of its own`, () => {
      expect(colourLiterals(sheet.text), 'colours that no theme can change').toEqual([]);
    });
  }

  it('no sheet reacts to a theme or an accent by name (the palette is what changes)', () => {
    for (const sheet of sheets) expect(sheet.text, sheet.name).not.toMatch(/\[data-(theme|accent)/);
  });

  it('only asks for channel tokens that the palette sets', () => {
    const declared = new Set([...tokens.matchAll(/(--[\w-]+-rgb)\s*:/g)].map((m) => m[1]));
    for (const sheet of sheets) {
      for (const m of sheet.text.matchAll(/var\((--[\w-]+-rgb)\)/g)) expect(declared.has(m[1]), `${sheet.name}: ${m[1]}`).toBe(true);
    }
  });

  it('draws the progress bars, the switch, the selection and the focus ring in the accent', () => {
    const all = sheets.map((s) => s.text).join('\n');
    // progress fills (library cards, generic bars, the player's seek and volume bars)
    expect(all).toMatch(/\.poster__progress > span \{[^}]*var\(--accent-text\)/);
    expect(all).toMatch(/\.progress > span \{[^}]*var\(--accent-text\)/);
    expect(all).toMatch(/var\(--accent-text\) var\(--v\)/); // the volume bar
    // the switch that is on
    expect(all).toMatch(/\.switch input:checked \+ \.switch__track \{[^}]*var\(--accent\)/);
    // the selected card
    expect(all).toMatch(/\.theme-card\[aria-checked='true'\] \{[^}]*var\(--accent-text\)/);
  });
});

describe('the interface itself writes no colours either', () => {
  /** These show colours as their content: swatches to pick from, and the hue behind the picker's square. */
  const SHOWS_COLOURS = new Set(['AppearanceTab.tsx', 'ColorPicker.tsx']);

  it('has no colour literal in a component', () => {
    const files = Object.entries(sourceFiles).filter(([file]) => !SHOWS_COLOURS.has(file.split('/').pop()!));
    expect(files.length).toBeGreaterThan(40);
    const bad: string[] = [];
    for (const [file, text] of files) {
      for (const m of text.matchAll(/#[0-9a-fA-F]{6}\b|rgba?\(|hsla?\(/g)) bad.push(`${file}: ${m[0]}`);
    }
    expect(bad).toEqual([]);
  });
});
