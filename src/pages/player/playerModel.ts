import type { PlayerSnapshot, Settings, TrackDto } from '@/types/api';

/**
 * The player's state without the position: what the screen needs that does not change four times
 * a second. The screen follows this; only the timeline follows the position.
 */
export type PlayerShape = Omit<PlayerSnapshot, 'position'>;

/** The shape of `snapshot` if it is about `episodeId` (the store may still hold the film before). */
export function shapeOf(snapshot: PlayerSnapshot | null, episodeId: number): PlayerShape | null {
  if (!snapshot || snapshot.episodeId !== episodeId) return null;
  const { position, ...shape } = snapshot;
  void position;
  return shape;
}

/** The speeds the speed menu and the `[` `]` keys step through. */
export const SPEEDS = [0.5, 0.75, 1, 1.25, 1.5, 2, 3, 4] as const;

export const ASPECTS: { value: string; label: string }[] = [
  { value: 'auto', label: 'Original shape' },
  { value: '16:9', label: '16:9' },
  { value: '4:3', label: '4:3' },
  { value: '21:9', label: '21:9' },
  { value: '1:1', label: '1:1' },
  { value: 'fill', label: 'Fill the window' },
];

/** How long "Resumed at 11:04 | Start over" stays on the picture: long enough to read and to reach "Start over", then it goes. */
export const RESUME_NOTICE_MS = 3000;

export const MAX_VOLUME = 130;
export const VOLUME_STEP = 5;

export const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

/** The next speed in [`SPEEDS`] above (1) or below (-1) `current`; stays at the ends. */
export function stepSpeed(current: number, direction: 1 | -1): number {
  if (direction === 1) return SPEEDS.find((s) => s > current + 1e-6) ?? SPEEDS[SPEEDS.length - 1]!;
  return [...SPEEDS].reverse().find((s) => s < current - 1e-6) ?? SPEEDS[0]!;
}

export function describeSpeed(speed: number): string {
  return `${Number.isInteger(speed) ? speed : speed.toFixed(2).replace(/0$/, '')}×`;
}

let names: Intl.DisplayNames | null | undefined;
/** "eng" -> "English". Unknown codes come back upper-cased rather than hidden. */
export function languageName(code: string | null | undefined): string | null {
  if (!code) return null;
  const c = code.trim().toLowerCase();
  if (!c || c === 'und') return null;
  try {
    names ??= typeof Intl.DisplayNames === 'function' ? new Intl.DisplayNames(['en'], { type: 'language' }) : null;
    const n = names?.of(c);
    if (n && n.toLowerCase() !== c) return n;
  } catch {
    /* not a code the platform knows */
  }
  return c.toUpperCase();
}

/** What a track is called in a menu: its language and title, or its position. */
export function trackLabel(t: TrackDto, index: number): string {
  const lang = languageName(t.lang);
  const title = t.title?.trim() || null;
  const parts = [lang, title && title.toLowerCase() !== lang?.toLowerCase() ? title : null].filter(Boolean);
  return parts.length > 0 ? parts.join(', ') : `Track ${index + 1}`;
}

export function trackDetail(t: TrackDto): string {
  return [t.codec ? t.codec.toUpperCase() : null, t.external ? 'Separate file' : null, t.default ? 'Default' : null]
    .filter(Boolean)
    .join(', ');
}

/** Subtitles on `C`: off, then each track in turn, then off again. Returns the id to select (`null` = off). */
export function nextSubtitle(tracks: TrackDto[]): number | null {
  if (tracks.length === 0) return null;
  const at = tracks.findIndex((t) => t.selected);
  if (at < 0) return tracks[0]!.id;
  return tracks[at + 1]?.id ?? null;
}

export function describeSubtitle(tracks: TrackDto[], id: number | null): string {
  if (id == null) return 'Subtitles off';
  const i = tracks.findIndex((t) => t.id === id);
  return i < 0 ? 'Subtitles on' : `Subtitles: ${trackLabel(tracks[i]!, i)}`;
}

/** How far an arrow key seeks, in seconds. */
export function seekStep(longStep: boolean, p: Pick<Settings['player'], 'seekStepSeconds' | 'seekStepLongSeconds'>): number {
  return longStep ? p.seekStepLongSeconds : p.seekStepSeconds;
}

