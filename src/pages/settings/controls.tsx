import { useEffect, useId, useRef, useState, type ReactNode } from 'react';
import { Input, Select, SettingRow, Switch } from '@/components/ui';
import { parseWhole } from './settingsModel';

/** A titled group of settings in one panel. */
export function Section({ title, description, children, action }: { title: string; description?: ReactNode; children: ReactNode; action?: ReactNode }) {
  const id = useId();
  return (
    <section className="sset" aria-labelledby={id}>
      <header className="sset__head">
        <div>
          <h2 id={id}>{title}</h2>
          {description && <p className="muted">{description}</p>}
        </div>
        {action}
      </header>
      <div className="panel panel--pad sset__panel">{children}</div>
    </section>
  );
}

/** A setting row with an on/off switch. The title is the switch's name. */
export function ToggleRow({
  title,
  hint,
  checked,
  onChange,
  disabled,
}: {
  title: string;
  hint?: ReactNode;
  checked: boolean;
  onChange: (value: boolean) => void;
  disabled?: boolean;
}) {
  const id = useId();
  return (
    <SettingRow title={title} hint={hint} htmlFor={id}>
      <Switch id={id} label={title} checked={checked} onChange={onChange} disabled={disabled} />
    </SettingRow>
  );
}

export interface Choice<T extends string | number> {
  value: T;
  label: string;
}

/** A setting row with a drop-down list. */
export function SelectRow<T extends string | number>({
  title,
  hint,
  value,
  options,
  onChange,
}: {
  title: string;
  hint?: ReactNode;
  value: T;
  options: readonly Choice<T>[];
  onChange: (value: T) => void;
}) {
  const id = useId();
  return (
    <SettingRow title={title} hint={hint} htmlFor={id}>
      <Select
        id={id}
        value={String(value)}
        onChange={(e) => {
          const picked = options.find((o) => String(o.value) === e.target.value);
          if (picked) onChange(picked.value);
        }}
      >
        {options.map((o) => (
          <option key={String(o.value)} value={String(o.value)}>
            {o.label}
          </option>
        ))}
      </Select>
    </SettingRow>
  );
}

/**
 * The text of a box that is saved later. It follows the saved value, so the box always shows what
 * was really kept, except while the person has already typed something else: the late echo of an
 * earlier save must not wipe that out.
 */
function useDraft(saved: string) {
  const [text, setText] = useState(saved);
  const inStep = useRef(saved); // what the box showed when it was last in step with the saved value
  useEffect(() => {
    setText((current) => (current === inStep.current ? saved : current));
    inStep.current = saved;
  }, [saved]);
  /** The box now shows `next`, which is what is being saved. */
  const settle = (next: string) => {
    inStep.current = next;
    setText(next);
  };
  return { text, setText, settle };
}

/**
 * A whole number typed in a box. It is saved when the box loses focus or Enter is pressed, and what
 * is saved is clamped into the range the engine accepts, so the box always shows the real value.
 */
export function NumberRow({
  title,
  hint,
  value,
  min,
  max,
  unit,
  onCommit,
}: {
  title: string;
  hint?: ReactNode;
  value: number;
  min: number;
  max: number;
  unit?: string;
  onCommit: (value: number) => void;
}) {
  const id = useId();
  const hintId = useId();
  const { text, setText, settle } = useDraft(String(value));
  const commit = () => {
    const next = parseWhole(text, min, max, value);
    settle(String(next));
    if (next !== value) onCommit(next);
  };
  return (
    <SettingRow
      title={title}
      htmlFor={id}
      hint={
        <>
          {hint}
          <span id={hintId} className="quiet sset__range">
            {hint ? ' ' : ''}Between {min} and {max}.
          </span>
        </>
      }
    >
      <span className="numfield">
        <Input
          id={id}
          type="number"
          inputMode="numeric"
          min={min}
          max={max}
          value={text}
          aria-describedby={hintId}
          onChange={(e) => setText(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => {
            if (e.key === 'Enter') commit();
          }}
        />
        {unit && <span className="quiet">{unit}</span>}
      </span>
    </SettingRow>
  );
}

/** A slider. The value is saved when it is let go (pointer or keyboard), not on every step. */
export function RangeRow({
  title,
  hint,
  value,
  min,
  max,
  step = 1,
  format,
  onCommit,
}: {
  title: string;
  hint?: ReactNode;
  value: number;
  min: number;
  max: number;
  step?: number;
  format: (value: number) => string;
  onCommit: (value: number) => void;
}) {
  const id = useId();
  const [live, setLive] = useState(value);
  useEffect(() => setLive(value), [value]);
  const commit = () => {
    if (live !== value) onCommit(live);
  };
  return (
    <SettingRow title={title} hint={hint} htmlFor={id}>
      <span className="rangefield">
        <input
          id={id}
          className="range"
          type="range"
          min={min}
          max={max}
          step={step}
          value={live}
          aria-valuetext={format(live)}
          onChange={(e) => setLive(Number(e.target.value))}
          onPointerUp={commit}
          onKeyUp={commit}
          onBlur={commit}
        />
        <output htmlFor={id} className="num rangefield__value">
          {format(live)}
        </output>
      </span>
    </SettingRow>
  );
}

/** A setting row with a text box that is saved when it loses focus or Enter is pressed. */
export function TextRow({
  title,
  hint,
  value,
  placeholder,
  onCommit,
}: {
  title: string;
  hint?: ReactNode;
  value: string;
  placeholder?: string;
  onCommit: (value: string) => void;
}) {
  const id = useId();
  const { text, setText, settle } = useDraft(value);
  const commit = () => {
    if (text === value) return;
    settle(text);
    onCommit(text);
  };
  return (
    <SettingRow title={title} hint={hint} htmlFor={id}>
      <Input
        id={id}
        value={text}
        placeholder={placeholder}
        autoComplete="off"
        spellCheck={false}
        onChange={(e) => setText(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === 'Enter') commit();
        }}
      />
    </SettingRow>
  );
}
