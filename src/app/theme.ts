/**
 * The look of the application: a background (a theme) and an accent colour, each either one of the ready-made
 * choices or a colour of the person's own. Everything the style sheets draw comes from the custom properties set here
 * on `<html>` (`--bg`, `--surface`, `--text`, `--accent`, ...), so one change reaches the sidebar, buttons, toggles,
 * progress bars, cards, the player's controls, dialogs and notifications alike.
 *
 * Whatever is chosen, the interface stays dark and readable. That is worked out here, not left to the person:
 *
 * * a background that is too light is darkened (hue and saturation kept) until the lightest surface built on it is
 *   as dark as the ready-made themes' are, so text keeps its contrast;
 * * text colours are lightened until they reach their contrast on every surface;
 * * an accent that would vanish into the surfaces is lightened until it can be seen; the label on it is white or
 *   near-black, whichever reads better (always at least 4.5:1); the accent as *text* (links, the selected item,
 *   progress fills) is lightened until it reads on the lightest surface.
 *
 * `tests/unit/theme.test.ts` proves those promises for every theme with every accent and for a grid of custom colours.
 * The names are the ones the engine stores (`tests/fixtures/appearance.json` is checked on both sides).
 */
import type { AccentName, Settings, ThemeName } from '@/types/api';
import {
  channels,
  contrast,
  hslToRgb,
  lightenUntil,
  luminance,
  mix,
  parseHex,
  rgbToHsl,
  snap,
  toHex,
  worstContrast,
  type Rgb,
} from './color';

export type Colours = Pick<Settings['appearance'], 'theme' | 'accent' | 'customAccent' | 'customBackground'>;

/** What the application looks like until someone changes it (the same as the engine's defaults, see the fixture). */
export const DEFAULT_COLOURS: Colours = { theme: 'noir', accent: 'violet', customAccent: '#7c3aed', customBackground: '#0b0b14' };

export type PresetTheme = Exclude<ThemeName, 'custom'>;
export type PresetAccent = Exclude<AccentName, 'custom'>;

/** Every colour a theme decides (`#rrggbb`, except the translucent ones). */
export interface Surfaces {
  bg: string;
  raised: string;
  surface: string;
  surface2: string;
  surface3: string;
  text: string;
  text2: string;
  text3: string;
  line: string;
  lineStrong: string;
  scrim: string;
}

/** Everything an accent decides. */
export interface AccentSet {
  /** Fills: primary buttons, the switch that is on, the selection. */
  fill: string;
  /** The fill under the pointer. */
  hover: string;
  /** The accent as text or a thin line on the dark surfaces: links, the selected item, progress fills, focus rings. */
  text: string;
  /** A wash of the accent behind the selected item. */
  soft: string;
  /** The label on a fill. */
  on: string;
}

// ---------------------------------------------------------------------------------------------------------------------
// What the person can choose from

export const THEME_LIST: readonly { value: ThemeName; label: string; hint: string }[] = [
  { value: 'noir', label: 'Noir', hint: 'Blue-black with a violet cast. The default.' },
  { value: 'midnight', label: 'Midnight', hint: 'Deep navy' },
  { value: 'amoled', label: 'Black', hint: 'True black, for OLED screens' },
  { value: 'graphite', label: 'Graphite', hint: 'Neutral dark grey' },
  { value: 'ember', label: 'Ember', hint: 'Warm, like a projector lamp' },
  { value: 'forest', label: 'Forest', hint: 'Green-black' },
  { value: 'ocean', label: 'Ocean', hint: 'Deep sea blue' },
  { value: 'plum', label: 'Plum', hint: 'Dark aubergine' },
  { value: 'wine', label: 'Wine', hint: 'Dark burgundy' },
  { value: 'custom', label: 'Custom', hint: 'A background of your own' },
];

/** The way the six accents the application started with were drawn: kept as they were, as long as they read. */
interface Classic {
  text: string;
  soft: string;
  on: string;
}

/**
 * `color` is the accent's fill (a button's own colour); what the interface makes of it is [`deriveAccent`]'s work.
 * `classic` is only there for the accents that existed before the others did, so nobody's look moves.
 */
