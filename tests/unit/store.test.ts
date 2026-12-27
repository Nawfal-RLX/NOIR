import { describe, expect, it } from 'vitest';
import { createStore, sameValue } from '@/services/store';

describe('sameValue', () => {
  it('compares plain data by what it holds', () => {
    expect(sameValue(1, 1)).toBe(true);
    expect(sameValue('a', 'b')).toBe(false);
    expect(sameValue(null, null)).toBe(true);
    expect(sameValue(null, {})).toBe(false);
    expect(sameValue({ a: 1, b: [1, 2, { c: 3 }] }, { a: 1, b: [1, 2, { c: 3 }] })).toBe(true);
    expect(sameValue({ a: 1, b: [1, 2, { c: 3 }] }, { a: 1, b: [1, 2, { c: 4 }] })).toBe(false);
  });

  it('tells arrays from objects and sees a missing or extra key', () => {
    expect(sameValue([], {})).toBe(false);
    expect(sameValue({ a: 1 }, { a: 1, b: undefined })).toBe(false);
    expect(sameValue({ a: undefined }, { b: undefined })).toBe(false);
    expect(sameValue([1, 2], [1, 2, 3])).toBe(false);
  });

  it('is what lets a snapshot that was sent again count as unchanged', () => {
    const first = { audio: [{ id: 1, lang: 'eng' }], volume: 100 };
    const again = JSON.parse(JSON.stringify(first)) as typeof first;
    expect(again).not.toBe(first);
    expect(sameValue(first, again)).toBe(true);
  });
});

describe('createStore', () => {
  it('tells its listeners about a change and not about the same value', () => {
    const store = createStore(1);
    let calls = 0;
    const stop = store.subscribe(() => (calls += 1));
    store.set(1);
    store.set(2);
    store.set((n) => n + 1);
    stop();
    store.set(9);
    expect(calls).toBe(2);
    expect(store.get()).toBe(9);
  });
});
