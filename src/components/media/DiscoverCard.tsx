import { Star } from 'lucide-react';
import type { DiscoverItem } from '@/types/api';
import { Artwork } from './Artwork';

/** A trending title from the provider. It is information, not a library item. */
export function DiscoverCard({ item }: { item: DiscoverItem }) {
  return (
    <article
      className="poster poster--static"
      title={`${item.title}${item.year ? ` (${item.year})` : ''}${item.overview ? `\n\n${item.overview}` : ''}`}
      aria-label={`${item.title}${item.year ? `, ${item.year}` : ''}`}>
      <div className="poster__frame">
        <Artwork src={item.poster} title={item.title} year={item.year} />
        {item.inLibrary && <span className="poster__flag poster__flag--ok">In your library</span>}
      </div>
      <div className="poster__caption">
        <strong className="truncate">{item.title}</strong>
        <span className="meta-row meta-row--small meta-row--line">
          {item.year && <span>{item.year}</span>}
          {item.rating != null && item.rating > 0 && (
            <span className="num">
              <Star size={11} fill="currentColor" aria-hidden="true" /> {item.rating.toFixed(1)}
            </span>
          )}
        </span>
      </div>
    </article>
  );
}
