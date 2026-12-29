import { Link } from 'react-router-dom';
import { FolderPlus, Telescope } from 'lucide-react';
import { EmptyState, Skeleton } from '@/components/ui';
import { ContinueCard, DiscoverCard, Hero, PosterCard, Shelf } from '@/components/media';
import { useDiscover, useHome } from '@/hooks/queries';
import { connectivity } from '@/services/live';
import { useStore } from '@/services/store';
import { episodeLabel } from '@/services/format';
import { SHORTCUTS } from '@/app/shell/destinations';

function HomeSkeleton() {
  return (
    <div className="page" aria-busy="true" aria-label="Loading your library">
      <Skeleton height={420} style={{ borderRadius: 0 }} />
      <div className="page__pad" style={{ display: 'flex', gap: 22, paddingTop: 28 }}>
        {Array.from({ length: 8 }, (_, i) => (
          <Skeleton key={i} width={168} height={252} />
        ))}
      </div>
    </div>
  );
}

export function HomePage() {
  const { data: home, isLoading, error } = useHome();
  const online = useStore(connectivity, (c) => c?.online ?? null);
  const discover = useDiscover(online === true);

  if (isLoading) return <HomeSkeleton />;
  if (error || !home) {
    return (
      <div className="page page--center">
        <EmptyState title="Your library could not be loaded" icon={<Telescope size={24} />}>
          {error instanceof Error ? error.message : 'Something went wrong while reading your library.'}
        </EmptyState>
      </div>
    );
  }

  if (home.counts.all === 0) {
    return (
      <div className="page page--center">
        <EmptyState
          blinds
          icon={<FolderPlus size={24} />}
          title="Your library is empty"
          action={
            <Link to="/settings/library" className="btn btn--primary btn--large">
              Choose a media folder
            </Link>
          }
        >
          NOIR lists the films, series and anime in the folders you choose. Name each folder like <code>Dune (2021),movie</code> or{' '}
          <code>Breaking Bad,series</code>, and the rest happens by itself.
        </EmptyState>
      </div>
    );
  }

  // trending titles come from the providers: shown only while they can be reached, never from a stale copy
  const trending = online === true && discover.data && !discover.data.stale ? discover.data.items : [];

  return (
    <div className="page">
      {home.heroes.length > 0 && <Hero items={home.heroes} />}
      <div className="page__pad page__shelves">
        <nav className="quick" aria-label="Browse by category">
          {SHORTCUTS.map(({ to, label, icon: Icon, count }) => (
            <Link key={to} to={to} className="quick__item">
              <Icon size={18} strokeWidth={1.9} aria-hidden="true" />
              <span>{label}</span>
              {count && <span className="quick__count num">{count(home.counts).toLocaleString()}</span>}
            </Link>
          ))}
        </nav>
        {home.continueWatching.length > 0 && (
          <Shelf title="Continue watching" id="continue" action={<Link to="/continue">See all</Link>}>
            {home.continueWatching.map((c) => (
              <ContinueCard key={c.media.id} item={c} />
            ))}
          </Shelf>
        )}
        {home.recentlyAdded.length > 0 && (
          <Shelf title="Recently added" id="recent" action={<Link to="/recent">See all</Link>}>
            {home.recentlyAdded.map((m) => (
              <PosterCard key={m.id} media={m} showCategory />
            ))}
          </Shelf>
        )}
        {home.newEpisodes.length > 0 && (
          <Shelf title="New episodes" id="new">
            {home.newEpisodes.map((n) => (
              <PosterCard key={n.media.id} media={n.media} caption={`${episodeLabel(n.latest.season, n.latest.number)} is the latest`} />
            ))}
          </Shelf>
        )}
        {trending.length > 0 && (
          <Shelf title="Trending now" id="trending">
            {trending.map((i) => (
              <DiscoverCard key={`${i.provider}-${i.externalId}`} item={i} />
            ))}
          </Shelf>
        )}
        {home.favorites.length > 0 && (
          <Shelf title="Favorites" id="favorites" action={<Link to="/favorites">See all</Link>}>
            {home.favorites.map((m) => (
              <PosterCard key={m.id} media={m} showCategory />
            ))}
          </Shelf>
        )}
        {home.recentlyWatched.length > 0 && (
          <Shelf title="Recently watched" id="watched">
            {home.recentlyWatched.map((m) => (
              <PosterCard key={m.id} media={m} showCategory />
            ))}
          </Shelf>
        )}
        {home.continueWatching.length === 0 && home.recentlyAdded.length === 0 && (
          <EmptyState title="Nothing to watch yet" icon={<FolderPlus size={22} />}>
            Your folders are listed, but they hold no video files yet.
          </EmptyState>
        )}
      </div>
    </div>
  );
}
