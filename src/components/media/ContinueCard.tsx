import { Link } from 'react-router-dom';
import { Info, Play } from 'lucide-react';
import type { ContinueItem } from '@/types/api';
import { episodeLabel, formatClock, isEpisodic } from '@/services/format';
import { Artwork } from './Artwork';

/** A film or episode that is partly watched: one click resumes it. */
export function ContinueCard({ item }: { item: ContinueItem }) {
  const { media: m, target } = item;
  const ep = target.episode;
  const left = target.durationSeconds != null ? Math.max(0, target.durationSeconds - target.positionSeconds) : null;
  const label = isEpisodic(m.category) ? `${episodeLabel(ep.season, ep.number)}${ep.title ? `, ${ep.title}` : ''}` : (m.year ? String(m.year) : '');
  return (
    <div className="continue">
      <Link
        to={`/watch/${ep.episodeId}`}
        className="continue__link has-full"
        title={`${m.title}${label ? `\n${label}` : ''}`}
        data-full={`${m.title}${label ? ` — ${label}` : ''}`}
        aria-label={`Resume ${m.title}${label ? `, ${label}` : ''}`}
      >
        <div className="continue__frame">
          <Artwork src={m.backdrop ?? m.poster} fallbacks={[m.poster]} title={m.title} ratio="backdrop" />
          <span className="continue__play" aria-hidden="true">
            <Play size={22} fill="currentColor" />
          </span>
          <span className="poster__progress" aria-hidden="true">
            <span style={{ width: `${Math.min(100, target.percent)}%` }} />
          </span>
        </div>
        <div className="continue__caption">
          <strong className="truncate">{m.title}</strong>
          {label && <span className="continue__label clamp-2">{label}</span>}
          {left != null && <span className="continue__left num">{formatClock(left)} left</span>}
        </div>
      </Link>
      <Link to={`/media/${m.id}`} className="icon-btn icon-btn--solid continue__info" aria-label={`Details of ${m.title}`} data-tip="Details">
        <Info size={16} />
      </Link>
    </div>
  );
}
