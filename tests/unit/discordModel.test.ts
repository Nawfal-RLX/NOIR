import { describe, expect, it } from 'vitest';
// the engine's own source: what is sketched in Settings must be what it sends
import rust from '../../crates/noir-core/src/discord/activity.rs?raw';
import type { DiscordStatus, Settings } from '@/types/api';
import { HOW_IT_WORKS, NEVER_SHARED, SHARED_ALWAYS, SHARED_WITH_TITLE, describeDiscord, previewCards, shownSentence } from '@/pages/settings/discordModel';

const on: Settings['discord'] = { enabled: true, consentGiven: true, showActivity: true };
const status = (over: Partial<DiscordStatus> = {}): DiscordStatus => ({ state: 'connected', detail: null, user: null, shown: 'none', ...over });

describe('what the Settings screen says about Discord', () => {
  it('says nothing about Discord missing while it is off', () => {
    const line = describeDiscord({ enabled: false, consentGiven: true, showActivity: true }, status({ state: 'waiting', detail: 'Discord is not running.' }));
    expect(line).toMatchObject({ tone: 'default', word: 'Off' });
    expect(line.sentence).not.toMatch(/not running|waiting/i);
  });

  it('is off without the consent, whatever else the settings say', () => {
    expect(describeDiscord({ enabled: true, consentGiven: false, showActivity: true }, status()).word).toBe('Off');
  });

  it('says it is connecting until the engine has said anything', () => {
    expect(describeDiscord(on, null).word).toBe('Connecting');
    expect(describeDiscord(on, status({ state: 'disabled' })).word).toBe('Connecting');
    expect(describeDiscord(on, status({ state: 'connecting' })).word).toBe('Connecting');
  });

  it('names the user Discord greeted it with and what is on the profile', () => {
    const line = describeDiscord(on, status({ user: 'Kai', shown: 'watching' }));
    expect(line).toMatchObject({ tone: 'ok', word: 'Connected' });
    expect(line.sentence).toContain('as Kai');
    expect(line.sentence).toContain('what you are watching');
    expect(describeDiscord(on, status({ user: null, shown: 'browsing' })).sentence).not.toContain(' as ');
  });

  it('gives the engine’s own sentence for waiting and for errors, with a fallback', () => {
    expect(describeDiscord(on, status({ state: 'waiting', detail: 'Discord is not running, or its local connection cannot be reached. NOIR keeps looking.' }))).toMatchObject({
      tone: 'warn',
      word: 'Waiting for Discord',
      sentence: 'Discord is not running, or its local connection cannot be reached. NOIR keeps looking.',
    });
    expect(describeDiscord(on, status({ state: 'error', detail: 'Discord did not accept the connection. NOIR tries again now and then.' }))).toMatchObject({ tone: 'danger', word: 'Not working' });
    expect(describeDiscord(on, status({ state: 'error', detail: null })).sentence).toMatch(/tries again/);
    expect(describeDiscord(on, status({ state: 'waiting', detail: null })).sentence).toMatch(/keeps looking/);
  });

  it('has a sentence for everything that can be on the profile', () => {
    for (const shown of ['none', 'browsing', 'generic', 'watching'] as const) {
      expect(shownSentence(shown)).toMatch(/\.$/);
    }
    expect(shownSentence('generic')).toContain('without the title');
  });
});

describe('what the person is told is shared', () => {
  const all = (xs: readonly string[]) => xs.join('\n');

  it('names the title, the picture and the time bar only under the switch that controls them', () => {
    expect(all(SHARED_ALWAYS)).not.toMatch(/title|episode|clock|picture|bar/i);
    expect(all(SHARED_WITH_TITLE)).toMatch(/title/i);
    expect(all(SHARED_WITH_TITLE)).toMatch(/picture/i);
    expect(all(SHARED_WITH_TITLE)).toMatch(/time bar/i);
  });

  it('is honest about the picture: only its public address is named, and Discord loads it itself', () => {
    const shared = all(SHARED_WITH_TITLE);
    expect(shared).toContain('public web address');
    expect(shared).toContain('TMDB or AniList');
    expect(shared).toContain('Discord loads the picture itself');
    expect(all(HOW_IT_WORKS)).toContain('loads the artwork from its public address');
  });

  it('says what never leaves: files, folders, the library, your own pictures, links, the account', () => {
    const never = all(NEVER_SHARED);
    for (const word of ['File names', 'folder names', 'library', 'watch history', 'Pictures from your own computer', 'none at all while', 'Links or buttons', 'account', 'password or token']) {
      expect(never).toContain(word);
    }
    // the old promise (no picture but the logo) is no longer true, and must not be made
    expect(never).not.toContain('any picture other than the NOIR logo');
  });

  it('says it is local, opt-in, and cleared on the way out', () => {
    const how = all(HOW_IT_WORKS);
    expect(how).toContain('only to the Discord app running on this computer');
    expect(how).toContain('sends nothing over the internet itself');
    expect(how).toContain('only after you agree');
    expect(how).toContain('removes NOIR from your profile');
  });

  it('sketches the two cards: watching (with the title, or private) and browsing', () => {
    const [watching, browsing] = previewCards(true);
    expect(watching).toMatchObject({ header: 'Watching NOIR', picture: 'episode', time: '12:34 / 23:00' });
    expect(watching.lines).toEqual(['Tidewater Signals', 'S2 • E3 · Ice Watch 3']);
    expect(browsing).toMatchObject({ header: 'Playing NOIR', picture: 'logo' });
    expect(browsing.lines).toEqual(['Exploring the NOIR universe', 'Discovering anime, movies & series']);

    const [privateWatching, browsingToo] = previewCards(false);
    expect(privateWatching).toMatchObject({ header: 'Watching NOIR', picture: 'logo', time: null });
    expect(privateWatching.lines).toEqual(['A private screening', 'Details kept private']);
    expect(all(privateWatching.lines)).not.toMatch(/Tidewater|Ice Watch|S2/);
    expect(browsingToo).toEqual(browsing);
  });

  it('previews the very words the engine sends', () => {
    const samples = new Set(['Tidewater Signals', 'S2 • E3 · Ice Watch 3']);
    for (const card of [...previewCards(true), ...previewCards(false)]) {
      for (const line of card.lines) {
        if (!samples.has(line)) expect(rust, line).toContain(line);
      }
    }
    // the sample episode line is built the way the engine builds it: short form, then " · ", then the name
    expect(rust).toContain('S{season} • E{number}');
    expect(rust).toContain('{short} · {name}');
  });
});
