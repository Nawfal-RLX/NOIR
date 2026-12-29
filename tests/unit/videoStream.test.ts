import { describe, expect, it, vi } from 'vitest';
import {
  compareReadback,
  FRAME_MAGIC,
  HEADER_BYTES,
  MAX_EDGE,
  parsePicture,
  pictureUrl,
  probePoints,
  StreamError,
  VideoStream,
  type Painter,
  type Picture,
  type StreamState,
} from '@/pages/player/videoStream';

/** What the server sends: 16 header bytes, then `width * height * 4` bytes of rgb0. */
function wire(seq: number, width: number, height: number, fill = 0x7f): ArrayBuffer {
  const buffer = new ArrayBuffer(HEADER_BYTES + width * height * 4);
  const view = new DataView(buffer);
  view.setUint32(0, FRAME_MAGIC, true);
  view.setUint32(4, seq, true);
  view.setUint32(8, width, true);
  view.setUint32(12, height, true);
  new Uint8Array(buffer, HEADER_BYTES).fill(fill);
  return buffer;
}

describe('the picture on the wire', () => {
  it('starts with the letters NFRM, as the server writes them', () => {
    const bytes = new Uint8Array(wire(1, 2, 2));
    expect(String.fromCharCode(...bytes.slice(0, 4))).toBe('NFRM');
  });

  it('is read back as it was sent', () => {
    const p = parsePicture(wire(41, 4, 3, 9));
    expect(p.seq).toBe(41);
    expect([p.width, p.height]).toEqual([4, 3]);
    expect(p.pixels.length).toBe(4 * 3 * 4);
    expect(p.pixels.every((b) => b === 9)).toBe(true);
  });

  it('refuses what is not a picture, and says why', () => {
    expect(() => parsePicture(new ArrayBuffer(5))).toThrow(/truncated/);
    const wrongMagic = wire(1, 2, 2);
    new DataView(wrongMagic).setUint32(0, 0x12345678, true);
    expect(() => parsePicture(wrongMagic)).toThrow(/not a picture/);
    expect(() => parsePicture(wire(1, 2, 2).slice(0, HEADER_BYTES + 7))).toThrow(/arrived with 7 bytes/);
    const zero = wire(1, 2, 2);
    new DataView(zero).setUint32(8, 0, true);
    expect(() => parsePicture(zero)).toThrow(StreamError);
    const huge = wire(1, 2, 2);
    new DataView(huge).setUint32(8, MAX_EDGE + 1, true);
    expect(() => parsePicture(huge)).toThrow(/claims/);
  });

  it('is a view of the received bytes, not a copy of a large frame', () => {
    const buffer = wire(1, 8, 8);
    const p = parsePicture(buffer);
    expect(p.pixels.buffer).toBe(buffer);
    expect(p.pixels.byteOffset).toBe(HEADER_BYTES);
  });
});

describe('the address of a request', () => {
  it('carries the secret, the last picture seen, the size wanted and how long to wait', () => {
    const url = pictureUrl({ url: 'http://127.0.0.1:5000/', token: 'abc' }, 12, 1280.4, 719.6, 1000);
    const parsed = new URL(url);
    expect(parsed.origin).toBe('http://127.0.0.1:5000');
    expect(parsed.pathname).toBe('/frame');
    expect(Object.fromEntries(parsed.searchParams)).toEqual({ t: 'abc', after: '12', w: '1280', h: '720', wait: '1000' });
  });

  it('writes a secret safely into the query', () => {
    const url = pictureUrl({ url: 'http://127.0.0.1:1', token: 'a b&c=d' }, 0, 16, 16, 1);
    expect(new URL(url).searchParams.get('t')).toBe('a b&c=d');
  });
});

// ---------------------------------------------------------------------------------------------
// The loop, with a pretend server and a pretend painter
// ---------------------------------------------------------------------------------------------

interface Call {
  url: URL;
  init: RequestInit;
  reply: (response: Partial<Response> | Error) => void;
}

