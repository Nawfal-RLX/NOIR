import type { Category, DiscoveryDto, MetadataState } from '@/types/api';

export function plural(n: number, one: string, many?: string): string {
  return `${n.toLocaleString()} ${n === 1 ? one : (many ?? `${one}s`)}`;
}

/** 83 -> "1:23", 5025 -> "1:23:45" */
export function formatClock(seconds: number | null | undefined): string {
  if (seconds == null || !Number.isFinite(seconds) || seconds < 0) return '0:00';
  const s = Math.floor(seconds);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = s % 60;
  const mm = h > 0 ? String(m).padStart(2, '0') : String(m);
  return `${h > 0 ? `${h}:` : ''}${mm}:${String(r).padStart(2, '0')}`;
}

/** 155 -> "2 h 35 min" */
export function formatRuntime(minutes: number | null | undefined): string {
  if (!minutes || minutes <= 0) return '';
  const h = Math.floor(minutes / 60);
  const m = Math.round(minutes % 60);
  if (h === 0) return `${m} min`;
  return m === 0 ? `${h} h` : `${h} h ${m} min`;
}

export function formatBytes(bytes: number | null | undefined): string {
  if (bytes == null || !Number.isFinite(bytes)) return '';
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let v = Math.max(0, bytes);
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v >= 100 || i === 0 ? Math.round(v) : v.toFixed(1)} ${units[i]}`;
}

const REL = typeof Intl !== 'undefined' && 'RelativeTimeFormat' in Intl ? new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' }) : null;

/** A unix timestamp in seconds -> "3 hours ago". */
export function formatAgo(unixSeconds: number | null | undefined, now = Date.now()): string {
  if (!unixSeconds) return 'never';
  const diff = unixSeconds - Math.floor(now / 1000);
  const abs = Math.abs(diff);
  const steps: [number, Intl.RelativeTimeFormatUnit][] = [
    [60, 'second'],
    [3600, 'minute'],
    [86400, 'hour'],
    [86400 * 30, 'day'],
    [86400 * 365, 'month'],
    [Infinity, 'year'],
  ];
  const divisors = [1, 60, 3600, 86400, 86400 * 30, 86400 * 365];
  for (let i = 0; i < steps.length; i++) {
    if (abs < steps[i]![0]) {
      const value = Math.round(diff / divisors[i]!);
      return abs < 45 ? 'just now' : REL ? REL.format(value, steps[i]![1]) : `${Math.abs(value)} ${steps[i]![1]}s ago`;
    }
  }
  return '';
}

export function formatDate(unixSeconds: number | null | undefined): string {
  if (!unixSeconds) return '';
  return new Date(unixSeconds * 1000).toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' });
}

export const pad2 = (n: number) => String(n).padStart(2, '0');

/**
 * How long a title is, for the big headings: the longer it is the smaller it is set, so that a title
 * of a hundred and thirty letters is read in full instead of cut off after three lines.
 */
export function titleLength(title: string): 'short' | 'long' | 'longer' {
  const n = [...title.trim()].length;
  return n > 90 ? 'longer' : n > 48 ? 'long' : 'short';
}

/** `S02E05`; movies and unnumbered files have no label. */
export function episodeLabel(season: number, number: number): string {
  return season > 0 ? `S${pad2(season)}E${pad2(number)}` : `E${pad2(number)}`;
}

const CATEGORY_LABEL: Record<Category, string> = {
  anime: 'Anime',
  'anime-movie': 'Anime movie',
  series: 'Series',
  movie: 'Movie',
};
export const categoryLabel = (c: Category) => CATEGORY_LABEL[c];
export const isEpisodic = (c: Category) => c === 'series' || c === 'anime';

export const METADATA_STATE_LABEL: Record<MetadataState, string> = {
  pending: 'Waiting for details',
  matched: 'Details found',
  manual: 'Matched by you',
  ambiguous: 'Needs your choice',
  not_found: 'No match found',
  needs_credentials: 'Needs a TMDB key',
  error: 'Could not load details',
};

/** States where the user has something to do. */
export const needsAttention = (s: MetadataState) => s === 'ambiguous' || s === 'not_found' || s === 'error' || s === 'needs_credentials';

/** "3 new episodes" / "1 new movie" in the words of a discovery. */
export function describeDiscovery(d: DiscoveryDto): { title: string; body: string } {
  const year = d.year ? ` (${d.year})` : '';
  if (d.kind === 'newEpisodes') {
    const n = d.episodeCount || d.fileCount;
    const span = episodeSpan(d);
    return {
      title: `New episodes of ${d.title}`,
      body: `${plural(n, 'new episode')}${span ? `: ${span}` : ''}`,
    };
  }
  const what = categoryLabel(d.category).toLowerCase();
  const detail = isEpisodic(d.category) ? (d.episodeCount > 0 ? `, ${plural(d.episodeCount, 'episode')}` : ', no episodes yet') : '';
  return { title: `New ${what} found`, body: `${d.title}${year}${detail}` };
}

/** "S01E03" or "S01E03–E05" from the files of a discovery. */
export function episodeSpan(d: DiscoveryDto): string {
  const eps = d.files
    .filter((f) => f.episode != null)
    .map((f) => ({ s: f.season ?? 1, e: f.episode as number }))
    .sort((a, b) => a.s - b.s || a.e - b.e);
  if (eps.length === 0) return '';
  const first = eps[0]!;
  const last = eps[eps.length - 1]!;
  if (first.s === last.s && first.e === last.e) return episodeLabel(first.s, first.e);
  if (first.s === last.s) return `${episodeLabel(first.s, first.e)}–E${pad2(last.e)}`;
  return `${episodeLabel(first.s, first.e)}–${episodeLabel(last.s, last.e)}`;
}
