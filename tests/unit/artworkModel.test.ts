import { describe, expect, it } from 'vitest';
import {
  afterError,
  afterRetry,
  candidateKeys,
  createLoadedMemory,
  initialView,
  isStandIn,
  retryDelayMs,
  retryDepth,
  withBust,
  worthRetrying,
} from '@/components/media/artworkModel';

describe('candidateKeys', () => {
  it('lists the pictures best first, without empty entries or repeats', () => {
    expect(candidateKeys('still', ['backdrop', null, undefined, 'poster', 'backdrop'])).toEqual(['still', 'backdrop', 'poster']);
    expect(candidateKeys(null, ['backdrop', 'poster'])).toEqual(['backdrop', 'poster']);
    expect(candidateKeys('a')).toEqual(['a']);
    expect(candidateKeys(undefined, [null])).toEqual([]);
  });
});

describe('the fallback chain', () => {
  const chain = ['still', 'backdrop', 'poster'];

  it('starts with the best picture and goes down one step at a time when a picture fails', () => {
    let v = initialView(chain);
    expect(v).toEqual({ index: 0, state: 'loading', bust: 0 });
    v = afterError(v, chain, 0);
    expect(v).toEqual({ index: 1, state: 'loading', bust: 0 });
    v = afterError(v, chain, 1);
    expect(v.index).toBe(2);
    v = afterError(v, chain, 2);
    expect(v).toEqual({ index: 3, state: 'failed', bust: 0 });
  });

  it('ignores the late answer of a picture that is not the one shown any more', () => {
    const v = { index: 2, state: 'loading', bust: 0 } as const;
    expect(afterError(v, chain, 0)).toBe(v);
  });

  it('has nothing to show for an item without any picture', () => {
    expect(initialView([])).toEqual({ index: 0, state: 'failed', bust: 0 });
    expect(worthRetrying(initialView([]), [])).toBe(false);
  });

  it('is worth retrying only while something better than the shown picture could still come', () => {
    expect(worthRetrying({ index: 0, state: 'loading', bust: 0 }, chain)).toBe(false);
    expect(worthRetrying({ index: 0, state: 'ready', bust: 0 }, chain)).toBe(false);
    expect(worthRetrying({ index: 1, state: 'ready', bust: 0 }, chain)).toBe(true);
    expect(worthRetrying({ index: 3, state: 'failed', bust: 0 }, chain)).toBe(true);
  });

  it('asks again for the pictures above the shown one, or for all when none is shown', () => {
    expect(retryDepth({ index: 2, state: 'ready', bust: 0 }, chain)).toBe(2);
    expect(retryDepth({ index: 3, state: 'failed', bust: 0 }, chain)).toBe(3);
  });

  it('shows a picture that arrived later at once, under an address that is a new request', () => {
    const v = afterRetry(0, 4);
    expect(v).toEqual({ index: 0, state: 'ready', bust: 4 });
    expect(withBust('noir://localhost/art%2Fabc', v.bust)).toBe('noir://localhost/art%2Fabc?r=4');
    expect(withBust('/art/abc?x=1', 2)).toBe('/art/abc?x=1&r=2');
    expect(withBust('/art/abc', 0)).toBe('/art/abc');
  });
});

describe('retryDelayMs', () => {
  it('starts quickly, slows down, and settles at ten minutes without ever giving up', () => {
    const delays = Array.from({ length: 8 }, (_, i) => retryDelayMs(i));
    expect(delays[0]).toBe(15_000);
    for (let i = 1; i < delays.length; i += 1) expect(delays[i]).toBeGreaterThanOrEqual(delays[i - 1]);
    expect(delays.at(-1)).toBe(600_000);
    expect(retryDelayMs(500)).toBe(600_000);
  });
});

describe('what stands in for a picture', () => {
  it('is any picture but the item\'s own, also when the item never had one', () => {
    // an episode the provider listed, with its still on screen
    expect(isStandIn({ index: 0, state: 'ready', bust: 0 }, ['still', 'backdrop', 'poster'], 'still')).toBe(false);
    // its still could not be had: the backdrop is shown
    expect(isStandIn({ index: 1, state: 'ready', bust: 0 }, ['still', 'backdrop', 'poster'], 'still')).toBe(true);
    // an episode nobody listed: the backdrop is the first (and best) picture there is, and still not the episode's own
    expect(isStandIn({ index: 0, state: 'ready', bust: 0 }, ['backdrop', 'poster'], null)).toBe(true);
    expect(isStandIn({ index: 0, state: 'loading', bust: 0 }, ['backdrop', 'poster'], undefined)).toBe(true);
  });

  it('is nothing when nothing could be loaded: the typeset card is not a picture', () => {
    expect(isStandIn({ index: 3, state: 'failed', bust: 0 }, ['still', 'backdrop', 'poster'], 'still')).toBe(false);
    expect(isStandIn(initialView([]), [], null)).toBe(false);
  });

  it('is not for a poster that has its own picture, retried or not', () => {
    expect(isStandIn({ index: 0, state: 'ready', bust: 3 }, ['poster'], 'poster')).toBe(false);
  });
});

describe('pictures that were shown before', () => {
  it('start out as shown, so that no placeholder card announces them again', () => {
    const known = (c: string) => c === 'poster';
    expect(initialView(['poster'], known)).toEqual({ index: 0, state: 'ready', bust: 0 });
    // only the first candidate counts: a stand-in that happens to be known does not hide the wait for the item's own picture
    expect(initialView(['still', 'poster'], known)).toEqual({ index: 0, state: 'loading', bust: 0 });
    expect(initialView(['still'], known)).toEqual({ index: 0, state: 'loading', bust: 0 });
    expect(initialView([], known)).toEqual({ index: 0, state: 'failed', bust: 0 });
  });

  it('go down the chain as before when the cached picture turns out to be gone', () => {
    const chain = ['poster', 'backdrop'];
    const v = initialView(chain, () => true);
    expect(v.state).toBe('ready');
    expect(afterError(v, chain, 0)).toEqual({ index: 1, state: 'loading', bust: 0 });
  });
});

describe('the memory of loaded pictures', () => {
  it('knows what was loaded and forgets what failed', () => {
    const memory = createLoadedMemory();
    expect(memory.has('a')).toBe(false);
    memory.remember('a');
    expect(memory.has('a')).toBe(true);
    memory.forget('a');
    expect(memory.has('a')).toBe(false);
    expect(memory.has(null)).toBe(false);
    expect(memory.has(undefined)).toBe(false);
  });

  it('is bounded: the picture shown longest ago is forgotten first, and one shown again is kept', () => {
    const memory = createLoadedMemory(3);
    memory.remember('a');
    memory.remember('b');
    memory.remember('c');
    memory.remember('a'); // shown again: now the newest
    memory.remember('d'); // over the limit: the oldest ('b') goes
    expect(memory.size).toBe(3);
    expect(memory.has('b')).toBe(false);
    expect(memory.has('a')).toBe(true);
    expect(memory.has('c')).toBe(true);
    expect(memory.has('d')).toBe(true);
  });
});
