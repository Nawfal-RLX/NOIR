import { RefreshCw, Search, Undo2 } from 'lucide-react';
import { Button } from '@/components/ui';
import type { MediaDetails, SeasonDto } from '@/types/api';
import { canMatchSeason, canRefreshSeason, provenance, seasonName } from './seasonModel';

interface Props {
  d: MediaDetails;
  season: SeasonDto;
  /** A refresh, a match or taking a match back is under way. */
  busy: 'refresh' | 'clear' | null;
  onRefresh: () => void;
  onMatch: () => void;
  onClearMatch: () => void;
}

/**
 * The things that can be done to one season's details: ask the provider again, choose its entry by hand, or
 * go back to matching it automatically. They sit at the very end of the season's page, below the whole
 * episode list, and change that season only.
 */
export function SeasonActions({ d, season, busy, onRefresh, onMatch, onClearMatch }: Props) {
  const p = provenance(season);
  const refreshable = canRefreshSeason(d, season);
  const matchable = canMatchSeason(d);
  if (!refreshable && !matchable && p.kind !== 'manual') return null;
  const name = seasonName(season.season);
  return (
    <section className="sactions" aria-labelledby="sactions-title" data-season={season.season} aria-busy={busy != null}>
      <div className="sactions__text">
        <h2 id="sactions-title">Manage {name}</h2>
        <p className="muted">Only {name} is asked about or changed. The series, the other seasons and your watch history stay as they are.</p>
      </div>
      <div className="sactions__row">
        {refreshable && (
          <Button size="small" icon={<RefreshCw size={14} />} busy={busy === 'refresh'} disabled={busy != null} onClick={onRefresh}>
            Refresh this season
          </Button>
        )}
        {matchable && (
          <Button size="small" icon={<Search size={14} />} disabled={busy != null} onClick={onMatch}>
            {p.kind === 'none' ? 'Match this season…' : 'Change this season’s match…'}
          </Button>
        )}
        {p.kind === 'manual' && (
          <Button size="small" variant="ghost" icon={<Undo2 size={14} />} busy={busy === 'clear'} disabled={busy != null} onClick={onClearMatch}>
            Use automatic matching
          </Button>
        )}
      </div>
    </section>
  );
}
