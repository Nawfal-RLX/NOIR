/**
 * The picture of the Windows player.
 *
 * libmpv draws every frame (subtitles included) into memory and a small server inside NOIR, bound to
 * the loopback address only, hands the newest one to this page, which paints it on a canvas under the
 * controls. Nothing depends on how Windows composes windows, on a transparent web view, or on a
 * graphics driver: the picture is ordinary page content. (The first Windows build drew the picture in
 * a native window behind the page instead, and on real Windows that gave sound and a black screen.)
 *
 * The protocol is one request, repeated: `GET /frame?t=<token>&after=<seq>&w=<px>&h=<px>&wait=<ms>`.
 * The answer is held until a picture newer than `after` exists (`204` when none comes within `wait`),
 * which is also how the page says how large the picture should be. Every picture is 16 header bytes
 * (the letters `NFRM`, a sequence number, the width and the height, little endian) followed by
 * `width * height * 4` bytes of `rgb0`, top row first. The server's side is `src/playback/stream.rs`.
 *
 * A page that cannot keep up does not stall: the server keeps only the newest picture, so pictures
 * are skipped and the sound and the clock go on. The loop notices the skipping (a gap in the sequence
 * numbers) and asks for smaller pictures, a step at a time, and tries larger ones again when it has
 * been smooth for a while. The canvas is shown at the same size either way; a smaller picture is
 * only a little softer.
 *
 * This file has no React in it, and the network and the painter are handed in, so the loop can be
 * tested without a browser; the painters are tested in one.
 */

/** The first four bytes of a picture: `NFRM`, read as a little-endian number. */
export const FRAME_MAGIC = 0x4d52464e;
export const HEADER_BYTES = 16;
export const MIN_EDGE = 16;
export const MAX_EDGE = 8192;

/** Where the pictures come from and the secret that opens it (`PlayerStatus.stream`). */
export interface StreamAddress {
  url: string;
  token: string;
}

export interface Picture {
  seq: number;
  width: number;
  height: number;
  /** `width * height * 4` bytes of `rgb0`, top row first. */
  pixels: Uint8Array;
}

export class StreamError extends Error {
  constructor(
    message: string,
    /** The HTTP status that caused it, when there was one. */
    readonly status: number | null = null,
  ) {
    super(message);
    this.name = 'StreamError';
  }
}

/** Reads a picture off the wire; throws a `StreamError` that says what is wrong with it. */
export function parsePicture(buffer: ArrayBuffer): Picture {
  if (buffer.byteLength < HEADER_BYTES) throw new StreamError('a picture arrived truncated');
  const view = new DataView(buffer, 0, HEADER_BYTES);
  if (view.getUint32(0, true) !== FRAME_MAGIC) throw new StreamError('the answer is not a picture');
  const seq = view.getUint32(4, true);
  const width = view.getUint32(8, true);
  const height = view.getUint32(12, true);
  if (width < 1 || height < 1 || width > MAX_EDGE || height > MAX_EDGE) {
    throw new StreamError(`a picture claims to be ${width}x${height}`);
  }
  if (buffer.byteLength !== HEADER_BYTES + width * height * 4) {
    throw new StreamError(`a ${width}x${height} picture arrived with ${buffer.byteLength - HEADER_BYTES} bytes`);
  }
  return { seq, width, height, pixels: new Uint8Array(buffer, HEADER_BYTES) };
}

/** The address of one request for a picture. */
export function pictureUrl(address: StreamAddress, after: number, width: number, height: number, waitMs: number): string {
  const base = address.url.replace(/\/+$/, '');
  const q = new URLSearchParams({
    t: address.token,
    after: String(after),
    w: String(Math.round(width)),
    h: String(Math.round(height)),
    wait: String(Math.round(waitMs)),
  });
  return `${base}/frame?${q.toString()}`;
}

/**
 * Where the stream is, from the page's point of view:
 *  - `connecting`: nothing has answered yet;
 *  - `waiting`: the server answers but has no picture (nothing is playing yet);
 *  - `live`: pictures are being painted (a paused film stays `live`: its last picture is on screen);
 *  - `failed`: the server could not be reached, or refused, or sent something that is not a picture.
 */
export type StreamPhase = 'connecting' | 'waiting' | 'live' | 'failed';