/** A fetch whose answers the test gives, one request at a time; aborting rejects like the real one. */
function server() {
  const calls: Call[] = [];
  const waiting: Call[] = [];
  const fetchImpl = ((input: RequestInfo | URL, init: RequestInit = {}) =>
    new Promise<Response>((resolve, reject) => {
      const call: Call = {
        url: new URL(String(input)),
        init,
        reply: (r) => {
          if (r instanceof Error) reject(r);
          else resolve(r as Response);
        },
      };
      init.signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')));
      calls.push(call);
      waiting.push(call);
    })) as typeof fetch;
  return {
    fetchImpl,
    calls,
    /** The next request nobody has answered yet. */
    async next(): Promise<Call> {
      await vi.waitFor(() => expect(waiting.length).toBeGreaterThan(0), { interval: 1, timeout: 3000 });
      return waiting.shift()!;
    },
  };
}

const picture = (seq: number, w = 64, h = 36): Partial<Response> => ({
  status: 200,
  ok: true,
  arrayBuffer: async () => wire(seq, w, h),
});
const nothing: Partial<Response> = { status: 204, ok: true };
const status = (code: number): Partial<Response> => ({ status: code, ok: false });

function painter(): Painter & { painted: Picture[] } {
  const painted: Picture[] = [];
  return { kind: 'webgl', painted, broken: null, paint: (p) => void painted.push(p), dispose: () => undefined };
}

/** A stream wired to the pretend server; sleeps are instant so that retries do not slow the tests. */
function open(options: { failuresBeforeFailed?: number; now?: () => number } = {}) {
  const s = server();
  const p = painter();
  const states: StreamState[] = [];
  const stream = new VideoStream({
    address: { url: 'http://127.0.0.1:7000', token: 'tok' },
    painter: p,
    onState: (state) => states.push(state),
    fetch: s.fetchImpl,
    // a pause that still lets the event loop turn (an instant one would starve the timers the tests use)
    sleep: () => new Promise((resolve) => setTimeout(resolve, 1)),
    ...options,
  });
  return { stream, s, p, states };
}