export const ACCENT_LIST: readonly { value: AccentName; label: string; color: string; classic?: Classic }[] = [
  { value: 'violet', label: 'Violet', color: '#7c3aed', classic: { text: '#a78bfa', soft: 'rgb(139 92 246 / 0.16)', on: '#ffffff' } },
  { value: 'indigo', label: 'Indigo', color: '#4f46e5', classic: { text: '#a5b4fc', soft: 'rgb(99 102 241 / 0.17)', on: '#ffffff' } },
  { value: 'blue', label: 'Blue', color: '#2563eb' },
  { value: 'sky', label: 'Sky', color: '#0369a1', classic: { text: '#7dd3fc', soft: 'rgb(14 165 233 / 0.17)', on: '#ffffff' } },
  { value: 'cyan', label: 'Cyan', color: '#0e7490' },
  { value: 'teal', label: 'Teal', color: '#0f766e' },
  { value: 'emerald', label: 'Emerald', color: '#047857', classic: { text: '#6ee7b7', soft: 'rgb(16 185 129 / 0.16)', on: '#ffffff' } },
  { value: 'lime', label: 'Lime', color: '#65a30d' },
  { value: 'amber', label: 'Amber', color: '#f59e0b', classic: { text: '#fcd34d', soft: 'rgb(245 158 11 / 0.17)', on: '#1c1100' } },
  { value: 'orange', label: 'Orange', color: '#ea580c' },
  { value: 'red', label: 'Red', color: '#dc2626' },
  { value: 'rose', label: 'Rose', color: '#e11d48', classic: { text: '#fda4af', soft: 'rgb(244 63 94 / 0.16)', on: '#ffffff' } },
  { value: 'pink', label: 'Pink', color: '#db2777' },
  { value: 'fuchsia', label: 'Fuchsia', color: '#c026d3' },
  { value: 'custom', label: 'Custom', color: DEFAULT_COLOURS.customAccent },
];

export const THEME_NAMES: readonly ThemeName[] = THEME_LIST.map((t) => t.value);
export const ACCENT_NAMES: readonly AccentName[] = ACCENT_LIST.map((a) => a.value);

// ---------------------------------------------------------------------------------------------------------------------
// Backgrounds and surfaces

/** The three themes the application has always had, as they have always been drawn (the default must not move). */
const FIXED: Record<'noir' | 'midnight' | 'amoled', Surfaces> = {
  noir: {
    bg: '#08080e',
    raised: '#0e0e17',
    surface: '#14141f',
    surface2: '#1c1c2a',
    surface3: '#262637',
    text: '#eceaf6',
    text2: '#a9a7be',
    text3: '#8482a1',
    line: 'rgb(255 255 255 / 0.07)',
    lineStrong: 'rgb(255 255 255 / 0.15)',
    scrim: 'rgb(4 4 8 / 0.72)',
  },
  midnight: {
    bg: '#060a16',
    raised: '#0a1020',
    surface: '#101a2f',
    surface2: '#17233d',
    surface3: '#21304f',
    text: '#e8eefc',
    text2: '#a3b1cf',
    text3: '#7f8eae',
    line: 'rgb(190 210 255 / 0.08)',
    lineStrong: 'rgb(190 210 255 / 0.17)',
    scrim: 'rgb(4 4 8 / 0.72)',
  },
  amoled: {
    bg: '#000000',
    raised: '#050507',
    surface: '#0d0d12',
    surface2: '#15151c',
    surface3: '#202029',
    text: '#eceaf6',
    text2: '#a9a7be',
    text3: '#8381a0',
    line: 'rgb(255 255 255 / 0.07)',
    lineStrong: 'rgb(255 255 255 / 0.15)',
    scrim: 'rgb(0 0 0 / 0.8)',
  },
};

/** The ready-made backgrounds that are worked out from one colour, the way a custom one is. */
const SEEDS: Record<Exclude<PresetTheme, keyof typeof FIXED>, string> = {
  graphite: '#0b0c0e',
  ember: '#110a06',
  forest: '#07110c',
  ocean: '#061118',
  plum: '#0e0715',
  wine: '#13070b',
};

/** How much lighter than the background each surface is (HSL lightness), and how much of its saturation it keeps. */
const LIFT = [0, 0.029, 0.057, 0.094, 0.139] as const;
const KEEP = [1, 0.89, 0.79, 0.74, 0.68] as const;
/** The lightest a surface may get (relative luminance): white text stays above 8:1 on it. Noir's own is 0.021. */
const MAX_SURFACE_3_LUMINANCE = 0.05;
const MAX_SATURATION = 0.7;

