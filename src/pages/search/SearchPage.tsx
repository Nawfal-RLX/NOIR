import { Link, useSearchParams } from 'react-router-dom';
import { SearchX } from 'lucide-react';
import { EmptyState, Skeleton } from '@/components/ui';
import { PosterCard } from '@/components/media';
import { useSearch } from '@/hooks/queries';
import { episodeLabel } from '@/services/format';

export function SearchPage() {
  const [params] = useSearchParams();
  const q = (params.get('q') ?? '').trim();
  const { data, isLoading } = useSearch(q, 80);
  const shows = data?.filter((h) => !h.episode) ?? [];
  const episodes = data?.filter((h) => h.episode) ?? [];

  return (
    <div className="page">
      <div className="page__pad" style={{ paddingTop: 28, display: 'grid', gap: 24 }}>
        <h1 className="page-title">{q ? `Results for “${q}”` : 'Search'}</h1>
        {!q && <p className="muted">Type in the search box above to look through your titles and episode names.</p>}
        {q && isLoading && (
          <div className="lib-skeleton" aria-busy="true">
            {Array.from({ length: 8 }, (_, i) => (
              <Skeleton key={i} height={250} />
            ))}
          </div>
        )}
        {q && !isLoading && (data?.length ?? 0) === 0 && (
          <EmptyState icon={<SearchX size={24} />} title="Nothing found">
            No title or episode in your library matches “{q}”. Check the spelling, or try fewer words.
          </EmptyState>
        )}
        {shows.length > 0 && (
          <section aria-label="Titles" className="search-grid">
            {shows.map((h) => (
              <PosterCard key={h.media.id} media={h.media} showCategory />
            ))}
          </section>
        )}
        {episodes.length > 0 && (
          <section aria-labelledby="ep-hits" style={{ display: 'grid', gap: 10 }}>
            <h2 id="ep-hits" style={{ fontSize: 18 }}>
              Episodes
            </h2>
            <ul className="hit-list">
              {episodes.map((h) => (
                <li key={`${h.media.id}-${h.episode!.episodeId}`}>
                  <Link to={`/media/${h.media.id}`} className="hit">
                    <strong>{h.media.title}</strong>
                    <span className="muted">
                      {episodeLabel(h.episode!.season, h.episode!.number)}
                      {h.episode!.title ? `, ${h.episode!.title}` : ''}
                    </span>
                  </Link>
                </li>
              ))}
            </ul>
          </section>
        )}
      </div>
    </div>
  );
}
