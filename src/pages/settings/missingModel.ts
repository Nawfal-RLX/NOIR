/**
 * The Missing Media Manager's logic without the screen: grouping the list, what is selected, the facts the
 * confirmation dialog states, and the wording of what happened. Everything here is a plain function, so it is
 * tested on its own (tests/unit/missingModel.test.ts).
 */
import { formatDate, plural } from '@/services/format';
import type { Category, MissingMediaItem, PurgeReport, PurgeSkipReason } from '@/types/api';

/** The order of the groups, in the words of the request: anime, anime movies, TV series, movies. */
export const CATEGORY_ORDER: readonly Category[] = ['anime', 'anime-movie', 'series', 'movie'];

/** A group's heading. */
export const GROUP_LABEL: Record<Category, string> = {
  anime: 'Anime',
  'anime-movie': 'Anime Movies',
  series: 'TV Series',
  movie: 'Movies',
};

/** What one row says it is. */
export const KIND_LABEL: Record<Category, string> = {
  anime: 'Anime',
  'anime-movie': 'Anime Movie',
  series: 'TV Series',
  movie: 'Movie',
};

export interface MissingGroup {
  category: Category;
  label: string;
  items: MissingMediaItem[];
}

/** The items in their groups, groups in [`CATEGORY_ORDER`], empty groups left out, each group's order kept. */
export function groupByCategory(items: readonly MissingMediaItem[]): MissingGroup[] {
  return CATEGORY_ORDER.map((category) => ({
    category,
    label: GROUP_LABEL[category],
    items: items.filter((i) => i.category === category),
  })).filter((g) => g.items.length > 0);
}

// ---------------------------------------------------------------------------
// Selection. A selection is a set of item ids; every function returns a new one (or the same one when
// nothing changed, so that React does not redraw for nothing).
// ---------------------------------------------------------------------------

export type Selection = ReadonlySet<number>;

export const NOTHING: Selection = new Set<number>();

/** `id` selected (or not): the same selection when it already is so. */
export function setSelected(selection: Selection, id: number, on: boolean): Selection {
  if (selection.has(id) === on) return selection;
  const next = new Set(selection);
  if (on) next.add(id);
  else next.delete(id);
  return next;
}

/** Several at once: one group, or everything. */
export function setMany(selection: Selection, ids: readonly number[], on: boolean): Selection {
  if (ids.every((id) => selection.has(id) === on)) return selection;
  const next = new Set(selection);
  for (const id of ids) {
    if (on) next.add(id);
    else next.delete(id);
  }
  return next;
}

export const selectAll = (items: readonly MissingMediaItem[]): Selection => new Set(items.map((i) => i.id));

/** Keeps what is still listed: after a refresh (a drive came back, items were removed) a selection never names a stranger. */
export function pruned(selection: Selection, items: readonly MissingMediaItem[]): Selection {
  if (selection.size === 0) return selection;
  const listed = new Set(items.map((i) => i.id));
  const kept = [...selection].filter((id) => listed.has(id));
  return kept.length === selection.size ? selection : new Set(kept);
}

export type CheckState = 'none' | 'some' | 'all';

/** The state of a "select all of these" checkbox. */
export function checkState(selection: Selection, items: readonly MissingMediaItem[]): CheckState {
  if (items.length === 0) return 'none';
  const on = items.filter((i) => selection.has(i.id)).length;
  return on === 0 ? 'none' : on === items.length ? 'all' : 'some';
}

/** The chosen items, in the order they are listed. */
export const chosen = (selection: Selection, items: readonly MissingMediaItem[]): MissingMediaItem[] => items.filter((i) => selection.has(i.id));

// ---------------------------------------------------------------------------
// What the confirmation dialog tells the person
// ---------------------------------------------------------------------------

export interface Consequences {
  titles: number;
  /** Episodes (or films) marked watched: history that goes with them. */
  watched: number;
  /** How many of the titles have any watched episode. */
  titlesWithHistory: number;
  favorites: number;
  /** Titles whose library folder cannot be read right now: probably an unplugged drive, not a deleted folder. */
  unreachable: number;
  /** Those library folders, once each. */
  unreachableFolders: string[];
}

export function consequences(selected: readonly MissingMediaItem[]): Consequences {
  const folders = new Set<string>();
  let unreachable = 0;
  for (const i of selected) {
    if (!i.libraryFolderAvailable) {
      unreachable += 1;
      folders.add(i.libraryFolder);
    }
  }
  return {
    titles: selected.length,
    watched: selected.reduce((n, i) => n + i.watchedEpisodes, 0),
    titlesWithHistory: selected.filter((i) => i.watchedEpisodes > 0).length,
    favorites: selected.filter((i) => i.favorite).length,
    unreachable,
    unreachableFolders: [...folders].sort(),
  };
}

/** The titles named in the dialog: the first few, then how many more. */
export function previewTitles(selected: readonly MissingMediaItem[], max = 6): { shown: string[]; more: number } {
  const shown = selected.slice(0, max).map((i) => (i.year ? `${i.title} (${i.year})` : i.title));
  return { shown, more: Math.max(0, selected.length - shown.length) };
}

// ---------------------------------------------------------------------------
// Wording
// ---------------------------------------------------------------------------

const SKIP_WHY: Record<PurgeSkipReason, string> = {
  'not-found': 'it was already removed',
  'not-missing': 'it is not marked as missing any more',
  'files-back': 'its files are on the disk again',
  'in-use': 'it is playing right now',
  unverified: 'the disk did not answer in time',
};

export const describeSkip = (reason: PurgeSkipReason): string => SKIP_WHY[reason] ?? 'it could not be checked';

export interface Outcome {
  tone: 'success' | 'warning';
  title: string;
  body: string;
}

/** What the notification says after "Delete Selected". */
export function describeOutcome(report: Pick<PurgeReport, 'removed' | 'skipped'>): Outcome {
  const kept = report.skipped.length;
  const keptNote = (() => {
    if (kept === 0) return '';
    const reasons = [...new Set(report.skipped.map((s) => describeSkip(s.reason)))];
    return `${plural(kept, 'item was', 'items were')} kept because ${reasons.join(', and because ')}.`;
  })();
  if (report.removed === 0) {
    return {
      tone: 'warning',
      title: 'Nothing was removed',
      body: keptNote || 'None of the selected items could be removed.',
    };
  }
  return {
    tone: 'success',
    title: `Permanently removed ${plural(report.removed, 'item')}`,
    body: `Their library entries, metadata, cached artwork and watch history are gone. Your video files were not touched.${keptNote ? ` ${keptNote}` : ''}`,
  };
}

/** "Missing since Dec 3, 2026", or nothing when it is not known. */
export function missingSince(item: Pick<MissingMediaItem, 'missingSince'>): string {
  const when = formatDate(item.missingSince);
  return when ? `Missing since ${when}` : '';
}

/** The small print under a title: what is on record and what would be lost. */
export function describeFacts(item: MissingMediaItem): string {
  const parts: string[] = [];
  if (item.filesOnRecord > 0) parts.push(`${plural(item.filesOnRecord, 'file')} on record`);
  if (item.watchedEpisodes > 0) parts.push(`${item.watchedEpisodes.toLocaleString()} watched`);
  const since = missingSince(item);
  if (since) parts.push(since);
  return parts.join(' · ');
}