describe('VideoStream', () => {
  it('does not ask for pictures until the page has a size, then asks for that size', async () => {
    const { stream, s } = open();
    stream.start();
    await new Promise((r) => setTimeout(r, 120));
    expect(s.calls).toHaveLength(0);
    stream.resize(1280, 720);
    const call = await s.next();
    expect(call.url.searchParams.get('w')).toBe('1280');
    expect(call.url.searchParams.get('h')).toBe('720');
    expect(call.url.searchParams.get('after')).toBe('0');
    expect(call.url.searchParams.get('t')).toBe('tok');
    stream.stop();
  });

  it('asks with the options a cross-origin loopback request needs, and sends no cookies or referrer', async () => {
    const { stream, s } = open();
    stream.resize(640, 360);
    stream.start();
    const call = await s.next();
    expect(call.init).toMatchObject({ mode: 'cors', credentials: 'omit', cache: 'no-store', referrerPolicy: 'no-referrer' });
    stream.stop();
  });

  it('is waiting while the server has no picture, then live and painting once one arrives', async () => {
    const { stream, s, p } = open();
    stream.resize(640, 360);
    stream.start();
    (await s.next()).reply(nothing);
    await vi.waitFor(() => expect(stream.state.phase).toBe('waiting'));
    (await s.next()).reply(picture(5));
    await vi.waitFor(() => expect(stream.state.phase).toBe('live'));
    expect(p.painted.map((x) => x.seq)).toEqual([5]);
    expect(stream.state.pictures).toBe(1);
    expect([stream.state.width, stream.state.height]).toEqual([64, 36]);
    expect(stream.state.renderer).toBe('webgl');
    stream.stop();
  });

  it('asks for what is newer than the last picture it has painted', async () => {
    const { stream, s } = open();
    stream.resize(640, 360);
    stream.start();
    (await s.next()).reply(picture(7));
    const second = await s.next();
    expect(second.url.searchParams.get('after')).toBe('7');
    second.reply(picture(9));
    const third = await s.next();
    expect(third.url.searchParams.get('after')).toBe('9');
    stream.stop();
  });

  it('stays live while the film is paused (an empty answer keeps the last picture on screen)', async () => {
    const { stream, s } = open();
    stream.resize(640, 360);
    stream.start();
    (await s.next()).reply(picture(1));
    await vi.waitFor(() => expect(stream.state.phase).toBe('live'));
    (await s.next()).reply(nothing);
    (await s.next()).reply(nothing);
    await vi.waitFor(() => expect(s.calls.length).toBeGreaterThanOrEqual(4));
    expect(stream.state.phase).toBe('live');
    expect(stream.state.error).toBeNull();
    stream.stop();
  });

  it('does not spin when the server answers an empty request at once', async () => {
    let t = 0;
    const slept: number[] = [];
    const s = server();
    const stream = new VideoStream({
      address: { url: 'http://127.0.0.1:7000', token: 'tok' },
      painter: painter(),
      fetch: s.fetchImpl,
      now: () => t,
      sleep: (ms) => {
        slept.push(ms);
        return new Promise((resolve) => setTimeout(resolve, 1));
      },
    });
    stream.resize(640, 360);
    stream.start();
    (await s.next()).reply(nothing); // answered at once: the clock did not move
    await s.next();
    expect(slept.some((ms) => ms > 0 && ms <= 100)).toBe(true);
    stream.stop();
  });

  it('fails only after several requests in a row have failed, and says the server cannot be reached', async () => {
    const { stream, s, states } = open({ failuresBeforeFailed: 3 });
    stream.resize(640, 360);
    stream.start();
    (await s.next()).reply(new TypeError('Failed to fetch'));
    (await s.next()).reply(new TypeError('Failed to fetch'));
    expect(stream.state.phase).not.toBe('failed');
    (await s.next()).reply(new TypeError('Failed to fetch'));
    await vi.waitFor(() => expect(stream.state.phase).toBe('failed'));
    expect(stream.state.error).toMatch(/could not be reached/);
    expect(states.filter((x) => x.phase === 'failed')).toHaveLength(1);
    stream.stop();
  });

  it('keeps trying after a failure, and is live again when pictures come back', async () => {
    const { stream, s } = open({ failuresBeforeFailed: 1 });
    stream.resize(640, 360);
    stream.start();
    (await s.next()).reply(new TypeError('Failed to fetch'));
    await vi.waitFor(() => expect(stream.state.phase).toBe('failed'));
    (await s.next()).reply(picture(3));
    await vi.waitFor(() => expect(stream.state.phase).toBe('live'));
    expect(stream.state.error).toBeNull();
    stream.stop();
  });

  it('reports a refusal with the status the server gave', async () => {
    const { stream, s } = open({ failuresBeforeFailed: 1 });
    stream.resize(640, 360);
    stream.start();
    (await s.next()).reply(status(403));
    await vi.waitFor(() => expect(stream.state.phase).toBe('failed'));
    expect(stream.state.error).toMatch(/answered 403/);
    stream.stop();
  });

  it('treats an answer that is not a picture as a failure and paints nothing', async () => {
    const { stream, s, p } = open({ failuresBeforeFailed: 1 });
    stream.resize(640, 360);
    stream.start();
    (await s.next()).reply({ status: 200, ok: true, arrayBuffer: async () => new ArrayBuffer(40) });
    await vi.waitFor(() => expect(stream.state.phase).toBe('failed'));
    expect(p.painted).toHaveLength(0);
    stream.stop();
  });

  it('cancels a request that waits for the old size and asks again at the new one', async () => {
    const { stream, s } = open();
    stream.resize(640, 360);
    stream.start();
    const first = await s.next();
    expect(first.url.searchParams.get('w')).toBe('640');
    stream.resize(800, 450);
    const second = await s.next(); // the first was aborted by the page, not answered
    expect(first.init.signal?.aborted).toBe(true);
    expect(second.url.searchParams.get('w')).toBe('800');
    expect(second.url.searchParams.get('h')).toBe('450');
    expect(stream.state.phase).not.toBe('failed');
    stream.stop();
  });

  it('asks once for a size reached after many small changes (dragging a window edge)', async () => {
    const { stream, s } = open();
    stream.resize(640, 360);
    stream.start();
    await s.next();
    for (let w = 650; w <= 800; w += 10) stream.resize(w, Math.round((w * 9) / 16));
    const next = await s.next();
    expect(next.url.searchParams.get('w')).toBe('800');
    // only the request that waited for the first size was cancelled: the page did not send one per step
    expect(s.calls.length).toBeLessThanOrEqual(3);
    stream.stop();
  });

  it('stops: the request in flight is cancelled and no more are made', async () => {
    const { stream, s } = open();
    stream.resize(640, 360);
    stream.start();
    const call = await s.next();
    stream.stop();
    expect(call.init.signal?.aborted).toBe(true);
    await new Promise((r) => setTimeout(r, 80));
    expect(s.calls).toHaveLength(1);
  });

  it('reports the rate of pictures about once a second', async () => {
    let t = 0;
    const { stream, s, states } = open({ now: () => t });
    stream.resize(640, 360);
    stream.start();
    for (let i = 1; i <= 25; i += 1) {
      t += 100; // ten pictures a second
      (await s.next()).reply(picture(i));
      await vi.waitFor(() => expect(stream.state.pictures).toBe(i));
    }
    const live = states.filter((x) => x.phase === 'live');
    expect(live.length).toBeGreaterThanOrEqual(2);
    expect(live.length).toBeLessThan(10); // not one report per picture
    expect(stream.state.fps).toBeGreaterThan(8);
    expect(stream.state.fps).toBeLessThan(12);
    stream.stop();
  });
});

