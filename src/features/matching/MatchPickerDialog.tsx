import { useEffect, useMemo, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Link } from 'react-router-dom';
import { CloudOff, KeyRound, SearchX } from 'lucide-react';
import { Banner, Button, Dialog, Segmented, SearchInput, Skeleton } from '@/components/ui';
import { Artwork } from '@/components/media/Artwork';
import { api } from '@/services/api';
import { keys } from '@/hooks/queries';
import { useToasts } from '@/app/toasts';
import type { CandidateDto, Provider } from '@/types/api';

/** The word a match score is shown as. It is never presented as a rating. */
export function matchQuality(score: number): 'Strong match' | 'Possible match' | 'Weak match' {
  if (score >= 0.85) return 'Strong match';
  if (score >= 0.6) return 'Possible match';
  return 'Weak match';
}

const PROVIDER_LABEL: Record<Provider, string> = { tmdb: 'TMDB', anilist: 'AniList' };

interface Props {
  mediaId: number;
  /** What to search for first; defaults to the title NOIR read from the folder name. */
  initialQuery?: string;
  /**
   * Choose the entry that is one season of an anime instead of the match of the whole title: AniList only,
   * and only this season is changed.
   */
  season?: number;
  onClose: () => void;
}

/**
 * "Choose the right match": the candidates a provider offers for a title, side by side
 * with poster, year and description, so the choice is the person's and never a guess.
 * With `season`, the same list picks the AniList entry that is that season of an anime.
 */
