import { ChevronRight } from 'lucide-react';
import type { EpisodeStats, MediaDetails } from '@/types/api';
import { chipSummary, yearOf, type SeasonChip } from './seasonModel';

/**
 * The numbers of a title or of one season. They stay numbers: hairlines between them, no cards.
 * "Watched" counts every episode that was seen, with or without a file here; "still to watch" counts what is
 * on the disk and not seen.
 */
export function Counters({ stats, label, className }: { stats: EpisodeStats; label: string; className?: string }) {
  const off = stats.watchedOffDisk ?? 0;
  return (
    <dl className={`stats${className ? ` ${className}` : ''}`} aria-label={label}>
      <div className="stats__item">
        <dt>In the provider’s data</dt>
        <dd className="num" data-counter="metadata">
          {stats.metadata ?? 'Unknown'}
        </dd>
        <dd className="quiet">{stats.metadata == null ? 'not listed, or still airing' : 'episodes listed'}</dd>
      </div>
      <div className="stats__item">
        <dt>On your disk</dt>
        <dd className="num" data-counter="local">
          {stats.local}
        </dd>
        <dd className="quiet">episode files</dd>
      </div>
      <div className="stats__item">
        <dt>Watched</dt>
        <dd className="num" data-counter="watched">
          {stats.watched + off}
        </dd>
        <dd className="quiet" data-counter-note="watched">
          {off > 0 ? `${stats.watched} on disk, ${off} without a file` : 'of those on disk'}
        </dd>
      </div>
      <div className="stats__item">
        <dt>Still to watch</dt>
        <dd className="num" data-counter="unwatched">
          {stats.unwatched}
        </dd>
        <dd className="quiet">of those on disk</dd>
      </div>
    </dl>
  );
}

/** `TMDB`, `AniList`: the name of the source a person knows. */
const SOURCE: Record<string, string> = { tmdb: 'TMDB', anilist: 'AniList' };

/** The line under the card's title: where the series' details come from, with no ids and no jargon. */
export function sourceSentence(d: MediaDetails): string {
  const source = d.provider ? (SOURCE[d.provider] ?? d.provider) : null;
  if (!source) return 'No details from TMDB or AniList yet, so only what is in the folder is shown.';
  return d.metadataState === 'manual' ? `Details from ${source}, matched by you.` : `Details from ${source}.`;
}

/** The years the seasons aired in, `2019` or `2019–2024`, from what the provider gave. */
export function yearsAired(d: MediaDetails): string | null {
  const years = d.seasons
    .filter((s) => s.season > 0)
    .map((s) => s.releaseYear ?? yearOf(s.airDate))
    .filter((y): y is number => y != null && y > 0);
  if (years.length === 0) return d.year ? String(d.year) : null;
  const first = Math.min(...years);
  const last = Math.max(...years);
  return first === last ? String(first) : `${first}–${last}`;
}

interface Props {
  d: MediaDetails;
  /** Every season there is to show (see `seasonChips`). */
  chips: readonly SeasonChip[];
  onOpenSeason: (season: number) => void;
}

/**
 * What the page says about the series as a whole: where its details come from, a few facts and its episode
 * numbers, and then, apart from those, the numbers of each season. The numbers of a season are never
 * mixed into the series' own; a season is opened from here or from the chips above.
 */
export function SeriesPanel({ d, chips, onOpenSeason }: Props) {
  const regular = chips.filter((c) => c.season > 0).length;
  const specials = chips.some((c) => c.season === 0);
  const years = yearsAired(d);
  const facts: string[] = [];
  if (regular > 0) facts.push(`${regular} ${regular === 1 ? 'season' : 'seasons'}${specials ? ' and specials' : ''}`);
  if (years) facts.push(`Aired ${years}`);
  return (
    <section className="spanel spanel--series" aria-labelledby="spanel-title" data-scope="series">
      <div className="spanel__head">
        <div>
          <h2 id="spanel-title">About the series</h2>
          <p className="spanel__source muted">{sourceSentence(d)}</p>
        </div>
      </div>

      {facts.length > 0 && (
        <p className="spanel__facts" data-facts="series">
          {facts.map((f) => (
            <span key={f}>{f}</span>
          ))}
        </p>
      )}

      <div className="spanel__block" data-block="series">
        <h3 className="spanel__sub">Whole series</h3>
        <Counters stats={d.stats} label="Whole series episode counts" />
      </div>

      {chips.length > 1 && (
        <div className="spanel__block" data-block="seasons">
          <h3 className="spanel__sub">Season by season</h3>
          <table className="sbreak" aria-label="Episode counts of each season, apart from the whole series’">
            <thead>
              <tr>
                <th scope="col">Season</th>
                <th scope="col">Listed</th>
                <th scope="col">On disk</th>
                <th scope="col">Watched</th>
                <th scope="col">To watch</th>
                <th scope="col" aria-label="Open the season" />
              </tr>
            </thead>
            <tbody>
              {chips.map((c) => {
                const off = c.stats.watchedOffDisk ?? 0;
                return (
                  <tr key={c.season} data-season={c.season} title={chipSummary(c.label, c.stats)}>
                    <th scope="row">{c.label}</th>
                    <td className="num" data-cell="listed" data-label="Listed">
                      {c.stats.metadata ?? '–'}
                    </td>
                    <td className="num" data-cell="local" data-label="On disk">
                      {c.stats.local}
                    </td>
                    <td className="num" data-cell="watched" data-label="Watched" title={off > 0 ? `${c.stats.watched} on disk, ${off} without a file` : undefined}>
                      {c.stats.watched + off}
                    </td>
                    <td className="num" data-cell="unwatched" data-label="To watch">
                      {c.stats.unwatched}
                    </td>
                    <td className="sbreak__open">
                      <button type="button" className="linklike" aria-label={`Open ${c.label}`} onClick={() => onOpenSeason(c.season)}>
                        Open <ChevronRight size={14} aria-hidden="true" />
                      </button>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}