/** The contrast each text colour reaches on the surfaces (noir's own values clear every one of these). */
export const TEXT_CONTRAST = { text: 10, text2: 6, text3Surfaces: 4.5, text3Lightest: 3.9 } as const;
/** The accent's fill is seen against the lightest surface at least this well; the accent as text reaches 4.5. */
export const MIN_FILL_CONTRAST = 2.2;
export const MIN_TEXT_ACCENT_CONTRAST = 4.5;
export const MIN_LABEL_CONTRAST = 4.5;
/** The accent as text is the accent's own hue at about this lightness (a pale tone, like the ready-made themes had). */
const TEXT_ACCENT_LIGHTNESS = 0.76;

const rgbOf = (hex: string): Rgb => parseHex(hex) ?? { r: 0, g: 0, b: 0 };
const tinted = (h: number, s: number, l: number): Rgb => hslToRgb({ h, s: Math.min(1, s), l });

/** Surfaces for a background colour: the ladder of five, text that reads on all of it, and a note whether it was darkened. */
export function deriveSurfaces(background: string): Surfaces & { adjusted: boolean } {
  const base = parseHex(background) ?? rgbOf(DEFAULT_COLOURS.customBackground);
  const { h, s: s0, l: l0 } = rgbToHsl(base);
  const s = Math.min(s0, MAX_SATURATION);
  const ramp = (l: number): Rgb[] => LIFT.map((lift, i) => snap(hslToRgb({ h, s: s * KEEP[i], l: l + lift })));

  let l = l0;
  let adjusted = false;
  if (luminance(ramp(l)[4]) > MAX_SURFACE_3_LUMINANCE) {
    // too light: the lightest background whose lightest surface is still dark enough
    adjusted = true;
    let lo = 0;
    let hi = l0;
    for (let i = 0; i < 28; i++) {
      const mid = (lo + hi) / 2;
      if (luminance(ramp(mid)[4]) > MAX_SURFACE_3_LUMINANCE) hi = mid;
      else lo = mid;
    }
    l = lo;
  }
  const [bg, raised, surface, surface2, surface3] = ramp(l);
  const all = [bg, raised, surface, surface2, surface3];

  const text = lightenUntil(tinted(h, s * 1.6, 0.94), all, TEXT_CONTRAST.text);
  const text2 = lightenUntil(tinted(h, s * 0.5, 0.72), all, TEXT_CONTRAST.text2);
  let text3 = lightenUntil(tinted(h, s * 0.45, 0.58), [bg, raised, surface, surface2], TEXT_CONTRAST.text3Surfaces);
  text3 = lightenUntil(text3, [surface3], TEXT_CONTRAST.text3Lightest);

  return {
    bg: toHex(bg),
    raised: toHex(raised),
    surface: toHex(surface),
    surface2: toHex(surface2),
    surface3: toHex(surface3),
    text: toHex(text),
    text2: toHex(text2),
    text3: toHex(text3),
    line: 'rgb(255 255 255 / 0.07)',
    lineStrong: 'rgb(255 255 255 / 0.15)',
    scrim: `rgb(${channels(mix(bg, { r: 0, g: 0, b: 0 }, 0.5))} / 0.72)`,
    adjusted,
  };
}

/** The surfaces of a theme. `customBackground` is only looked at for `custom`. */
export function surfacesFor(theme: ThemeName, customBackground: string): Surfaces & { adjusted: boolean } {
  if (theme === 'noir' || theme === 'midnight' || theme === 'amoled') return { ...FIXED[theme], adjusted: false };
  if (theme === 'custom') return deriveSurfaces(customBackground);
  return deriveSurfaces(SEEDS[theme] ?? SEEDS.graphite);
}

// ---------------------------------------------------------------------------------------------------------------------
// Accents

/**
 * The label's colour on a fill: white when it reads (4.5:1), otherwise a near-black of the accent's own hue, and only
 * when even that does not reach it, black. Since the contrast of white and of black on any colour multiply to 21, one
 * of the two always reaches 4.58 - there is never a fill without a readable label.
 */
