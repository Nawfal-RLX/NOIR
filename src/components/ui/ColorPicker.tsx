import { useEffect, useId, useRef, useState, type KeyboardEvent, type PointerEvent } from 'react';
import { clamp, hsvToRgb, normalizeHex, parseHex, rgbToHsv, toHex, type Hsv } from '@/app/color';

export interface ColorPickerProps {
  /** `#rrggbb` */
  value: string;
  /** Called with `#rrggbb` as the colour is chosen: while dragging, typing a valid code, or pressing an arrow key. */
  onChange: (hex: string) => void;
  /** What the colour is for ("Accent colour"): the name of every part of the picker. */
  label: string;
  /** Ready-made colours to start from. */
  swatches?: readonly { color: string; label: string }[];
  testId?: string;
  /**
   * How bright the square goes (0..1, default 1). A picker for dark backgrounds shows only the dark part of the range,
   * where the choices are, instead of a square that is black below its top edge.
   */
  maxBrightness?: number;
}

const toHsv = (hex: string, fallbackHue: number): Hsv => {
  const rgb = parseHex(hex);
  if (!rgb) return { h: fallbackHue, s: 0, v: 0 };
  const hsv = rgbToHsv(rgb);
  // a grey or black has no hue of its own: keep the one that was being worked on, or the slider would jump to red
  return hsv.s < 0.005 || hsv.v < 0.005 ? { ...hsv, h: fallbackHue } : hsv;
};

const pct = (v: number) => Math.round(v * 100);

/**
 * A colour picker made of things that work the same in every web view: a saturation/brightness square, a hue slider
 * and a hex field. (The platform's own `<input type="color">` is a different dialog on every system, and on some it is
 * missing altogether.) The square is a slider for assistive technology: arrow keys move it, Shift takes bigger steps.
 */
export function ColorPicker({ value, onChange, label, swatches, testId, maxBrightness = 1 }: ColorPickerProps) {
  const id = useId();
  const area = useRef<HTMLDivElement>(null);
  const [hsv, setHsv] = useState<Hsv>(() => toHsv(value, 262));
  const [text, setText] = useState(() => normalizeHex(value) ?? value);
  const [editing, setEditing] = useState(false);
  const current = normalizeHex(value) ?? '#000000';

  // somebody else changed the colour (a preset, Reset): follow it
  useEffect(() => {
    setHsv((prev) => (toHex(hsvToRgb(prev)) === current ? prev : toHsv(current, prev.h)));
    if (!editing) setText(current);
  }, [current, editing]);

  const commit = (next: Hsv) => {
    setHsv(next);
    const hex = toHex(hsvToRgb(next));
    setText(hex);
    onChange(hex);
  };

  const fromPointer = (e: PointerEvent<HTMLDivElement>) => {
    const box = area.current?.getBoundingClientRect();
    if (!box || box.width === 0 || box.height === 0) return;
    commit({ h: hsv.h, s: clamp((e.clientX - box.left) / box.width, 0, 1), v: clamp(1 - (e.clientY - box.top) / box.height, 0, 1) * maxBrightness });
  };

  const onAreaKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const step = e.shiftKey ? 0.1 : 0.01;
    const moves: Record<string, [number, number]> = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, step], ArrowDown: [0, -step] };
    const move = moves[e.key];
    if (!move) return;
    e.preventDefault();
    commit({ h: hsv.h, s: clamp(hsv.s + move[0], 0, 1), v: clamp(hsv.v + move[1] * maxBrightness, 0, 1) });
  };

  const typed = normalizeHex(text);
  const invalid = editing && text.trim() !== '' && !typed;

  return (
    <div className="cpick" role="group" aria-label={label} data-testid={testId}>
      <div
        ref={area}
        className="cpick__area"
        style={{
          // left to right: the grey to the full colour at the top row's brightness; bottom to top: black away
          backgroundImage: `linear-gradient(to top, #000, rgb(0 0 0 / 0)), linear-gradient(to right, ${toHex(hsvToRgb({ h: hsv.h, s: 0, v: maxBrightness }))}, ${toHex(hsvToRgb({ h: hsv.h, s: 1, v: maxBrightness }))})`,
        }}
        role="slider"
        tabIndex={0}
        aria-label={`${label}: saturation and brightness`}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={pct(hsv.s)}
        aria-valuetext={`Saturation ${pct(hsv.s)} percent, brightness ${pct(hsv.v)} percent`}
        onPointerDown={(e) => {
          e.currentTarget.setPointerCapture(e.pointerId);
          fromPointer(e);
        }}
        onPointerMove={(e) => {
          if (e.currentTarget.hasPointerCapture(e.pointerId)) fromPointer(e);
        }}
        onKeyDown={onAreaKey}
        data-testid="picker-area"
      >
        <span
          className="cpick__thumb"
          style={{ left: `${hsv.s * 100}%`, top: `${(1 - Math.min(1, hsv.v / maxBrightness)) * 100}%`, background: current }}
          aria-hidden="true"
        />
      </div>

      <input
        className="cpick__hue"
        type="range"
        min={0}
        max={360}
        step={1}
        value={Math.round(hsv.h)}
        aria-label={`${label}: hue`}
        onChange={(e) => commit({ ...hsv, h: Number(e.target.value) })}
        data-testid="picker-hue"
      />

      <div className="cpick__row">
        <span className="cpick__chip" style={{ background: current }} aria-hidden="true" />
        <label className="cpick__hex" htmlFor={`${id}-hex`}>
          <span className="sr-only">{label}: hex code</span>
          <input
            id={`${id}-hex`}
            className="input"
            type="text"
            value={text}
            spellCheck={false}
            autoComplete="off"
            maxLength={9}
            aria-invalid={invalid || undefined}
            aria-describedby={invalid ? `${id}-err` : undefined}
            onFocus={() => setEditing(true)}
            onChange={(e) => {
              setText(e.target.value);
              const hex = normalizeHex(e.target.value);
              if (hex) {
                setHsv((prev) => toHsv(hex, prev.h));
                onChange(hex);
              }
            }}
            onBlur={() => {
              setEditing(false);
              setText(current);
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter') e.currentTarget.blur();
            }}
            data-testid="picker-hex"
          />
        </label>
        {invalid && (
          <span id={`${id}-err`} className="cpick__error" role="alert">
            Use six digits, like #7c3aed
          </span>
        )}
      </div>

      {swatches && swatches.length > 0 && (
        <div className="cpick__swatches" role="group" aria-label={`${label}: quick picks`}>
          {swatches.map((s) => (
            <button
              key={s.color}
              type="button"
              className="cpick__swatch"
              style={{ background: s.color }}
              aria-label={s.label}
              aria-pressed={normalizeHex(s.color) === current}
              onClick={() => {
                setHsv((prev) => toHsv(s.color, prev.h));
                setText(normalizeHex(s.color) ?? s.color);
                onChange(normalizeHex(s.color) ?? s.color);
              }}
            />
          ))}
        </div>
      )}
    </div>
  );
}
