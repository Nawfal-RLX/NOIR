import { useCallback, useEffect, useMemo, useState } from 'react';
import { Link, useSearchParams } from 'react-router-dom';
import { ArrowDownAZ, ArrowUpAZ, FolderPlus, SearchX } from 'lucide-react';
import { Button, Chip, EmptyState, Select, SearchInput, Segmented, Skeleton } from '@/components/ui';
import { PosterCard, VirtualGrid } from '@/components/media';
import { useCounts, useLibrary } from '@/hooks/queries';
import type { Category, MediaCard, MediaQuery, SortDir, SortKey, WatchFilter } from '@/types/api';

const SORTS: { value: SortKey; label: string; natural: SortDir }[] = [
  { value: 'title', label: 'Title', natural: 'asc' },
  { value: 'recentlyAdded', label: 'Recently added', natural: 'desc' },
  { value: 'recentlyWatched', label: 'Recently watched', natural: 'desc' },
  { value: 'year', label: 'Year', natural: 'desc' },
  { value: 'rating', label: 'Rating', natural: 'desc' },
  { value: 'unwatched', label: 'Unwatched episodes', natural: 'desc' },
];

const WATCH: { value: WatchFilter; label: string }[] = [
  { value: 'all', label: 'All' },
  { value: 'unwatched', label: 'Unwatched' },
  { value: 'inProgress', label: 'In progress' },
  { value: 'watched', label: 'Watched' },
];

type CategoryChoice = 'all' | Category;

export interface LibraryPageProps {
  title: string;
  /** Categories this page is fixed to (empty = the visitor may choose). */
  categories?: Category[];
  favoritesOnly?: boolean;
  /** Offer a switch between the listed categories (e.g. anime series / anime movies). */
  splitCategories?: boolean;
  /** The sort the page opens with; the visitor may still change it. */
  defaultSort?: SortKey;
  /** Open with "Recently added" switched on (the visitor may switch it off). */
  defaultRecent?: boolean;
  empty?: { title: string; text: string };
}

const CATEGORY_CHOICES: { value: CategoryChoice; label: string }[] = [
  { value: 'all', label: 'Everything' },
  { value: 'movie', label: 'Movies' },
  { value: 'series', label: 'Series' },
  { value: 'anime', label: 'Anime' },
  { value: 'anime-movie', label: 'Anime movies' },
];