export interface StreamState {
  phase: StreamPhase;
  /** Pictures painted since the stream started. */
  pictures: number;
  /** Size of the last picture painted. */
  width: number;
  height: number;
  /** Pictures painted per second, over the last second or so. */
  fps: number;
  /** `webgl` or `2d`: how pictures are painted. */
  renderer: Painter['kind'] | null;
  /** The last thing that went wrong, for the log and the notice. */
  error: string | null;
  /** Fraction of the shown size that pictures are asked for: 1 unless the page could not keep up. */
  scale: number;
  /** Pictures the server drew that were replaced by newer ones before this page asked for them. */
  skipped: number;
}

/** Something that puts a picture on a canvas. */
export interface Painter {
  readonly kind: 'webgl' | '2d';
  paint(picture: Picture): void;
  /**
   * Set when the painter has found that what it draws does not come out on the canvas (see
   * `compareReadback`); the owner then paints with something else.
   */
  readonly broken: string | null;
  dispose(): void;
}

export interface VideoStreamOptions {
  address: StreamAddress;
  painter: Painter;
  /** Called when the phase changes, and about once a second while pictures arrive (the rate). */
  onState?: (state: StreamState) => void;
  /** Called once when the painter reports that it draws nothing that shows. */
  onPainterBroken?: (reason: string) => void;
  /** How long the server may hold a request open waiting for a newer picture. */
  waitMs?: number;
  /** Requests in a row that must fail before the phase becomes `failed`. */
  failuresBeforeFailed?: number;
  fetch?: typeof fetch;
  now?: () => number;
  sleep?: (ms: number) => Promise<void>;
}

const DEFAULT_WAIT_MS = 1000;
/** A change of size is passed on after this long, so that dragging a window edge is not a request per pixel. */
const RESIZE_SETTLE_MS = 60;
/** An empty answer faster than this is followed by a short pause before the next request. */
const QUICK_ANSWER_MS = 25;
/** The sizes pictures are asked for, as fractions of the size they are shown at: best first. */
export const SCALE_LADDER = [1, 0.75, 0.5, 0.35] as const;
/** How long pictures are counted before the page decides whether it is keeping up. */
const JUDGE_MS = 1500;
/** A stretch with fewer pictures than this proves nothing (a film that is nearly still, a seek). */
const JUDGE_MIN_PICTURES = 12;
/** More than this share of the pictures skipped: the page cannot keep up at this size. */
const LOSS_LIMIT = 0.2;
/** A stretch with no more loss than this is clean. */
const CLEAN_LOSS = 0.02;
/** After this long without trouble a larger picture is tried again. */
const STEADY_MS = 20_000;
/** A larger picture that goes wrong within this long was a bad idea: wait longer before the next try. */
const PROBATION_MS = 6000;
const HOLD_OFF_MS = 90_000;

export class VideoStream {
  private readonly address: StreamAddress;
  private readonly painter: Painter;
  private readonly onState?: (state: StreamState) => void;
  private readonly onPainterBroken?: (reason: string) => void;
  private brokenReported = false;
  private readonly waitMs: number;
  private readonly failuresBeforeFailed: number;
  private readonly fetchImpl: typeof fetch;
  private readonly now: () => number;
  private readonly sleep: (ms: number) => Promise<void>;

  private running = false;
  /** The size the picture is shown at. */
  private size = { width: 0, height: 0 };
  /** Index into `SCALE_LADDER`: 0 is the shown size. */
  private level = 0;
  private count = { since: -1, pictures: 0, skipped: 0 };
  private skippedTotal = 0;
  private cleanSince = -1;
  private triedLargerAt = -1;
  private holdOffUntil = 0;
  private pending: { control: AbortController; width: number; height: number } | null = null;
  private resizeTimer: ReturnType<typeof setTimeout> | null = null;
  private pictures = 0;
  private recent: number[] = [];
  private lastReport = 0;
  private current: StreamState = {
    phase: 'connecting',
    pictures: 0,
    width: 0,
    height: 0,
    fps: 0,
    renderer: null,
    error: null,
    scale: 1,
    skipped: 0,
  };

  constructor(options: VideoStreamOptions) {
    this.address = options.address;
    this.painter = options.painter;
    this.onState = options.onState;
    this.onPainterBroken = options.onPainterBroken;
    this.waitMs = options.waitMs ?? DEFAULT_WAIT_MS;
    this.failuresBeforeFailed = options.failuresBeforeFailed ?? 3;
    this.fetchImpl = options.fetch ?? ((...a) => fetch(...a));
    this.now = options.now ?? (() => performance.now());
    this.sleep = options.sleep ?? ((ms) => new Promise((resolve) => setTimeout(resolve, ms)));
    this.current.renderer = this.painter.kind;
  }

