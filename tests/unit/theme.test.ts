import { afterEach, describe, expect, it, vi } from 'vitest';
import fixture from '../fixtures/appearance.json';
import tokens from '@/styles/tokens.css?raw';
import { contrast, hslToRgb, luminance, normalizeHex, parseHex, rgbToHsl, snap, toHex, worstContrast } from '@/app/color';
import {
  ACCENT_LIST,
  ACCENT_NAMES,
  DEFAULT_COLOURS,
  MIN_FILL_CONTRAST,
  MIN_LABEL_CONTRAST,
  MIN_TEXT_ACCENT_CONTRAST,
  PALETTE_VARS,
  TEXT_CONTRAST,
  THEME_LIST,
  THEME_NAMES,
  accentColour,
  applyPalette,
  applyRememberedPalette,
  buildPalette,
  deriveAccent,
  deriveSurfaces,
  readability,
  sameColours,
  surfacesFor,
  type Colours,
  type Palette,
} from '@/app/theme';
import type { AccentName, ThemeName } from '@/types/api';

const rgb = (hex: string) => parseHex(hex)!;
const MAX_LIGHTEST_SURFACE = 0.05;

/** Everything the application promises about a palette, whichever colours it was made from. */
function expectReadable(p: Palette, label: string) {
  const s = p.surfaces;
  const all = [s.bg, s.raised, s.surface, s.surface2, s.surface3].map(rgb);
  const lightest = all[4];

  expect(worstContrast(rgb(s.text), all), `${label}: text`).toBeGreaterThanOrEqual(TEXT_CONTRAST.text);
  expect(worstContrast(rgb(s.text2), all), `${label}: secondary text`).toBeGreaterThanOrEqual(TEXT_CONTRAST.text2);
  expect(worstContrast(rgb(s.text3), all.slice(0, 4)), `${label}: quiet text`).toBeGreaterThanOrEqual(TEXT_CONTRAST.text3Surfaces);
  expect(contrast(rgb(s.text3), lightest), `${label}: quiet text on the lightest surface`).toBeGreaterThanOrEqual(TEXT_CONTRAST.text3Lightest);

  expect(worstContrast(rgb(p.accents.text), all), `${label}: the accent as text`).toBeGreaterThanOrEqual(MIN_TEXT_ACCENT_CONTRAST);
  expect(contrast(rgb(p.accents.on), rgb(p.accents.fill)), `${label}: the label on the fill`).toBeGreaterThanOrEqual(MIN_LABEL_CONTRAST);
  expect(contrast(rgb(p.accents.on), rgb(p.accents.hover)), `${label}: the label on the hover fill`).toBeGreaterThanOrEqual(MIN_LABEL_CONTRAST);
  expect(contrast(rgb(p.accents.fill), lightest), `${label}: the fill against the lightest surface`).toBeGreaterThanOrEqual(MIN_FILL_CONTRAST);

  // dark, and in order: each surface is lighter than the one below it
  expect(luminance(lightest), `${label}: the lightest surface is dark`).toBeLessThanOrEqual(MAX_LIGHTEST_SURFACE);
  for (let i = 1; i < all.length; i++) expect(luminance(all[i]), `${label}: surface ${i} is lighter than ${i - 1}`).toBeGreaterThanOrEqual(luminance(all[i - 1]));
}

