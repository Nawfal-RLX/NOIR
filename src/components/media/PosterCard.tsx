import { Link } from 'react-router-dom';
import { Check, CircleHelp, Heart, TriangleAlert } from 'lucide-react';
import type { MediaCard } from '@/types/api';
import { categoryLabel, isEpisodic, needsAttention, plural } from '@/services/format';
import { Artwork } from './Artwork';

interface PosterCardProps {
  media: MediaCard;
  /** Show the category (lists that mix movies, series and anime). */
  showCategory?: boolean;
  /** 0..100: a thin bar under the picture (watch progress). */
  progress?: number;
  to?: string;
  /** Replaces the second caption line. */
  caption?: string;
  className?: string;
}

/** Everything about a title that fits on a poster; each mark means one thing. */
export function PosterCard({ media: m, showCategory, progress, to, caption, className }: PosterCardProps) {
  const episodic = isEpisodic(m.category);
  const allWatched = m.localEpisodeCount > 0 && m.unwatchedCount === 0;
  const attention = needsAttention(m.metadataState);

  const sub: string[] = [];
  if (caption) sub.push(caption);
  else {
    if (m.year) sub.push(String(m.year));
    if (showCategory) sub.push(categoryLabel(m.category));
    if (episodic) {
      sub.push(
        m.localEpisodeCount === 0
          ? 'No episodes yet'
          : m.unwatchedCount === 0
            ? plural(m.localEpisodeCount, 'episode')
            : `${m.watchedCount} of ${m.localEpisodeCount} watched`,
      );
    }
  }

  return (
    <Link
      to={to ?? `/media/${m.id}`}
      className={`poster has-full${m.missingOnDisk ? ' poster--missing' : ''}${className ? ` ${className}` : ''}`}
      title={m.title}
      data-full={m.title}
      aria-label={`${m.title}${m.year ? `, ${m.year}` : ''}${m.newEpisodeCount > 0 ? `, ${plural(m.newEpisodeCount, 'new episode')}` : ''}`}
    >
      <div className="poster__frame">
        <Artwork src={m.poster} title={m.title} year={m.year} />
        {m.newEpisodeCount > 0 && (
          <span className="poster__new" title={plural(m.newEpisodeCount, 'new episode')}>
            <span className="dot dot--new" aria-hidden="true" />
            {m.newEpisodeCount} new
          </span>
        )}
        <span className="poster__marks">
          {m.favorite && (
            <span className="poster__mark" title="In your favorites">
              <Heart size={13} fill="currentColor" aria-hidden="true" />
            </span>
          )}
          {allWatched && (
            <span className="poster__mark poster__mark--ok" title="Everything watched">
              <Check size={13} strokeWidth={3} aria-hidden="true" />
            </span>
          )}
        </span>
        {m.missingOnDisk && (
          <span className="poster__flag poster__flag--danger">
            <TriangleAlert size={12} aria-hidden="true" /> Files missing
          </span>
        )}
        {!m.missingOnDisk && attention && (
          <span className="poster__flag" title="The details of this title need a look">
            <CircleHelp size={12} aria-hidden="true" /> Needs a look
          </span>
        )}
        {progress != null && progress > 0 && (
          <span className="poster__progress" aria-hidden="true">
            <span style={{ width: `${Math.min(100, progress)}%` }} />
          </span>
        )}
      </div>
      <div className="poster__caption">
        <strong className="truncate">{m.title}</strong>
        {sub.length > 0 && (
          <span className="meta-row meta-row--small meta-row--line">
            {sub.map((s) => (
              <span key={s}>{s}</span>
            ))}
          </span>
        )}
      </div>
    </Link>
  );
}
