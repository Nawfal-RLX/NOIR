import { useEffect, useRef, useState } from 'react';
import { createPainter, VideoStream, type StreamAddress, type StreamState } from './videoStream';

/**
 * The picture on Windows: a canvas that fills the player and is painted from the frames libmpv draws
 * (see `videoStream.ts`). It sits under the scrims and controls like any other part of the page.
 * What it reports (`onState`) is how the pictures are getting here, so the player can say so when
 * they are not.
 */
export function VideoCanvas({
  address,
  onState,
}: {
  address: StreamAddress;
  onState: (state: StreamState) => void;
}) {
  const box = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  // WebGL can be present and still fail in setup; a canvas keeps the kind of context it first gave out,
  // so the fallback is a new canvas
  const [plain, setPlain] = useState(false);
  const onStateRef = useRef(onState);
  onStateRef.current = onState;

  useEffect(() => {
    const element = canvas.current;
    const holder = box.current;
    if (!element || !holder) return;
    let painter;
    try {
      painter = createPainter(element, { prefer: plain ? '2d' : 'webgl' });
    } catch (e) {
      if (!plain) {
        setPlain(true);
        return;
      }
      onStateRef.current({
        phase: 'failed',
        pictures: 0,
        width: 0,
        height: 0,
        fps: 0,
        renderer: null,
        error: e instanceof Error ? e.message : String(e),
        scale: 1,
        skipped: 0,
      });
      return;
    }
    const stream = new VideoStream({
      address,
      painter,
      onState: (s) => onStateRef.current(s),
      // WebGL drew nothing that shows: paint with a 2D canvas instead (a canvas keeps the kind of
      // context it first gave out, so this is a new canvas) and say so for the log
      onPainterBroken: (reason) => {
        onStateRef.current({ ...stream.state, error: reason });
        if (!plain) setPlain(true);
      },
    });

    // the size the picture is drawn at is the size it is shown at, in device pixels
    const fit = (width: number, height: number) => stream.resize(width, height);
    const observer = new ResizeObserver((entries) => {
      const entry = entries[entries.length - 1];
      if (!entry) return;
      const device = entry.devicePixelContentBoxSize?.[0];
      if (device) fit(device.inlineSize, device.blockSize);
      else fit(entry.contentRect.width * (window.devicePixelRatio || 1), entry.contentRect.height * (window.devicePixelRatio || 1));
    });
    try {
      observer.observe(holder, { box: 'device-pixel-content-box' });
    } catch {
      observer.observe(holder);
    }
    const rect = holder.getBoundingClientRect();
    fit(rect.width * (window.devicePixelRatio || 1), rect.height * (window.devicePixelRatio || 1));
    onStateRef.current(stream.state);
    stream.start();
    return () => {
      observer.disconnect();
      stream.stop();
      painter.dispose();
    };
  }, [address.url, address.token, plain]);

  return (
    <div ref={box} className="player__picture" aria-hidden="true">
      <canvas key={plain ? 'plain' : 'gl'} ref={canvas} className="player__canvas" />
    </div>
  );
}