// ---------------------------------------------------------------------------------------------
// Keeping up: a page that cannot take every picture asks for smaller ones
// ---------------------------------------------------------------------------------------------

/**
 * Feeds the loop pictures whose sequence numbers advance by `step` (1: nothing was skipped; 4: three
 * of every four were replaced before the page asked), `every` milliseconds apart on a fake clock,
 * and returns what size each next request asked for.
 */
async function feed(
  stream: VideoStream,
  s: ReturnType<typeof server>,
  clock: { t: number },
  { count, step, every }: { count: number; step: number; every: number },
  seqRef: { seq: number },
): Promise<string[]> {
  const asked: string[] = [];
  for (let i = 0; i < count; i += 1) {
    const call = await s.next();
    asked.push(`${call.url.searchParams.get('w')}x${call.url.searchParams.get('h')}`);
    clock.t += every;
    seqRef.seq += step;
    const w = Number(call.url.searchParams.get('w'));
    const h = Number(call.url.searchParams.get('h'));
    call.reply(picture(seqRef.seq, w, h));
    await vi.waitFor(() => expect(stream.state.pictures).toBeGreaterThan(i), { interval: 1, timeout: 3000 });
  }
  return asked;
}

function adaptive() {
  const clock = { t: 0 };
  const seq = { seq: 0 };
  const s = server();
  const stream = new VideoStream({
    address: { url: 'http://127.0.0.1:7000', token: 'tok' },
    painter: painter(),
    fetch: s.fetchImpl,
    now: () => clock.t,
    sleep: () => new Promise((resolve) => setTimeout(resolve, 1)),
  });
  stream.resize(1600, 900);
  stream.start();
  return { stream, s, clock, seq };
}