function labelFor(fill: Rgb): Rgb {
  const white = { r: 255, g: 255, b: 255 };
  if (contrast(white, fill) >= MIN_LABEL_CONTRAST) return white;
  const { h, s } = rgbToHsl(fill);
  const ink = snap(tinted(h, Math.min(s, 0.4), 0.02));
  if (contrast(ink, fill) >= MIN_LABEL_CONTRAST) return ink;
  return { r: 0, g: 0, b: 0 };
}

/**
 * What an accent colour comes to on the given surfaces: the fill (lightened if it would not be seen against the
 * lightest surface), a label that reads on it, a hover step, the accent as text, and a wash for the selected item.
 */
export function deriveAccent(color: string, surface3: string, classic?: Classic): AccentSet & { adjusted: boolean } {
  const base = parseHex(color) ?? rgbOf(DEFAULT_COLOURS.customAccent);
  const lightest = rgbOf(surface3);

  const fill = lightenUntil(base, [lightest], MIN_FILL_CONTRAST);
  const adjusted = toHex(fill) !== toHex(base);
  // the accents the application started with keep their own label, if it reads on the fill
  const label = classic && contrast(rgbOf(classic.on), fill) >= MIN_LABEL_CONTRAST ? rgbOf(classic.on) : labelFor(fill);

  // one step lighter on hover, as far as the label still reads (a pale fill with a dark label can go further)
  const { h, s, l } = rgbToHsl(fill);
  let hover = fill;
  for (let lift = 0.07; lift > 0.004; lift -= 0.005) {
    const candidate = snap(hslToRgb({ h, s, l: Math.min(0.97, l + lift) }));
    if (contrast(label, candidate) >= MIN_LABEL_CONTRAST) {
      hover = candidate;
      break;
    }
  }

  // as text: the same hue, paler, and never less than it needs to be read on the lightest surface
  const pale = classic && !adjusted ? rgbOf(classic.text) : snap(hslToRgb({ h, s: Math.min(s, 0.95), l: Math.max(l, TEXT_ACCENT_LIGHTNESS) }));
  const text = lightenUntil(pale, [lightest], MIN_TEXT_ACCENT_CONTRAST);
  return {
    fill: toHex(fill),
    hover: toHex(hover),
    text: toHex(text),
    soft: classic && !adjusted ? classic.soft : `rgb(${channels(hover)} / 0.16)`,
    on: toHex(label),
    adjusted,
  };
}

/** The accent colour of a choice, before the guard rails. */
export function accentColour(accent: AccentName, customAccent: string): string {
  if (accent === 'custom') return parseHex(customAccent) ? customAccent : DEFAULT_COLOURS.customAccent;
  return ACCENT_LIST.find((a) => a.value === accent)?.color ?? DEFAULT_COLOURS.customAccent;
}

// ---------------------------------------------------------------------------------------------------------------------
// The palette: every custom property, and putting it on the page

export interface Palette {
  theme: ThemeName;
  accent: AccentName;
  surfaces: Surfaces;
  accents: AccentSet;
  /** The background was too light and has been darkened. */
  backgroundAdjusted: boolean;
  /** The accent was too dark for the surfaces and has been lightened. */
  accentAdjusted: boolean;
  /** The custom properties for `<html>`. */
  vars: Record<string, string>;
}

/** Every custom property a palette sets. A cached palette is only accepted if it has these and nothing else. */
export const PALETTE_VARS = [
  '--bg',
  '--bg-raised',
  '--surface',
  '--surface-2',
  '--surface-3',
  '--bg-rgb',
  '--raised-rgb',
  '--line',
  '--line-strong',
  '--scrim',
  '--text',
  '--text-2',
  '--text-3',
  '--accent',
  '--accent-hover',
  '--accent-text',
  '--accent-soft',
  '--on-accent',
] as const;