export function percentOf(position: number, duration: number | null): number {
  if (!duration || duration <= 0 || !Number.isFinite(position)) return 0;
  return clamp((position / duration) * 100, 0, 100);
}

/** How many steps the seek bar's fill is drawn in while the bar's width is not known yet. */
const FALLBACK_STEPS = 1000;

/**
 * Where the seek bar's fill ends, in whole pixels of the bar (`step` of `steps`), and the same as a
 * percentage for the page. The fill is only written to the page when `step` changes: every write
 * makes the web view repaint, and the window has to composite the film again with it, so a
 * position that moves by a hundredth of a pixel is not worth one.
 */
export function fillStep(position: number, duration: number | null, width: number) {
  const steps = width > 0 ? Math.round(width) : FALLBACK_STEPS;
  const step = Math.round((percentOf(position, duration) / 100) * steps);
  return { step, steps, percent: Math.round((step / steps) * 100_000) / 1000 };
}

/** How long the fill takes to move by one pixel at this `speed` (a bar's width is in pixels). */
export function msPerStep(duration: number | null, width: number, speed: number): number {
  if (!duration || duration <= 0 || width <= 0 || speed <= 0) return Infinity;
  return (duration / width / speed) * 1000;
}

/** "-12:03" until the end, or an empty string while the length is unknown. */
export function remainingLabel(position: number, duration: number | null, clock: (s: number) => string): string {
  if (!duration || duration <= 0) return '';
  return `-${clock(Math.max(0, duration - position))}`;
}

/** The time under a pointer at `x` of a bar that spans `left`..`left + width`. */
export function timeAtPointer(x: number, left: number, width: number, duration: number | null): number {
  if (!duration || width <= 0) return 0;
  return clamp((x - left) / width, 0, 1) * duration;
}

export type FailureKind = 'unavailable' | 'missing' | 'other';

/** Sorts a failed `player_open` into what the screen should say. */
export function classifyFailure(e: unknown): { kind: FailureKind; message: string } {
  const code = e && typeof e === 'object' && 'code' in e ? String((e as { code: unknown }).code) : '';
  const message = e instanceof Error ? e.message : 'Something went wrong while starting playback.';
  if (code === 'mpv_unavailable') return { kind: 'unavailable', message };
  if (code === 'not_found') return { kind: 'missing', message: 'This episode is not in the library any more.' };
  return { kind: 'other', message };
}

/** Whole seconds left of an autoplay countdown that ends at `endsAt` (never negative). */
export function secondsLeft(endsAt: number, now: number): number {
  return Math.max(0, Math.ceil((endsAt - now) / 1000));
}

/** Volume after a key press: lands on a multiple of the step, between silence and the maximum. */
export function stepVolume(current: number, direction: 1 | -1): number {
  const moved =
    direction === 1
      ? Math.floor(current / VOLUME_STEP) * VOLUME_STEP + VOLUME_STEP
      : Math.ceil(current / VOLUME_STEP) * VOLUME_STEP - VOLUME_STEP;
  return clamp(moved, 0, MAX_VOLUME);
}

export function describeVolume(volume: number, muted: boolean): string {
  return muted || volume <= 0 ? 'Muted' : `Volume ${Math.round(volume)}%`;
}

/** "+10 s", "−1 min": what the screen says after a jump. */
export function describeSeek(seconds: number): string {
  const s = Math.abs(Math.round(seconds));
  const amount = s >= 60 && s % 60 === 0 ? `${s / 60} min` : `${s} s`;
  return `${seconds < 0 ? '−' : '+'}${amount}`;
}

/** "+0.1 s", "−0.25 s", "0 s": the shift of the subtitles. */
export function describeDelay(seconds: number): string {
  const v = Math.round(seconds * 100) / 100;
  if (v === 0) return '0 s';
  return `${v < 0 ? '−' : '+'}${Math.abs(v)} s`;
}

export function describeAspect(value: string): string {
  return ASPECTS.find((a) => a.value === value)?.label ?? value;
}

/** A file is open (or opening) in the player. */
export function isLive(state: string | null | undefined): boolean {
  return state === 'loading' || state === 'playing' || state === 'paused';
}

