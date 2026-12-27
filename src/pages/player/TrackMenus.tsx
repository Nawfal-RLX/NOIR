import { AudioLines, Captions, CaptionsOff, Minus, Plus, Proportions } from 'lucide-react';
import { IconButton, Menu, MenuItem } from '@/components/ui';
import type { TrackDto } from '@/types/api';
import { ASPECTS, SPEEDS, describeDelay, describeSpeed, trackDetail, trackLabel } from './playerModel';

interface MenuProps {
  /** Told when the menu opens or closes, so the controls stay up while it is open. */
  onOpenChange: (open: boolean) => void;
}

export function SpeedMenu({ speed, onSpeed, onOpenChange }: MenuProps & { speed: number; onSpeed: (speed: number) => void }) {
  return (
    <Menu
      placement="up"
      onOpenChange={onOpenChange}
      trigger={({ open, toggle, ref }) => (
        <button
          ref={ref}
          type="button"
          className="player__pill"
          aria-haspopup="menu"
          aria-expanded={open}
          aria-label={`Playback speed, ${describeSpeed(speed)}`}
          data-tip="Playback speed"
          onClick={toggle}
        >
          {describeSpeed(speed)}
        </button>
      )}
    >
      {(close) =>
        SPEEDS.map((s) => (
          <MenuItem
            key={s}
            checked={Math.abs(s - speed) < 1e-6}
            onClick={() => {
              onSpeed(s);
              close();
            }}
          >
            <span className="menu__label">{describeSpeed(s)}</span>
            {s === 1 && <span className="menu__hint">Normal</span>}
          </MenuItem>
        ))
      }
    </Menu>
  );
}

export function AudioMenu({ tracks, onAudio, onOpenChange }: MenuProps & { tracks: TrackDto[]; onAudio: (id: number) => void }) {
  return (
    <Menu
      placement="up"
      onOpenChange={onOpenChange}
      trigger={({ open, toggle, ref }) => (
        <IconButton ref={ref} label="Audio track" aria-haspopup="menu" aria-expanded={open} onClick={toggle}>
          <AudioLines size={20} />
        </IconButton>
      )}
    >
      {(close) =>
        tracks.length === 0 ? (
          <MenuItem disabled onClick={close}>
            No audio tracks
          </MenuItem>
        ) : (
          tracks.map((t, i) => (
            <MenuItem
              key={t.id}
              checked={t.selected}
              onClick={() => {
                onAudio(t.id);
                close();
              }}
            >
              <span className="menu__label">{trackLabel(t, i)}</span>
              <span className="menu__hint">{trackDetail(t)}</span>
            </MenuItem>
          ))
        )
      }
    </Menu>
  );
}

export function SubtitleMenu({
  tracks,
  delay,
  onSubtitle,
  onDelay,
  onOpenChange,
}: MenuProps & {
  tracks: TrackDto[];
  delay: number;
  onSubtitle: (id: number | null) => void;
  /** Shifts the subtitles by this many seconds (negative = earlier). */
  onDelay: (delta: number) => void;
}) {
  const on = tracks.some((t) => t.selected);
  return (
    <Menu
      placement="up"
      onOpenChange={onOpenChange}
      trigger={({ open, toggle, ref }) => (
        <IconButton ref={ref} label="Subtitles" aria-haspopup="menu" aria-expanded={open} aria-pressed={on} onClick={toggle}>
          {on ? <Captions size={20} /> : <CaptionsOff size={20} />}
        </IconButton>
      )}
    >
      {(close) => (
        <>
          <MenuItem
            checked={!on}
            onClick={() => {
              onSubtitle(null);
              close();
            }}
          >
            <span className="menu__label">Off</span>
          </MenuItem>
          {tracks.map((t, i) => (
            <MenuItem
              key={t.id}
              checked={t.selected}
              onClick={() => {
                onSubtitle(t.id);
                close();
              }}
            >
              <span className="menu__label">{trackLabel(t, i)}</span>
              <span className="menu__hint">{trackDetail(t)}</span>
            </MenuItem>
          ))}
          {tracks.length === 0 && (
            <div className="menu__note">This file has no subtitles, and none sit beside it.</div>
          )}
          {on && (
            <>
              <div className="menu__sep" />
              <div className="menu__row" role="group" aria-label="Subtitle timing">
                <span className="menu__label">Timing</span>
                <button type="button" className="icon-btn" aria-label="Show subtitles 0.1 seconds earlier" onClick={() => onDelay(-0.1)}>
                  <Minus size={16} />
                </button>
                <output className="menu__value num" aria-live="polite">
                  {describeDelay(delay)}
                </output>
                <button type="button" className="icon-btn" aria-label="Show subtitles 0.1 seconds later" onClick={() => onDelay(0.1)}>
                  <Plus size={16} />
                </button>
                <button type="button" className="btn btn--ghost btn--small" disabled={Math.abs(delay) < 0.005} onClick={() => onDelay(-delay)}>
                  Reset
                </button>
              </div>
            </>
          )}
        </>
      )}
    </Menu>
  );
}

export function AspectMenu({ aspect, onAspect, onOpenChange }: MenuProps & { aspect: string; onAspect: (aspect: string) => void }) {
  return (
    <Menu
      placement="up"
      onOpenChange={onOpenChange}
      trigger={({ open, toggle, ref }) => (
        <IconButton ref={ref} label="Picture shape" aria-haspopup="menu" aria-expanded={open} onClick={toggle}>
          <Proportions size={20} />
        </IconButton>
      )}
    >
      {(close) =>
        ASPECTS.map((a) => (
          <MenuItem
            key={a.value}
            checked={a.value === aspect}
            onClick={() => {
              onAspect(a.value);
              close();
            }}
          >
            <span className="menu__label">{a.label}</span>
          </MenuItem>
        ))
      }
    </Menu>
  );
}
