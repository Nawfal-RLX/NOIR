import { describe, expect, it } from 'vitest';
import type { PlayerSnapshot, TrackDto } from '@/types/api';
import {
  classifyFailure,
  clamp,
  describeAspect,
  describeDelay,
  describeSeek,
  describeSpeed,
  describeSubtitle,
  describeVolume,
  fillStep,
  isLive,
  languageName,
  msPerStep,
  nextSubtitle,
  percentOf,
  remainingLabel,
  RESUME_NOTICE_MS,
  secondsLeft,
  seekStep,
  shapeOf,
  stepSpeed,
  stepVolume,
  timeAtPointer,
  trackDetail,
  trackLabel,
} from '@/pages/player/playerModel';
import { formatClock } from '@/services/format';

const track = (over: Partial<TrackDto> = {}): TrackDto => ({
  id: 1,
  title: null,
  lang: null,
  codec: null,
  default: false,
  external: false,
  selected: false,
  ...over,
});

describe('speeds', () => {
  it('steps through the list and stops at both ends', () => {
    expect(stepSpeed(1, 1)).toBe(1.25);
    expect(stepSpeed(1, -1)).toBe(0.75);
    expect(stepSpeed(4, 1)).toBe(4);
    expect(stepSpeed(0.5, -1)).toBe(0.5);
  });
  it('steps from a speed that is not in the list', () => {
    expect(stepSpeed(1.1, 1)).toBe(1.25);
    expect(stepSpeed(1.1, -1)).toBe(1);
  });
  it('writes speeds the way people say them', () => {
    expect(describeSpeed(1)).toBe('1×');
    expect(describeSpeed(1.5)).toBe('1.5×');
    expect(describeSpeed(0.75)).toBe('0.75×');
    expect(describeSpeed(1.25)).toBe('1.25×');
  });
});

describe('track names', () => {
  it('names a language and shows an unknown code rather than hiding it', () => {
    expect(languageName('eng')).toBe('English');
    expect(languageName('jpn')).toBe('Japanese');
    expect(languageName('zzzz')).toBe('ZZZZ');
    expect(languageName('und')).toBeNull();
    expect(languageName(null)).toBeNull();
  });
  it('labels a track by language and title, or by its place', () => {
    expect(trackLabel(track({ lang: 'eng' }), 0)).toBe('English');
    expect(trackLabel(track({ lang: 'eng', title: 'Commentary' }), 1)).toBe('English, Commentary');
    expect(trackLabel(track({ lang: 'eng', title: 'English' }), 0)).toBe('English');
    expect(trackLabel(track({ title: 'Forced' }), 0)).toBe('Forced');
    expect(trackLabel(track(), 2)).toBe('Track 3');
  });
  it('details the codec and where it comes from', () => {
    expect(trackDetail(track({ codec: 'aac', default: true }))).toBe('AAC, Default');
    expect(trackDetail(track({ codec: 'subrip', external: true }))).toBe('SUBRIP, Separate file');
    expect(trackDetail(track())).toBe('');
  });
});

describe('subtitles on C', () => {
  const tracks = [track({ id: 3 }), track({ id: 5 })];
  it('goes off, first, second, off', () => {
    expect(nextSubtitle(tracks)).toBe(3);
    expect(nextSubtitle([track({ id: 3, selected: true }), track({ id: 5 })])).toBe(5);
    expect(nextSubtitle([track({ id: 3 }), track({ id: 5, selected: true })])).toBeNull();
  });
  it('does nothing without subtitles', () => expect(nextSubtitle([])).toBeNull());
  it('says what it chose', () => {
    expect(describeSubtitle(tracks, null)).toBe('Subtitles off');
    expect(describeSubtitle([track({ id: 3, lang: 'eng' })], 3)).toBe('Subtitles: English');
    expect(describeSubtitle(tracks, 99)).toBe('Subtitles on');
  });
});