export function buildPalette(colours: Colours): Palette {
  const surfaces = surfacesFor(colours.theme, colours.customBackground);
  const classic = ACCENT_LIST.find((a) => a.value === colours.accent)?.classic;
  const accents = deriveAccent(accentColour(colours.accent, colours.customAccent), surfaces.surface3, classic);
  const vars: Record<string, string> = {
    '--bg': surfaces.bg,
    '--bg-raised': surfaces.raised,
    '--surface': surfaces.surface,
    '--surface-2': surfaces.surface2,
    '--surface-3': surfaces.surface3,
    '--bg-rgb': channels(rgbOf(surfaces.bg)),
    '--raised-rgb': channels(rgbOf(surfaces.raised)),
    '--line': surfaces.line,
    '--line-strong': surfaces.lineStrong,
    '--scrim': surfaces.scrim,
    '--text': surfaces.text,
    '--text-2': surfaces.text2,
    '--text-3': surfaces.text3,
    '--accent': accents.fill,
    '--accent-hover': accents.hover,
    '--accent-text': accents.text,
    '--accent-soft': accents.soft,
    '--on-accent': accents.on,
  };
  return {
    theme: colours.theme,
    accent: colours.accent,
    surfaces,
    accents,
    backgroundAdjusted: surfaces.adjusted,
    accentAdjusted: accents.adjusted,
    vars,
  };
}

/** The contrast of everything the interface says against everything it says it on: the worst case, for the tests and the notes. */
export function readability(p: Palette): { text: number; text2: number; text3: number; accentText: number; label: number; fill: number } {
  const s = p.surfaces;
  const all = [s.bg, s.raised, s.surface, s.surface2, s.surface3].map(rgbOf);
  return {
    text: worstContrast(rgbOf(s.text), all),
    text2: worstContrast(rgbOf(s.text2), all),
    text3: worstContrast(rgbOf(s.text3), all),
    accentText: worstContrast(rgbOf(p.accents.text), all),
    label: Math.min(contrast(rgbOf(p.accents.on), rgbOf(p.accents.fill)), contrast(rgbOf(p.accents.on), rgbOf(p.accents.hover))),
    fill: contrast(rgbOf(p.accents.fill), rgbOf(s.surface3)),
  };
}

const CACHE_KEY = 'noir.palette.v1';

/** Puts a palette on the page. `remember` keeps it for the next start, so the first frame is already in the right colours. */
export function applyPalette(p: Palette, { remember = false, root = document.documentElement }: { remember?: boolean; root?: HTMLElement } = {}): void {
  for (const [name, value] of Object.entries(p.vars)) root.style.setProperty(name, value);
  root.dataset.theme = p.theme;
  root.dataset.accent = p.accent;
  if (remember) {
    try {
      localStorage.setItem(CACHE_KEY, JSON.stringify({ theme: p.theme, accent: p.accent, vars: p.vars }));
    } catch {
      /* private window, storage blocked or full: the next start is one frame slower, nothing else */
    }
  }
}

const SAFE_VALUE = /^[#a-z0-9 ./%(),-]{1,80}$/i;

/**
 * The palette used last time, applied before anything is drawn (see `main.tsx`), so a person who chose another
 * theme never sees the default flash by while the settings load. Anything that does not look exactly like what
 * [`applyPalette`] wrote is ignored.
 */
export function applyRememberedPalette(root: HTMLElement = document.documentElement): boolean {
  try {
    const raw = localStorage.getItem(CACHE_KEY);
    if (!raw) return false;
    const data = JSON.parse(raw) as { theme?: unknown; accent?: unknown; vars?: unknown };
    if (!THEME_NAMES.includes(data.theme as ThemeName) || !ACCENT_NAMES.includes(data.accent as AccentName)) return false;
    if (!data.vars || typeof data.vars !== 'object') return false;
    const vars = data.vars as Record<string, unknown>;
    if (PALETTE_VARS.some((name) => typeof vars[name] !== 'string' || !SAFE_VALUE.test(vars[name] as string))) return false;
    for (const name of PALETTE_VARS) root.style.setProperty(name, vars[name] as string);
    root.dataset.theme = data.theme as string;
    root.dataset.accent = data.accent as string;
    return true;
  } catch {
    return false;
  }
}

/** Two choices of colours that look the same. */
export function sameColours(a: Colours, b: Colours): boolean {
  const norm = (c: Colours) => ({
    theme: c.theme,
    accent: c.accent,
    // the custom colours only count while they are in use
    customAccent: c.accent === 'custom' ? (parseHex(c.customAccent) ? toHex(rgbOf(c.customAccent)) : '') : '',
    customBackground: c.theme === 'custom' ? (parseHex(c.customBackground) ? toHex(rgbOf(c.customBackground)) : '') : '',
  });
  return JSON.stringify(norm(a)) === JSON.stringify(norm(b));
}