describe('VideoStream keeping up', () => {
  it('asks for the shown size while every picture is taken', async () => {
    const { stream, s, clock, seq } = adaptive();
    const asked = await feed(stream, s, clock, { count: 40, step: 1, every: 100 }, seq);
    expect(new Set(asked)).toEqual(new Set(['1600x900']));
    expect(stream.state.scale).toBe(1);
    expect(stream.state.skipped).toBe(0);
    stream.stop();
  });

  it('asks for a smaller picture when most pictures are replaced before it asks, and says so', async () => {
    const { stream, s, clock, seq } = adaptive();
    const asked = await feed(stream, s, clock, { count: 40, step: 4, every: 100 }, seq);
    expect(asked[0]).toBe('1600x900');
    expect(asked.at(-1)).not.toBe('1600x900');
    expect(stream.state.scale).toBeLessThan(1);
    expect(stream.state.skipped).toBeGreaterThan(0);
    // the picture is asked for at the same shape
    const [w, h] = asked.at(-1)!.split('x').map(Number);
    expect(Math.abs(w! / h! - 16 / 9)).toBeLessThan(0.02);
    stream.stop();
  });

  it('keeps going down while pictures are still lost, and stops at the floor', async () => {
    const { stream, s, clock, seq } = adaptive();
    await feed(stream, s, clock, { count: 200, step: 6, every: 100 }, seq);
    expect(stream.state.scale).toBe(0.35);
    stream.stop();
  }, 60_000);

  it('does not change anything for a few skipped pictures', async () => {
    const { stream, s, clock, seq } = adaptive();
    // one picture in twenty is lost: 5 %, under the limit
    for (let round = 0; round < 6; round += 1) {
      await feed(stream, s, clock, { count: 19, step: 1, every: 100 }, seq);
      await feed(stream, s, clock, { count: 1, step: 2, every: 100 }, seq);
    }
    expect(stream.state.scale).toBe(1);
    stream.stop();
  }, 60_000);

  it('does not judge a film that sends few pictures (a still image, a pause)', async () => {
    const { stream, s, clock, seq } = adaptive();
    // 5 pictures in 10 seconds, every other one skipped
    await feed(stream, s, clock, { count: 5, step: 2, every: 2000 }, seq);
    expect(stream.state.scale).toBe(1);
    stream.stop();
  });

  it('tries larger pictures again after a long smooth stretch, one step at a time', async () => {
    const { stream, s, clock, seq } = adaptive();
    await feed(stream, s, clock, { count: 31, step: 4, every: 100 }, seq); // two judgements: two steps down
    const low = stream.state.scale;
    expect(low).toBe(0.5);
    // 40 s without loss
    await feed(stream, s, clock, { count: 400, step: 1, every: 100 }, seq);
    expect(stream.state.scale).toBeGreaterThan(low);
    stream.stop();
  }, 60_000);

  it('waits a long time before trying a size again that did not hold', async () => {
    const { stream, s, clock, seq } = adaptive();
    await feed(stream, s, clock, { count: 31, step: 4, every: 100 }, seq); // down two steps
    const low = stream.state.scale;
    expect(low).toBe(0.5);
    await feed(stream, s, clock, { count: 215, step: 1, every: 100 }, seq); // 21 s clean: up one step
    expect(stream.state.scale).toBeGreaterThan(low);
    await feed(stream, s, clock, { count: 30, step: 4, every: 100 }, seq); // the larger size fails at once: down again
    const afterFail = stream.state.scale;
    expect(afterFail).toBeLessThanOrEqual(low);
    // 60 s of clean pictures is not enough now (it was 20 s before): the hold-off is 90 s
    await feed(stream, s, clock, { count: 600, step: 1, every: 100 }, seq);
    expect(stream.state.scale).toBe(afterFail);
    // after more than the hold-off it tries again
    await feed(stream, s, clock, { count: 500, step: 1, every: 100 }, seq);
    expect(stream.state.scale).toBeGreaterThan(afterFail);
    stream.stop();
  }, 90_000);

  it('follows the window when it is resized while smaller pictures are asked for', async () => {
    const { stream, s, clock, seq } = adaptive();
    await feed(stream, s, clock, { count: 30, step: 4, every: 100 }, seq);
    const scale = stream.state.scale;
    expect(scale).toBeLessThan(1);
    const stale = await s.next(); // the request waiting for the old size
    stream.resize(800, 450);
    const fresh = await s.next();
    expect(stale.init.signal?.aborted).toBe(true);
    expect(Number(fresh.url.searchParams.get('w'))).toBe(Math.round(800 * scale));
    expect(Number(fresh.url.searchParams.get('h'))).toBe(Math.round(450 * scale));
    stream.stop();
  });
});

