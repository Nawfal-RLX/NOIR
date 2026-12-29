/**
 * The words of the Discord settings: what the connection is doing, and exactly what is and is not shared.
 * Kept apart from the screen so that what the person is told can be tested against what the engine does.
 */
import type { DiscordShown, DiscordStatus, Settings } from '@/types/api';

export type DiscordTone = 'default' | 'ok' | 'warn' | 'danger';

export interface DiscordLine {
  tone: DiscordTone;
  /** One or two words for the badge. */
  word: string;
  /** A sentence under it. */
  sentence: string;
}

/** What is on the profile, in a sentence. */
export function shownSentence(shown: DiscordShown): string {
  switch (shown) {
    case 'browsing':
      return 'Your profile says you are exploring your NOIR library.';
    case 'generic':
      return 'Your profile says you are at a private screening, without the title.';
    case 'watching':
      return 'Your profile shows what you are watching.';
    default:
      return 'Nothing is on your profile right now.';
  }
}

/**
 * What the Settings screen says about the connection. The switch the person set comes first: while it is
 * off, nothing is said about Discord being missing, because nothing is looking for it.
 */
export function describeDiscord(settings: Settings['discord'], status: DiscordStatus | null): DiscordLine {
  if (!settings.enabled || !settings.consentGiven) {
    return { tone: 'default', word: 'Off', sentence: 'NOIR is not looking for Discord and shares nothing.' };
  }
  switch (status?.state ?? 'disabled') {
    case 'connected': {
      const who = status?.user ? ` as ${status.user}` : '';
      return { tone: 'ok', word: 'Connected', sentence: `Connected to the Discord app on this computer${who}. ${shownSentence(status?.shown ?? 'none')}` };
    }
    case 'waiting':
      return { tone: 'warn', word: 'Waiting for Discord', sentence: status?.detail ?? 'Discord is not running. NOIR keeps looking.' };
    case 'error':
      return { tone: 'danger', word: 'Not working', sentence: status?.detail ?? 'Something went wrong with the connection. NOIR tries again now and then.' };
    default:
      // `connecting`, or switched on a moment ago and the engine has not said yet
      return { tone: 'default', word: 'Connecting', sentence: 'Looking for the Discord app on this computer…' };
  }
}

/** Shared whenever it is on. */
export const SHARED_ALWAYS: readonly string[] = [
  'That you are using NOIR (its name and its logo).',
  'Whether you are exploring your library or watching something.',
];

/** Shared only while "Show what I am watching" is on. */
export const SHARED_WITH_TITLE: readonly string[] = [
  'The title and the episode you are watching, for example “Tidewater Signals”, “S2 • E3 · Ice Watch 3”.',
  'A picture of it: the episode’s own image, or the poster. NOIR uploads nothing: it gives Discord the picture’s public web address, as TMDB or AniList published it, and Discord loads the picture itself.',
  'How far into it you are, as a time bar. Pausing says “Paused” and stops the bar.',
];

/** Never shared, with or without the switch. */
export const NEVER_SHARED: readonly string[] = [
  'File names, folder names, or where anything is stored on this computer.',
  'Your library, your watch history or your favourites.',
  'Pictures from your own computer. Only the public address of artwork from TMDB or AniList can be named, and none at all while “Show what I am watching” is off.',
  'Links or buttons: there are none on the profile.',
  'Anything about your Discord account. NOIR does not sign in to Discord, holds no password or token, and only learns the user name Discord greets it with, which it shows here and never saves.',
];

/** How the connection works, in the words of the dialog. */
export const HOW_IT_WORKS: readonly string[] = [
  'NOIR talks only to the Discord app running on this computer, and sends nothing over the internet itself.',
  'Discord shows what NOIR tells it on your profile, and loads the artwork from its public address on its own, as it would for any link.',
  'NOIR starts looking for Discord only after you agree here.',
  'Switching it off, withdrawing your consent, or closing NOIR removes NOIR from your profile.',
];

/** A sketch of one card on the profile. Discord draws the real one, so the details around it may differ. */
export interface PreviewCard {
  /** What the sketch shows: "While you watch". */
  label: string;
  /** The small line above the card. */
  header: string;
  /** The lines under the name NOIR. */
  lines: readonly string[];
  /** The clock or time bar under the lines, when there is one. */
  time: string | null;
  /** The big picture is the episode's own image, or the NOIR logo. */
  picture: 'episode' | 'logo';
}

/** The cards as they will read, for the sketches under the switches: the words are the ones the engine sends. */
export function previewCards(showActivity: boolean): readonly PreviewCard[] {
  const watching: PreviewCard = showActivity
    ? { label: 'While you watch', header: 'Watching NOIR', lines: ['Tidewater Signals', 'S2 • E3 · Ice Watch 3'], time: '12:34 / 23:00', picture: 'episode' }
    : { label: 'While you watch', header: 'Watching NOIR', lines: ['A private screening', 'Details kept private'], time: null, picture: 'logo' };
  const browsing: PreviewCard = {
    label: 'While you browse',
    header: 'Playing NOIR',
    lines: ['Exploring the NOIR universe', 'Discovering anime, movies & series'],
    time: '12:34',
    picture: 'logo',
  };
  return [watching, browsing];
}
