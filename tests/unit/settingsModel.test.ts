import { describe, expect, it } from 'vitest';
import {
  describeArtworkFailures,
  describeHours,
  describeMegabytes,
  describeMinutes,
  isSettingsTab,
  msToSeconds,
  parseWhole,
  secondsToMs,
  withCurrent,
} from '@/pages/settings/settingsModel';

describe('parseWhole', () => {
  it('clamps into the range', () => {
    expect(parseWhole('5', 1, 8, 3)).toBe(5);
    expect(parseWhole('0', 1, 8, 3)).toBe(1);
    expect(parseWhole('99', 1, 8, 3)).toBe(8);
    expect(parseWhole(' 7 ', 1, 8, 3)).toBe(7);
  });
  it('keeps the old value when the text is not a number', () => {
    expect(parseWhole('', 1, 8, 3)).toBe(3);
    expect(parseWhole('abc', 1, 8, 3)).toBe(3);
  });
});

describe('notification durations', () => {
  it('converts between milliseconds and seconds', () => {
    expect(msToSeconds(4000)).toBe(4);
    expect(msToSeconds(2500)).toBe(2.5);
    expect(secondsToMs(2.5)).toBe(2500);
  });
});

describe('wording', () => {
  it('describes how often a folder is checked', () => {
    expect(describeMinutes(0)).toBe('Never');
    expect(describeMinutes(15)).toBe('15 minutes');
    expect(describeMinutes(60)).toBe('1 hour');
    expect(describeMinutes(180)).toBe('3 hours');
    expect(describeMinutes(1440)).toBe('Once a day');
    expect(describeMinutes(90)).toBe('90 minutes');
  });
  it('describes how long details are kept', () => {
    expect(describeHours(24)).toBe('24 hours');
    expect(describeHours(72)).toBe('3 days');
    expect(describeHours(168)).toBe('1 week');
    expect(describeHours(336)).toBe('2 weeks');
    expect(describeHours(720)).toBe('30 days');
    expect(describeHours(2160)).toBe('90 days');
  });
  it('describes sizes', () => {
    expect(describeMegabytes(256)).toBe('256 MB');
    expect(describeMegabytes(1024)).toBe('1 GB');
    expect(describeMegabytes(1536)).toBe('1.5 GB');
  });
});

describe('artwork failures', () => {
  it('says how many pictures failed for each reason, and skips empty counts', () => {
    expect(
      describeArtworkFailures([
        { kind: 'http_error', count: 3 },
        { kind: 'network', count: 1 },
        { kind: 'cache_read', count: 0 },
      ]),
    ).toEqual(['3 because the server has no such image (yet)', '1 because the image server did not answer']);
  });
  it('never shows a raw code it does not know', () => {
    expect(describeArtworkFailures([{ kind: 'strange_new_code', count: 2 }])).toEqual(['2 because of a problem that was not recognised']);
    expect(describeArtworkFailures([])).toEqual([]);
  });
});

describe('withCurrent', () => {
  it('adds a value that is not listed, in order', () => {
    expect(withCurrent([15, 30, 60], 45)).toEqual([15, 30, 45, 60]);
    expect(withCurrent([15, 30, 60], 30)).toEqual([15, 30, 60]);
  });
});

describe('isSettingsTab', () => {
  it('accepts only known sections', () => {
    expect(isSettingsTab('updates')).toBe(true);
    expect(isSettingsTab('nope')).toBe(false);
    expect(isSettingsTab(undefined)).toBe(false);
  });
});
