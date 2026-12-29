import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useLocation, useNavigate, useParams } from 'react-router-dom';
import { Captions, CaptionsOff, Gauge, Pause, Play, Proportions, Volume2, VolumeX } from 'lucide-react';
import { Spinner } from '@/components/ui';
import { useOverlays } from '@/app/overlays';
import { useSettings } from '@/app/settings';
import { useToasts } from '@/app/toasts';
import { usePlayerStatus } from '@/hooks/queries';
import { api } from '@/services/api';
import { formatClock } from '@/services/format';
import { player } from '@/services/live';
import { useStoreValue } from '@/services/store';
import { transport } from '@/services/transport';
import type { EpisodeRef, PlayerCommand, PlayerEnded } from '@/types/api';
import { FailurePanel, FinishedPanel, PlayerHeader, ResumeChip, UpNext } from './Panels';
import { Transport, type TransportActions } from './Transport';
import { VideoCanvas } from './VideoCanvas';
import type { StreamState } from './videoStream';
import {
  clamp,
  describeAspect,
  describeDelay,
  describeSeek,
  describeSpeed,
  describeSubtitle,
  describeVolume,
  nextSubtitle,
  RESUME_NOTICE_MS,
  seekStep,
  shapeOf,
  stepSpeed,
  stepVolume,
  trackLabel,
} from './playerModel';
import { useChrome, useAfter, useExpiry, useFullscreen, useOsd } from './usePlayerUi';
import { usePlayerKeys, type KeyActions } from './usePlayerKeys';
import { sendCommand, usePlayerSession } from './usePlayerSession';
import { useScreenshot } from './useScreenshot';

/** A click on the picture waits this long to see whether it is the first half of a double click. */
const CLICK_DELAY_MS = 230;
const WHEEL_EVERY_MS = 70;
/** How long what the person just asked for is trusted over the engine's older answer. */
const ASKED_FOR_MS = 500;
/** A film that has played this long without a picture on a page that draws it gets a notice (and a log line). */
const NO_PICTURE_MS = 5000;

/**
 * The player screen. libmpv draws the film. On Linux it draws into a native surface behind the page,
 * and this screen is transparent where the picture is; on Windows libmpv's frames come to the page
 * (`VideoCanvas`) and are painted on a canvas under the controls. Either way this screen carries
 * every control on top of the picture.
 */