describe('the names agree with the engine', () => {
  it('has the themes and the accents the shared list has, in the same order', () => {
    expect([...THEME_NAMES]).toEqual(fixture.themes);
    expect([...ACCENT_NAMES]).toEqual(fixture.accents);
    expect(DEFAULT_COLOURS).toEqual(fixture.defaults);
  });

  it('describes every theme and accent once, with a name and a hint', () => {
    expect(new Set(THEME_LIST.map((t) => t.value)).size).toBe(THEME_LIST.length);
    for (const t of THEME_LIST) {
      expect(t.label.length).toBeGreaterThan(1);
      expect(t.hint.length).toBeGreaterThan(5);
    }
    for (const a of ACCENT_LIST) expect(a.color, a.value).toMatch(/^#[0-9a-f]{6}$/);
  });
});

describe('the style sheet and the palette say the same about the default look', () => {
  const root = /:root\s*\{([\s\S]*?)\n\}/.exec(tokens)![1];
  const declared = Object.fromEntries([...root.matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)].map((m) => [m[1], m[2].trim()]));

  it('declares every custom property a palette sets, with the value the default palette has', () => {
    const vars = buildPalette(DEFAULT_COLOURS).vars;
    expect(Object.keys(vars).sort()).toEqual([...PALETTE_VARS].sort());
    for (const name of PALETTE_VARS) expect(declared[name], name).toBe(vars[name]);
  });

  it('no longer carries a block per theme or accent (the palette sets those)', () => {
    expect(tokens).not.toMatch(/data-theme|data-accent/);
  });
});

describe('every theme with every accent', () => {
  for (const theme of THEME_NAMES) {
    for (const accent of ACCENT_NAMES) {
      it(`${theme} + ${accent} is readable`, () => {
        const p = buildPalette({ ...DEFAULT_COLOURS, theme, accent });
        expectReadable(p, `${theme} + ${accent}`);
        // the ready-made choices need no correction
        expect(p.backgroundAdjusted).toBe(false);
        if (accent !== 'custom') expect(p.accents.fill, `${accent} as it is on ${theme}`).toBe(toHex(lighter(ACCENT_LIST.find((a) => a.value === accent)!.color, p)));
      });
    }
  }

  // the fill is the accent's own colour unless it would vanish; this is what "unless" means
  function lighter(color: string, p: Palette) {
    return p.accentAdjusted ? rgb(p.accents.fill) : rgb(color);
  }

  it('keeps the look the application started with (its quiet text one level lighter, to reach 4.5 : 1)', () => {
    const p = buildPalette(DEFAULT_COLOURS);
    expect(p.surfaces).toMatchObject({ bg: '#08080e', raised: '#0e0e17', surface: '#14141f', surface2: '#1c1c2a', surface3: '#262637', text: '#eceaf6', text2: '#a9a7be', text3: '#8482a1' });
    expect(p.accents).toMatchObject({ fill: '#7c3aed', text: '#a78bfa', soft: 'rgb(139 92 246 / 0.16)', on: '#ffffff' });
    // the other five original accents, on the original theme
    const want: Record<string, [string, string, string]> = {
      indigo: ['#4f46e5', '#a5b4fc', '#ffffff'],
      rose: ['#e11d48', '#fda4af', '#ffffff'],
      emerald: ['#047857', '#6ee7b7', '#ffffff'],
      amber: ['#f59e0b', '#fcd34d', '#1c1100'],
      sky: ['#0369a1', '#7dd3fc', '#ffffff'],
    };
    for (const [accent, [fill, text, on]] of Object.entries(want)) {
      expect(buildPalette({ ...DEFAULT_COLOURS, accent: accent as AccentName }).accents, accent).toMatchObject({ fill, text, on });
    }
  });

  it('gives each ready-made accent a look of its own', () => {
    const fills = ACCENT_LIST.filter((a) => a.value !== 'custom').map((a) => buildPalette({ ...DEFAULT_COLOURS, accent: a.value }).accents.fill);
    expect(new Set(fills).size).toBe(fills.length);
    const backgrounds = THEME_LIST.filter((t) => t.value !== 'custom').map((t) => surfacesFor(t.value, '#000000').bg);
    expect(new Set(backgrounds).size).toBe(backgrounds.length);
  });
});

