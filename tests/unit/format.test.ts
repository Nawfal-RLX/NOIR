import { describe, expect, it } from 'vitest';
import { episodeLabel, pad2, titleLength } from '@/services/format';

describe('titleLength', () => {
  it('sorts titles into the three sizes the big headings are set in', () => {
    expect(titleLength('Dune')).toBe('short');
    expect(titleLength('The Quiet Harbor Chronicles')).toBe('short');
    expect(titleLength('x'.repeat(48))).toBe('short');
    expect(titleLength('x'.repeat(49))).toBe('long');
    expect(titleLength('x'.repeat(90))).toBe('long');
    expect(titleLength('x'.repeat(91))).toBe('longer');
  });

  it('counts what a person counts: letters, not the pieces they are stored in', () => {
    // each of these is one character on screen, however many bytes or UTF-16 units it takes
    expect(titleLength('静'.repeat(48))).toBe('short');
    expect(titleLength('😀'.repeat(48))).toBe('short');
    expect(titleLength('😀'.repeat(49))).toBe('long');
  });

  it('ignores the space around a title and copes with an empty one', () => {
    expect(titleLength(`   ${'x'.repeat(48)}   `)).toBe('short');
    expect(titleLength('')).toBe('short');
  });
});

describe('numbers in labels', () => {
  it('pads to two digits and leaves longer numbers alone', () => {
    expect(pad2(3)).toBe('03');
    expect(pad2(120)).toBe('120');
  });

  it('writes a season and episode, or the episode alone when there is no season', () => {
    expect(episodeLabel(1, 1)).toBe('S01E01');
    expect(episodeLabel(12, 105)).toBe('S12E105');
    expect(episodeLabel(0, 4)).toBe('E04');
  });
});