  get state(): StreamState {
    return this.current;
  }

  /** Starts asking for pictures (a no-op when it already does). */
  start(): void {
    if (this.running) return;
    this.running = true;
    void this.loop();
  }

  /** Stops asking; the request in flight is cancelled. The painter is left to its owner. */
  stop(): void {
    this.running = false;
    if (this.resizeTimer) clearTimeout(this.resizeTimer);
    this.resizeTimer = null;
    this.pending?.control.abort();
    this.pending = null;
  }

  /** The size the picture is shown at, in device pixels. A picture of that size is asked for next. */
  resize(width: number, height: number): void {
    const next = { width: Math.round(width), height: Math.round(height) };
    if (next.width === this.size.width && next.height === this.size.height) return;
    const first = this.size.width === 0;
    this.size = next;
    if (first || !this.pending) return;
    // a request that is waiting was made for the old size: cancel it so that the new size is asked for
    // at once (a paused film is not going to send another picture on its own)
    if (this.resizeTimer) return;
    this.resizeTimer = setTimeout(() => {
      this.resizeTimer = null;
      const p = this.pending;
      const want = this.requested();
      if (p && (p.width !== want.width || p.height !== want.height)) p.control.abort();
    }, RESIZE_SETTLE_MS);
  }

  /** The size of the picture to ask for: the shown size, scaled down while the page cannot keep up. */
  private requested(): { width: number; height: number } {
    const scale = SCALE_LADDER[this.level]!;
    return {
      width: Math.max(MIN_EDGE, Math.round(this.size.width * scale)),
      height: Math.max(MIN_EDGE, Math.round(this.size.height * scale)),
    };
  }

  private set(change: Partial<StreamState>, notify: boolean): void {
    this.current = { ...this.current, ...change };
    if (notify) this.onState?.(this.current);
  }

  private async loop(): Promise<void> {
    let after = 0;
    let failures = 0;
    while (this.running) {
      if (this.size.width < MIN_EDGE || this.size.height < MIN_EDGE) {
        // the page has not been laid out yet
        await this.sleep(40);
        continue;
      }
      const { width, height } = this.requested();
      const control = new AbortController();
      this.pending = { control, width, height };
      const asked = this.now();
      try {
        const response = await this.fetchImpl(pictureUrl(this.address, after, width, height, this.waitMs), {
          signal: control.signal,
          cache: 'no-store',
          credentials: 'omit',
          mode: 'cors',
          referrerPolicy: 'no-referrer',
        });
        if (response.status === 204) {
          failures = 0;
          // connected, nothing newer: a paused film keeps its picture, a film not yet started waits
          if (this.pictures === 0) {
            if (this.current.phase !== 'waiting') this.set({ phase: 'waiting', error: null }, true);
          } else if (this.current.phase !== 'live') {
            this.set({ phase: 'live', error: null }, true);
          }
          // the server holds a request open until a picture exists: an answer that comes at once is
          // not to be asked again at once, or the page spins
          if (this.now() - asked < QUICK_ANSWER_MS) await this.sleep(QUICK_ANSWER_MS);
          continue;
        }
        if (!response.ok) throw new StreamError(`the picture server answered ${response.status}`, response.status);
        const picture = parsePicture(await response.arrayBuffer());
        const previous = after;
        after = picture.seq;
        this.painter.paint(picture);
        failures = 0;
        this.painted(picture, previous);
        if (this.painter.broken && !this.brokenReported) {
          this.brokenReported = true;
          this.onPainterBroken?.(this.painter.broken);
        }
      } catch (error) {
        if (!this.running) return;
        if (control.signal.aborted) continue; // a new size: ask again at once
        failures += 1;
        const text = describeError(error);
        if (failures >= this.failuresBeforeFailed) this.set({ phase: 'failed', error: text }, this.current.phase !== 'failed');
        else this.set({ error: text }, false);
        await this.sleep(Math.min(200 * failures, 2000));
      } finally {
        if (this.pending?.control === control) this.pending = null;
      }
    }
  }

