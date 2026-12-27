import { useEffect, useMemo, useRef, useState } from 'react';
import { useVirtualizer } from '@tanstack/react-virtual';
import { Banner, Button, Checkbox, Chip, Dialog, SearchInput, Spinner } from '@/components/ui';
import { Artwork } from '@/components/media';
import { useToasts } from '@/app/toasts';
import { useCounts, useLibrary } from '@/hooks/queries';
import { api } from '@/services/api';
import { categoryLabel, needsAttention, plural } from '@/services/format';
import type { Category, MediaCard, MediaQuery, RefreshFields } from '@/types/api';
import { anyField, type RefreshChoice } from './syncModel';

const ROW = 60;
const PAGE = 240;
/** Safety stop for "Select All": no library has more titles than this. */
const SELECT_ALL_LIMIT = 20_000;

const CATEGORIES: { value: Category; label: string }[] = [
  { value: 'movie', label: 'Movies' },
  { value: 'series', label: 'Series' },
  { value: 'anime', label: 'Anime' },
  { value: 'anime-movie', label: 'Anime movies' },
];

const FIELD_OPTIONS: { key: keyof RefreshFields; label: string; hint: string }[] = [
  { key: 'details', label: 'Details', hint: 'Ratings, descriptions, genres, titles' },
  { key: 'artwork', label: 'Artwork', hint: 'Posters, backdrops, episode stills' },
  { key: 'episodes', label: 'Episodes', hint: 'Episode titles, descriptions, air dates' },
];

function useDebounced<T>(value: T, ms: number): T {
  const [v, setV] = useState(value);
  useEffect(() => {
    const t = window.setTimeout(() => setV(value), ms);
    return () => window.clearTimeout(t);
  }, [value, ms]);
  return v;
}

/**
 * Settings → Updates → Refresh Metadata → "Choose titles". A searchable list of the whole library
 * with multi-select; nothing is fetched here. The choice goes back to the Updates tab, and the
 * Confirm button there runs it.
 */