export function PlayerPage() {
  const episodeId = Number(useParams().episodeId);
  const navigate = useNavigate();
  const location = useLocation();
  const { settings } = useSettings();
  const overlays = useOverlays();
  const toasts = useToasts();
  const status = usePlayerStatus();
  const { failure, retry } = usePlayerSession(episodeId);

  // What the screen follows is the player's state without its position, which changes four times a
  // second: the screen itself stays as it is while the film plays, and the timeline (see
  // `Transport`) reads the position on its own. The store may still hold the previous film for a
  // moment, which is not ours.
  const snap = useStoreValue(player, (s) => shapeOf(s, episodeId));
  const snapRef = useRef(snap);
  snapRef.current = snap;

  const [ended, setEnded] = useState<PlayerEnded | null>(null);
  const [autoplayCancelled, setAutoplayCancelled] = useState(false);
  const [resumeAt, setResumeAt] = useState<number | null>(null);
  const [overBars, setOverBars] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const openMenus = useRef(new Set<string>());

  const fullscreen = useFullscreen();
  const osd = useOsd();

  const playing = snap?.state === 'playing';
  const surface = status.data?.surface ?? null;
  const native = surface === 'native';
  // on a page that paints the picture itself: where the pictures come from
  const stream = surface === 'stream' ? (status.data?.stream ?? null) : null;
  const [picture, setPicture] = useState<StreamState | null>(null);
  const stopped = snap?.state === 'error' ? (snap.error ?? 'Playback stopped unexpectedly.') : null;
  const problem = failure ?? (stopped ? { kind: 'other' as const, message: stopped } : null);
  const chrome = useChrome(!playing || menuOpen || overBars || problem != null || ended != null);
  const idle = playing && !chrome.shown;
  const busy = useAfter(problem == null && ended == null && (snap == null || snap.state === 'loading' || snap.buffering), 350);
  // sound and controls work but no picture arrives: say so (and write it to the log) instead of a silent black screen
  const noPicture = useAfter(stream != null && playing && picture?.phase !== 'live', NO_PICTURE_MS);
  const reportedPicture = useRef('');
  useEffect(() => {
    if (!stream || !picture || picture.phase === 'connecting') return;
    const key = `${picture.phase}|${noPicture}|${picture.error ?? ''}|${picture.scale}`;
    if (reportedPicture.current === key) return;
    reportedPicture.current = key;
    api
      .reportPicture({
        phase: picture.phase,
        error: picture.error,
        pictures: picture.pictures,
        width: picture.width,
        height: picture.height,
        renderer: picture.renderer,
        noPictureSeconds: noPicture ? NO_PICTURE_MS / 1000 : 0,
        scale: picture.scale,
        skipped: picture.skipped,
      })
      .catch(() => undefined);
  }, [stream, picture, noPicture]);

  // the page is see-through only while there is a native surface behind it to see
  useEffect(() => {
    if (!native) return;
    const root = document.documentElement;
    root.classList.add('is-playing');
    return () => root.classList.remove('is-playing');
  }, [native]);

  // a new film starts from a clean slate
  useEffect(() => {
    setEnded(null);
    setAutoplayCancelled(false);
    setResumeAt(null);
  }, [episodeId]);

  useEffect(() => {
    const id = Number.isInteger(episodeId) ? episodeId : null;
    return transport.on('player-ended', (ev) => {
      if (ev.episodeId === id) setEnded(ev);
    });
  }, [episodeId]);

  const resumedFrom = snap?.resumedFrom ?? null;
  useEffect(() => {
    if (resumedFrom != null && resumedFrom > 0) setResumeAt(resumedFrom);
  }, [resumedFrom, snap?.episodeId]);
  // "Resumed at ..." is a note, not a state: it goes about three seconds after it came, whatever
  // the screen does meanwhile (the player pauses, the controls come and go ...)
  useExpiry(resumeAt, RESUME_NOTICE_MS, () => setResumeAt(null));

  const toastsRef = useRef(toasts);
  toastsRef.current = toasts;
  const send = useCallback((command: PlayerCommand) => {
    void sendCommand(command).then((refused) => {
      if (refused) toastsRef.current.push({ tone: 'error', title: 'The player did not accept that', body: refused, durationMs: 4000 });
    });
  }, []);

  const onMenu = useCallback((name: string, open: boolean) => {
    if (open) openMenus.current.add(name);
    else openMenus.current.delete(name);
    setMenuOpen(openMenus.current.size > 0);
  }, []);

  const goTo = useCallback(
    (ref: EpisodeRef | null) => {
      if (ref) navigate(`/watch/${ref.episodeId}`, { replace: true });
    },
    [navigate],
  );

  const mediaId = snap?.mediaId ?? ended?.mediaId ?? null;
  const goBack = useCallback(() => {
    // back to wherever the person came from; straight into this screen (a reload) it is the details
    if (location.key !== 'default') navigate(-1);
    else navigate(mediaId ? `/media/${mediaId}` : '/', { replace: true });
  }, [location.key, mediaId, navigate]);

  const replay = useCallback(() => {
    setEnded(null);
    setAutoplayCancelled(false);
    retry();
  }, [retry]);

  const wheelAt = useRef(0);
  const clickTimer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(clickTimer.current), []);

  const settingsRef = useRef(settings.player);
  settingsRef.current = settings.player;

  // what was just asked for counts until the engine has answered: keys pressed in quick
  // succession (or held down) must build on each other, not on the answer that is still coming
  const asked = useRef<{ volume?: [number, number]; speed?: [number, number] }>({});

  /** Everything the person can do to the playing film, by keyboard, mouse or button. */
  const act = useMemo(() => {
    const cur = () => snapRef.current;
    const lately = (key: 'volume' | 'speed', answered: number) => {
      const asking = asked.current[key];
      return asking && performance.now() - asking[1] < ASKED_FOR_MS ? asking[0] : answered;
    };
    const shape = {
      toggle() {
        const s = cur();
        if (!s || s.state === 'loading') return;
        if (s.state === 'ended' || s.state === 'idle') return replay();
        const pausing = s.state === 'playing';
        osd.show(pausing ? 'Paused' : 'Playing', pausing ? <Pause size={18} /> : <Play size={18} />);
        send({ type: 'toggle' });
      },
      seekTo(seconds: number) {
        send({ type: 'seekAbsolute', seconds: Math.max(0, seconds) });
      },
      skip(seconds: number) {
        if (!cur()?.seekable) return;
        osd.show(describeSeek(seconds));
        send({ type: 'seekRelative', seconds });
      },
      seekPercent(percent: number) {
        const s = cur();
        if (!s?.seekable || !s.duration) return;
        osd.show(`${percent}%  ${formatClock((s.duration * percent) / 100)}`);
        send({ type: 'seekPercent', percent });
      },
      volumeTo(volume: number) {
        const s = cur();
        const v = clamp(volume, 0, 130);
        asked.current.volume = [v, performance.now()];
        if (s?.muted && v > 0) send({ type: 'setMuted', muted: false });
        send({ type: 'setVolume', volume: v });
      },
      volumeStep(direction: 1 | -1) {
        const s = cur();
        if (!s) return;
        const v = stepVolume(s.muted ? 0 : lately('volume', s.volume), direction);
        shape.volumeTo(v);
        osd.show(describeVolume(v, false), v > 0 ? <Volume2 size={18} /> : <VolumeX size={18} />);
      },
      mute() {
        const s = cur();
        if (!s) return;
        osd.show(describeVolume(s.volume, !s.muted), s.muted ? <Volume2 size={18} /> : <VolumeX size={18} />);
        send({ type: 'setMuted', muted: !s.muted });
      },
      speedTo(speed: number) {
        asked.current.speed = [speed, performance.now()];
        osd.show(`Speed ${describeSpeed(speed)}`, <Gauge size={18} />);
        send({ type: 'setSpeed', speed });
      },
      speedStep(direction: 1 | -1) {
        const s = cur();
        if (s) shape.speedTo(stepSpeed(lately('speed', s.speed), direction));
      },
      audio(id: number) {
        const s = cur();
        const at = s?.audioTracks.findIndex((t) => t.id === id) ?? -1;
        const track = s?.audioTracks[at];
        if (track) osd.show(`Audio: ${trackLabel(track, at)}`);
        send({ type: 'setAudio', id });
      },
      subtitle(id: number | null) {
        const s = cur();
        osd.show(describeSubtitle(s?.subtitleTracks ?? [], id), id == null ? <CaptionsOff size={18} /> : <Captions size={18} />);
        send({ type: 'setSubtitle', id });
      },
      nextSubtitle() {
        const s = cur();
        if (s) shape.subtitle(nextSubtitle(s.subtitleTracks));
      },
      subtitleDelay(delta: number) {
        const s = cur();
        osd.show(`Subtitles ${describeDelay((s?.subtitleDelay ?? 0) + delta)}`, <Captions size={18} />);
        send({ type: 'subtitleDelay', seconds: delta });
      },
      aspect(aspect: string) {
        osd.show(`Shape: ${describeAspect(aspect)}`, <Proportions size={18} />);
        send({ type: 'setAspect', aspect });
      },
      frameStep() {
        if (!cur()) return;
        osd.show('Next frame');
        send({ type: 'frameStep' });
      },
    };
    return shape;
  }, [osd, send, replay]);

  const nextRef = useRef(snap?.next ?? null);
  nextRef.current = snap?.next ?? null;
  const previousRef = useRef(snap?.previous ?? null);
  previousRef.current = snap?.previous ?? null;

  // a picture can be taken while a film is showing (playing or paused), and not while a notice has taken its place
  const canTake = useRef(false);
  canTake.current = (snap?.state === 'playing' || snap?.state === 'paused') && problem == null && ended == null;
  const screenshot = useScreenshot(() => canTake.current);

  const keys: KeyActions = {
    toggle: act.toggle,
    seek: act.skip,
    seekStep: (long) => seekStep(long, settingsRef.current),
    seekPercent: act.seekPercent,
    volume: act.volumeStep,
    mute: act.mute,
    fullscreen: () => void fullscreen.toggle(),
    subtitles: act.nextSubtitle,
    next: () => goTo(nextRef.current),
    previous: () => goTo(previousRef.current),
    speed: act.speedStep,
    frameStep: act.frameStep,
    screenshot: screenshot.take,
    shortcuts: overlays.showShortcuts,
    escape: () => (fullscreen.on ? void fullscreen.set(false) : goBack()),
    wake: chrome.wake,
  };
  usePlayerKeys(keys, true, settings.screenshot.shortcut);

  // stable for as long as the film plays, so that the controls are not asked to render for nothing
  const toggleFullscreen = fullscreen.toggle;
  const actions: TransportActions = useMemo(
    () => ({
      toggle: act.toggle,
      seekTo: act.seekTo,
      skip: act.skip,
      next: () => goTo(nextRef.current),
      previous: () => goTo(previousRef.current),
      volume: act.volumeTo,
      mute: act.mute,
      speed: act.speedTo,
      audio: act.audio,
      subtitle: act.subtitle,
      subtitleDelay: act.subtitleDelay,
      aspect: act.aspect,
      fullscreen: () => void toggleFullscreen(),
    }),
    [act, goTo, toggleFullscreen],
  );

  const onStageClick = () => {
    window.clearTimeout(clickTimer.current);
    clickTimer.current = window.setTimeout(act.toggle, CLICK_DELAY_MS);
  };
  const onStageDoubleClick = () => {
    window.clearTimeout(clickTimer.current);
    void fullscreen.toggle();
  };
  const onWheel = (e: React.WheelEvent) => {
    const now = performance.now();
    if (now - wheelAt.current < WHEEL_EVERY_MS || e.deltaY === 0) return;
    wheelAt.current = now;
    act.volumeStep(e.deltaY < 0 ? 1 : -1);
    chrome.wake();
  };

  const next = ended?.next ?? null;
  const autoplaySeconds = next && settings.player.autoplayNext && !autoplayCancelled ? settings.player.autoplayCountdownSeconds : null;

  return (
    <main
      className={`player${idle ? ' player--idle' : ''}${chrome.shown ? '' : ' player--bare'}`}
      data-surface={surface ?? 'unknown'}
      data-capturing={screenshot.active ? 'true' : undefined}
      aria-label="Player"
      onPointerMove={chrome.wake}
      onPointerDown={chrome.wake}
    >
      {stream && <VideoCanvas address={stream} onState={setPicture} />}
      <div
        className="player__stage"
        onClick={onStageClick}
        onDoubleClick={onStageDoubleClick}
        onWheel={onWheel}
        onContextMenu={(e) => e.preventDefault()}
      />
      <div className="player__scrim player__scrim--top" aria-hidden="true" />
      <div className="player__scrim player__scrim--bottom" aria-hidden="true" />

      <PlayerHeader
        snap={snap}
        onBack={goBack}
        onShortcuts={overlays.showShortcuts}
        onHover={setOverBars}
        surface={
          !problem && status.data && (status.data.surface === 'headless' || status.data.surface === 'none')
            ? status.data.surface
            : null
        }
        surfaceNote={status.data?.surfaceNote ?? null}
        picture={stream && !problem && (noPicture || picture?.phase === 'failed') ? picture : null}
      />

      {busy && (
        <div className="player__busy" role="status" aria-label="Opening the film">
          <Spinner large />
        </div>
      )}

      <div className="osd-live" aria-live="polite">
        {osd.message && (
          <div key={osd.message.id} className="osd">
            {osd.message.icon}
            <span>{osd.message.text}</span>
          </div>
        )}
      </div>

      {resumeAt != null && !problem && (
        <ResumeChip
          at={formatClock(resumeAt)}
          onStartOver={() => {
            setResumeAt(null);
            act.seekTo(0);
          }}
        />
      )}

      {problem && (
        <FailurePanel
          kind={problem.kind}
          message={problem.message}
          installHint={status.data?.installHint ?? null}
          onRetry={() => {
            void status.refetch();
            retry();
          }}
          onBack={goBack}
        />
      )}

      {!problem && ended && (next ? (
        <UpNext
          next={next}
          seconds={autoplaySeconds}
          onPlay={() => goTo(next)}
          onCancel={() => setAutoplayCancelled(true)}
          onBack={goBack}
        />
      ) : (
        <FinishedPanel onReplay={replay} onBack={goBack} />
      ))}

      {snap && snap.state !== 'idle' && !problem && (
        <Transport
          live={chrome.shown}
          fullscreen={fullscreen.on}
          skipSeconds={settings.player.seekStepSeconds}
          actions={actions}
          onMenu={onMenu}
          onHover={setOverBars}
        />
      )}
    </main>
  );
}