  private painted(picture: Picture, previous: number): void {
    this.pictures += 1;
    this.judge(picture, previous);
    const t = this.now();
    this.recent.push(t);
    while (this.recent.length > 1 && t - this.recent[0]! > 1000) this.recent.shift();
    const span = t - this.recent[0]!;
    const fps = this.recent.length > 1 && span > 0 ? Math.round(((this.recent.length - 1) * 10_000) / span) / 10 : 0;
    const phaseChanged = this.current.phase !== 'live';
    const due = t - this.lastReport >= 1000;
    this.set(
      {
        phase: 'live',
        pictures: this.pictures,
        width: picture.width,
        height: picture.height,
        fps,
        error: null,
        scale: SCALE_LADDER[this.level]!,
        skipped: this.skippedTotal,
      },
      phaseChanged || due,
    );
    if (phaseChanged || due) this.lastReport = t;
  }

  /**
   * Decides whether the page keeps up. The server numbers every picture it draws; a gap between the
   * number asked after and the number that came is pictures that were replaced before this page got
   * to them. Too many of those: ask for smaller pictures. A long clean stretch: try larger ones.
   */
  private judge(picture: Picture, previous: number): void {
    const t = this.now();
    // the first picture has nothing before it to compare with
    const skipped = previous > 0 && picture.seq > previous ? picture.seq - previous - 1 : 0;
    this.skippedTotal += skipped;
    if (this.count.since < 0) this.count.since = t;
    this.count.pictures += 1;
    this.count.skipped += skipped;
    if (t - this.count.since < JUDGE_MS || this.count.pictures < JUDGE_MIN_PICTURES) return;

    const loss = this.count.skipped / (this.count.skipped + this.count.pictures);
    this.count = { since: t, pictures: 0, skipped: 0 };
    if (loss > LOSS_LIMIT) {
      this.cleanSince = t;
      if (this.level < SCALE_LADDER.length - 1) {
        // a larger size that was tried and did not hold: do not try it again for a good while
        if (this.triedLargerAt >= 0 && t - this.triedLargerAt < PROBATION_MS) this.holdOffUntil = t + HOLD_OFF_MS;
        this.triedLargerAt = -1;
        this.level += 1;
      }
    } else if (loss > CLEAN_LOSS) {
      this.cleanSince = t;
    } else {
      if (this.cleanSince < 0) this.cleanSince = t;
      if (this.level > 0 && t - this.cleanSince >= STEADY_MS && t >= this.holdOffUntil) {
        this.level -= 1;
        this.triedLargerAt = t;
        this.cleanSince = t;
      }
    }
  }
}

function describeError(error: unknown): string {
  if (error instanceof StreamError) return error.message;
  if (error instanceof Error) {
    // `fetch` says only "Failed to fetch" when the connection is refused or blocked
    return error.message === 'Failed to fetch' || error.name === 'TypeError'
      ? 'the picture server could not be reached (connection refused or blocked)'
      : error.message;
  }
  return String(error);
}

// ---------------------------------------------------------------------------------------------
// Checking that what was drawn is on the canvas
// ---------------------------------------------------------------------------------------------

/** A point of a picture bright enough to tell a drawn picture from a black canvas. */
export interface ProbePoint {
  x: number;
  y: number;
  rgb: [number, number, number];
}

const PROBE_BRIGHTNESS = 48;
/** How far a read-back colour may be from the picture's before it counts as a different colour. */
const PROBE_TOLERANCE = 24;
/** Points needed to say anything about a picture. */
const PROBE_MIN_POINTS = 3;

/**
 * Up to `want` points spread over the picture, each bright enough to matter. The grid is 8 by 5 and
 * is walked with a stride that visits every column and every row early (7 is coprime with 40).
 */
export function probePoints(picture: Picture, want = 8): ProbePoint[] {
  const columns = 8;
  const rows = 5;
  const found: ProbePoint[] = [];
  for (let k = 0; k < columns * rows && found.length < want; k += 1) {
    const cell = (k * 7) % (columns * rows);
    const c = cell % columns;
    const r = Math.floor(cell / columns);
    const x = Math.min(picture.width - 1, Math.floor(((c + 0.5) * picture.width) / columns));
    const y = Math.min(picture.height - 1, Math.floor(((r + 0.5) * picture.height) / rows));
    const i = (y * picture.width + x) * 4;
    const rgb: [number, number, number] = [picture.pixels[i]!, picture.pixels[i + 1]!, picture.pixels[i + 2]!];
    if (Math.max(...rgb) >= PROBE_BRIGHTNESS) found.push({ x, y, rgb });
  }
  return found;
}

/**
 * Compares colours read back from the canvas with the picture's own at the same places:
 * `ok` when they agree, `bad` when the canvas holds something else (black, typically), `unsure` when
 * the picture is too dark to tell.
 */
