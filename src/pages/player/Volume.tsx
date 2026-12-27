import { useEffect, useRef, useState } from 'react';
import { Volume, Volume1, Volume2, VolumeX } from 'lucide-react';
import { IconButton } from '@/components/ui';
import { MAX_VOLUME } from './playerModel';

/** How often a dragged slider tells the engine (the last position is always sent). */
const SEND_EVERY_MS = 50;

/** Mute button and volume slider (0 to 130 %). */
export function VolumeControl({
  volume,
  muted,
  onVolume,
  onMute,
}: {
  volume: number;
  muted: boolean;
  onVolume: (volume: number) => void;
  onMute: () => void;
}) {
  const level = muted ? 0 : volume;
  // while the slider is being moved it shows where the hand is, not the engine's older answer
  const [local, setLocal] = useState<number | null>(null);
  const shown = local ?? level;
  const lastSent = useRef(0);
  const trailing = useRef<number | undefined>(undefined);

  useEffect(() => {
    if (local != null && Math.abs(level - local) < 0.5) setLocal(null);
  }, [level, local]);
  useEffect(() => {
    if (local == null) return;
    const t = window.setTimeout(() => setLocal(null), 700);
    return () => window.clearTimeout(t);
  }, [local]);
  useEffect(() => () => window.clearTimeout(trailing.current), []);

  const change = (value: number) => {
    setLocal(value);
    window.clearTimeout(trailing.current);
    const wait = SEND_EVERY_MS - (performance.now() - lastSent.current);
    if (wait <= 0) {
      lastSent.current = performance.now();
      onVolume(value);
    } else {
      trailing.current = window.setTimeout(() => {
        lastSent.current = performance.now();
        onVolume(value);
      }, wait);
    }
  };

  const Icon = shown <= 0 ? VolumeX : shown < 34 ? Volume : shown < 67 ? Volume1 : Volume2;
  return (
    <div className="vol">
      <IconButton label={muted ? 'Unmute' : 'Mute'} aria-pressed={muted} onClick={onMute}>
        <Icon size={20} />
      </IconButton>
      <input
        className="vol__slider"
        type="range"
        min={0}
        max={MAX_VOLUME}
        step={1}
        value={Math.round(shown)}
        aria-label="Volume"
        aria-valuetext={muted ? 'Muted' : `${Math.round(shown)} percent`}
        style={{ ['--v' as string]: `${(shown / MAX_VOLUME) * 100}%` }}
        onChange={(e) => change(Number(e.target.value))}
      />
    </div>
  );
}
