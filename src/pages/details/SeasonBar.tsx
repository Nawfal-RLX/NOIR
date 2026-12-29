import { useRef, type KeyboardEvent } from 'react';
import { Layers } from 'lucide-react';
import type { EpisodeStats } from '@/types/api';
import { chipCount, chipSummary, type SeasonChip } from './seasonModel';

export const SEASON_PANEL_ID = 'season-panel';

/** The id of the tab of a season (`null` = the whole series): the panel it controls says which one labels it. */
export const seasonTabId = (season: number | null) => `season-tab-${season ?? 'all'}`;

interface Props {
  chips: readonly SeasonChip[];
  /** The season shown; `null` is the whole series. */
  selected: number | null;
  /** The counts of the whole series, for its own chip. */
  series: EpisodeStats;
  onSelect: (season: number | null) => void;
}

/**
 * `[Whole series] [Season 1] [Season 2] ...`: one chip per season, and the chip that brings the page back to
 * the series as a whole. The chosen one is filled and carries a mark, so the choice does not depend on a colour
 * alone. Arrow keys, Home and End move between them (choosing is only a read of what is stored, so moving
 * is choosing). Each chip shows how many of the episodes on the disk have been watched.
 */
export function SeasonBar({ chips, selected, series, onSelect }: Props) {
  const items = [
    { season: null as number | null, label: 'Whole series', stats: series },
    ...chips.map((c) => ({ season: c.season as number | null, label: c.label, stats: c.stats })),
  ];
  const refs = useRef<(HTMLButtonElement | null)[]>([]);
  const at = Math.max(0, items.findIndex((i) => i.season === selected));

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const last = items.length - 1;
    const next =
      e.key === 'ArrowRight' || e.key === 'ArrowDown' ? (at >= last ? 0 : at + 1) : e.key === 'ArrowLeft' || e.key === 'ArrowUp' ? (at <= 0 ? last : at - 1) : e.key === 'Home' ? 0 : e.key === 'End' ? last : -1;
    if (next < 0) return;
    e.preventDefault();
    onSelect(items[next]!.season);
    refs.current[next]?.focus();
  };

  return (
    <div className="seasonbar" role="tablist" aria-label="Seasons" aria-orientation="horizontal" onKeyDown={onKeyDown}>
      {items.map((item, i) => {
        const on = item.season === selected;
        return (
          <button
            key={item.season ?? 'all'}
            ref={(el) => {
              refs.current[i] = el;
            }}
            id={seasonTabId(item.season)}
            type="button"
            role="tab"
            className="seasonchip"
            data-whole={item.season == null}
            aria-selected={on}
            aria-controls={SEASON_PANEL_ID}
            tabIndex={on ? 0 : -1}
            title={chipSummary(item.label, item.stats)}
            onClick={() => onSelect(item.season)}
          >
            {item.season == null && <Layers size={14} aria-hidden="true" />}
            <span className="seasonchip__label">{item.label}</span>
            <span className="seasonchip__count num">{chipCount(item.stats)}</span>
          </button>
        );
      })}
    </div>
  );
}