/** Library, Movies, Series, Anime and Favorites: one page with different starting points. */
export function LibraryPage({ title, categories, favoritesOnly, splitCategories, defaultSort = 'title', defaultRecent = false, empty }: LibraryPageProps) {
  const [params, setParams] = useSearchParams();
  const { data: counts } = useCounts();

  const sort = (params.get('sort') as SortKey | null) ?? defaultSort;
  const natural = SORTS.find((s) => s.value === sort)?.natural ?? 'asc';
  const dir = (params.get('dir') as SortDir | null) ?? natural;
  const watch = (params.get('watch') as WatchFilter | null) ?? 'all';
  const fav = favoritesOnly || params.get('fav') === '1';
  const review = params.get('review') === '1';
  const recent = params.has('new') ? params.get('new') === '1' : defaultRecent;
  const missing = params.get('missing') === '1';
  const local = params.get('local') === '1';
  const pick = (params.get('cat') as CategoryChoice | null) ?? 'all';
  const urlText = params.get('q') ?? '';

  const [text, setText] = useState(urlText);
  useEffect(() => setText(urlText), [urlText]);

  const set = useCallback(
    (changes: Record<string, string | null>) => {
      setParams(
        (prev) => {
          const next = new URLSearchParams(prev);
          for (const [k, v] of Object.entries(changes)) {
            if (v == null || v === '') next.delete(k);
            else next.set(k, v);
          }
          return next;
        },
        { replace: true },
      );
    },
    [setParams],
  );

  // typing filters the grid after a short pause
  useEffect(() => {
    if (text === urlText) return;
    const t = window.setTimeout(() => set({ q: text.trim() || null }), 220);
    return () => window.clearTimeout(t);
  }, [text, urlText, set]);

  const effectiveCategories: Category[] = useMemo(() => {
    if (categories && categories.length > 0) {
      return splitCategories && pick !== 'all' && categories.includes(pick as Category) ? [pick as Category] : categories;
    }
    return pick === 'all' ? [] : [pick];
  }, [categories, splitCategories, pick]);

  const query: MediaQuery = useMemo(
    () => ({
      categories: effectiveCategories,
      search: urlText || null,
      favoritesOnly: fav,
      watch,
      needsReview: review,
      recentlyAdded: recent,
      missingOnly: missing,
      hasLocal: local ? true : null,
      sort,
      dir,
    }),
    [effectiveCategories, urlText, fav, watch, review, recent, missing, local, sort, dir],
  );

  const lib = useLibrary(query);
  const items: MediaCard[] = useMemo(() => lib.data?.pages.flatMap((p) => p.items) ?? [], [lib.data]);
  const total = lib.data?.pages[0]?.total ?? 0;
  const loadMore = useCallback(() => {
    if (lib.hasNextPage && !lib.isFetchingNextPage) void lib.fetchNextPage();
  }, [lib]);

  const filtered =
    Boolean(urlText) ||
    watch !== 'all' ||
    review ||
    missing ||
    local ||
    recent !== defaultRecent ||
    (fav && !favoritesOnly) || (splitCategories && pick !== 'all') || (!categories?.length && pick !== 'all');
  const showCategory = effectiveCategories.length !== 1;
  const libraryEmpty = (counts?.all ?? 1) === 0;

  return (
    <div className="page page--library">
      <header className="page__pad lib-head">
        <div className="lib-head__title">
          <h1 className="page-title">{title}</h1>
          {!lib.isLoading && (
            <span className="muted num" aria-live="polite">
              {total.toLocaleString()} {total === 1 ? 'title' : 'titles'}
            </span>
          )}
        </div>

        <div className="lib-tools" role="search" aria-label={`Filter ${title.toLowerCase()}`}>
          <div className="lib-tools__search">
            <SearchInput value={text} onChange={setText} placeholder={`Search in ${title.toLowerCase()}`} label={`Search in ${title.toLowerCase()}`} />
          </div>
          {!categories?.length && (
            <Select aria-label="Show" value={pick} onChange={(e) => set({ cat: e.target.value === 'all' ? null : e.target.value })} style={{ width: 170 }}>
              {CATEGORY_CHOICES.map((c) => (
                <option key={c.value} value={c.value}>
                  {c.label}
                </option>
              ))}
            </Select>
          )}
          {splitCategories && categories && categories.length > 1 && (
            <Segmented
              label="Kind"
              value={pick === 'all' ? 'all' : pick}
              options={[{ value: 'all' as CategoryChoice, label: 'All' }, ...categories.map((c) => ({ value: c as CategoryChoice, label: c === 'anime' ? 'Series' : 'Movies' }))]}
              onChange={(v) => set({ cat: v === 'all' ? null : v })}
            />
          )}
          <div className="lib-tools__sort">
            <Select aria-label="Sort by" value={sort} onChange={(e) => set({ sort: e.target.value === defaultSort ? null : e.target.value, dir: null })} style={{ width: 190 }}>
              {SORTS.map((s) => (
                <option key={s.value} value={s.value}>
                  {s.label}
                </option>
              ))}
            </Select>
            <button
              type="button"
              className="icon-btn icon-btn--solid"
              aria-label={dir === 'asc' ? 'Ascending order. Switch to descending' : 'Descending order. Switch to ascending'}
              data-tip={dir === 'asc' ? 'Ascending' : 'Descending'}
              onClick={() => set({ dir: dir === 'asc' ? 'desc' : 'asc' })}
            >
              {dir === 'asc' ? <ArrowDownAZ size={18} /> : <ArrowUpAZ size={18} />}
            </button>
          </div>
        </div>

        <div className="lib-chips" role="group" aria-label="Filters">
          {WATCH.map((w) => (
            <Chip key={w.value} pressed={watch === w.value} onClick={() => set({ watch: w.value === 'all' ? null : w.value })}>
              {w.label}
            </Chip>
          ))}
          {!favoritesOnly && (
            <Chip pressed={fav} onClick={() => set({ fav: fav ? null : '1' })}>
              Favorites
            </Chip>
          )}
          <Chip pressed={recent} onClick={() => set({ new: !recent === defaultRecent ? null : !recent ? '1' : '0' })}>
            Recently added
          </Chip>
          <Chip pressed={missing} onClick={() => set({ missing: missing ? null : '1' })}>
            Missing local files
          </Chip>
          <Chip pressed={local} onClick={() => set({ local: local ? null : '1' })}>
            Available episodes
          </Chip>
          {(counts?.needsReview ?? 0) > 0 && (
            <Chip pressed={review} onClick={() => set({ review: review ? null : '1' })}>
              Needs a look ({counts?.needsReview})
            </Chip>
          )}
          {filtered && (
            <Button variant="ghost" size="small" onClick={() => setParams({}, { replace: true })}>
              Clear filters
            </Button>
          )}
        </div>
      </header>

      <div className="page__pad lib-body">
        {lib.isLoading ? (
          <div className="lib-skeleton" aria-busy="true" aria-label="Loading">
            {Array.from({ length: 18 }, (_, i) => (
              <Skeleton key={i} height={250} />
            ))}
          </div>
        ) : items.length === 0 ? (
          libraryEmpty ? (
            <EmptyState
              blinds
              icon={<FolderPlus size={24} />}
              title={empty?.title ?? 'Nothing here yet'}
              action={
                <Link to="/settings/library" className="btn btn--primary">
                  Choose a media folder
                </Link>
              }
            >
              {empty?.text ?? 'Add the folder where your films and series live and they will appear here.'}
            </EmptyState>
          ) : filtered ? (
            <EmptyState icon={<SearchX size={24} />} title="Nothing matches" action={<Button onClick={() => setParams({}, { replace: true })}>Clear filters</Button>}>
              No title fits the filters you chose.
            </EmptyState>
          ) : (
            <EmptyState icon={<SearchX size={24} />} title={empty?.title ?? `No ${title.toLowerCase()} yet`}>
              {empty?.text ?? 'Titles of this kind appear here as soon as NOIR finds them in your folders.'}
            </EmptyState>
          )
        ) : (
          <VirtualGrid
            label={title}
            items={items}
            total={total}
            getKey={(m) => m.id}
            render={(m) => <PosterCard media={m} showCategory={showCategory} />}
            onEndReached={loadMore}
          />
        )}
      </div>
    </div>
  );
}
