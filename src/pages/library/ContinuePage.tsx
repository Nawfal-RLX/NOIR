import { Link } from 'react-router-dom';
import { CirclePlay, Telescope } from 'lucide-react';
import { ContinueCard } from '@/components/media';
import { EmptyState, Skeleton } from '@/components/ui';
import { useContinueWatching } from '@/hooks/queries';

/** Everything started and not finished, most recent first: the whole list behind the home page shelf. */
export function ContinuePage() {
  const { data: items, isLoading, error } = useContinueWatching();
  const count = items?.length ?? 0;
  return (
    <div className="page page--library">
      <header className="page__pad lib-head">
        <div className="lib-head__title">
          <h1 className="page-title">Continue watching</h1>
          {!isLoading && !error && (
            <span className="muted num" aria-live="polite">
              {count.toLocaleString()} {count === 1 ? 'title' : 'titles'}
            </span>
          )}
        </div>
      </header>
      <div className="page__pad lib-body">
        {isLoading ? (
          <div className="continue-grid" aria-busy="true" aria-label="Loading">
            {Array.from({ length: 6 }, (_, i) => (
              <Skeleton key={i} height={170} />
            ))}
          </div>
        ) : error ? (
          <EmptyState icon={<Telescope size={24} />} title="This list could not be loaded">
            {error instanceof Error ? error.message : 'Something went wrong while reading your library.'}
          </EmptyState>
        ) : count === 0 ? (
          <EmptyState
            icon={<CirclePlay size={24} />}
            title="Nothing to continue"
            action={
              <Link to="/library" className="btn btn--primary">
                Browse your library
              </Link>
            }
          >
            Films and episodes you start show up here, so you can pick up where you stopped.
          </EmptyState>
        ) : (
          <ul className="continue-grid" aria-label="Continue watching">
            {items?.map((c) => (
              <li key={c.media.id}>
                <ContinueCard item={c} />
              </li>
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}
