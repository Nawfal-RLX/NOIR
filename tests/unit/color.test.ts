import { describe, expect, it } from 'vitest';
import {
  channels,
  contrast,
  hslToRgb,
  hsvToRgb,
  lightenUntil,
  luminance,
  mix,
  normalizeHex,
  parseHex,
  rgbToHsl,
  rgbToHsv,
  snap,
  toHex,
  worstContrast,
} from '@/app/color';

const WHITE = { r: 255, g: 255, b: 255 };
const BLACK = { r: 0, g: 0, b: 0 };

describe('colours written in hex', () => {
  it('accepts every ordinary spelling and writes them all the same way', () => {
    expect(normalizeHex('#7C3AED')).toBe('#7c3aed');
    expect(normalizeHex('7c3aed')).toBe('#7c3aed');
    expect(normalizeHex('  #7c3aed  ')).toBe('#7c3aed');
    expect(normalizeHex('#abc')).toBe('#aabbcc');
    expect(normalizeHex('ABC')).toBe('#aabbcc');
  });

  it('refuses what is not a colour', () => {
    for (const bad of ['', '#', '#12', '#1234', '#12345', '#1234567', '#12345g', 'rgb(1 2 3)', 'red', '#7c3aed; background: red', '##7c3aed', '0x7c3aed']) {
      expect(normalizeHex(bad), JSON.stringify(bad)).toBeNull();
      expect(parseHex(bad), JSON.stringify(bad)).toBeNull();
    }
  });

  it('goes to channels and back without loss, and clamps what is out of range', () => {
    expect(parseHex('#7c3aed')).toEqual({ r: 124, g: 58, b: 237 });
    for (const hex of ['#000000', '#ffffff', '#7c3aed', '#0b0b14', '#fcd34d', '#010203']) expect(toHex(parseHex(hex)!)).toBe(hex);
    expect(toHex({ r: -20, g: 300, b: 127.6 })).toBe('#00ff80');
    expect(channels({ r: 8, g: 8.4, b: 14.6 })).toBe('8 8 15');
    expect(snap({ r: 1.4, g: 254.6, b: -3 })).toEqual({ r: 1, g: 255, b: 0 });
  });
});

describe('colour spaces', () => {
  const grid: string[] = [];
  for (const r of [0, 17, 128, 255]) for (const g of [0, 99, 200, 255]) for (const b of [0, 64, 255]) grid.push(toHex({ r, g, b }));

  it('HSL and HSV bring every colour on a grid back to itself', () => {
    for (const hex of grid) {
      const rgb = parseHex(hex)!;
      expect(toHex(hslToRgb(rgbToHsl(rgb))), `hsl ${hex}`).toBe(hex);
      expect(toHex(hsvToRgb(rgbToHsv(rgb))), `hsv ${hex}`).toBe(hex);
    }
  });

  it('knows the primaries', () => {
    expect(rgbToHsl({ r: 255, g: 0, b: 0 })).toEqual({ h: 0, s: 1, l: 0.5 });
    expect(rgbToHsl({ r: 0, g: 255, b: 0 }).h).toBe(120);
    expect(rgbToHsl({ r: 0, g: 0, b: 255 }).h).toBe(240);
    expect(rgbToHsv({ r: 255, g: 255, b: 0 })).toEqual({ h: 60, s: 1, v: 1 });
    expect(rgbToHsl({ r: 90, g: 90, b: 90 }).s).toBe(0);
    expect(toHex(hslToRgb({ h: 480, s: 1, l: 0.5 }))).toBe('#00ff00'); // hues wrap around
    expect(toHex(hsvToRgb({ h: -120, s: 1, v: 1 }))).toBe('#0000ff');
  });
});

describe('contrast', () => {
  it('is 21 for black on white, 1 for a colour on itself, and does not care about the order', () => {
    expect(luminance(WHITE)).toBeCloseTo(1, 6);
    expect(luminance(BLACK)).toBe(0);
    expect(contrast(BLACK, WHITE)).toBeCloseTo(21, 6);
    expect(contrast(WHITE, BLACK)).toBeCloseTo(21, 6);
    expect(contrast(parseHex('#7c3aed')!, parseHex('#7c3aed')!)).toBe(1);
  });

  it('agrees with the published values of the WCAG examples', () => {
    // #777777 on white is the textbook "just under 4.5": 4.48
    expect(contrast(parseHex('#777777')!, WHITE)).toBeCloseTo(4.48, 2);
    // #767676 is the lightest grey that reaches 4.5 on white
    expect(contrast(parseHex('#767676')!, WHITE)).toBeGreaterThan(4.5);
  });

  it('white and black on any colour multiply to 21: one of them always reads', () => {
    for (let h = 0; h < 360; h += 20) {
      for (const s of [0, 0.4, 1]) {
        for (const l of [0, 0.1, 0.3, 0.5, 0.7, 0.9, 1]) {
          const c = snap(hslToRgb({ h, s, l }));
          expect(contrast(c, WHITE) * contrast(c, BLACK)).toBeCloseTo(21, 6);
          expect(Math.max(contrast(c, WHITE), contrast(c, BLACK))).toBeGreaterThanOrEqual(4.58);
        }
      }
    }
  });

  it('mixes two colours', () => {
    expect(mix(BLACK, WHITE, 0.5)).toEqual({ r: 127.5, g: 127.5, b: 127.5 });
    expect(mix(parseHex('#102030')!, parseHex('#102030')!, 0.7)).toEqual(parseHex('#102030'));
  });
});

describe('lightening until a colour can be read', () => {
  const surfaces = ['#08080e', '#262637'].map((h) => parseHex(h)!);

  it('leaves a colour that already reads exactly as it is', () => {
    const fine = parseHex('#eceaf6')!;
    expect(lightenUntil(fine, surfaces, 7)).toEqual(fine);
  });

  it('lightens a dark colour, keeping its hue, until it reaches the contrast', () => {
    const dark = parseHex('#3b2a7a')!;
    expect(worstContrast(dark, surfaces)).toBeLessThan(4.5);
    const lifted = lightenUntil(dark, surfaces, 4.5);
    expect(worstContrast(lifted, surfaces)).toBeGreaterThanOrEqual(4.5);
    expect(Math.abs(rgbToHsl(lifted).h - rgbToHsl(dark).h)).toBeLessThan(4);
    // and not further than it had to
    expect(worstContrast(lifted, surfaces)).toBeLessThan(5.2);
  });

  it('ends at white when nothing less would do', () => {
    expect(lightenUntil(BLACK, surfaces, 25)).toEqual(WHITE);
  });
});
