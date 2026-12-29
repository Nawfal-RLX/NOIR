import { memo, useEffect, useRef, useState, type ReactNode } from 'react';
import { ArrowLeft, Film, FileX, Keyboard, PlugZap, RotateCcw, TriangleAlert } from 'lucide-react';
import { Banner, Button, IconButton, ProgressBar } from '@/components/ui';
import { episodeLabel } from '@/services/format';
import type { EpisodeRef } from '@/types/api';
import { secondsLeft, type FailureKind, type PlayerShape } from './playerModel';
import type { StreamState } from './videoStream';

/** Title and what is playing, along the top. */
export const PlayerHeader = memo(function PlayerHeader({
  snap,
  onBack,
  onShortcuts,
  onHover,
  surface,
  surfaceNote,
  picture,
}: {
  snap: PlayerShape | null;
  onBack: () => void;
  onShortcuts: () => void;
  onHover: (over: boolean) => void;
  /** Set when there is no window for the picture; the note about it is part of the bar, under the title, however long the title is. */
  surface: 'headless' | 'none' | null;
  surfaceNote: string | null;
  /** Set when the page draws the picture and none is arriving. */
  picture: StreamState | null;
}) {
  const meta = [snap?.episodeLabel, snap?.episodeTitle].filter((m): m is string => Boolean(m));
  const hardware = snap?.hwdecCurrent && snap.hwdecCurrent !== 'no' ? snap.hwdecCurrent : null;
  return (
    <header className="player__top">
      <div className="player__row" onPointerEnter={() => onHover(true)} onPointerLeave={() => onHover(false)}>
        <IconButton label="Back" large onClick={onBack}>
          <ArrowLeft size={22} />
        </IconButton>
        <div className="player__title">
          <h1 className={snap?.mediaTitle ? 'title-face' : 'sr-only'}>{snap?.mediaTitle ?? 'Player'}</h1>
          {meta.length > 0 && (
            <div className="meta-row">
              {meta.map((m) => (
                <span key={m}>{m}</span>
              ))}
            </div>
          )}
        </div>
        <div className="player__tools">
          {hardware && (
            <span className="badge" title={`Decoding on the graphics hardware (${hardware})`}>
              {hardware}
            </span>
          )}
          <IconButton label="Keyboard shortcuts" onClick={onShortcuts}>
            <Keyboard size={20} />
          </IconButton>
        </div>
      </div>
      {surface && <SurfaceNote surface={surface} note={surfaceNote} />}
      {picture && <PictureNotice state={picture} />}
    </header>
  );
});

function Card({ icon, title, children, actions }: { icon: ReactNode; title: string; children?: ReactNode; actions: ReactNode }) {
  return (
    <div className="player__panel" role="alert">
      <div className="player__card">
        <div className="empty__icon">{icon}</div>
        <h2>{title}</h2>
        {children}
        <div className="player__actions">{actions}</div>
      </div>
    </div>
  );
}

/** Playback could not start, or stopped with an error. */
export function FailurePanel({
  kind,
  message,
  installHint,
  onRetry,
  onBack,
}: {
  kind: FailureKind;
  message: string;
  installHint: string | null;
  onRetry: () => void;
  onBack: () => void;
}) {
  const view =
    kind === 'unavailable'
      ? { icon: <PlugZap size={24} />, title: 'The video engine is not installed' }
      : kind === 'missing'
        ? { icon: <FileX size={24} />, title: 'This episode is not available' }
        : { icon: <TriangleAlert size={24} />, title: 'Playback could not start' };
  return (
    <Card
      icon={view.icon}
      title={view.title}
      actions={
        <>
          {kind !== 'missing' && (
            <Button variant="primary" icon={<RotateCcw size={16} />} onClick={onRetry}>
              {kind === 'unavailable' ? 'Check again' : 'Try again'}
            </Button>
          )}
          <Button onClick={onBack}>Go back</Button>
        </>
      }
    >
      <p className="muted">{message}</p>
      {kind === 'unavailable' && (
        <p className="muted">NOIR plays everything through libmpv. It is a system library, not part of NOIR, so it has to be installed once.</p>
      )}
      {installHint && <code className="player__code">{installHint}</code>}
    </Card>
  );
}