describe('a background of your own', () => {
  const hues = [0, 30, 60, 90, 120, 150, 180, 210, 240, 270, 300, 330];
  const grid: string[] = ['#000000', '#ffffff', '#808080', '#ff0000', '#00ff00', '#0000ff', '#ffff00', '#00ffff', '#ff00ff'];
  for (const h of hues) for (const s of [0.15, 0.5, 1]) for (const l of [0.02, 0.06, 0.12, 0.2, 0.4, 0.6, 0.85]) grid.push(toHex(hslToRgb({ h, s, l })));

  it('stays dark and readable for every colour on a grid, from black to white', () => {
    expect(grid.length).toBeGreaterThan(250);
    for (const hex of grid) expectReadable(buildPalette({ ...DEFAULT_COLOURS, theme: 'custom', customBackground: hex }), `background ${hex}`);
  });

  it('only changes a background that is too light, and says so', () => {
    for (const hex of grid) {
      const d = deriveSurfaces(hex);
      const tooLight = luminance(rgb(d.surface3)) <= MAX_LIGHTEST_SURFACE && d.adjusted === false;
      expect(tooLight || d.adjusted, hex).toBe(true);
      if (!d.adjusted) {
        // as chosen (within what 8-bit channels and the saturation limit allow): never a different colour
        const want = snap(rgb(hex));
        const got = rgb(d.bg);
        if (rgbToHsl(want).s <= 0.7) for (const c of ['r', 'g', 'b'] as const) expect(Math.abs(got[c] - want[c]), `${hex} ${c}`).toBeLessThanOrEqual(2);
      }
    }
    expect(deriveSurfaces('#0b0b14').adjusted).toBe(false);
    expect(deriveSurfaces('#ffffff').adjusted).toBe(true);
    expect(deriveSurfaces('#ff0000').adjusted).toBe(true);
  });

  it('darkens as little as it has to, and keeps the hue', () => {
    for (const hex of ['#ffffff', '#3b82f6', '#22c55e', '#ef4444', '#eab308', '#a855f7', '#94a3b8']) {
      const d = deriveSurfaces(hex);
      expect(d.adjusted, hex).toBe(true);
      const lightest = luminance(rgb(d.surface3));
      expect(lightest, `${hex} is darkened no more than needed`).toBeGreaterThan(MAX_LIGHTEST_SURFACE * 0.85);
      const before = rgbToHsl(rgb(hex));
      if (before.s > 0.3) {
        const after = rgbToHsl(rgb(d.surface3));
        const diff = Math.abs(((after.h - before.h + 540) % 360) - 180);
        expect(diff, `${hex} keeps its hue`).toBeLessThan(8);
      }
    }
  });

  it('falls back to a usable background for something that is not a colour', () => {
    expect(deriveSurfaces('not a colour').bg).toBe(deriveSurfaces(DEFAULT_COLOURS.customBackground).bg);
  });
});