export function MatchPickerDialog({ mediaId, initialQuery, season, onClose }: Props) {
  const qc = useQueryClient();
  const toasts = useToasts();
  const [text, setText] = useState(initialQuery ?? '');
  const [query, setQuery] = useState<string | null>(initialQuery?.trim() ? initialQuery.trim() : null);
  const [provider, setProvider] = useState<Provider | null>(null);
  const [chosen, setChosen] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const listRef = useRef<HTMLUListElement>(null);
  const seasonName = season === 0 ? 'Specials' : `Season ${season}`;

  const result = useQuery({
    queryKey: season != null ? ['candidates', mediaId, 'season', season, query] : ['candidates', mediaId, provider, query],
    queryFn: () => (season != null ? api.seasonCandidates(mediaId, season, query) : api.matchCandidates(mediaId, query, provider)),
    retry: false,
    staleTime: 60_000,
  });
  const data = result.data;
  const used: Provider = season != null ? 'anilist' : (provider ?? data?.provider ?? 'tmdb');

  // the search box starts from the title the engine searched for
  useEffect(() => {
    if (data && !text && !query) setText(data.query);
  }, [data, text, query]);
  // a new result list starts with nothing chosen
  useEffect(() => setChosen(null), [data]);

  const candidates = useMemo(() => data?.candidates ?? [], [data]);
  const keyOf = (c: CandidateDto) => `${c.provider}:${c.externalId}`;
  const selected = candidates.find((c) => keyOf(c) === chosen) ?? null;

  const search = () => setQuery(text.trim() || null);

  const choose = async () => {
    if (!selected) return;
    setSaving(true);
    try {
      if (season != null) {
        await api.setSeasonMatch(mediaId, season, selected.externalId);
      } else {
        const m = await api.setMatch(mediaId, selected.provider, selected.externalId);
        toasts.push({
          tone: 'success',
          title: `Matched to ${m.title}${m.year ? ` (${m.year})` : ''}`,
          body: m.fallbackUsed ? 'Episode details come from TMDB, as you chose in Settings.' : 'Your watch history and favorites are kept.',
        });
      }
      for (const k of [keys.details(mediaId), keys.episodes(mediaId), keys.unassigned(mediaId), ['library'], keys.home, keys.counts]) {
        void qc.invalidateQueries({ queryKey: k });
      }
      if (season != null) {
        toasts.push({
          tone: 'success',
          title: `${seasonName} is now “${selected.title}”${selected.year ? ` (${selected.year})` : ''}`,
          body: 'Only this season changed. The other seasons, your watch history and favorites are kept, and NOIR keeps this choice.',
        });
      }
      onClose();
    } catch (e) {
      toasts.push({ tone: 'error', title: 'The match was not saved', body: e instanceof Error ? e.message : undefined, durationMs: 7000 });
    } finally {
      setSaving(false);
    }
  };

  const onListKey = (e: React.KeyboardEvent) => {
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(e.key)) return;
    const radios = [...(listRef.current?.querySelectorAll<HTMLElement>('[role="radio"]') ?? [])];
    const at = radios.indexOf(document.activeElement as HTMLElement);
    if (radios.length === 0) return;
    e.preventDefault();
    const next =
      e.key === 'Home' ? 0 : e.key === 'End' ? radios.length - 1 : e.key === 'ArrowDown' ? Math.min(radios.length - 1, at + 1) : Math.max(0, at - 1);
    const c = candidates[next];
    if (c) {
      setChosen(keyOf(c));
      radios[next]?.focus();
    }
  };

  return (
    <Dialog
      title={season != null ? `Choose the entry for ${seasonName}` : 'Choose the right match'}
      size="wide"
      onClose={onClose}
      description={
        season != null
          ? `Each season of an anime is an entry of its own on AniList. Pick the one that is ${seasonName} of this title: only this season changes, and NOIR keeps your choice.`
          : 'NOIR does not guess between similar titles. Pick the one that is yours; your watch history and favorites are kept.'
      }
      footer={
        <>
          <span className="spacer" title={selected ? `${selected.title}${selected.year ? `, ${selected.year}` : ''}` : undefined}>
            {selected ? `${selected.title}${selected.year ? `, ${selected.year}` : ''}` : 'Nothing chosen yet'}
          </span>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" onClick={choose} disabled={!selected} busy={saving}>
            {season != null ? `Use for ${seasonName}` : 'Use this match'}
          </Button>
        </>
      }
    >
      <div className="picker__bar">
        <div className="picker__search">
          <SearchInput value={text} onChange={setText} onSubmit={search} placeholder="Search by title" label="Title to search for" autoFocus />
        </div>
        <Button onClick={search} disabled={!text.trim()}>
          Search
        </Button>
        {season == null && (
          <Segmented
            label="Search in"
            value={used}
            options={[
              { value: 'tmdb' as Provider, label: 'TMDB' },
              { value: 'anilist' as Provider, label: 'AniList' },
            ]}
            onChange={(p) => setProvider(p)}
          />
        )}
      </div>

      {result.isLoading && (
        <div className="picker__list" aria-busy="true" aria-label="Searching">
          {Array.from({ length: 4 }, (_, i) => (
            <Skeleton key={i} height={116} />
          ))}
        </div>
      )}

      {result.isError && (
        <Banner
          tone="danger"
          title="The search did not work"
          action={
            <Button size="small" onClick={() => void result.refetch()}>
              Try again
            </Button>
          }
        >
          {result.error instanceof Error ? result.error.message : 'Something went wrong while asking the provider.'}
        </Banner>
      )}

      {data?.needsCredentials && (
        <Banner
          tone="info"
          title="TMDB needs a credential"
          action={
            <Link to="/settings/metadata" className="btn btn--small" onClick={onClose}>
              <KeyRound size={14} aria-hidden="true" /> Open settings
            </Link>
          }
        >
          Movies and series are looked up on TMDB with your own free key. AniList needs none: switch to it above for anime.
        </Banner>
      )}

      {data?.offline && (
        <Banner
          tone="warn"
          title="You are offline"
          action={
            <Button size="small" icon={<CloudOff size={14} />} onClick={() => void result.refetch()}>
              Try again
            </Button>
          }
        >
          {data.message ?? 'The provider cannot be reached right now. Searching works again as soon as the connection does.'}
        </Banner>
      )}

      {data && !data.needsCredentials && !data.offline && candidates.length === 0 && (
        <div className="picker__empty">
          <SearchX size={22} aria-hidden="true" />
          <strong>Nothing found for “{data.query}”</strong>
          <span className="muted">{data.message ?? 'Try the original title, fewer words, or the other provider.'}</span>
        </div>
      )}

      {candidates.length > 0 && (
        <ul className="picker__list" role="radiogroup" aria-label="Possible matches" ref={listRef} onKeyDown={onListKey}>
          {candidates.map((c, i) => {
            const on = keyOf(c) === chosen;
            const quality = matchQuality(c.score);
            return (
              <li key={keyOf(c)}>
                <button
                  type="button"
                  role="radio"
                  aria-checked={on}
                  tabIndex={on || (!chosen && i === 0) ? 0 : -1}
                  className="candidate"
                  data-on={on}
                  // what is cut off in the list (a long original title, the description) can be read in full
                  title={[c.title, c.originalTitle && c.originalTitle !== c.title ? c.originalTitle : '', c.overview ?? ''].filter(Boolean).join('\n')}
                  onClick={() => setChosen(keyOf(c))}
                >
                  <Artwork src={c.poster} title={c.title} year={c.year} ratio="poster" compact className="candidate__art" />
                  <span className="candidate__text">
                    <strong className="candidate__title">{c.title}</strong>
                    {c.originalTitle && c.originalTitle !== c.title && <span className="quiet truncate">{c.originalTitle}</span>}
                    <span className="meta-row meta-row--small">
                      {c.year && <span>{c.year}</span>}
                      {c.format && <span>{c.format}</span>}
                      {c.episodeCount != null && c.episodeCount > 0 && <span>{c.episodeCount} episodes</span>}
                      {c.rating != null && c.rating > 0 && <span className="num">{c.rating.toFixed(1)} rating</span>}
                      <span>{PROVIDER_LABEL[c.provider]}</span>
                    </span>
                    {c.overview && <span className="candidate__overview clamp-2 muted">{c.overview}</span>}
                  </span>
                  <span className={`candidate__quality candidate__quality--${quality.split(' ')[0]!.toLowerCase()}`}>{quality}</span>
                </button>
              </li>
            );
          })}
        </ul>
      )}
    </Dialog>
  );
}