export function compareReadback(points: ProbePoint[], read: (x: number, y: number) => [number, number, number]): 'ok' | 'bad' | 'unsure' {
  if (points.length < PROBE_MIN_POINTS) return 'unsure';
  let agree = 0;
  for (const p of points) {
    const got = read(p.x, p.y);
    if (got.every((v, i) => Math.abs(v - p.rgb[i]!) <= PROBE_TOLERANCE)) agree += 1;
  }
  return agree >= Math.ceil(points.length * 0.7) ? 'ok' : 'bad';
}

/** Pictures checked before the painter is trusted; a film too dark to tell is given this many tries. */
const CHECKS_NEEDED = 1;
const CHECK_TRIES = 40;
const BAD_VERDICTS_TO_BREAK = 2;

// ---------------------------------------------------------------------------------------------
// Painters
// ---------------------------------------------------------------------------------------------

const VERTEX = `
attribute vec2 p;
varying vec2 uv;
void main() {
  uv = vec2(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
  gl_Position = vec4(p, 0.0, 1.0);
}`;

// the fourth byte of a picture's pixel is not defined: the colour is the first three, the alpha is 1
const FRAGMENT = `
precision mediump float;
varying vec2 uv;
uniform sampler2D tex;
void main() {
  gl_FragColor = vec4(texture2D(tex, uv).rgb, 1.0);
}`;

export interface PainterOptions {
  /** Keep what was drawn so that it can be read back (tests only; it costs a little speed). */
  keepDrawing?: boolean;
}

/** Paints with WebGL: one texture upload and one draw per picture, scaled by the graphics chip. */
class GlPainter implements Painter {
  readonly kind = 'webgl' as const;
  private program: WebGLProgram | null = null;
  private texture: WebGLTexture | null = null;
  private buffer: WebGLBuffer | null = null;
  private textureSize = { width: 0, height: 0 };
  private lost = false;
  broken: string | null = null;
  /** Verdicts so far: how many pictures have been checked against the canvas, and how they went. */
  private verified = 0;
  private tries = 0;
  private bad = 0;
  private readonly onLost = (e: Event) => {
    e.preventDefault();
    this.lost = true;
  };
  private readonly onRestored = () => {
    this.lost = false;
    this.textureSize = { width: 0, height: 0 };
    this.verified = 0;
    this.tries = 0;
    this.build();
  };

  constructor(
    private readonly canvas: HTMLCanvasElement,
    private readonly gl: WebGLRenderingContext,
  ) {
    canvas.addEventListener('webglcontextlost', this.onLost);
    canvas.addEventListener('webglcontextrestored', this.onRestored);
    this.build();
  }