describe('an accent of your own', () => {
  const themes: ThemeName[] = ['noir', 'amoled', 'forest', 'ocean'];
  const colours: string[] = ['#000000', '#ffffff', '#808080', '#ff0000', '#00ff00', '#0000ff', '#ffff00', '#00ffff', '#ff00ff', '#1e3a8a', '#7c3aed'];
  for (let h = 0; h < 360; h += 24) for (const s of [0.3, 0.7, 1]) for (const l of [0.05, 0.15, 0.3, 0.5, 0.7, 0.9]) colours.push(toHex(hslToRgb({ h, s, l })));

  it('has a visible fill, a readable label and readable text, for every colour on a grid', () => {
    expect(colours.length).toBeGreaterThan(250);
    for (const theme of themes) {
      for (const hex of colours) {
        expectReadable(buildPalette({ ...DEFAULT_COLOURS, theme, accent: 'custom', customAccent: hex }), `${theme} + accent ${hex}`);
      }
    }
  });

  it('only changes a colour that would be lost against the surfaces, and says so', () => {
    const dark = buildPalette({ ...DEFAULT_COLOURS, accent: 'custom', customAccent: '#0a1a3a' });
    expect(dark.accentAdjusted).toBe(true);
    expect(dark.accents.fill).not.toBe('#0a1a3a');
    const fine = buildPalette({ ...DEFAULT_COLOURS, accent: 'custom', customAccent: '#7c3aed' });
    expect(fine.accentAdjusted).toBe(false);
    expect(fine.accents.fill).toBe('#7c3aed');
    // a pale colour is left alone and gets a dark label
    const pale = buildPalette({ ...DEFAULT_COLOURS, accent: 'custom', customAccent: '#fde68a' });
    expect(pale.accentAdjusted).toBe(false);
    expect(luminance(rgb(pale.accents.on))).toBeLessThan(0.05);
  });

  it('falls back to the default custom colour for something that is not a colour', () => {
    expect(accentColour('custom', 'banana')).toBe(DEFAULT_COLOURS.customAccent);
    expect(accentColour('custom', '#FF8800')).toBe('#FF8800');
    expect(accentColour('amber', 'banana')).toBe('#f59e0b');
  });

  it('hovers a step lighter where the label still reads, and not where it would not', () => {
    const violet = deriveAccent('#7c3aed', '#262637');
    expect(luminance(rgb(violet.hover))).toBeGreaterThan(luminance(rgb(violet.fill)));
    const amber = deriveAccent('#f59e0b', '#262637');
    expect(luminance(rgb(amber.hover))).toBeGreaterThan(luminance(rgb(amber.fill)));
    // a fill that has no room left keeps its own colour
    const edge = deriveAccent('#a82e30', '#262637');
    expect(contrast(rgb(edge.on), rgb(edge.hover))).toBeGreaterThanOrEqual(MIN_LABEL_CONTRAST);
  });
});

describe('what the palette sets', () => {
  it('has the channel tokens agree with the colours they spell', () => {
    const { vars } = buildPalette({ ...DEFAULT_COLOURS, theme: 'forest', accent: 'amber' });
    const pair: [string, string][] = [
      ['--bg', '--bg-rgb'],
      ['--bg-raised', '--raised-rgb'],
    ];
    for (const [hex, ch] of pair) {
      const c = rgb(vars[hex]);
      expect(vars[ch], ch).toBe(`${c.r} ${c.g} ${c.b}`);
    }
  });

  it('reports the readability it promises', () => {
    const r = readability(buildPalette(DEFAULT_COLOURS));
    expect(r.text).toBeGreaterThan(12);
    expect(r.accentText).toBeGreaterThanOrEqual(4.5);
    expect(r.label).toBeGreaterThanOrEqual(4.5);
  });

  it('compares choices by what they look like', () => {
    const a: Colours = { ...DEFAULT_COLOURS };
    expect(sameColours(a, { ...a, customAccent: '#ff0000' })).toBe(true); // not in use
    expect(sameColours(a, { ...a, customBackground: '#112233' })).toBe(true);
    expect(sameColours(a, { ...a, accent: 'amber' })).toBe(false);
    expect(sameColours({ ...a, accent: 'custom', customAccent: '#FF0000' }, { ...a, accent: 'custom', customAccent: '#ff0000' })).toBe(true);
    expect(sameColours({ ...a, accent: 'custom', customAccent: '#ff0000' }, { ...a, accent: 'custom', customAccent: '#ff0001' })).toBe(false);
    expect(sameColours({ ...a, theme: 'custom', customBackground: '#101010' }, { ...a, theme: 'custom', customBackground: '#101011' })).toBe(false);
  });
});