describe('seeking', () => {
  const p = { seekStepSeconds: 10, seekStepLongSeconds: 60 };
  it('uses the short or the long step from the settings', () => {
    expect(seekStep(false, p)).toBe(10);
    expect(seekStep(true, p)).toBe(60);
  });
  it('maps a pointer onto the bar', () => {
    expect(timeAtPointer(150, 100, 200, 400)).toBe(100);
    expect(timeAtPointer(0, 100, 200, 400)).toBe(0);
    expect(timeAtPointer(999, 100, 200, 400)).toBe(400);
    expect(timeAtPointer(150, 100, 200, null)).toBe(0);
    expect(timeAtPointer(150, 100, 0, 400)).toBe(0);
  });
  it('reports progress and what remains', () => {
    expect(percentOf(30, 120)).toBe(25);
    expect(percentOf(300, 120)).toBe(100);
    expect(percentOf(30, null)).toBe(0);
    expect(percentOf(Number.NaN, 100)).toBe(0);
    expect(remainingLabel(30, 120, formatClock)).toBe('-1:30');
    expect(remainingLabel(200, 120, formatClock)).toBe('-0:00');
    expect(remainingLabel(30, null, formatClock)).toBe('');
  });
  it('clamps', () => {
    expect(clamp(5, 0, 3)).toBe(3);
    expect(clamp(-1, 0, 3)).toBe(0);
  });
});

describe('failures', () => {
  it('tells a missing libmpv from a missing episode from anything else', () => {
    expect(classifyFailure({ code: 'mpv_unavailable', message: 'libmpv is not available: x' }).kind).toBe('unavailable');
    expect(classifyFailure({ code: 'not_found', message: 'episode was not found' })).toEqual({
      kind: 'missing',
      message: 'This episode is not in the library any more.',
    });
    const other = classifyFailure(Object.assign(new Error('The file is gone.'), { code: 'playback' }));
    expect(other).toEqual({ kind: 'other', message: 'The file is gone.' });
    expect(classifyFailure('weird').kind).toBe('other');
  });
});

describe('autoplay countdown', () => {
  it('counts whole seconds down and never goes negative', () => {
    expect(secondsLeft(10_000, 0)).toBe(10);
    expect(secondsLeft(10_000, 9_001)).toBe(1);
    expect(secondsLeft(10_000, 10_000)).toBe(0);
    expect(secondsLeft(10_000, 12_000)).toBe(0);
  });
});

describe('what the screen says after a key', () => {
  it('moves the volume to the next multiple of five, within 0 and 130', () => {
    expect(stepVolume(50, 1)).toBe(55);
    expect(stepVolume(50, -1)).toBe(45);
    expect(stepVolume(52, 1)).toBe(55);
    expect(stepVolume(52, -1)).toBe(50);
    expect(stepVolume(0, -1)).toBe(0);
    expect(stepVolume(130, 1)).toBe(130);
    expect(stepVolume(127, 1)).toBe(130);
  });

  it('names the volume, or says it is muted', () => {
    expect(describeVolume(64.6, false)).toBe('Volume 65%');
    expect(describeVolume(80, true)).toBe('Muted');
    expect(describeVolume(0, false)).toBe('Muted');
  });

  it('writes a jump the way a person would', () => {
    expect(describeSeek(10)).toBe('+10 s');
    expect(describeSeek(-5)).toBe('\u22125 s');
    expect(describeSeek(60)).toBe('+1 min');
    expect(describeSeek(-120)).toBe('\u22122 min');
    expect(describeSeek(90)).toBe('+90 s');
  });

  it('writes the subtitle timing without floating point noise', () => {
    expect(describeDelay(0)).toBe('0 s');
    expect(describeDelay(0.1 + 0.2)).toBe('+0.3 s');
    expect(describeDelay(-0.25)).toBe('\u22120.25 s');
    expect(describeDelay(0.001)).toBe('0 s');
  });

  it('names picture shapes, and shows an unknown one as it is', () => {
    expect(describeAspect('auto')).toBe('Original shape');
    expect(describeAspect('fill')).toBe('Fill the window');
    expect(describeAspect('2.35:1')).toBe('2.35:1');
  });

  it('knows when a film is open', () => {
    expect(isLive('loading')).toBe(true);
    expect(isLive('playing')).toBe(true);
    expect(isLive('paused')).toBe(true);
    expect(isLive('ended')).toBe(false);
    expect(isLive('error')).toBe(false);
    expect(isLive(null)).toBe(false);
  });
});

