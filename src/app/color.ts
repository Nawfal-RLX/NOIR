/**
 * Colour arithmetic for the themes: `#rrggbb` <-> RGB <-> HSL / HSV, and the WCAG contrast ratio.
 * No dependencies and no DOM, so the unit tests can run it anywhere.
 */

/** Channels 0..255 (they may be fractions while a colour is being worked out). */
export interface Rgb {
  r: number;
  g: number;
  b: number;
}
/** `h` in degrees 0..360, `s` and `l` 0..1. */
export interface Hsl {
  h: number;
  s: number;
  l: number;
}
/** `h` in degrees 0..360, `s` and `v` 0..1. */
export interface Hsv {
  h: number;
  s: number;
  v: number;
}

export const clamp = (v: number, lo: number, hi: number): number => Math.min(hi, Math.max(lo, v));

/**
 * `#rrggbb` in lower case for anything that is a colour written in hex: `#rgb` or `#rrggbb`, with or without the
 * `#`, in any case, with spaces around it. `null` for everything else.
 */
export function normalizeHex(input: string): string | null {
  const m = /^\s*#?([0-9a-f]{3}|[0-9a-f]{6})\s*$/i.exec(input);
  if (!m) return null;
  let hex = m[1].toLowerCase();
  if (hex.length === 3) hex = [...hex].map((c) => c + c).join('');
  return `#${hex}`;
}

/** The channels of a colour written in hex (see [`normalizeHex`]); `null` when it is not one. */
export function parseHex(input: string): Rgb | null {
  const hex = normalizeHex(input);
  if (!hex) return null;
  return { r: parseInt(hex.slice(1, 3), 16), g: parseInt(hex.slice(3, 5), 16), b: parseInt(hex.slice(5, 7), 16) };
}

/** `#rrggbb`; channels are rounded and kept inside 0..255. */
export function toHex(c: Rgb): string {
  const part = (v: number) => Math.round(clamp(v, 0, 255)).toString(16).padStart(2, '0');
  return `#${part(c.r)}${part(c.g)}${part(c.b)}`;
}

/** The colour as it is once it is written as `#rrggbb`: whole channels. Contrast is judged on this, not on the fractions. */
export function snap(c: Rgb): Rgb {
  return { r: Math.round(clamp(c.r, 0, 255)), g: Math.round(clamp(c.g, 0, 255)), b: Math.round(clamp(c.b, 0, 255)) };
}

/** `r g b` - the form `rgb(var(--token) / 0.5)` needs. */
export function channels(c: Rgb): string {
  return `${Math.round(clamp(c.r, 0, 255))} ${Math.round(clamp(c.g, 0, 255))} ${Math.round(clamp(c.b, 0, 255))}`;
}

export function rgbToHsl({ r, g, b }: Rgb): Hsl {
  const R = r / 255;
  const G = g / 255;
  const B = b / 255;
  const max = Math.max(R, G, B);
  const min = Math.min(R, G, B);
  const l = (max + min) / 2;
  const d = max - min;
  if (d === 0) return { h: 0, s: 0, l };
  const s = d / (1 - Math.abs(2 * l - 1));
  let h: number;
  if (max === R) h = ((G - B) / d) % 6;
  else if (max === G) h = (B - R) / d + 2;
  else h = (R - G) / d + 4;
  h *= 60;
  if (h < 0) h += 360;
  return { h, s: clamp(s, 0, 1), l };
}

export function hslToRgb({ h, s, l }: Hsl): Rgb {
  const hue = ((h % 360) + 360) % 360;
  const sat = clamp(s, 0, 1);
  const lig = clamp(l, 0, 1);
  const c = (1 - Math.abs(2 * lig - 1)) * sat;
  const x = c * (1 - Math.abs(((hue / 60) % 2) - 1));
  const m = lig - c / 2;
  let r = 0;
  let g = 0;
  let b = 0;
  if (hue < 60) [r, g, b] = [c, x, 0];
  else if (hue < 120) [r, g, b] = [x, c, 0];
  else if (hue < 180) [r, g, b] = [0, c, x];
  else if (hue < 240) [r, g, b] = [0, x, c];
  else if (hue < 300) [r, g, b] = [x, 0, c];
  else [r, g, b] = [c, 0, x];
  return { r: (r + m) * 255, g: (g + m) * 255, b: (b + m) * 255 };
}

export function rgbToHsv({ r, g, b }: Rgb): Hsv {
  const R = r / 255;
  const G = g / 255;
  const B = b / 255;
  const max = Math.max(R, G, B);
  const min = Math.min(R, G, B);
  const d = max - min;
  let h = 0;
  if (d !== 0) {
    if (max === R) h = ((G - B) / d) % 6;
    else if (max === G) h = (B - R) / d + 2;
    else h = (R - G) / d + 4;
    h *= 60;
    if (h < 0) h += 360;
  }
  return { h, s: max === 0 ? 0 : d / max, v: max };
}

export function hsvToRgb({ h, s, v }: Hsv): Rgb {
  const hue = ((h % 360) + 360) % 360;
  const sat = clamp(s, 0, 1);
  const val = clamp(v, 0, 1);
  const c = val * sat;
  const x = c * (1 - Math.abs(((hue / 60) % 2) - 1));
  const m = val - c;
  let r = 0;
  let g = 0;
  let b = 0;
  if (hue < 60) [r, g, b] = [c, x, 0];
  else if (hue < 120) [r, g, b] = [x, c, 0];
  else if (hue < 180) [r, g, b] = [0, c, x];
  else if (hue < 240) [r, g, b] = [0, x, c];
  else if (hue < 300) [r, g, b] = [x, 0, c];
  else [r, g, b] = [c, 0, x];
  return { r: (r + m) * 255, g: (g + m) * 255, b: (b + m) * 255 };
}

/** WCAG relative luminance, 0 (black) .. 1 (white). */
export function luminance({ r, g, b }: Rgb): number {
  const lin = (v: number) => {
    const c = clamp(v, 0, 255) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}

/** WCAG contrast ratio, 1 (none) .. 21 (black on white). Order does not matter. */
export function contrast(a: Rgb, b: Rgb): number {
  const la = luminance(a);
  const lb = luminance(b);
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

/** `a` moved towards `b` by `t` (0 = `a`, 1 = `b`). */
export function mix(a: Rgb, b: Rgb, t: number): Rgb {
  return { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t };
}

/** The smallest contrast `fg` has against any of `against`. */
export function worstContrast(fg: Rgb, against: readonly Rgb[]): number {
  return Math.min(...against.map((c) => contrast(fg, c)));
}

/**
 * `fg` made lighter - hue and saturation kept - until it reaches `min` against every colour in `against`. Colours
 * that already do are returned as they are. White is the end of the road (and reaches any `min` the dark surfaces
 * of this application allow).
 */
export function lightenUntil(fg: Rgb, against: readonly Rgb[], min: number): Rgb {
  const start = snap(fg);
  if (worstContrast(start, against) >= min) return start;
  const { h, s, l } = rgbToHsl(start);
  for (let step = 1; step <= 200; step++) {
    const candidate = snap(hslToRgb({ h, s, l: Math.min(1, l + step * 0.005) }));
    if (worstContrast(candidate, against) >= min) return candidate;
  }
  return { r: 255, g: 255, b: 255 };
}
