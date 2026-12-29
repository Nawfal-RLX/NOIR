import { useCallback, useEffect, useState } from 'react';
import { Keyboard, RotateCcw } from 'lucide-react';
import { Button } from '@/components/ui';
import { describeRefusal, describeShortcut, normalizeShortcut, readShortcut, shortcutParts } from '@/services/shortcuts';

/**
 * Chooses a keyboard shortcut by pressing it. The button shows the one in use; clicking it listens for the
 * next combination, tells the person at once why a combination cannot be used, and keeps the first one that can.
 * Escape, or clicking away, leaves the shortcut as it was.
 */
export function ShortcutRecorder({
  value,
  fallback,
  label,
  onChange,
}: {
  value: string;
  /** What "Reset" goes back to. */
  fallback: string;
  /** What the shortcut is for, for the screen reader. */
  label: string;
  onChange: (shortcut: string) => void;
}) {
  const [listening, setListening] = useState(false);
  const [held, setHeld] = useState('');
  const [note, setNote] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);

  const stop = useCallback(() => {
    setListening(false);
    setHeld('');
  }, []);

  useEffect(() => {
    if (!listening) return;
    const modifiers = (e: KeyboardEvent) =>
      [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift'].filter(Boolean).join(' + ');
    const onDown = (e: KeyboardEvent) => {
      // nothing else on the page may hear what is typed here
      e.preventDefault();
      e.stopPropagation();
      if (e.key === 'Escape' && !(e.ctrlKey || e.altKey || e.shiftKey || e.metaKey)) {
        setNote(null);
        stop();
        return;
      }
      const reading = readShortcut(e);
      if ('shortcut' in reading) {
        setNote(null);
        setSaved(true);
        stop();
        onChange(reading.shortcut);
        return;
      }
      setHeld(reading.refusal === 'incomplete' ? modifiers(e) : '');
      setNote(describeRefusal(reading.refusal));
    };
    const onUp = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      setHeld(modifiers(e));
    };
    window.addEventListener('keydown', onDown, true);
    window.addEventListener('keyup', onUp, true);
    return () => {
      window.removeEventListener('keydown', onDown, true);
      window.removeEventListener('keyup', onUp, true);
    };
  }, [listening, onChange, stop]);

  const current = normalizeShortcut(value) ?? fallback;
  const isDefault = current === normalizeShortcut(fallback);

  return (
    <div className="shortcut-field">
      <div className="shortcut-field__row">
        <button
          type="button"
          className="shortcut-field__button"
          data-testid="shortcut-change"
          data-listening={listening ? 'true' : undefined}
          aria-label={listening ? `${label}: press the new shortcut, or Escape to keep ${describeShortcut(current)}` : `${label}: ${describeShortcut(current)}. Press to change.`}
          onClick={() => {
            setNote(null);
            setSaved(false);
            setHeld('');
            setListening((on) => !on);
          }}
          onBlur={stop}
        >
          {listening ? (
            <span className="shortcut-field__prompt">{held ? `${held} + …` : 'Press the new shortcut…'}</span>
          ) : (
            <span className="shortcut-field__keys" data-testid="shortcut-current">
              {shortcutParts(current).map((part) => (
                <kbd key={part}>{part}</kbd>
              ))}
            </span>
          )}
          {!listening && <Keyboard size={15} aria-hidden="true" />}
        </button>
        {!isDefault && !listening && (
          <Button
            variant="ghost"
            size="small"
            icon={<RotateCcw size={14} aria-hidden="true" />}
            data-testid="shortcut-reset"
            onClick={() => {
              setNote(null);
              setSaved(false);
              onChange(fallback);
            }}
          >
            Reset to {describeShortcut(fallback)}
          </Button>
        )}
      </div>
      <p className="shortcut-field__note" role="status" aria-live="polite" data-testid="shortcut-note" data-tone={note ? 'warn' : undefined}>
        {listening ? (note ?? 'Press Ctrl or Alt together with a key. Escape keeps the current one.') : saved ? `Saved: ${describeShortcut(current)}.` : ''}
      </p>
    </div>
  );
}