  private compile(type: number, source: string): WebGLShader {
    const { gl } = this;
    const shader = gl.createShader(type);
    if (!shader) throw new Error('WebGL could not create a shader');
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
      throw new Error(`a WebGL shader did not compile: ${gl.getShaderInfoLog(shader) ?? 'no reason given'}`);
    }
    return shader;
  }

  private build(): void {
    const { gl } = this;
    const program = gl.createProgram();
    if (!program) throw new Error('WebGL could not create a program');
    gl.attachShader(program, this.compile(gl.VERTEX_SHADER, VERTEX));
    gl.attachShader(program, this.compile(gl.FRAGMENT_SHADER, FRAGMENT));
    gl.bindAttribLocation(program, 0, 'p');
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      throw new Error(`the WebGL program did not link: ${gl.getProgramInfoLog(program) ?? 'no reason given'}`);
    }
    gl.useProgram(program);
    gl.uniform1i(gl.getUniformLocation(program, 'tex'), 0);

    const buffer = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);

    const texture = gl.createTexture();
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
    gl.disable(gl.DEPTH_TEST);
    gl.disable(gl.BLEND);
    this.program = program;
    this.buffer = buffer;
    this.texture = texture;
  }

  paint(picture: Picture): void {
    const { gl, canvas } = this;
    if (this.lost || gl.isContextLost()) return;
    if (canvas.width !== picture.width || canvas.height !== picture.height) {
      canvas.width = picture.width;
      canvas.height = picture.height;
    }
    gl.viewport(0, 0, picture.width, picture.height);
    gl.bindTexture(gl.TEXTURE_2D, this.texture);
    if (this.textureSize.width !== picture.width || this.textureSize.height !== picture.height) {
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, picture.width, picture.height, 0, gl.RGBA, gl.UNSIGNED_BYTE, picture.pixels);
      this.textureSize = { width: picture.width, height: picture.height };
    } else {
      gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, picture.width, picture.height, gl.RGBA, gl.UNSIGNED_BYTE, picture.pixels);
    }
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    if (this.verified < CHECKS_NEEDED && this.tries < CHECK_TRIES && !this.broken) this.verify(picture);
  }

  /**
   * Reads a few pixels back right after drawing (before the canvas is presented, when they are still
   * there) and compares them with the picture. WebGL can be created, compile its shaders and accept
   * every call and still put nothing on the screen; that is found here rather than by the person
   * looking at a black rectangle.
   */
  private verify(picture: Picture): void {
    const { gl } = this;
    if (gl.isContextLost()) return;
    this.tries += 1;
    const out = new Uint8Array(4);
    const verdict = compareReadback(probePoints(picture), (x, y) => {
      // WebGL counts rows from the bottom
      gl.readPixels(x, picture.height - 1 - y, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, out);
      return [out[0]!, out[1]!, out[2]!];
    });
    if (verdict === 'ok') this.verified += 1;
    else if (verdict === 'bad') {
      this.bad += 1;
      if (this.bad >= BAD_VERDICTS_TO_BREAK) {
        this.broken = 'WebGL accepted the picture but nothing of it came out on the canvas (it reads back as black or as another picture)';
      }
    }
  }

  dispose(): void {
    this.canvas.removeEventListener('webglcontextlost', this.onLost);
    this.canvas.removeEventListener('webglcontextrestored', this.onRestored);
    const { gl } = this;
    if (!gl.isContextLost()) {
      if (this.texture) gl.deleteTexture(this.texture);
      if (this.buffer) gl.deleteBuffer(this.buffer);
      if (this.program) gl.deleteProgram(this.program);
    }
    this.texture = this.buffer = this.program = null;
  }
}

const LITTLE_ENDIAN = new Uint8Array(new Uint32Array([1]).buffer)[0] === 1;

/** Paints with a plain 2D canvas: slower (a copy and an alpha fix per picture), used when WebGL is not there. */
class CanvasPainter implements Painter {
  readonly kind = '2d' as const;
  /** A 2D canvas is the painter that is left: there is nothing to fall back to. */
  readonly broken = null;
  private image: ImageData | null = null;

  constructor(
    private readonly canvas: HTMLCanvasElement,
    private readonly context: CanvasRenderingContext2D,
  ) {}

  paint(picture: Picture): void {
    const { canvas, context } = this;
    if (canvas.width !== picture.width || canvas.height !== picture.height) {
      canvas.width = picture.width;
      canvas.height = picture.height;
    }
    if (!this.image || this.image.width !== picture.width || this.image.height !== picture.height) {
      this.image = context.createImageData(picture.width, picture.height);
    }
    const data = this.image.data;
    data.set(picture.pixels);
    // the fourth byte of a picture's pixel is not defined: make every pixel opaque
    if (LITTLE_ENDIAN) {
      const words = new Uint32Array(data.buffer, data.byteOffset, data.byteLength >> 2);
      for (let i = 0; i < words.length; i += 1) words[i] = words[i]! | 0xff000000;
    } else {
      for (let i = 3; i < data.length; i += 4) data[i] = 255;
    }
    context.putImageData(this.image, 0, 0);
  }

  dispose(): void {
    this.image = null;
  }
}

/**
 * A painter for `canvas`: WebGL when the browser engine has it and it works, otherwise a 2D canvas.
 * A canvas keeps the kind of context it first gave out, so when WebGL was tried and then failed in
 * setup the caller must pass a fresh canvas and `prefer: '2d'` (`VideoCanvas` does).
 */
export function createPainter(canvas: HTMLCanvasElement, options: PainterOptions & { prefer?: 'webgl' | '2d' } = {}): Painter {
  if (options.prefer !== '2d') {
    const gl = canvas.getContext('webgl', {
      alpha: false,
      antialias: false,
      depth: false,
      stencil: false,
      premultipliedAlpha: false,
      preserveDrawingBuffer: options.keepDrawing === true,
      powerPreference: 'high-performance',
    });
    if (gl) return new GlPainter(canvas, gl);
  }
  const context = canvas.getContext('2d', { alpha: false });
  if (!context) throw new Error('this web view can draw neither with WebGL nor on a 2D canvas');
  return new CanvasPainter(canvas, context);
}