// ---------------------------------------------------------------------------------------------
// Checking that what was drawn is on the canvas
// ---------------------------------------------------------------------------------------------

/** A picture of vertical bars: grey, red, green, blue, white, with a dark strip along the bottom. */
function barsPicture(width = 80, height = 50): Picture {
  const colours = [
    [160, 160, 160],
    [200, 20, 20],
    [20, 200, 20],
    [20, 20, 200],
    [235, 235, 235],
  ];
  const pixels = new Uint8Array(width * height * 4);
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const c = y > height * 0.85 ? [5, 5, 5] : colours[Math.floor((x * colours.length) / width)]!;
      pixels.set([c[0]!, c[1]!, c[2]!, 0], (y * width + x) * 4);
    }
  }
  return { seq: 1, width, height, pixels };
}

describe('probing the canvas against the picture', () => {
  it('picks points that are bright enough to tell a picture from black, spread over it', () => {
    const points = probePoints(barsPicture(), 8);
    expect(points.length).toBeGreaterThanOrEqual(3);
    expect(points.length).toBeLessThanOrEqual(8);
    expect(points.every((p) => Math.max(...p.rgb) >= 48)).toBe(true);
    expect(new Set(points.map((p) => p.x)).size).toBeGreaterThan(2);
  });

  it('finds nothing to probe in a dark picture', () => {
    const dark: Picture = { seq: 1, width: 64, height: 36, pixels: new Uint8Array(64 * 36 * 4).fill(10) };
    expect(probePoints(dark)).toEqual([]);
    expect(compareReadback([], () => [0, 0, 0])).toBe('unsure');
  });

  it('agrees when the canvas holds the picture (within a small difference)', () => {
    const picture = barsPicture();
    const at = (x: number, y: number): [number, number, number] => {
      const i = (y * picture.width + x) * 4;
      return [picture.pixels[i]! + 3, picture.pixels[i + 1]! - 3, picture.pixels[i + 2]!];
    };
    expect(compareReadback(probePoints(picture), at)).toBe('ok');
  });

  it('says bad when the canvas is black, and when it holds a different picture', () => {
    const picture = barsPicture();
    expect(compareReadback(probePoints(picture), () => [0, 0, 0])).toBe('bad');
    expect(compareReadback(probePoints(picture), () => [10, 200, 10])).toBe('bad');
  });

  it('tolerates a few points that differ, not most of them', () => {
    const picture = barsPicture();
    const points = probePoints(picture);
    let n = 0;
    const mostlyRight = (x: number, y: number): [number, number, number] => {
      n += 1;
      const i = (y * picture.width + x) * 4;
      return n === 1 ? [0, 0, 0] : [picture.pixels[i]!, picture.pixels[i + 1]!, picture.pixels[i + 2]!];
    };
    expect(compareReadback(points, mostlyRight)).toBe('ok');
    let m = 0;
    const mostlyWrong = (x: number, y: number): [number, number, number] => {
      m += 1;
      const i = (y * picture.width + x) * 4;
      return m === 1 ? [picture.pixels[i]!, picture.pixels[i + 1]!, picture.pixels[i + 2]!] : [0, 0, 0];
    };
    expect(compareReadback(points, mostlyWrong)).toBe('bad');
  });
});

describe('a painter that is found broken', () => {
  it('is reported once, to the owner, which paints with something else', async () => {
    const s = server();
    const reasons: string[] = [];
    const broken = { ...painter(), broken: 'WebGL drew nothing' as string | null };
    const stream = new VideoStream({
      address: { url: 'http://127.0.0.1:7000', token: 'tok' },
      painter: broken,
      onPainterBroken: (r) => reasons.push(r),
      fetch: s.fetchImpl,
      sleep: () => new Promise((resolve) => setTimeout(resolve, 1)),
    });
    stream.resize(640, 360);
    stream.start();
    (await s.next()).reply(picture(1));
    (await s.next()).reply(picture(2));
    await vi.waitFor(() => expect(stream.state.pictures).toBe(2));
    expect(reasons).toEqual(['WebGL drew nothing']);
    stream.stop();
  });
});
