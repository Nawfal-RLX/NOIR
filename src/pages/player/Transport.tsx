import { memo } from 'react';
import { Maximize, Minimize, Pause, Play, RotateCcw, RotateCw, SkipBack, SkipForward } from 'lucide-react';
import { IconButton, Spinner } from '@/components/ui';
import { episodeLabel, formatClock } from '@/services/format';
import { player } from '@/services/live';
import { useStoreValue } from '@/services/store';
import type { EpisodeRef, PlayerSnapshot } from '@/types/api';
import { SeekBar } from './SeekBar';
import { AspectMenu, AudioMenu, SpeedMenu, SubtitleMenu } from './TrackMenus';
import { VolumeControl } from './Volume';
import { remainingLabel } from './playerModel';

export interface TransportActions {
  toggle: () => void;
  /** Absolute position, in seconds. */
  seekTo: (seconds: number) => void;
  skip: (seconds: number) => void;
  next: () => void;
  previous: () => void;
  volume: (volume: number) => void;
  mute: () => void;
  speed: (speed: number) => void;
  audio: (id: number) => void;
  subtitle: (id: number | null) => void;
  subtitleDelay: (delta: number) => void;
  aspect: (aspect: string) => void;
  fullscreen: () => void;
}

const describe = (ref: EpisodeRef | null, fallback: string) => (ref ? `${fallback}, ${episodeLabel(ref.season, ref.number)}` : fallback);

/** What the timeline shows. It is the one part of the controls that changes four times a second. */
const selectTimeline = (s: PlayerSnapshot | null) =>
  s && { position: s.position, duration: s.duration, speed: s.speed, playing: s.state === 'playing', seekable: s.seekable };

/** What the buttons show: everything but the position, so they stay as they are while the film plays. */
const selectButtons = (s: PlayerSnapshot | null) =>
  s && {
    state: s.state,
    volume: s.volume,
    muted: s.muted,
    speed: s.speed,
    seekable: s.seekable,
    videoAspect: s.videoAspect,
    subtitleDelay: s.subtitleDelay,
    audioTracks: s.audioTracks,
    subtitleTracks: s.subtitleTracks,
    hasNext: s.hasNext,
    hasPrevious: s.hasPrevious,
    next: s.next,
    previous: s.previous,
  };

/**
 * The bar along the bottom: where we are in the film, and everything that changes how it plays.
 *
 * It reads the player's state itself, in two parts that change independently: the [`Timeline`]
 * follows the position, the [`Buttons`] only change when something about the playback does. Neither
 * re-renders for the other's sake, and this component, whose props are all stable, does not render
 * at all while the film plays.
 */
export const Transport = memo(function Transport({
  live,
  fullscreen,
  skipSeconds,
  actions,
  onMenu,
  onHover,
}: {
  /** The controls are on screen. */
  live: boolean;
  fullscreen: boolean;
  skipSeconds: number;
  actions: TransportActions;
  /** A menu of the bar opened or closed. */
  onMenu: (name: string, open: boolean) => void;
  /** The pointer entered or left the bar. */
  onHover: (over: boolean) => void;
}) {
  return (
    <footer className="player__bottom">
      <Timeline live={live} onSeek={actions.seekTo} onHover={onHover} />
      <Buttons fullscreen={fullscreen} skipSeconds={skipSeconds} actions={actions} onMenu={onMenu} onHover={onHover} />
    </footer>
  );
});

const Timeline = memo(function Timeline({
  live,
  onSeek,
  onHover,
}: {
  live: boolean;
  onSeek: (seconds: number) => void;
  onHover: (over: boolean) => void;
}) {
  const t = useStoreValue(player, selectTimeline);
  if (!t) return null;
  const left = remainingLabel(t.position, t.duration, formatClock);
  return (
    <div className="player__row player__timeline" onPointerEnter={() => onHover(true)} onPointerLeave={() => onHover(false)}>
      <span className="player__time num">{formatClock(t.position)}</span>
      <SeekBar
        position={t.position}
        duration={t.duration}
        speed={t.speed}
        playing={t.playing}
        live={live}
        seekable={t.seekable}
        onSeek={onSeek}
      />
      <span className="player__time num" title="Time left">
        {left || '--:--'}
      </span>
    </div>
  );
});

const Buttons = memo(function Buttons({
  fullscreen,
  skipSeconds,
  actions,
  onMenu,
  onHover,
}: {
  fullscreen: boolean;
  skipSeconds: number;
  actions: TransportActions;
  onMenu: (name: string, open: boolean) => void;
  onHover: (over: boolean) => void;
}) {
  const b = useStoreValue(player, selectButtons);
  if (!b) return null;
  const playing = b.state === 'playing';
  const loading = b.state === 'loading';
  return (
    <div className="player__row player__transport" onPointerEnter={() => onHover(true)} onPointerLeave={() => onHover(false)}>
      <div className="player__group">
        <IconButton label={describe(b.previous, 'Previous episode')} disabled={!b.hasPrevious} onClick={actions.previous}>
          <SkipBack size={20} />
        </IconButton>
        <IconButton className="skip" label={`Back ${skipSeconds} seconds`} disabled={!b.seekable} onClick={() => actions.skip(-skipSeconds)}>
          <RotateCcw size={20} />
          <span className="skip__n" aria-hidden="true">
            {skipSeconds}
          </span>
        </IconButton>
        <IconButton
          solid
          round
          large
          className="player__play"
          label={playing ? 'Pause' : 'Play'}
          disabled={loading}
          onClick={actions.toggle}
        >
          {loading ? <Spinner /> : playing ? <Pause size={22} fill="currentColor" /> : <Play size={22} fill="currentColor" />}
        </IconButton>
        <IconButton className="skip" label={`Forward ${skipSeconds} seconds`} disabled={!b.seekable} onClick={() => actions.skip(skipSeconds)}>
          <RotateCw size={20} />
          <span className="skip__n" aria-hidden="true">
            {skipSeconds}
          </span>
        </IconButton>
        <IconButton label={describe(b.next, 'Next episode')} disabled={!b.hasNext} onClick={actions.next}>
          <SkipForward size={20} />
        </IconButton>
        <VolumeControl volume={b.volume} muted={b.muted} onVolume={actions.volume} onMute={actions.mute} />
      </div>
      <div className="player__group">
        <SpeedMenu speed={b.speed} onSpeed={actions.speed} onOpenChange={(o) => onMenu('speed', o)} />
        <AudioMenu tracks={b.audioTracks} onAudio={actions.audio} onOpenChange={(o) => onMenu('audio', o)} />
        <SubtitleMenu
          tracks={b.subtitleTracks}
          delay={b.subtitleDelay}
          onSubtitle={actions.subtitle}
          onDelay={actions.subtitleDelay}
          onOpenChange={(o) => onMenu('subtitles', o)}
        />
        <AspectMenu aspect={b.videoAspect} onAspect={actions.aspect} onOpenChange={(o) => onMenu('aspect', o)} />
        <IconButton label={fullscreen ? 'Leave full screen' : 'Full screen'} onClick={actions.fullscreen}>
          {fullscreen ? <Minimize size={20} /> : <Maximize size={20} />}
        </IconButton>
      </div>
    </div>
  );
});