describe('the seek bar fill', () => {
  it('moves in whole pixels of the bar', () => {
    // a 24 minute film on a 1200 px bar: one pixel is 1.2 s
    const at = (seconds: number) => fillStep(seconds, 1440, 1200).step;
    expect(at(0)).toBe(0);
    expect(at(0.5)).toBe(0);
    expect(at(0.7)).toBe(1);
    expect(at(60)).toBe(50);
    expect(at(1440)).toBe(1200);
    expect(fillStep(720, 1440, 1200).percent).toBe(50);
  });

  it('stays put while the position moves by less than a pixel, which is what keeps the page still', () => {
    // a pixel is 1.2 s here: a whole second of film inside one step is a second of no page writes
    const steps = new Set<number>();
    for (let t = 100.3; t < 101.3; t += 0.016) steps.add(fillStep(t, 1440, 1200).step);
    expect(steps.size).toBe(1);
    expect(fillStep(101.5, 1440, 1200).step).not.toBe(fillStep(100.3, 1440, 1200).step);
  });

  it('is clamped to the bar, and empty while the length is unknown', () => {
    expect(fillStep(-5, 100, 800).step).toBe(0);
    expect(fillStep(500, 100, 800).step).toBe(800);
    expect(fillStep(30, null, 800)).toEqual({ step: 0, steps: 800, percent: 0 });
    expect(fillStep(Number.NaN, 100, 800).step).toBe(0);
  });

  it('falls back to a thousand steps until the width is known', () => {
    expect(fillStep(50, 100, 0)).toEqual({ step: 500, steps: 1000, percent: 50 });
  });

  it('knows how long a pixel takes at the current speed', () => {
    expect(msPerStep(1440, 1200, 1)).toBeCloseTo(1200);
    expect(msPerStep(1440, 1200, 2)).toBeCloseTo(600);
    expect(msPerStep(null, 1200, 1)).toBe(Infinity);
    expect(msPerStep(1440, 0, 1)).toBe(Infinity);
    expect(msPerStep(1440, 1200, 0)).toBe(Infinity);
  });
});

describe('what the player screen follows', () => {
  const snapshot = (over: Partial<PlayerSnapshot> = {}): PlayerSnapshot => ({
    state: 'playing',
    episodeId: 7,
    mediaId: 1,
    mediaTitle: 'A film',
    episodeLabel: null,
    episodeTitle: null,
    fileName: 'a.mkv',
    position: 12.5,
    duration: 100,
    volume: 100,
    muted: false,
    speed: 1,
    buffering: false,
    seekable: true,
    videoAspect: 'auto',
    hwdecCurrent: null,
    subtitleDelay: 0,
    audioTracks: [],
    subtitleTracks: [],
    hasNext: false,
    hasPrevious: false,
    next: null,
    previous: null,
    error: null,
    resumedFrom: null,
    ...over,
  });

  it('leaves the position out', () => {
    const shape = shapeOf(snapshot(), 7);
    expect(shape).not.toBeNull();
    expect(shape).not.toHaveProperty('position');
    expect(shape?.mediaTitle).toBe('A film');
  });

  it('is the same data for two positions of the same film', () => {
    expect(shapeOf(snapshot({ position: 1 }), 7)).toEqual(shapeOf(snapshot({ position: 99 }), 7));
  });

  it('belongs to one episode: the film before, or nothing, is not it', () => {
    expect(shapeOf(snapshot({ episodeId: 3 }), 7)).toBeNull();
    expect(shapeOf(null, 7)).toBeNull();
  });
});

describe('the "Resumed at" note', () => {
  it('stays about three seconds: long enough to read and to reach "Start over", short enough to be a note', () => {
    expect(RESUME_NOTICE_MS).toBeGreaterThanOrEqual(2500);
    expect(RESUME_NOTICE_MS).toBeLessThanOrEqual(4000);
  });
});