/** The last episode (or a film) came to its end. */
export function FinishedPanel({ onReplay, onBack }: { onReplay: () => void; onBack: () => void }) {
  return (
    <Card
      icon={<Film size={24} />}
      title="That was the last one"
      actions={
        <>
          <Button variant="primary" icon={<RotateCcw size={16} />} onClick={onReplay}>
            Watch again
          </Button>
          <Button onClick={onBack}>Back to details</Button>
        </>
      }
    >
      <p className="muted">There is nothing queued after this in your library.</p>
    </Card>
  );
}

/**
 * What comes next: the next episode, with a countdown when autoplay is on (`seconds` is `null`
 * once it was cancelled or when autoplay is off).
 */
export function UpNext({
  next,
  seconds,
  onPlay,
  onCancel,
  onBack,
}: {
  next: EpisodeRef;
  seconds: number | null;
  onPlay: () => void;
  onCancel: () => void;
  onBack: () => void;
}) {
  const [left, setLeft] = useState(seconds ?? 0);
  const fired = useRef(false);
  const play = useRef(onPlay);
  play.current = onPlay;

  useEffect(() => {
    fired.current = false;
    if (seconds == null) return;
    const endsAt = Date.now() + seconds * 1000;
    const tick = () => {
      const remaining = secondsLeft(endsAt, Date.now());
      setLeft(remaining);
      if (remaining <= 0 && !fired.current) {
        fired.current = true;
        play.current();
      }
    };
    tick();
    const id = window.setInterval(tick, 200);
    return () => window.clearInterval(id);
  }, [seconds, next.episodeId]);

  const label = episodeLabel(next.season, next.number);
  return (
    <aside className="upnext" aria-label="Up next">
      <div className="upnext__kicker">Up next</div>
      <div className="upnext__title">
        <span className="num">{label}</span>
        {next.title && <span className="truncate">{next.title}</span>}
      </div>
      {seconds != null && (
        <>
          <p className="muted" aria-live="polite">
            Starting in {left} {left === 1 ? 'second' : 'seconds'}
          </p>
          <ProgressBar value={seconds - left} max={Math.max(1, seconds)} label="Time until the next episode starts" />
        </>
      )}
      <div className="upnext__actions">
        <Button variant="primary" onClick={onPlay}>
          Play now
        </Button>
        {seconds != null ? (
          <Button variant="ghost" onClick={onCancel}>
            Cancel
          </Button>
        ) : (
          <Button variant="ghost" onClick={onBack}>
            Back to details
          </Button>
        )}
      </div>
    </aside>
  );
}

/**
 * "Resumed at 12:03", with a way back to the start. It only shows; the page decides how long it
 * stays (see `RESUME_NOTICE_MS`), so that drawing the screen again cannot keep it up.
 */
export function ResumeChip({ at, onStartOver }: { at: string; onStartOver: () => void }) {
  return (
    <div className="resume-chip" role="status">
      <span>Resumed at {at}</span>
      <button type="button" onClick={onStartOver}>
        Start over
      </button>
    </div>
  );
}

/**
 * Said when the sound plays and the controls work but the picture is not arriving at the page that
 * paints it. The reason is whatever the page could tell; the same words are written to NOIR's log.
 */
export function PictureNotice({ state }: { state: StreamState }) {
  const why =
    state.error ??
    (state.phase === 'waiting'
      ? 'The player has not produced a picture yet.'
      : 'No picture has arrived from the player.');
  return (
    <div className="player__notice">
      <Banner tone="warn" title="The picture is not reaching the player window">
        {`${why} The sound and the controls still work. Details are in NOIR's log file.`}
      </Banner>
    </div>
  );
}

/** Said when there is no window for the picture (the engine runs without one). */
export function SurfaceNote({ surface, note }: { surface: 'headless' | 'none'; note: string | null }) {
  return (
    <div className="player__notice">
      <Banner
        tone="warn"
        title={surface === 'headless' ? 'This engine runs without a video window' : 'There is no video window'}
      >
        {note ??
          'Playback, position and watch history are real, but nothing is drawn: the picture needs the NOIR desktop application.'}
      </Banner>
    </div>
  );
}
