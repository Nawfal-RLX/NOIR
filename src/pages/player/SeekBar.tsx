import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from 'react';
import { formatClock } from '@/services/format';
import { clamp, fillStep, msPerStep, timeAtPointer } from './playerModel';

const SCRUB_EVERY_MS = 120;
/** While playing, the fill is looked at no more often than this, and no less often than the other. */
const FILL_MIN_MS = 100;
const FILL_MAX_MS = 500;

/**
 * The seek bar.
 *
 * The fill follows the film between the engine's position reports (which arrive about four times a
 * second), but it is deliberately thrifty with the page. Each write to the page makes the web view
 * repaint, and over a native video surface every repaint of the page makes the whole window
 * composite the film again on the same thread that draws it; a fill moved on every display frame
 * (what this bar used to do) kept the controls at a fraction of their normal speed. So the fill is
 * written only when its drawn position changes by a whole pixel, is looked at no more than ten
 * times a second, and is left alone while the controls are hidden (`live` is false) or the film
 * is paused.
 */
export function SeekBar({
  position,
  duration,
  speed,
  playing,
  live,
  seekable,
  onSeek,
}: {
  position: number;
  duration: number | null;
  speed: number;
  playing: boolean;
  /** The controls are on screen: only then is the fill worth drawing. */
  live: boolean;
  seekable: boolean;
  onSeek: (seconds: number) => void;
}) {
  const bar = useRef<HTMLDivElement>(null);
  const width = useRef(0);
  /** The step (whole pixel) the fill was last drawn at. */
  const drawn = useRef<number | null>(null);
  const dragging = useRef<number | null>(null);
  const lastScrub = useRef(0);
  const anchor = useRef({ position, at: performance.now(), speed, playing });
  const frame = useRef(0);
  const pending = useRef<{ x: number; time: number } | null>(null);
  const [hover, setHover] = useState<{ x: number; time: number } | null>(null);
  const [dragTime, setDragTime] = useState<number | null>(null);

  const durationRef = useRef(duration);
  durationRef.current = duration;
  const liveRef = useRef(live);
  liveRef.current = live;

  const paint = (seconds: number) => {
    const el = bar.current;
    if (!el) return;
    const { step, percent } = fillStep(seconds, durationRef.current, width.current);
    if (step === drawn.current) return;
    drawn.current = step;
    el.style.setProperty('--p', `${percent}%`);
  };

  /** Where the film is now, by the clock, between two reports of the engine. */
  const now = () => {
    const a = anchor.current;
    const seconds = a.playing ? a.position + ((performance.now() - a.at) / 1000) * a.speed : a.position;
    return durationRef.current ? clamp(seconds, 0, durationRef.current) : seconds;
  };

  // the bar's width in pixels is what a "whole pixel" is measured against
  useEffect(() => {
    const el = bar.current;
    if (!el) return;
    const measure = () => {
      width.current = el.getBoundingClientRect().width;
      drawn.current = null;
      if (liveRef.current && dragging.current == null) paint(now());
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const watcher = new ResizeObserver(measure);
    watcher.observe(el);
    return () => watcher.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // the engine's report: where the film is, and how it is going
  useEffect(() => {
    anchor.current = { position, at: performance.now(), speed, playing };
    if (live && dragging.current == null) paint(position);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [position, speed, playing, duration]);

  // between reports: look at the fill when it could have moved by a pixel, and only while it shows
  useEffect(() => {
    if (!live) return;
    if (dragging.current == null) paint(now());
    if (!playing) return;
    let timer = 0;
    const tick = () => {
      paint(dragging.current ?? now());
      const wait = msPerStep(durationRef.current, width.current, anchor.current.speed);
      timer = window.setTimeout(tick, clamp(wait, FILL_MIN_MS, FILL_MAX_MS));
    };
    timer = window.setTimeout(tick, FILL_MIN_MS);
    return () => window.clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [playing, live, duration]);

  useEffect(() => () => cancelAnimationFrame(frame.current), []);

  const timeAt = (e: { clientX: number }) => {
    const r = bar.current!.getBoundingClientRect();
    return { time: timeAtPointer(e.clientX, r.left, r.width, duration), x: clamp(e.clientX - r.left, 0, r.width) };
  };

  /** A pointer can report far more often than the screen refreshes: what is shown follows once per frame. */
  const flush = () => {
    frame.current = 0;
    const p = pending.current;
    if (!p) return;
    setHover({ x: Math.round(p.x), time: p.time });
    if (dragging.current != null) {
      setDragTime(p.time);
      paint(p.time);
    }
  };
  const follow = (x: number, time: number) => {
    pending.current = { x, time };
    if (!frame.current) frame.current = requestAnimationFrame(flush);
  };

  const onDown = (e: ReactPointerEvent) => {
    if (!seekable || !duration || e.button !== 0) return;
    e.stopPropagation();
    bar.current?.setPointerCapture(e.pointerId);
    const { time } = timeAt(e);
    dragging.current = time;
    setDragTime(time);
    paint(time);
    lastScrub.current = performance.now();
    onSeek(time);
  };
  const onMove = (e: ReactPointerEvent) => {
    if (!duration) return;
    const { time, x } = timeAt(e);
    follow(x, time);
    if (dragging.current == null) return;
    dragging.current = time;
    if (performance.now() - lastScrub.current >= SCRUB_EVERY_MS) {
      lastScrub.current = performance.now();
      onSeek(time);
    }
  };
  const onUp = (e: ReactPointerEvent) => {
    if (dragging.current == null) return;
    const { time } = timeAt(e);
    dragging.current = null;
    pending.current = null;
    setDragTime(null);
    paint(time);
    onSeek(time);
  };
  const onLeave = () => {
    pending.current = null;
    cancelAnimationFrame(frame.current);
    frame.current = 0;
    setHover(null);
  };

  const shown = dragTime ?? position;
  return (
    <div
      ref={bar}
      className={`seek${seekable && duration ? '' : ' seek--off'}${dragTime != null ? ' is-dragging' : ''}`}
      role="slider"
      tabIndex={0}
      aria-label="Seek"
      aria-valuemin={0}
      aria-valuemax={Math.round(duration ?? 0)}
      aria-valuenow={Math.round(shown)}
      aria-valuetext={`${formatClock(shown)} of ${formatClock(duration)}`}
      aria-disabled={!seekable || !duration}
      onPointerDown={onDown}
      onPointerMove={onMove}
      onPointerUp={onUp}
      onPointerCancel={onUp}
      onPointerLeave={onLeave}
      onClick={(e) => e.stopPropagation()}
      onDoubleClick={(e) => e.stopPropagation()}
    >
      <div className="seek__track">
        <div className="seek__fill" />
      </div>
      <div className="seek__thumb" />
      {hover && dragTime == null && (
        <div className="seek__tip" style={{ left: hover.x }} aria-hidden="true">
          {formatClock(hover.time)}
        </div>
      )}
      {dragTime != null && (
        <div className="seek__tip" style={{ left: `calc(var(--p))` }} aria-hidden="true">
          {formatClock(dragTime)}
        </div>
      )}
    </div>
  );
}