describe('putting a palette on the page, and remembering it', () => {
  const fakeRoot = () => {
    const set = new Map<string, string>();
    return {
      set,
      root: { style: { setProperty: (k: string, v: string) => set.set(k, v) }, dataset: {} as Record<string, string> } as unknown as HTMLElement,
    };
  };
  const storage = (initial: Record<string, string> = {}) => {
    const data = new Map(Object.entries(initial));
    vi.stubGlobal('localStorage', {
      getItem: (k: string) => data.get(k) ?? null,
      setItem: (k: string, v: string) => void data.set(k, v),
    });
    return data;
  };
  afterEach(() => vi.unstubAllGlobals());

  it('sets every property and both attributes', () => {
    const { set, root } = fakeRoot();
    const p = buildPalette({ ...DEFAULT_COLOURS, theme: 'wine', accent: 'teal' });
    applyPalette(p, { root });
    expect([...set.keys()].sort()).toEqual([...PALETTE_VARS].sort());
    expect(root.dataset).toMatchObject({ theme: 'wine', accent: 'teal' });
    expect(set.get('--accent')).toBe(p.accents.fill);
  });

  it('brings the palette back at the next start, only if it was kept', () => {
    const data = storage();
    const first = fakeRoot();
    applyPalette(buildPalette({ ...DEFAULT_COLOURS, theme: 'ocean', accent: 'lime' }), { root: first.root });
    expect(data.size).toBe(0); // a preview is not remembered

    applyPalette(buildPalette({ ...DEFAULT_COLOURS, theme: 'ocean', accent: 'lime' }), { root: first.root, remember: true });
    expect(data.size).toBe(1);
    const next = fakeRoot();
    expect(applyRememberedPalette(next.root)).toBe(true);
    expect(next.set.get('--bg')).toBe(surfacesFor('ocean', '#000000').bg);
    expect(next.root.dataset).toMatchObject({ theme: 'ocean', accent: 'lime' });
  });

  it('ignores anything that is not exactly what it wrote', () => {
    const good = buildPalette(DEFAULT_COLOURS);
    const entry = (patch: (e: { theme: string; accent: string; vars: Record<string, unknown> }) => void) => {
      const e = { theme: 'noir', accent: 'violet', vars: { ...good.vars } as Record<string, unknown> };
      patch(e);
      return JSON.stringify(e);
    };
    const cases: Record<string, string> = {
      'not json': '{nope',
      'an unknown theme': entry((e) => (e.theme = 'neon')),
      'an unknown accent': entry((e) => (e.accent = 'banana')),
      'a missing property': entry((e) => delete e.vars['--accent']),
      'a value that is not text': entry((e) => (e.vars['--accent'] = 7)),
      'a value with more than a colour in it': entry((e) => (e.vars['--accent'] = 'red; background: url(//example.com/x)')),
      'a value that is far too long': entry((e) => (e.vars['--accent'] = '#'.padEnd(200, 'a'))),
      'no properties': JSON.stringify({ theme: 'noir', accent: 'violet' }),
    };
    for (const [name, raw] of Object.entries(cases)) {
      storage({ 'noir.palette.v1': raw });
      const { set, root } = fakeRoot();
      expect(applyRememberedPalette(root), name).toBe(false);
      expect(set.size, `${name}: nothing was set`).toBe(0);
    }
  });

  it('copes with storage that is missing or that throws', () => {
    vi.stubGlobal('localStorage', {
      getItem: () => {
        throw new Error('blocked');
      },
      setItem: () => {
        throw new Error('blocked');
      },
    });
    const { root } = fakeRoot();
    expect(applyRememberedPalette(root)).toBe(false);
    expect(() => applyPalette(buildPalette(DEFAULT_COLOURS), { root, remember: true })).not.toThrow();
    vi.unstubAllGlobals();
    expect(applyRememberedPalette(root)).toBe(false); // no localStorage at all (Node)
  });
});

describe('the hex spelling the picker and the engine share', () => {
  it('writes the default custom colours the way the engine stores them', () => {
    expect(normalizeHex(fixture.defaults.customAccent)).toBe(fixture.defaults.customAccent);
    expect(normalizeHex(fixture.defaults.customBackground)).toBe(fixture.defaults.customBackground);
  });
});