export function RefreshDialog({
  initial,
  onConfirm,
  onClose,
}: {
  initial: RefreshChoice;
  onConfirm: (choice: RefreshChoice) => void;
  onClose: () => void;
}) {
  const toasts = useToasts();
  const [search, setSearch] = useState('');
  const [categories, setCategories] = useState<Category[]>([]);
  const [selected, setSelected] = useState<ReadonlySet<number>>(() => new Set(initial.mediaIds));
  const [fields, setFields] = useState<RefreshFields>(initial.fields);
  const [loadingAll, setLoadingAll] = useState(false);

  const debounced = useDebounced(search.trim(), 250);
  const query = useMemo<MediaQuery>(
    () => ({ categories, search: debounced || null, sort: 'title', dir: 'asc' }),
    [categories, debounced],
  );
  const library = useLibrary(query);
  const { data: counts } = useCounts();

  const items = useMemo<MediaCard[]>(() => library.data?.pages.flatMap((p) => p.items) ?? [], [library.data]);
  const total = library.data?.pages[0]?.total ?? 0;
  const filtered = categories.length > 0 || debounced.length > 0;

  const scroller = useRef<HTMLDivElement>(null);
  const virtualizer = useVirtualizer({
    count: Math.max(total, items.length),
    getScrollElement: () => scroller.current,
    estimateSize: () => ROW,
    overscan: 8,
  });
  const virtual = virtualizer.getVirtualItems();
  const lastVisible = virtual[virtual.length - 1]?.index ?? -1;
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = library;
  useEffect(() => {
    if (hasNextPage && !isFetchingNextPage && lastVisible >= items.length - 12) void fetchNextPage();
  }, [lastVisible, items.length, hasNextPage, isFetchingNextPage, fetchNextPage]);

  // a new search starts at the top of the list
  useEffect(() => {
    scroller.current?.scrollTo({ top: 0 });
  }, [query]);

  const toggle = (id: number, on: boolean) =>
    setSelected((prev) => {
      const next = new Set(prev);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });

  const selectAll = async () => {
    setLoadingAll(true);
    try {
      const ids: number[] = [];
      let offset = 0;
      while (offset < SELECT_ALL_LIMIT) {
        const page = await api.library({ ...query, limit: PAGE, offset });
        for (const m of page.items) ids.push(m.id);
        offset += page.items.length;
        if (page.items.length === 0 || offset >= page.total) break;
      }
      setSelected((prev) => new Set([...prev, ...ids]));
    } catch (e) {
      toasts.push({ tone: 'error', title: 'Could not select every title', body: e instanceof Error ? e.message : undefined, durationMs: 7000 });
    } finally {
      setLoadingAll(false);
    }
  };

  const noFields = !anyField(fields);
  const canConfirm = selected.size > 0 && !noFields;

  return (
    <Dialog
      title="Refresh Metadata"
      size="wide"
      onClose={onClose}
      footer={
        <>
          <span className="spacer" role="status" aria-live="polite">
            {plural(selected.size, 'title')} selected
          </span>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" disabled={!canConfirm} onClick={() => onConfirm({ mediaIds: [...selected], fields })}>
            Confirm selection
          </Button>
        </>
      }
    >
      <div className="rd">
        <p className="muted rd__intro">
          Choose the titles whose details NOIR should fetch again. What you watched, where you stopped, your favorites and the links to your files are never changed.
          Nothing is fetched until you press Confirm on the Updates page.
        </p>

        <div className="rd__tools">
          <SearchInput value={search} onChange={setSearch} label="Search your library" placeholder="Search your library" autoFocus />
          <div className="rd__chips" role="group" aria-label="Show only">
            {CATEGORIES.map((c) => (
              <Chip
                key={c.value}
                pressed={categories.includes(c.value)}
                onClick={() => setCategories((cur) => (cur.includes(c.value) ? cur.filter((x) => x !== c.value) : [...cur, c.value]))}
              >
                {c.label}
              </Chip>
            ))}
          </div>
        </div>

        <div className="rd__bar">
          <span className="muted" aria-live="polite">
            {library.isLoading
              ? 'Loading your library'
              : filtered
                ? `${plural(total, 'title')} match${total === 1 ? 'es' : ''}${counts ? `, of ${counts.all} in your library` : ''}`
                : `${plural(total, 'title')} in your library`}
          </span>
          <span className="rd__bar-actions">
            <Button size="small" variant="ghost" onClick={() => void selectAll()} busy={loadingAll} disabled={total === 0}>
              Select All
            </Button>
            <Button size="small" variant="ghost" onClick={() => setSelected(new Set())} disabled={selected.size === 0}>
              Clear Selection
            </Button>
          </span>
        </div>

        {library.isError ? (
          <Banner tone="danger" title="Your library could not be listed">
            {library.error instanceof Error ? library.error.message : 'Try again in a moment.'}
          </Banner>
        ) : (
          <div ref={scroller} className="rd__list" role="region" aria-label="Titles to refresh" tabIndex={-1}>
            {library.isLoading ? (
              <div className="rd__empty">
                <Spinner label="Loading your library" />
              </div>
            ) : total === 0 ? (
              <div className="rd__empty">
                <strong>{filtered ? 'Nothing matches' : 'Your library is empty'}</strong>
                <span className="muted">{filtered ? 'Try a different search, or clear the filters.' : 'Add a folder under Library, then come back.'}</span>
              </div>
            ) : (
              <ul className="rd__inner" style={{ height: virtualizer.getTotalSize() }}>
                {virtual.map((row) => {
                  const m = items[row.index];
                  return (
                    <li
                      key={row.key}
                      className="rd__row"
                      style={{ height: ROW, transform: `translateY(${row.start}px)` }}
                      aria-setsize={total}
                      aria-posinset={row.index + 1}
                    >
                      {m ? (
                        <label className="rd__label">
                          <span className="check">
                            <input
                              type="checkbox"
                              checked={selected.has(m.id)}
                              aria-label={`${m.title}${m.year ? `, ${m.year}` : ''}`}
                              onChange={(e) => toggle(m.id, e.target.checked)}
                            />
                          </span>
                          <Artwork src={m.poster} title={m.title} year={m.year} ratio="poster" compact className="rd__art" />
                          <span className="rd__text">
                            <span className="rd__title truncate" title={m.title}>
                              {m.title}
                            </span>
                            <span className="meta-row meta-row--small">
                              {m.year ? <span>{m.year}</span> : null}
                              <span>{categoryLabel(m.category)}</span>
                              {needsAttention(m.metadataState) && <span>Needs a look</span>}
                            </span>
                          </span>
                        </label>
                      ) : (
                        <span className="rd__label rd__label--loading">
                          <Spinner />
                        </span>
                      )}
                    </li>
                  );
                })}
              </ul>
            )}
          </div>
        )}

        <fieldset className="rd__fields">
          <legend>What to refresh</legend>
          {FIELD_OPTIONS.map((f) => (
            <Checkbox key={f.key} checked={fields[f.key]} onChange={(on) => setFields((cur) => ({ ...cur, [f.key]: on }))}>
              <span className="rd__field">
                <span>{f.label}</span>
                <span className="quiet">{f.hint}</span>
              </span>
            </Checkbox>
          ))}
          {noFields && (
            <p className="field__error" role="alert">
              Choose at least one: details, artwork or episodes.
            </p>
          )}
        </fieldset>
      </div>
    </Dialog>
  );
}
